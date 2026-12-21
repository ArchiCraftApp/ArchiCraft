//! Slabs (SRS 4.12; SLB-001…003).

use glam::DVec2;
use serde::{Deserialize, Serialize};

use super::{Kind, KindDescriptor, KindPart, KindTag, PlanMeasure, transform_outline};
use crate::element::{Element, IfcClass, Position, PredefinedType, StructuralFunction};
use crate::fields::{self, FieldSpec, FieldType, FieldValue, Section};
use crate::ids::{MaterialId, StoreyId};
use crate::message::Message;
use crate::outline::{Outline, ReshapeError, ReshapeOp};
use crate::project::{DefaultsSlot, Project, RepairThresholds};
use crate::selection::{PartClass, PartRef};
use crate::storey::StoreyList;
use crate::template::TemplateContext;
use crate::transform::{Transform, TransformContext, TransformError, TransformNote, TransformSupport, Transformed};
use crate::validate;

/// Which face of a slab its elevation refers to (SLB-002).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum SlabReference {
    #[default]
    Top,
    Bottom,
}

impl SlabReference {
    /// The reference faces in display order.
    pub const ALL: [SlabReference; 2] = [SlabReference::Top, SlabReference::Bottom];

    /// Message key of the face's name (NFR-L10N-001).
    pub fn label_key(self) -> &'static str {
        match self {
            SlabReference::Top => "model-slab-reference-top",
            SlabReference::Bottom => "model-slab-reference-bottom",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            SlabReference::Top => "top",
            SlabReference::Bottom => "bottom",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "top" => Some(SlabReference::Top),
            "bottom" => Some(SlabReference::Bottom),
            _ => None,
        }
    }
}

/// The slab's own selectable parts (SEL-008). None yet: a slab's parts are
/// the nodes and edges of its outline, which
/// [`PartRef`](crate::selection::PartRef) addresses for every kind; later
/// slab parts, such as its layers, become variants here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SlabPart {}

impl From<SlabPart> for KindPart {
    fn from(part: SlabPart) -> Self {
        KindPart::Slab(part)
    }
}

/// A slab with a straight-edged outline and holes (SLB-001…003).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slab {
    /// The outer ring, then the holes inside it (SLB-003). After
    /// [`validate_slab`], which also runs on outlines loaded from IFCX and
    /// the journal, the outline holds: at least one ring, the outer ring,
    /// counter-clockwise, and the holes clockwise; every ring at least 3
    /// nodes, cleaned and without touching edges; every hole inside the outer
    /// ring, touching neither it nor another hole and not inside another
    /// hole; at most [`MAX_SLAB_POINTS`] nodes in all, which keeps the ring
    /// count within [`RingIndex`].
    ///
    /// [`validate_slab`]: crate::validate::validate_slab
    /// [`MAX_SLAB_POINTS`]: crate::validate::MAX_SLAB_POINTS
    /// [`RingIndex`]: crate::outline::RingIndex
    pub outline: Outline,
    pub thickness: f64,
    pub reference: SlabReference,
    /// Elevation of the reference face relative to the home storey.
    pub offset: f64,
    pub material: MaterialId,
}

/// The slab tool's defaults in the template (Appendix D.2): 0.20 m
/// reinforced concrete on the slabs layer, the top at the storey elevation.
fn template_defaults(context: &TemplateContext<'_>) -> DefaultsSlot {
    DefaultsSlot {
        layer: context.layer("Slabs"),
        position: Position::Undefined,
        structural: StructuralFunction::Undefined,
        ifc_class: Slab::DESCRIPTOR.default_class,
        predefined_type: None,
        kind: Slab {
            outline: Outline::from_point_rings([[DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y]]),
            thickness: 0.20,
            reference: SlabReference::Top,
            offset: 0.0,
            material: context.material("Reinforced concrete"),
        }
        .into(),
    }
}

impl Project {
    /// A new slab with `outline` and `holes` on `storey` with the slab
    /// tool's defaults (ELM-001). `nth` numbers slabs created together. The
    /// rings are kept as given; validation orients them.
    pub fn new_slab(&self, storey: StoreyId, outline: Vec<DVec2>, holes: Vec<Vec<DVec2>>, nth: u32) -> Element {
        let mut element = self.new_element(KindTag::Slab, storey, nth)
            .unwrap_or_else(|| unreachable!("slabs have template defaults"));
        if let Some(slab) = element.as_slab_mut() {
            slab.outline = Outline::from_point_rings(std::iter::once(outline).chain(holes));
        }
        element
    }
}

/// The slab's parameters (SLB-001, SLB-002), ranged as
/// [`validate::validate_slab`] checks them (ELM-017).
const FIELDS: &[FieldSpec] = &[
    FieldSpec::new(
        "thickness",
        "model-field-thickness",
        Section::Geometry,
        FieldType::Length,
        |e, _| e.as_slab().map(|s| FieldValue::Length(s.thickness)),
        |e, v, _| {
            if let (Some(s), Some(v)) = (e.as_slab_mut(), fields::length(v)) {
                s.thickness = v;
            }
        },
    )
    .ranged(validate::MIN_THICKNESS, validate::MAX_THICKNESS, "model-error-thickness-range"),
    FieldSpec::choice(
        "slab_reference",
        "model-field-slab-reference",
        Section::Geometry,
        |e, _| e.as_slab().map(|s| FieldValue::Code(s.reference.code())),
        |e, v, _| {
            if let (Some(s), Some(r)) = (e.as_slab_mut(), fields::code(v).and_then(SlabReference::from_code)) {
                s.reference = r;
            }
        },
        |_, _| {
            SlabReference::ALL
                .iter()
                .map(|r| (FieldValue::Code(r.code()), fields::message(r.label_key())))
                .collect()
        },
    ),
    FieldSpec::new(
        "elevation_offset",
        "model-field-elevation-offset",
        Section::Geometry,
        FieldType::Elevation,
        |e, _| e.as_slab().map(|s| FieldValue::Length(s.offset)),
        |e, v, _| {
            if let (Some(s), Some(v)) = (e.as_slab_mut(), fields::length(v)) {
                s.offset = v;
            }
        },
    )
    .ranged(-validate::MAX_OFFSET, validate::MAX_OFFSET, "model-error-slab-offset-range"),
];

impl Kind for Slab {
    /// ELM-011: `IfcSlab` by default, `IfcFooting` and `IfcCovering`
    /// selectable; ELM-019: names `SL-001`, `SL-002`, …
    const DESCRIPTOR: KindDescriptor = KindDescriptor {
        label_key: "model-kind-slab",
        noun_key: "model-kind-slab-noun",
        node_prefix: "Slab",
        code: "slab",
        name_prefix: "SL",
        default_class: IfcClass::Slab,
        ifc_classes: IfcClass::SLAB_CLASSES,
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

    type Part = SlabPart;

    fn material(&self) -> Option<MaterialId> {
        Some(self.material)
    }

    fn set_material(&mut self, material: MaterialId) {
        self.material = material;
    }

    /// Normalises the outline and holes (EDT-018), repaired with the
    /// default thresholds of Appendix D.1.
    fn validate(&self, _home: StoreyId, _storeys: &StoreyList) -> Result<Self, Message> {
        validate::validate_slab(self)
    }

    /// Repairs every ring of the outline with the project's thresholds
    /// through [`validate::repair_outline`] (EDT-018, EDT-019).
    fn validate_repairing(
        &self,
        _home: StoreyId,
        _storeys: &StoreyList,
        thresholds: &RepairThresholds,
    ) -> Result<(Self, Vec<validate::Repair>), Message> {
        validate::repair_slab(self, thresholds)
    }

    /// Transforms the outline and holes in plan, keeping the outline
    /// counter-clockwise and the holes clockwise (SLB-001); a vertical move
    /// changes the elevation offset; a scale keeps the thickness, with a
    /// note (EDT-001, EDT-006).
    ///
    /// A mirror reverses every ring and keeps its first node first, so the
    /// parts of a ring of `n` nodes map as follows (SEL-008,
    /// [`PartRef::Node`], [`PartRef::Edge`]): node `j` becomes node
    /// `(n - j) mod n`, and edge `j`, from node `j` to node `j + 1`, becomes
    /// edge `(n - 1 - j) mod n`, run the other way. Every other
    /// transformation keeps the indices.
    fn transform(&self, t: &Transform, _ctx: &TransformContext<'_>) -> Result<Transformed<Self>, TransformError> {
        let (plan, dz) = super::upright_parts(t, &Self::DESCRIPTOR)?;
        let mut slab = self.clone();
        transform_outline(&mut slab.outline, &plan);
        slab.offset += dz;
        let mut result = Transformed::new(slab);
        if super::scales(t) {
            result.notes.push(TransformNote::NotScaled { parameter: "thickness" });
        }
        Ok(result)
    }

    /// The reference face is at the offset above the home storey (SLB-002).
    fn vertical_extent(&self, home: StoreyId, storeys: &StoreyList) -> Option<(f64, f64)> {
        let reference = storeys.get(home)?.elevation + self.offset;
        Some(match self.reference {
            SlabReference::Top => (reference - self.thickness, reference),
            SlabReference::Bottom => (reference, reference + self.thickness),
        })
    }

    fn rehome(&mut self, home: StoreyId, storeys: &StoreyList, _target: StoreyId, target_elevation: f64) -> Option<()> {
        let home = storeys.get(home)?.elevation;
        self.offset = home + self.offset - target_elevation;
        Some(())
    }

    /// Holes lie inside the outline, so the outline bounds the slab.
    fn plan_bounds(&self) -> Option<(DVec2, DVec2)> {
        self.outline.bounds()
    }

    /// The outline's area net of the holes (MEA-003, SLB-003).
    fn plan_measure(&self) -> Option<PlanMeasure> {
        Some(PlanMeasure::Area(self.outline.area()))
    }

    /// The nodes and edges of the outline and every hole (SEL-008), in
    /// [`Outline::part_refs`] order: ring 0 first, then the holes, each
    /// ring's nodes before its edges. Whole rings ([`PartRef::Ring`]) are
    /// parts too ([`Kind::validate_part`]) but are not listed.
    fn part_refs(&self) -> Vec<PartRef> {
        self.outline.part_refs()
    }

    fn validate_part(&self, part: &PartRef) -> bool {
        self.outline.has_part(part)
    }

    fn part_label(&self, part: &PartRef) -> Option<Message> {
        self.outline.part_label(part)
    }

    /// Nodes and edges of the outline and the holes alike (SLB-003).
    fn part_class(&self, part: &PartRef) -> Option<PartClass> {
        self.outline.part_class(part)
    }

    fn part_anchor(&self, part: &PartRef) -> Option<DVec2> {
        self.outline.part_anchor(part)
    }

    fn part_outline(&self, part: &PartRef) -> Option<Vec<DVec2>> {
        self.outline.part_outline(part)
    }

    /// Edits the outline and its holes node by node and edge by edge, adds
    /// or subtracts drawn polygons and adds or deletes holes through
    /// [`Outline::reshape_parts`] (EDT-008, EDT-009, EDT-010, EDT-015,
    /// SLB-003, SLB-008). Refusals name the slab where they mention the
    /// kind.
    fn reshape(&mut self, parts: &[PartRef], op: &ReshapeOp) -> Result<Vec<Option<PartRef>>, ReshapeError> {
        self.outline
            .reshape_parts(parts, op)
            .map_err(|e| e.with_kind(KindTag::Slab))
    }
}
