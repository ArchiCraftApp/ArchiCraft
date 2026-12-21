//! Walls (SRS 4.11; WAL-001, WAL-003, WAL-033).

use glam::DVec2;
use serde::{Deserialize, Serialize};

use super::{
    Kind, KindDescriptor, KindPart, KindTag, PlanMeasure, StoreyLinkRef, Vertical, VerticalLink, plan_bounds_of, vertical,
};
use crate::element::{Element, IfcClass, Position, PredefinedType, StructuralFunction, TopLink};
use crate::fields::{self, FieldSpec, FieldType, FieldValue, Section};
use crate::ids::{MaterialId, StoreyId};
use crate::message::Message;
use crate::outline::{ReshapeError, ReshapeOp};
use crate::project::{DefaultsSlot, Project};
use crate::selection::{PartClass, PartRef};
use crate::storey::StoreyList;
use crate::template::TemplateContext;
use crate::transform::{Transform, TransformContext, TransformError, TransformNote, TransformSupport, Transformed};
use crate::validate;

/// Location of a wall's reference line within its thickness (WAL-003).
///
/// The reference line runs from start to end. The exterior side is on the
/// right of that direction and the interior side on the left, so walls drawn
/// counter-clockwise around a building have their exterior faces outside.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ReferenceLine {
    Outside,
    Center,
    Inside,
    /// Distance of the reference line from the exterior face, towards the
    /// interior face.
    Custom(f64),
}

impl ReferenceLine {
    /// Offsets of the exterior and interior faces from the reference line,
    /// measured along the left-hand normal of the reference line.
    pub fn face_offsets(self, thickness: f64) -> (f64, f64) {
        let from_exterior = match self {
            ReferenceLine::Outside => 0.0,
            ReferenceLine::Center => thickness / 2.0,
            ReferenceLine::Inside => thickness,
            ReferenceLine::Custom(offset) => offset,
        };
        (-from_exterior, thickness - from_exterior)
    }

    /// Message key of the location's name (NFR-L10N-001).
    pub fn label_key(self) -> &'static str {
        match self {
            ReferenceLine::Outside => "model-reference-line-outside",
            ReferenceLine::Center => "model-reference-line-center",
            ReferenceLine::Inside => "model-reference-line-inside",
            ReferenceLine::Custom(_) => "model-reference-line-custom",
        }
    }

    /// The locations the `reference_line` field offers, in display order; a
    /// custom location stands for every offset.
    pub const ALL: [ReferenceLine; 4] = [
        ReferenceLine::Outside,
        ReferenceLine::Center,
        ReferenceLine::Inside,
        ReferenceLine::Custom(0.0),
    ];

    /// The location with the code `code` ([`Self::code`]); the code
    /// `custom` gives a custom location at `custom_offset` from the exterior
    /// face. `None` for an unknown code.
    pub fn from_code(code: &str, custom_offset: f64) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.code() == code).map(|r| match r {
            ReferenceLine::Custom(_) => ReferenceLine::Custom(custom_offset),
            other => other,
        })
    }

    /// The location's code in the `reference_line` field, as in files.
    pub fn code(self) -> &'static str {
        match self {
            ReferenceLine::Outside => "outside",
            ReferenceLine::Center => "center",
            ReferenceLine::Inside => "inside",
            ReferenceLine::Custom(_) => "custom",
        }
    }

    /// Next location, for cycling while drawing (WAL-007).
    pub fn next(self) -> Self {
        match self {
            ReferenceLine::Outside => ReferenceLine::Center,
            ReferenceLine::Center => ReferenceLine::Inside,
            ReferenceLine::Inside | ReferenceLine::Custom(_) => ReferenceLine::Outside,
        }
    }
}

/// A side of a wall: the exterior side lies on the right of the reference
/// line's direction, the interior side on its left (WAL-003).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WallSide {
    Exterior,
    Interior,
}

/// The wall's own selectable parts (SEL-008), beside its start and end,
/// which are nodes 0 and 1 of [`PartRef`](crate::selection::PartRef)'s ring 0,
/// and its reference line, edge 0 of ring 0 between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WallPart {
    /// Skin `index` of the wall's skins counted from the exterior face; a
    /// wall without a layer structure has the one skin 0.
    Skin { index: u16 },
    /// The exterior or interior face along the whole wall, which
    /// [`ReshapeOp::MoveFace`] drags to change the thickness (WAL-033).
    Face { side: WallSide },
}

impl From<WallPart> for KindPart {
    fn from(part: WallPart) -> Self {
        KindPart::Wall(part)
    }
}

/// One skin of a wall: a band along the reference line through the wall's
/// whole length (SEL-008). Skins are numbered from the exterior face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinBand {
    /// Distance of the band's exterior side from the wall's exterior face,
    /// towards the interior face.
    pub offset: f64,
    pub thickness: f64,
    pub material: MaterialId,
}

/// The wall's start as a selectable part (SEL-008).
const START: PartRef = PartRef::Node { ring: 0, index: 0 };

/// The wall's end as a selectable part (SEL-008).
const END: PartRef = PartRef::Node { ring: 0, index: 1 };

/// The wall's reference line from start to end as a selectable part, the
/// one edge of ring 0 (SEL-008), which [`ReshapeOp::OffsetWall`] moves.
const REFERENCE_LINE: PartRef = PartRef::Edge { ring: 0, index: 0 };

/// The face on `side` as a selectable part (SEL-008).
const fn face(side: WallSide) -> PartRef {
    PartRef::Kind(KindPart::Wall(WallPart::Face { side }))
}

/// A straight wall (WAL-001, WAL-003).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wall {
    pub start: DVec2,
    pub end: DVec2,
    pub thickness: f64,
    pub reference_line: ReferenceLine,
    /// Base offset relative to the home storey elevation.
    pub base_offset: f64,
    pub top: TopLink,
    pub material: MaterialId,
}

impl Wall {
    pub fn length(&self) -> f64 {
        self.start.distance(self.end)
    }

    pub fn direction(&self) -> DVec2 {
        (self.end - self.start).normalize_or_zero()
    }

    /// The wall's skins from the exterior face (SEL-008): one band through
    /// the whole thickness, of the wall's material, as long as walls have no
    /// layer structure; a layer structure fills it with its layers without
    /// changing how [`WallPart::Skin`] addresses them.
    pub fn skin_bands(&self) -> Vec<SkinBand> {
        vec![SkinBand {
            offset: 0.0,
            thickness: self.thickness,
            material: self.material,
        }]
    }

    /// The number of skins, as a [`WallPart::Skin`] index.
    fn skin_count(&self) -> u16 {
        u16::try_from(self.skin_bands().len()).unwrap_or(u16::MAX)
    }

    /// The plan polygon of the skin `part` (SEL-008): its band along the
    /// unjoined wall, exterior side from start to end, then the interior
    /// side back. `None` unless `part` is a skin the wall has.
    fn skin_outline(&self, part: &PartRef) -> Option<[DVec2; 4]> {
        let PartRef::Kind(KindPart::Wall(WallPart::Skin { index })) = *part else {
            return None;
        };
        let band = *self.skin_bands().get(usize::from(index))?;
        let normal = self.direction().perp();
        let (exterior, _) = self.reference_line.face_offsets(self.thickness);
        let (outer, inner) = (exterior + band.offset, exterior + band.offset + band.thickness);
        Some([
            self.start + normal * outer,
            self.end + normal * outer,
            self.end + normal * inner,
            self.start + normal * inner,
        ])
    }

    /// The offset of the face on `side` from the reference line along its
    /// left-hand normal ([`ReferenceLine::face_offsets`]).
    pub fn face_offset(&self, side: WallSide) -> f64 {
        let (exterior, interior) = self.reference_line.face_offsets(self.thickness);
        match side {
            WallSide::Exterior => exterior,
            WallSide::Interior => interior,
        }
    }

    /// The face on `side` along the unjoined wall, from beside the start to
    /// beside the end (SEL-008).
    fn face_line(&self, side: WallSide) -> [DVec2; 2] {
        let offset = self.direction().perp() * self.face_offset(side);
        [self.start + offset, self.end + offset]
    }

    /// The wall with the face on `side` moved to `offset` from the reference
    /// line, along its left-hand normal (WAL-033), and start and end as they
    /// are (WAL-004). The thickness follows: an Outside or Inside wall moves
    /// only the dragged face; a Center wall stays centred, both faces at
    /// `offset` from the line on either side; a Custom wall moves the
    /// dragged face and keeps the other, its custom offset following the
    /// exterior face. The face that carries the reference line of an
    /// Outside or Inside wall is refused: dragging it would move the line,
    /// which is the job of [`ReshapeOp::OffsetWall`]. Does not validate the
    /// result: a face dragged across the other gives a thickness that
    /// validation rejects.
    pub fn with_face_at(&self, side: WallSide, offset: f64) -> Result<Wall, Message> {
        if !offset.is_finite() {
            return Err(Message::new("model-error-invalid-distance"));
        }
        let (exterior, interior) = self.reference_line.face_offsets(self.thickness);
        let (reference_line, thickness) = match (self.reference_line, side) {
            (ReferenceLine::Outside, WallSide::Exterior) | (ReferenceLine::Inside, WallSide::Interior) => {
                return Err(Message::new("model-error-face-on-reference-line"));
            }
            (ReferenceLine::Outside, WallSide::Interior) => (ReferenceLine::Outside, offset - exterior),
            (ReferenceLine::Inside, WallSide::Exterior) => (ReferenceLine::Inside, interior - offset),
            (ReferenceLine::Center, WallSide::Exterior) => (ReferenceLine::Center, -2.0 * offset),
            (ReferenceLine::Center, WallSide::Interior) => (ReferenceLine::Center, 2.0 * offset),
            (ReferenceLine::Custom(_), WallSide::Exterior) => (ReferenceLine::Custom(-offset), interior - offset),
            (ReferenceLine::Custom(custom), WallSide::Interior) => (ReferenceLine::Custom(custom), offset - exterior),
        };
        Ok(Wall {
            reference_line,
            thickness,
            ..self.clone()
        })
    }

    /// The wall moved by `distance` along the left-hand normal of its
    /// reference line (WAL-033): the plan move of [`Kind::transform`], so an
    /// offset is exactly a move by that vector.
    pub fn offset_by(&self, distance: f64) -> Result<Wall, Message> {
        if !distance.is_finite() {
            return Err(Message::new("model-error-invalid-distance"));
        }
        let delta = self.direction().perp() * distance;
        match self.transform(&Transform::plan_move(delta), &TransformContext::plan()) {
            Ok(moved) => Ok(moved.value),
            Err(TransformError::Invalid(message) | TransformError::Unsupported { reason: message, .. }) => {
                Err(message)
            }
        }
    }

    /// The wall's base offset and top as a [`VerticalLink`] (ELM-006).
    pub fn link(&self) -> VerticalLink {
        VerticalLink {
            base_offset: self.base_offset,
            top: self.top,
        }
    }

    /// Sets the wall's base offset and top from `link` (ELM-006). Does not
    /// validate the link; validation runs when a command applies the wall.
    pub fn set_link(&mut self, link: VerticalLink) {
        self.base_offset = link.base_offset;
        self.top = link.top;
    }

    /// Applies `change` to the wall's vertical link. The [`VerticalLink`]
    /// helpers leave the link unchanged when they fail.
    fn change_link<T>(&mut self, change: impl FnOnce(&mut VerticalLink) -> T) -> T {
        let mut link = self.link();
        let result = change(&mut link);
        self.set_link(link);
        result
    }
}

/// The wall tool's defaults in the template (Appendix D.2): 0.25 m brick on
/// the exterior walls layer, the reference line on the exterior face, the
/// top linked to the home storey + 1.
fn template_defaults(context: &TemplateContext<'_>) -> DefaultsSlot {
    DefaultsSlot {
        layer: context.layer("Exterior walls"),
        position: Position::Exterior,
        structural: StructuralFunction::Undefined,
        ifc_class: Wall::DESCRIPTOR.default_class,
        predefined_type: None,
        kind: Wall {
            start: DVec2::ZERO,
            end: DVec2::X,
            thickness: 0.25,
            reference_line: ReferenceLine::Outside,
            base_offset: 0.0,
            top: TopLink::Relative {
                storeys: 1,
                offset: 0.0,
            },
            material: context.material("Brick"),
        }
        .into(),
    }
}

impl Project {
    /// A new wall from `start` to `end` on `storey` with the wall tool's
    /// defaults (ELM-001). `nth` numbers walls created together.
    pub fn new_wall(&self, storey: StoreyId, start: DVec2, end: DVec2, nth: u32) -> Element {
        let mut element = self.new_element(KindTag::Wall, storey, nth)
            .unwrap_or_else(|| unreachable!("walls have template defaults"));
        if let Some(wall) = element.as_wall_mut() {
            (wall.start, wall.end) = (start, end);
        }
        element
    }
}

impl Vertical for Wall {
    fn link_of(element: &Element) -> Option<VerticalLink> {
        element.as_wall().map(Wall::link)
    }

    fn set_link_of(element: &mut Element, link: VerticalLink) {
        if let Some(wall) = element.as_wall_mut() {
            wall.set_link(link);
        }
    }
}

const HEIGHT_FIELDS: [FieldSpec; 6] = vertical::fields::<Wall>("model-error-wall-height-range");

/// The wall's parameters (WAL-001, WAL-003, ELM-006), ranged as
/// [`validate::validate_wall`] checks them (ELM-017).
const FIELDS: &[FieldSpec] = &[
    FieldSpec::new(
        "thickness",
        "model-field-thickness",
        Section::Geometry,
        FieldType::Length,
        |e, _| e.as_wall().map(|w| FieldValue::Length(w.thickness)),
        |e, v, _| {
            if let (Some(w), Some(v)) = (e.as_wall_mut(), fields::length(v)) {
                w.thickness = v;
            }
        },
    )
    .ranged(validate::MIN_THICKNESS, validate::MAX_THICKNESS, "model-error-thickness-range"),
    FieldSpec::choice(
        "reference_line",
        "model-field-reference-line",
        Section::Geometry,
        |e, _| e.as_wall().map(|w| FieldValue::Code(w.reference_line.code())),
        |e, v, _| {
            let Some(w) = e.as_wall_mut() else { return };
            // A custom offset starts where the line is, so it does not move
            // the wall.
            let current = -w.reference_line.face_offsets(w.thickness).0;
            if let Some(line) = fields::code(v).and_then(|c| ReferenceLine::from_code(c, current)) {
                w.reference_line = line;
            }
        },
        |_, _| {
            ReferenceLine::ALL
                .iter()
                .map(|r| (FieldValue::Code(r.code()), fields::message(r.label_key())))
                .collect()
        },
    ),
    FieldSpec::new(
        "reference_offset",
        "model-field-reference-offset",
        Section::Geometry,
        FieldType::Elevation,
        |e, _| match e.as_wall()?.reference_line {
            ReferenceLine::Custom(offset) => Some(FieldValue::Length(offset)),
            _ => None,
        },
        |e, v, _| {
            if let (Some(w), Some(v)) = (e.as_wall_mut(), fields::length(v))
                && let ReferenceLine::Custom(_) = w.reference_line
            {
                w.reference_line = ReferenceLine::Custom(v);
            }
        },
    )
    .ranged(
        -validate::MAX_THICKNESS,
        validate::MAX_THICKNESS,
        "model-error-reference-line-range",
    ),
    HEIGHT_FIELDS[0],
    HEIGHT_FIELDS[1],
    HEIGHT_FIELDS[2],
    HEIGHT_FIELDS[3],
    HEIGHT_FIELDS[4],
    HEIGHT_FIELDS[5],
];

impl Kind for Wall {
    /// ELM-011: `IfcWall` by default, `IfcFooting` selectable; ELM-019:
    /// names `W-001`, `W-002`, …
    const DESCRIPTOR: KindDescriptor = KindDescriptor {
        label_key: "model-kind-wall",
        noun_key: "model-kind-wall-noun",
        node_prefix: "Wall",
        code: "wall",
        name_prefix: "W",
        default_class: IfcClass::Wall,
        ifc_classes: IfcClass::WALL_CLASSES,
        predefined_types: PredefinedType::for_class,
        has_tool: true,
        has_body: true,
        ifcx_node: true,
        construction: true,
        template_defaults: Some(template_defaults),
        fields: FIELDS,
        part_roles: &[],
        transforms: TransformSupport::UPRIGHT,
    };

    type Part = WallPart;

    fn material(&self) -> Option<MaterialId> {
        Some(self.material)
    }

    fn set_material(&mut self, material: MaterialId) {
        self.material = material;
    }

    fn validate(&self, _home: StoreyId, storeys: &StoreyList) -> Result<Self, Message> {
        validate::validate_wall(self)?;
        if self.link().missing_storey(storeys).is_some() {
            return Err(Message::new("model-error-wall-top-storey-missing"));
        }
        Ok(self.clone())
    }

    /// The ends are transformed in plan; a vertical move changes the base
    /// offset and keeps the top's link ([`VerticalLink::moved_up`]); a
    /// scale keeps the thickness, with a note (EDT-001, EDT-006).
    fn transform(&self, t: &Transform, ctx: &TransformContext<'_>) -> Result<Transformed<Self>, TransformError> {
        let (plan, dz) = super::upright_parts(t, &Self::DESCRIPTOR)?;
        let link = self.link().moved_up(dz, ctx)?;
        let (start, end) = (plan.transform_point2(self.start), plan.transform_point2(self.end));
        // A mirror swaps the sides of the reference line. Swapping the ends
        // keeps the exterior face on the right, now on the mirrored exterior
        // side (WAL-003).
        let (start, end) = if super::reverses(&plan) {
            (end, start)
        } else {
            (start, end)
        };
        let mut wall = Self {
            start,
            end,
            ..self.clone()
        };
        wall.set_link(link);
        let mut result = Transformed::new(wall);
        if super::scales(t) {
            result.notes.push(TransformNote::NotScaled { parameter: "thickness" });
        }
        Ok(result)
    }

    fn vertical_extent(&self, home: StoreyId, storeys: &StoreyList) -> Option<(f64, f64)> {
        self.link().extent(home, storeys)
    }

    fn storey_links(&self) -> Vec<StoreyLinkRef> {
        self.link().storey_links()
    }

    fn relative_top(&self) -> Option<i32> {
        self.link().relative_top()
    }

    fn rehome(&mut self, home: StoreyId, storeys: &StoreyList, _target: StoreyId, target_elevation: f64) -> Option<()> {
        self.change_link(|link| link.rehome(home, storeys, target_elevation))
    }

    fn relink(&mut self, home: StoreyId, storeys: &StoreyList, target: StoreyId) -> Option<()> {
        self.change_link(|link| link.relink(home, storeys, target))
    }

    fn unlink_storey(&mut self, home: StoreyId, storeys: &StoreyList, storey: StoreyId) -> bool {
        self.change_link(|link| link.unlink_storey(home, storeys, storey))
    }

    fn fix_top(&mut self, height: f64) -> bool {
        self.change_link(|link| link.fix_top(height))
    }

    /// The wall moved by `distance` along the left-hand normal of its
    /// reference line ([`Wall::offset_by`], EDT-010), which is also the copy
    /// of a chain of this one wall ([`crate::wall_chain`]).
    fn offset_copy(&self, distance: f64) -> Result<Self, ReshapeError> {
        self.offset_by(distance).map_err(ReshapeError::Invalid)
    }

    /// The corners of the unjoined footprint: both faces at both ends.
    fn plan_bounds(&self) -> Option<(DVec2, DVec2)> {
        let normal = self.direction().perp();
        let (exterior, interior) = self.reference_line.face_offsets(self.thickness);
        plan_bounds_of(
            [self.start, self.end]
                .into_iter()
                .flat_map(|p| [p + normal * exterior, p + normal * interior]),
        )
    }

    /// The length along the reference line (MEA-003).
    fn plan_measure(&self) -> Option<PlanMeasure> {
        Some(PlanMeasure::Length(self.length()))
    }

    /// The start and end, nodes 0 and 1 of ring 0, the reference line
    /// between them, edge 0 of ring 0, the exterior and the interior face,
    /// then the skins from the exterior face ([`Wall::skin_bands`])
    /// (SEL-008).
    fn part_refs(&self) -> Vec<PartRef> {
        let skins = (0..self.skin_count()).map(|index| PartRef::Kind(WallPart::Skin { index }.into()));
        [
            START,
            END,
            REFERENCE_LINE,
            face(WallSide::Exterior),
            face(WallSide::Interior),
        ]
        .into_iter()
        .chain(skins)
        .collect()
    }

    fn validate_part(&self, part: &PartRef) -> bool {
        match *part {
            START | END | REFERENCE_LINE => true,
            PartRef::Kind(KindPart::Wall(WallPart::Face { .. })) => true,
            PartRef::Kind(KindPart::Wall(WallPart::Skin { index })) => index < self.skin_count(),
            _ => false,
        }
    }

    /// "Node 1" and "Node 2" for the ends, as the nodes of an outline are
    /// named, "Reference line", "Exterior face" and "Interior face", and
    /// "Skin 1", "Skin 2", … from the exterior face.
    fn part_label(&self, part: &PartRef) -> Option<Message> {
        match *part {
            START => Some(Message::new("model-part-node").count("index", 1)),
            END => Some(Message::new("model-part-node").count("index", 2)),
            REFERENCE_LINE => Some(Message::new("model-part-reference-line")),
            PartRef::Kind(KindPart::Wall(WallPart::Face { side })) => Some(Message::new(match side {
                WallSide::Exterior => "model-part-exterior-face",
                WallSide::Interior => "model-part-interior-face",
            })),
            PartRef::Kind(KindPart::Wall(WallPart::Skin { index })) if index < self.skin_count() => {
                Some(Message::new("model-part-skin").count("index", usize::from(index) + 1))
            }
            _ => None,
        }
    }

    /// The ends are wall ends, moved like outline nodes (NFR-USE-002); the
    /// faces are wall faces and the reference line is the wall's body
    /// (WAL-033). Skins have no handle.
    fn part_class(&self, part: &PartRef) -> Option<PartClass> {
        match *part {
            START | END => Some(PartClass::WallEnd),
            REFERENCE_LINE => Some(PartClass::WallBody),
            PartRef::Kind(KindPart::Wall(WallPart::Face { .. })) => Some(PartClass::WallFace),
            _ => None,
        }
    }

    /// An end's point; the middle of the reference line or of a face along
    /// the unjoined wall; the middle of a skin's band.
    fn part_anchor(&self, part: &PartRef) -> Option<DVec2> {
        match *part {
            START => Some(self.start),
            END => Some(self.end),
            _ => {
                let points = self.part_outline(part)?;
                Some(points.iter().sum::<DVec2>() / points.len() as f64)
            }
        }
    }

    /// An end's point; the reference line from start to end; a face along
    /// the unjoined wall, in the same direction; a skin's band along the
    /// unjoined wall, from the start on its exterior side to the end, then
    /// back on its interior side, as the geometry's wall footprint runs.
    fn part_outline(&self, part: &PartRef) -> Option<Vec<DVec2>> {
        match *part {
            START => Some(vec![self.start]),
            END => Some(vec![self.end]),
            REFERENCE_LINE => Some(vec![self.start, self.end]),
            PartRef::Kind(KindPart::Wall(WallPart::Face { side })) => Some(Vec::from(self.face_line(side))),
            _ => self.skin_outline(part).map(Vec::from),
        }
    }

    /// The wall's direct manipulation (WAL-033) on its parts, all of them
    /// checked before any changes: [`ReshapeOp::MoveNode`] on an end, as on
    /// any outline node (NFR-USE-002); [`ReshapeOp::MoveFace`] on a face
    /// ([`Wall::with_face_at`]), keeping start and end (WAL-004); and
    /// [`ReshapeOp::OffsetWall`] on the reference line ([`Wall::offset_by`]),
    /// whose `keep_joined` the reshape command carries out on the joined
    /// walls. A part the wall does not have is not found; every other
    /// pairing is refused. Each part stays selected.
    fn reshape(&mut self, parts: &[PartRef], op: &ReshapeOp) -> Result<Vec<Option<PartRef>>, ReshapeError> {
        for part in parts {
            if !self.validate_part(part) {
                return Err(ReshapeError::NotFound(Message::new(match part {
                    PartRef::Node { ring: 0, .. } => "model-error-node-missing",
                    PartRef::Edge { ring: 0, .. } => "model-error-edge-missing",
                    PartRef::Node { .. } | PartRef::Edge { .. } | PartRef::Ring { .. } => "model-error-ring-missing",
                    PartRef::Kind(_) => "model-error-reshape-part",
                })));
            }
            let takes = matches!(
                (*part, op),
                (START | END, ReshapeOp::MoveNode { .. })
                    | (PartRef::Kind(KindPart::Wall(WallPart::Face { .. })), ReshapeOp::MoveFace { .. })
                    | (REFERENCE_LINE, ReshapeOp::OffsetWall { .. })
            );
            if !takes {
                return Err(ReshapeError::Invalid(Message::new("model-error-reshape-part")));
            }
        }
        let mut wall = self.clone();
        let mut done: Vec<PartRef> = Vec::with_capacity(parts.len());
        for &part in parts {
            if done.contains(&part) {
                continue;
            }
            done.push(part);
            wall = match (part, op.clone()) {
                (START, ReshapeOp::MoveNode { to }) => {
                    validate::check_point(to).map_err(ReshapeError::Invalid)?;
                    Wall { start: to, ..wall }
                }
                (END, ReshapeOp::MoveNode { to }) => {
                    validate::check_point(to).map_err(ReshapeError::Invalid)?;
                    Wall { end: to, ..wall }
                }
                (PartRef::Kind(KindPart::Wall(WallPart::Face { side })), ReshapeOp::MoveFace { offset }) => {
                    wall.with_face_at(side, offset).map_err(ReshapeError::Invalid)?
                }
                (REFERENCE_LINE, ReshapeOp::OffsetWall { distance, .. }) => {
                    wall.offset_by(distance).map_err(ReshapeError::Invalid)?
                }
                _ => return Err(ReshapeError::Invalid(Message::new("model-error-reshape-part"))),
            };
        }
        *self = wall;
        Ok(parts.iter().map(|&part| Some(part)).collect())
    }
}
