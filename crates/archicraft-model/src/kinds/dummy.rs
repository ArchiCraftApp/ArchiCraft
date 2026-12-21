//! A test-only element kind, behind the cargo feature `test-kinds` (see the
//! documentation of [`crate::kinds`]).
//!
//! The dummy proves that a kind is one module plus one registry line: it is
//! registered like walls and slabs, but nothing outside this module and its
//! line in the registry names it. It is a box over a plan rectangle, turned
//! about its first corner, with a [`VerticalLink`] (ELM-006), and carries
//! flags for later
//! registry tests: compound parts (IFX-016), a panicking geometry generator
//! (NFR-REL-006), placement under the site (Table 5-1) and a profile it
//! uses as a column would (PRF-004).

use glam::DVec2;
use serde::{Deserialize, Serialize};

use super::{
    Container, Kind, KindDescriptor, KindPart, KindTag, PartSpec, StoreyLinkRef, Vertical, VerticalLink, plan_bounds_of, vertical,
};
use crate::element::{Element, IfcClass, Position, PredefinedType, StructuralFunction, TopLink};
use crate::fields::FieldSpec;
use crate::ids::{ElementId, MaterialId, ProfileId, StoreyId};
use crate::message::Message;
use crate::outline::ReshapeError;
use crate::profile::ProfileUsage;
use crate::project::Project;
use crate::selection::PartRef;
use crate::storey::StoreyList;
use crate::transform::{Transform, TransformClass, TransformContext, TransformError, TransformSupport, Transformed, sin_cos};
use crate::tolerance::near_zero;
use crate::validate;

/// The test kind's selectable parts (SEL-008): one variant per part
/// category SEL-008 names for compound elements, with the addressing the
/// real kinds are to use, plus the skins of a layered wall. They prove that
/// every part category is expressible before stairs, railings, curtain
/// walls, segmented members and free-form solids exist. Every index refers
/// to the element's parametric definition, never to its tessellation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DummyPart {
    /// Segment `index` of a segmented beam or column, in the part role
    /// `role` (for example core or cladding, numbered by the kind).
    Segment { index: u32, role: u16 },
    /// A face of a free-form solid, by its stable face id.
    Face(u32),
    /// An edge of a free-form solid, by its stable half-edge id.
    Edge(u32),
    /// A vertex of a free-form solid, by its stable vertex id.
    Vertex(u32),
    /// The frame at grid position (`u`, `v`) of a curtain wall.
    Frame { u: u16, v: u16 },
    /// The panel at grid position (`u`, `v`) of a curtain wall.
    Panel { u: u16, v: u16 },
    /// Step `index` of flight `flight` of a stair.
    Step { flight: u16, index: u16 },
    /// Skin `index` from the exterior face, as a layered wall's.
    Skin { index: u16 },
}

/// The roles of the compound parts [`Kind::parts`] declares (IFX-016):
/// child node names in files, not user-facing text.
const ROLES: [&str; 2] = ["Part_1", "Part_2"];

/// The selectable parts of a test element with parts (SEL-008), in
/// [`Kind::part_refs`] order: one per category, then a second skin. Part
/// `i` covers cell `i` of a 3 × 3 grid over the footprint, row by row from
/// the origin.
const PARTS: [DummyPart; 9] = [
    DummyPart::Segment { index: 0, role: 0 },
    DummyPart::Face(0),
    DummyPart::Edge(0),
    DummyPart::Vertex(0),
    DummyPart::Frame { u: 0, v: 0 },
    DummyPart::Panel { u: 0, v: 0 },
    DummyPart::Step { flight: 0, index: 0 },
    DummyPart::Skin { index: 0 },
    DummyPart::Skin { index: 1 },
];

impl DummyPart {
    /// The part's name (NFR-L10N-001), numbered from one.
    fn label(self) -> Message {
        let n = |value: u32| usize::try_from(value).map_or(usize::MAX, |v| v.saturating_add(1));
        let grid = |key, u: u16, v: u16| Message::new(key).count("column", n(u.into())).count("row", n(v.into()));
        match self {
            DummyPart::Segment { index, role } => Message::new("model-part-segment")
                .count("index", n(index))
                .count("role", n(role.into())),
            DummyPart::Face(id) => Message::new("model-part-face").count("index", n(id)),
            DummyPart::Edge(id) => Message::new("model-part-solid-edge").count("index", n(id)),
            DummyPart::Vertex(id) => Message::new("model-part-vertex").count("index", n(id)),
            DummyPart::Frame { u, v } => grid("model-part-frame", u, v),
            DummyPart::Panel { u, v } => grid("model-part-panel", u, v),
            DummyPart::Step { flight, index } => Message::new("model-part-step")
                .count("index", n(index.into()))
                .count("flight", n(flight.into())),
            DummyPart::Skin { index } => Message::new("model-part-skin").count("index", n(index.into())),
        }
    }
}

impl From<DummyPart> for KindPart {
    fn from(part: DummyPart) -> Self {
        KindPart::Dummy(part)
    }
}

/// A box over a plan rectangle: from `origin` to `origin + size`, turned
/// by `rotation` about `origin`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dummy {
    /// The rectangle's first corner, the one with the smallest coordinates
    /// before the turn.
    pub origin: DVec2,
    /// Extent of the plan rectangle along its own x and y, both positive.
    pub size: DVec2,
    /// The rectangle's turn about `origin`, counter-clockwise in radians:
    /// its own x runs along `(cos, sin)` of it (EDT-001).
    #[serde(default)]
    pub rotation: f64,
    pub link: VerticalLink,
    /// `None` stands in for the kinds without a material (SPC-001, ANN-007).
    pub material: Option<MaterialId>,
    /// Asks for compound parts: [`Kind::parts`] then declares `Part_1`, an
    /// IfcMember, and `Part_2`, an IfcPlate (IFX-016, Table 5-1), whose
    /// bodies the geometry crate's generator for this kind adds.
    pub parts: bool,
    /// Asks the geometry generator to panic, to exercise the fallback for
    /// failed elements (NFR-REL-006).
    pub panic_on_evaluate: bool,
    /// Places the element under the site instead of a storey (Table 5-1).
    pub site_level: bool,
    /// A profile the element uses as a column uses its cross-section, to
    /// exercise the profile commands, the change log and the reference to a
    /// stored profile (PRF-004).
    #[serde(default)]
    pub profile: Option<ProfileId>,
}

impl Dummy {
    /// A 1 m high box on its home storey's elevation, without flags.
    pub fn new(origin: DVec2, size: DVec2, material: MaterialId) -> Self {
        Self {
            material: Some(material),
            ..Self::without_material(origin, size)
        }
    }

    /// Like [`Dummy::new`], but without a material, standing in for the
    /// kinds that are not built of one (SPC-001, ANN-007).
    pub fn without_material(origin: DVec2, size: DVec2) -> Self {
        Self {
            origin,
            size,
            rotation: 0.0,
            link: VerticalLink {
                base_offset: 0.0,
                top: TopLink::Fixed { height: 1.0 },
            },
            material: None,
            parts: false,
            panic_on_evaluate: false,
            site_level: false,
            profile: None,
        }
    }

    /// An element of this kind on `storey` with the kind's default IFC
    /// class, the project's first layer and the next automatic name; `nth`
    /// numbers elements created together (ELM-019).
    pub fn into_element(self, project: &Project, storey: StoreyId, nth: u32) -> Element {
        Element {
            id: ElementId::new(),
            name: project.next_element_name(KindTag::Dummy, nth),
            storey,
            layer: project.layers[0].id,
            ifc_class: Self::DESCRIPTOR.default_class,
            predefined_type: None,
            position: Position::Undefined,
            structural: StructuralFunction::Undefined,
            locked: false,
            snap_excluded: false,
            group: None,
            kind: self.into(),
        }
    }

    /// The plan rectangle's corners, counter-clockwise from `origin`.
    pub fn corners(&self) -> [DVec2; 4] {
        self.turned(rectangle(DVec2::ZERO, self.size))
    }

    /// The unit vectors of the rectangle's own x and y, exact for whole
    /// quarter turns.
    pub fn axes(&self) -> (DVec2, DVec2) {
        let (sin, cos) = sin_cos(self.rotation);
        (DVec2::new(cos, sin), DVec2::new(-sin, cos))
    }

    /// `points`, given in the rectangle's own coordinates from `origin`,
    /// in plan.
    fn turned<const N: usize>(&self, points: [DVec2; N]) -> [DVec2; N] {
        let (u, v) = self.axes();
        points.map(|p| self.origin + u * p.x + v * p.y)
    }

    /// The part `part` of this element and its rectangle: its cell of the
    /// grid of [`PARTS`]. `None` without parts or for another part.
    fn part_cell(&self, part: &PartRef) -> Option<(DummyPart, [DVec2; 4])> {
        let PartRef::Kind(KindPart::Dummy(part)) = *part else {
            return None;
        };
        let i = (0u8..).zip(PARTS).find(|(_, p)| *p == part).map(|(i, _)| i)?;
        if !self.parts {
            return None;
        }
        let cell = self.size / 3.0;
        let low = cell * DVec2::new(f64::from(i % 3), f64::from(i / 3));
        Some((part, self.turned(rectangle(low, low + cell))))
    }
}

/// The corners of the axis-aligned rectangle from `low` to `high`,
/// counter-clockwise from `low`.
fn rectangle(low: DVec2, high: DVec2) -> [DVec2; 4] {
    [low, DVec2::new(high.x, low.y), high, DVec2::new(low.x, high.y)]
}

impl Vertical for Dummy {
    fn link_of(element: &Element) -> Option<VerticalLink> {
        element.as_dummy().map(|d| d.link)
    }

    fn set_link_of(element: &mut Element, link: VerticalLink) {
        if let Some(dummy) = element.as_dummy_mut() {
            dummy.link = link;
        }
    }
}

/// The base and top fields, which the application renders without knowing
/// the kind (UI-002, UI-003).
const FIELDS: [FieldSpec; 6] = vertical::fields::<Dummy>("model-error-wall-height-range");

impl Kind for Dummy {
    /// ELM-011: stands in for free-form solids and objects,
    /// `IfcBuildingElementProxy` by default and any Appendix D.5 class
    /// selectable; names `X-001`, `X-002`, …; no drawing tool.
    const DESCRIPTOR: KindDescriptor = KindDescriptor {
        label_key: "model-kind-test",
        noun_key: "model-kind-test-noun",
        node_prefix: "Dummy",
        code: "dummy",
        name_prefix: "X",
        default_class: IfcClass::BuildingElementProxy,
        ifc_classes: &IfcClass::SELECTABLE_D5,
        predefined_types: PredefinedType::for_class,
        has_tool: false,
        has_body: true,
        ifcx_node: true,
        construction: true,
        template_defaults: None,
        fields: &FIELDS,
        part_roles: &ROLES,
        transforms: TransformSupport::UPRIGHT.without(TransformClass::PlanReflection),
    };

    type Part = DummyPart;

    fn material(&self) -> Option<MaterialId> {
        self.material
    }

    /// Leaves a dummy without a material without one.
    fn set_material(&mut self, material: MaterialId) {
        if let Some(m) = &mut self.material {
            *m = material;
        }
    }

    fn profiles(&self) -> Vec<ProfileId> {
        self.profile.into_iter().collect()
    }

    fn replace_profile(&mut self, from: ProfileId, to: ProfileId) -> bool {
        match &mut self.profile {
            Some(profile) if *profile == from => {
                *profile = to;
                true
            }
            _ => false,
        }
    }

    /// Stands in for a column: only profiles usable by columns.
    fn accepts_profile(&self, usage: ProfileUsage) -> bool {
        usage.columns
    }

    /// The rectangle is checked as a polygon; a missing linked storey shows
    /// as an undeterminable extent in [`validate::validate_element`].
    fn validate(&self, _home: StoreyId, _storeys: &StoreyList) -> Result<Self, Message> {
        if !(self.size.x > 0.0 && self.size.y > 0.0) {
            return Err(Message::new("model-error-polygon-area"));
        }
        validate::validate_ring(&self.corners())?;
        validate::check_vertical_link(&self.link)?;
        Ok(self.clone())
    }

    /// Moves, plan and vertical, rotations and scales (EDT-001, EDT-006);
    /// a mirror is refused, so that the registry tests have a kind that
    /// declares a plan transformation unsupported (EDT-007). A scale by
    /// different factors along x and y is refused unless the rectangle is
    /// turned by whole quarter turns: otherwise its image is a
    /// parallelogram.
    fn transform(&self, t: &Transform, ctx: &TransformContext<'_>) -> Result<Transformed<Self>, TransformError> {
        let (plan, dz) = super::upright_parts(t, &Self::DESCRIPTOR)?;
        let (u, v) = self.axes();
        let (u_image, v_image) = (plan.transform_vector2(u), plan.transform_vector2(v));
        // Unit axes, so the scale of the rounding of their images' dot
        // product is the product of their lengths.
        if !near_zero(u_image.dot(v_image), u_image.length() * v_image.length()) {
            return Err(TransformError::unsupported(&Self::DESCRIPTOR, t.class()));
        }
        // The plan map is a rotation, a translation or a scale along the
        // rectangle's axes, so its own x turns by the angle of the map's x.
        let turn = plan.matrix2.x_axis.y.atan2(plan.matrix2.x_axis.x);
        Ok(Transformed::new(Self {
            origin: plan.transform_point2(self.origin),
            size: self.size * DVec2::new(u_image.length(), v_image.length()),
            rotation: self.rotation + turn,
            link: self.link.moved_up(dz, ctx)?,
            ..self.clone()
        }))
    }

    fn vertical_extent(&self, home: StoreyId, storeys: &StoreyList) -> Option<(f64, f64)> {
        self.link.extent(home, storeys)
    }

    fn storey_links(&self) -> Vec<StoreyLinkRef> {
        self.link.storey_links()
    }

    fn relative_top(&self) -> Option<i32> {
        self.link.relative_top()
    }

    fn rehome(&mut self, home: StoreyId, storeys: &StoreyList, _target: StoreyId, target_elevation: f64) -> Option<()> {
        self.link.rehome(home, storeys, target_elevation)
    }

    fn relink(&mut self, home: StoreyId, storeys: &StoreyList, target: StoreyId) -> Option<()> {
        self.link.relink(home, storeys, target)
    }

    fn unlink_storey(&mut self, home: StoreyId, storeys: &StoreyList, storey: StoreyId) -> bool {
        self.link.unlink_storey(home, storeys, storey)
    }

    fn fix_top(&mut self, height: f64) -> bool {
        self.link.fix_top(height)
    }

    /// IFX-016: two parts of the Table 5-1 part classes when asked for, in
    /// a stable order so that their ids survive edits.
    fn parts(&self) -> Vec<PartSpec> {
        if !self.parts {
            return Vec::new();
        }
        [(1, IfcClass::Member), (2, IfcClass::Plate)]
            .into_iter()
            .map(|(n, class)| PartSpec {
                role: format!("Part_{n}"),
                class,
                label: format!("Part {n}"),
            })
            .collect()
    }

    /// SEL-008: one part per category SEL-008 names and two skins when
    /// asked for parts, in the order of [`PARTS`].
    fn part_refs(&self) -> Vec<PartRef> {
        if !self.parts {
            return Vec::new();
        }
        PARTS.into_iter().map(|p| PartRef::Kind(p.into())).collect()
    }

    /// `Part_1`, an IfcMember, is the segment; `Part_2`, an IfcPlate, the
    /// panel.
    fn part_ref_for_role(&self, role: &str) -> Option<PartRef> {
        let part = match ROLES.iter().position(|r| *r == role)? {
            0 => DummyPart::Segment { index: 0, role: 0 },
            _ => DummyPart::Panel { u: 0, v: 0 },
        };
        self.parts.then_some(PartRef::Kind(part.into()))
    }

    fn validate_part(&self, part: &PartRef) -> bool {
        self.part_cell(part).is_some()
    }

    fn part_label(&self, part: &PartRef) -> Option<Message> {
        self.part_cell(part).map(|(part, _)| part.label())
    }

    /// The centre of the part's cell.
    fn part_anchor(&self, part: &PartRef) -> Option<DVec2> {
        self.part_cell(part).map(|(_, [low, _, high, _])| (low + high) / 2.0)
    }

    /// The part's cell.
    fn part_outline(&self, part: &PartRef) -> Option<Vec<DVec2>> {
        self.part_cell(part).map(|(_, cell)| cell.to_vec())
    }

    /// The rectangle moved by `distance` along its own y axis, the
    /// left-hand normal of its own x axis (EDT-010): a kind besides walls
    /// that copies through this hook, for the tests of the offset copy.
    fn offset_copy(&self, distance: f64) -> Result<Self, ReshapeError> {
        let (_, v) = self.axes();
        Ok(Self {
            origin: self.origin + v * distance,
            ..self.clone()
        })
    }

    fn container(&self) -> Container {
        if self.site_level {
            Container::Site
        } else {
            Container::Storey
        }
    }

    fn plan_bounds(&self) -> Option<(DVec2, DVec2)> {
        plan_bounds_of(self.corners())
    }
}
