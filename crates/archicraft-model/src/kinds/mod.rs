//! Element kinds and their registry (SRS 3.2, ELM-011, ELM-019).
//!
//! Every element has a kind: the tool that created it. Each kind is one
//! module holding its parameter payload and an implementation of [`Kind`],
//! which carries the kind's [`KindDescriptor`] (message keys, file code, name
//! prefix, IFC classes) and its behaviour hooks; [`crate::element`] keeps the
//! kind-independent element envelope. Project queries, validation and
//! commands ask the descriptor or call the hooks instead of matching on
//! kinds, so adding a kind is one new module plus one line in the `kinds!`
//! invocation below.
//!
//! The registry is a static table of `'static` descriptors, not a plugin
//! system (SRS Section 8). The macro generates, from the one list:
//! [`ElementKind`] (the payload enum; serde variant names are the payload
//! names), [`KindTag`] (the payload-free tag with [`KindTag::ALL`] and
//! [`KindTag::descriptor`]), [`KindPart`] (the kinds' selectable parts, one
//! variant wrapping each kind's [`Kind::Part`]), [`KINDS`], the
//! `Element::as_<kind>()` accessors and the methods of [`ElementKind`] that
//! delegate to the hooks. The three enums are `#[non_exhaustive]`: crates
//! outside the model match them with a wildcard arm for kinds they have no
//! specific code for.
//!
//! The part hooks ([`Kind::part_refs`] and the hooks after it) make an
//! element's parts selectable in edit mode (SEL-008): every kind reports,
//! names, places and outlines its own parts, so the selection code never
//! names a kind. Polygon-based kinds answer them with their
//! [`Outline`]'s nodes and edges.
//!
//! The base and top of vertical kinds is a shared [`VerticalLink`] (ELM-006),
//! and moves, rotations, mirrors and scales go through [`Kind::transform`],
//! which accepts what [`KindDescriptor::transforms`] declares (EDT-007).
//!
//! # The test kinds
//!
//! Two kinds exist only for tests, behind the cargo feature `test-kinds`:
//! they prove that a kind is one module plus one line in the list below, and
//! they exercise the paths other crates take for kinds they do not know yet.
//! One is a box with a body, the other a body-less kind bound to a drafting
//! view, as texts are and dimensions will be (ANN-002, ANN-010). The
//! feature is enabled through dev-dependencies, for this crate's own tests by
//! a dev-dependency on itself. Cargo (resolver 2 and later) activates the
//! features of dev-dependencies only in builds of tests, examples and
//! benchmarks, so a normal or release build never contains the test kind,
//! while `cargo test --workspace` builds every crate with it.

use glam::{DAffine2, DVec2};
use serde::{Deserialize, Serialize};

use crate::element::{Element, IfcClass, PredefinedType};
use crate::fields::FieldSpec;
use crate::ids::{MaterialId, ProfileId, StoreyId, TextStyleId};
use crate::message::Message;
use crate::outline::{Outline, ReshapeError, ReshapeOp};
use crate::profile::ProfileUsage;
use crate::project::{DefaultsSlot, RepairThresholds};
use crate::selection::{PartClass, PartRef};
use crate::storey::StoreyList;
use crate::template::TemplateContext;
use crate::transform::{Transform, TransformClass, TransformContext, TransformError, TransformSupport, Transformed};
use crate::validate::Repair;

mod member;
mod vertical;
pub(crate) use vertical::FIELD_KEYS as VERTICAL_FIELD_KEYS;

pub use self::column::{ColumnCut, MAX_CUT_ANGLE_DEG};
pub use self::member::{Anchor, CrossSection};
pub use self::slab::{SlabPart, SlabReference};
pub use self::space::BoundarySource;
pub(crate) use self::vertical::Vertical;
pub use self::vertical::VerticalLink;
pub use self::wall::{ReferenceLine, SkinBand, WallPart, WallSide};

/// The plan measure of an element, a read-only value the properties panel
/// shows beside its volume (MEA-003): a wall's length along its reference
/// line, a slab's area net of its holes, a space's net area (SPC-001).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlanMeasure {
    /// A length in metres.
    Length(f64),
    /// An area in square metres.
    Area(f64),
}

/// Static description of an element kind (ELM-011, ELM-019).
#[derive(Debug)]
pub struct KindDescriptor {
    /// Message key of the kind's name as a label, for example
    /// `model-kind-wall` ("Wall") (NFR-L10N-001).
    pub label_key: &'static str,
    /// Message key of the kind's noun in a sentence, with a `count`
    /// argument for the plural, for example `model-kind-wall-noun` ("wall",
    /// "walls"). [`crate::message::Arg::Kind`] arguments render with it.
    pub noun_key: &'static str,
    /// Prefix of the IFCX child keys of this kind's elements, for example
    /// `Wall` in `Wall_1a2b3c4d`. Part of the file format, not translated.
    pub node_prefix: &'static str,
    /// Stable identifier in files, for example `wall`.
    pub code: &'static str,
    /// Prefix of automatic element names, for example `W` for `W-001`
    /// (ELM-019).
    pub name_prefix: &'static str,
    /// The IFC class an element of this kind gets by default (ELM-011,
    /// Table 5-1).
    pub default_class: IfcClass,
    /// The IFC classes selectable for this kind, including the default
    /// (ELM-011).
    pub ifc_classes: &'static [IfcClass],
    /// The predefined types an element of this kind may carry with a class
    /// (IFX-024); [`PredefinedType::for_class`] unless the kind narrows it.
    pub predefined_types: fn(IfcClass) -> &'static [PredefinedType],
    /// Whether a drawing tool creates this kind. The name counters of such
    /// kinds are always written to files.
    pub has_tool: bool,
    /// Whether the kind's elements have a 3D body. Texts, 2D drafting
    /// elements, markers and dimensions have none: they belong to a
    /// [`DraftingView`](crate::drafting_view::DraftingView) of their home
    /// storey (ANN-002), their vertical extent has zero height at the
    /// storey's elevation, their geometry is empty, and the 3D views skip
    /// them. Consumers test this flag, never a list of kinds.
    pub has_body: bool,
    /// Whether the kind's elements are written as IFCX nodes. False for
    /// texts, markers and dimensions, which are stored in the ArchiCraft
    /// namespace only (ANN-010, SRS 3.2), while 2D drafting kinds are nodes
    /// without a body (`IfcAnnotation`, Table 5-1).
    pub ifcx_node: bool,
    /// Whether the kind's elements are construction elements: they may join
    /// at junctions, host openings, be trimmed and take part in solid
    /// operations, and their plan lines bound the regions of contour
    /// detection (INP-018). False for spaces (SPC-001), which describe the
    /// room the construction elements enclose and draw their own plan
    /// symbol, and for kinds without a body. Consumers test this flag, never
    /// a list of kinds.
    pub construction: bool,
    /// The tool's defaults in the template (ELM-001, Appendix D.2), with
    /// the kind's default class (ELM-011); `None` for a kind without tool
    /// defaults. Every kind with template defaults has a slot in
    /// [`crate::project::ToolDefaults`].
    pub template_defaults: Option<fn(&TemplateContext<'_>) -> DefaultsSlot>,
    /// The kind's parameters as the properties panel and the settings
    /// dialog show them, in display order (UI-002, UI-003, ELM-017);
    /// [`crate::fields::COMMON_FIELDS`] follow them.
    pub fields: &'static [FieldSpec],
    /// The roles of the compound parts [`Kind::parts`] may declare, such as
    /// `Part_1` (IFX-016); [`Kind::part_ref_for_role`] maps each to its
    /// selectable part (SEL-008). Empty for a kind without compound parts.
    pub part_roles: &'static [&'static str],
    /// The transformations [`Kind::transform`] accepts (EDT-007); it
    /// refuses every other [`TransformClass`]. The user interface checks it
    /// before it offers a transformation.
    pub transforms: TransformSupport,
}

/// A link from an element to a specific storey by ID (ELM-006). Relative
/// links follow the home storey and are not listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StoreyLinkRef {
    /// What is linked, for example "top". An internal key, not user-facing
    /// text: a message shows it only through its own localised wording
    /// (NFR-L10N-001).
    pub role: &'static str,
    /// The storey the link points to.
    pub storey: StoreyId,
}

/// A part of a compound element, written as a child node with its own IFC
/// class (IFX-016, Table 5-1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartSpec {
    /// Role and child name, for example `Flight_1`.
    pub role: String,
    pub class: IfcClass,
    /// User-facing name, for example "Flight 1".
    pub label: String,
}

/// The [`Kind::Part`] of a kind without kind-specific selectable parts
/// (SEL-008): it has no values, so its [`KindPart`] variant never occurs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NoPart {}

/// The spatial node an element is placed under (Table 5-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Container {
    /// Below its home storey, like walls and slabs.
    #[default]
    Storey,
    /// Below the site, like terrain.
    Site,
}

/// The parameters and behaviour of one element kind (SRS 3.2).
///
/// Hooks that depend on storeys take a [`StoreyList`] rather than the whole
/// project, so that elements can be checked against a proposed storey list
/// before it is applied.
pub trait Kind: Sized {
    const DESCRIPTOR: KindDescriptor;

    /// The kind's own selectable parts, beyond the outline nodes and edges
    /// every kind shares (SEL-008): a variant of [`KindPart`] wraps it, so a
    /// compound kind registers its parts here, in its own module, and the
    /// selection code stays unchanged. [`NoPart`] for a kind without any.
    /// Parts address the parametric definition, never the tessellation
    /// ([`PartRef`](crate::selection::PartRef)).
    type Part: Copy + std::fmt::Debug + Eq + std::hash::Hash + Serialize + for<'de> Deserialize<'de>;

    /// The element's (main) material, or `None` for a kind that is not
    /// built of a material, like a space (SPC-001) or a text (ANN-007).
    fn material(&self) -> Option<MaterialId> {
        None
    }

    /// Replaces the material; does nothing for a kind without one.
    fn set_material(&mut self, _material: MaterialId) {}

    /// The text style the element refers to (ANN-007), or `None` for a kind
    /// without text. [`crate::validate::validate_prototype`] checks that the
    /// project has it, as it checks the material.
    fn text_style(&self) -> Option<TextStyleId> {
        None
    }

    /// Replaces the text style; does nothing for a kind without one.
    fn set_text_style(&mut self, _style: TextStyleId) {}

    /// Whether the element's materials are its profile's (PRF-004), as a
    /// profile column's: the envelope's material field then gives way to a
    /// remark ([`crate::fields::COMMON_FIELDS`]), while [`Kind::material`]
    /// keeps the element's own material for a switch back.
    fn material_from_profile(&self) -> bool {
        false
    }

    /// The profiles the element refers to by ID (PRF-004), for example a
    /// column's cross-section, each once; empty for a kind without profiles.
    /// [`crate::project::Project::profile_users`] and the profile commands
    /// find an element's profiles only through this hook.
    fn profiles(&self) -> Vec<ProfileId> {
        Vec::new()
    }

    /// Replaces every reference to the profile `from` by `to`, as deleting
    /// `from` with a replacement does (PRF-004). Returns whether anything
    /// changed; does nothing for a kind without profiles.
    fn replace_profile(&mut self, _from: ProfileId, _to: ProfileId) -> bool {
        false
    }

    /// Whether the element may use a profile with the usage flags `usage`
    /// (PRF-004), for example a column one that allows columns.
    /// [`crate::validate::validate_prototype`] checks it for every profile
    /// of [`Kind::profiles`]. A kind without profiles accepts every usage.
    fn accepts_profile(&self, _usage: ProfileUsage) -> bool {
        true
    }

    /// Range checks (ELM-017, NFR-REL-005) and references to storeys, for
    /// an element on `home`, such as the binding of a 2D element to a view
    /// of its home storey (ANN-002). Returns the payload with normalised
    /// geometry, for example polygons cleaned and oriented (EDT-018). Errors
    /// are message keys (NFR-L10N-001).
    fn validate(&self, home: StoreyId, storeys: &StoreyList) -> Result<Self, Message>;

    /// [`Kind::validate`] with the project's repair thresholds (EDT-018,
    /// EDT-019): a kind whose outlines are repaired rather than rejected
    /// repairs them against `thresholds` and returns the repairs, without
    /// an element yet. The default validates and repairs nothing.
    fn validate_repairing(
        &self,
        home: StoreyId,
        storeys: &StoreyList,
        _thresholds: &RepairThresholds,
    ) -> Result<(Self, Vec<Repair>), Message> {
        self.validate(home, storeys).map(|valid| (valid, Vec::new()))
    }

    /// Checks what a placed element needs beyond its tool's defaults, such
    /// as a text's content (ANN-007): the defaults are a prototype without
    /// it, as they are without a height (ELM-001). Called by
    /// [`crate::validate::validate_element`], not for tool defaults.
    fn check_complete(&self) -> Result<(), Message> {
        Ok(())
    }

    /// The element transformed by `t` (EDT-001, EDT-006, EDT-007): its
    /// parameters transformed, so a mirror mirrors parameters, not meshes,
    /// with notes on what could not be applied, such as a thickness a scale
    /// leaves as it was. Accepts exactly the classes of
    /// [`KindDescriptor::transforms`], every kind plan moves, and refuses the
    /// others with [`TransformError::Unsupported`] naming the kind
    /// ([`TransformError::unsupported`]); an element may also refuse an
    /// accepted class for a reason of its own. `t` is valid
    /// ([`Transform::validate`]); `ctx` gives the storeys a vertical move is
    /// checked against.
    fn transform(&self, t: &Transform, ctx: &TransformContext<'_>) -> Result<Transformed<Self>, TransformError>;

    /// Absolute bottom and top elevations for an element on `home`
    /// (ELM-005, ELM-006). Storey links are resolved against `storeys`, so
    /// linked elements follow storey edits (STR-006). `None` if a storey it
    /// refers to is missing.
    fn vertical_extent(&self, home: StoreyId, storeys: &StoreyList) -> Option<(f64, f64)>;

    /// The storeys the element refers to by ID, besides its home storey
    /// (ELM-006).
    fn storey_links(&self) -> Vec<StoreyLinkRef> {
        Vec::new()
    }

    /// The number of storeys above the home storey (below it if negative)
    /// that the element's top is linked to relative to the home storey
    /// (ELM-006), or `None` if it has no such link. The relation store
    /// indexes it, so that the elements a storey edit moves are found
    /// without a scan (STR-006, [`crate::RelationStore::moved_by_storeys`]).
    fn relative_top(&self) -> Option<i32> {
        None
    }

    /// Re-expresses the element for the new home storey `target` at
    /// `target_elevation`, keeping its absolute position; storey links become
    /// fixed values (STR-004: moving the elements of a deleted storey), and
    /// a 2D element moves to the same view of `target` (ANN-002). `None`,
    /// leaving the element unchanged, if a storey is missing.
    fn rehome(&mut self, home: StoreyId, storeys: &StoreyList, target: StoreyId, target_elevation: f64) -> Option<()>;

    /// Binds an element made from the tool's defaults to its home storey
    /// `storey` (ELM-001): a 2D element's placeholder view becomes the plan
    /// view of `storey` (ANN-002). Does nothing for other kinds.
    fn place_on(&mut self, _storey: StoreyId) {}

    /// Re-expresses the element for the new home storey `target`, keeping
    /// its absolute position and its links to other storeys (ELM-005).
    fn relink(&mut self, home: StoreyId, storeys: &StoreyList, target: StoreyId) -> Option<()> {
        let target_elevation = storeys.get(target)?.elevation;
        self.rehome(home, storeys, target, target_elevation)
    }

    /// Replaces links to `storey`, which is about to be deleted, by fixed
    /// values that keep the element where it is (STR-004). Returns whether
    /// anything changed.
    fn unlink_storey(&mut self, _home: StoreyId, _storeys: &StoreyList, _storey: StoreyId) -> bool {
        false
    }

    /// Replaces the top of a vertical kind by the fixed height `height`
    /// above its base, keeping everything else (ELM-006). Returns whether
    /// the kind has a top; kinds without one stay unchanged.
    fn fix_top(&mut self, _height: f64) -> bool {
        false
    }

    /// The parts of a compound element (IFX-016); empty for simple ones.
    /// These are the IFC child parts written to files; the selectable parts
    /// are [`Kind::part_refs`].
    fn parts(&self) -> Vec<PartSpec> {
        Vec::new()
    }

    /// The element's selectable parts (SEL-008) in a stable order, which the
    /// kind documents; empty for a kind without parts. Every part listed
    /// passes [`Kind::validate_part`] and has a label, an anchor and an
    /// outline.
    fn part_refs(&self) -> Vec<PartRef> {
        Vec::new()
    }

    /// The selectable part a compound part of [`Kind::parts`] with the role
    /// `role` (one of [`KindDescriptor::part_roles`]) stands for, so that a
    /// hit on that part's body selects it (SEL-008). `None` by default.
    fn part_ref_for_role(&self, _role: &str) -> Option<PartRef> {
        None
    }

    /// The part's user-facing name (SEL-008, NFR-L10N-001), such as
    /// "Node 3", "Edge 2 of hole 1" or "Skin 1"; `None` for a part the
    /// element does not have.
    fn part_label(&self, _part: &PartRef) -> Option<Message> {
        None
    }

    /// The plan position of the part's handle and label (SEL-008); `None`
    /// for a part the element does not have.
    fn part_anchor(&self, _part: &PartRef) -> Option<DVec2> {
        None
    }

    /// The part in plan, for highlighting and hit tests (SEL-008): one
    /// point for a node, a polyline for an edge and a closed polygon,
    /// without the first point repeated, for an area such as a skin; `None`
    /// for a part the element does not have.
    fn part_outline(&self, _part: &PartRef) -> Option<Vec<DVec2>> {
        None
    }

    /// The class of the part's handle (EDT-008, EDT-009): a node or an edge
    /// of an outline ring, a wall's end, face or reference line; `None` for
    /// a part without a handle, such as a skin or a whole ring, and for a
    /// part the element does not have. The default has no handles.
    fn part_class(&self, _part: &PartRef) -> Option<PartClass> {
        None
    }

    /// Whether the element has the part (SEL-008): `false` for an index out
    /// of range and for a part of another kind, so that a selection drops
    /// parts that an edit removed ([`Selection::retain_valid`]).
    ///
    /// [`Selection::retain_valid`]: crate::selection::Selection::retain_valid
    fn validate_part(&self, part: &PartRef) -> bool {
        self.part_refs().contains(part)
    }

    /// Applies the node, edge or ring operation `op` to every one of
    /// `parts`, each addressed in the element as it is before the call
    /// (EDT-008, EDT-009, EDT-010), and returns the part to select
    /// afterwards for each, in the order of `parts`. Polygon-based kinds
    /// answer with [`Outline::reshape_parts`], so that every one of them
    /// edits its outline and holes alike (NFR-USE-002); a wall moves its
    /// ends with the same node operation and has operations of its own on
    /// its faces and reference line (WAL-033). The result is not
    /// validated yet: [`crate::command::Command::Reshape`] validates and
    /// repairs it as any other edit. The default refuses with
    /// [`ReshapeError::Unsupported`] naming the kind.
    fn reshape(&mut self, _parts: &[PartRef], _op: &ReshapeOp) -> Result<Vec<Option<PartRef>>, ReshapeError> {
        Err(ReshapeError::Unsupported(
            Message::new("model-error-reshape-unsupported").nested("kind", Message::new(Self::DESCRIPTOR.label_key)),
        ))
    }

    /// The element's parallel copy at `distance` along the left-hand normal
    /// of its direction, a negative distance to the right (EDT-010): the
    /// parameters only, which [`crate::command::Command::OffsetCopy`] puts
    /// into a new element. `distance` is finite. The command copies walls
    /// as chains joined end to end instead ([`crate::wall_chain`],
    /// EDT-023); a wall's hook is the copy of a chain of that one wall. The
    /// result is not validated yet; the command validates it as a new
    /// element. The default refuses with [`ReshapeError::Unsupported`]
    /// naming the kind.
    fn offset_copy(&self, _distance: f64) -> Result<Self, ReshapeError> {
        Err(ReshapeError::Unsupported(
            Message::new("model-error-offset-copy-unsupported")
                .nested("kind", Message::new(Self::DESCRIPTOR.label_key)),
        ))
    }

    /// The spatial node the element is placed under (Table 5-1).
    fn container(&self) -> Container {
        Container::Storey
    }

    /// Smallest and largest plan coordinates the element covers. `None` if
    /// it has no points.
    fn plan_bounds(&self) -> Option<(DVec2, DVec2)>;

    /// The element's plan measure (MEA-003), `None` for a kind without one.
    fn plan_measure(&self) -> Option<PlanMeasure> {
        None
    }
}

/// Bounding box of plan points, `None` if there are none.
pub(crate) fn plan_bounds_of(points: impl IntoIterator<Item = DVec2>) -> Option<(DVec2, DVec2)> {
    points
        .into_iter()
        .map(|p| (p, p))
        .reduce(|(lo, hi), (l, h)| (lo.min(l), hi.max(h)))
}

/// The plan part of `t` for a kind whose parameters are plan positions and
/// directions only (EDT-001, EDT-007): refuses, naming the kind, a class
/// `descriptor` does not accept and, whatever it declares, a vertical move
/// and a tilted rotation, which such parameters cannot represent.
pub(crate) fn plan_part(t: &Transform, descriptor: &KindDescriptor) -> Result<DAffine2, TransformError> {
    let (plan, dz) = upright_parts(t, descriptor)?;
    if dz == 0.0 {
        Ok(plan)
    } else {
        Err(TransformError::unsupported(descriptor, t.class()))
    }
}

/// The plan part of `t` and its vertical part ([`Transform::dz`]), for the
/// kinds that apply both, or the refusal by the kind `descriptor` describes
/// of a class it does not accept. A rotation about a tilted axis, which has
/// no plan part, is always refused.
pub(crate) fn upright_parts(t: &Transform, descriptor: &KindDescriptor) -> Result<(DAffine2, f64), TransformError> {
    let class = t.class();
    match t.plan() {
        Some(plan) if class != TransformClass::TiltedRotation && descriptor.transforms.accepts(class) => {
            Ok((plan, t.dz()))
        }
        _ => Err(TransformError::unsupported(descriptor, class)),
    }
}

/// Whether `t` scales, which leaves thicknesses as they are (EDT-006).
pub(crate) fn scales(t: &Transform) -> bool {
    matches!(t, Transform::Scale { .. })
}

/// Whether the plan map reverses orientation, as a mirror does, which swaps
/// the sides of lines and turns counter-clockwise polygons clockwise.
pub(crate) fn reverses(plan: &DAffine2) -> bool {
    plan.matrix2.determinant() < 0.0
}

/// Transforms every ring of `outline` point by point. A mirror reverses the
/// orientation, so each ring is reversed as well, keeping its first point
/// first: node `j` becomes node `n - j` (mod `n`) and each edge stays between
/// its nodes. The outer ring stays counter-clockwise and the holes clockwise
/// (SLB-001, SPC-001).
pub(crate) fn transform_outline(outline: &mut Outline, plan: &DAffine2) {
    let mirror = reverses(plan);
    for ring in &mut outline.rings {
        for vertex in &mut ring.vertices {
            vertex.point = plan.transform_point2(vertex.point);
        }
        if mirror && ring.len() > 1 {
            ring.reverse();
            ring.vertices.rotate_right(1);
        }
    }
}

/// Generates the registry from one list of
/// `module => Payload (as_kind, as_kind_mut)` entries, each optionally behind
/// attributes such as `#[cfg(…)]`; see the module documentation.
macro_rules! kinds {
    ($($(#[$meta:meta])* $module:ident => $Payload:ident ($as_kind:ident, $as_kind_mut:ident)),+ $(,)?) => {
        $($(#[$meta])* mod $module;)+
        $($(#[$meta])* pub use self::$module::$Payload;)+

        /// The kind-specific parameters of an element (SRS 3.2).
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[non_exhaustive]
        pub enum ElementKind {
            $($(#[$meta])* $Payload($Payload),)+
        }

        /// A kind-specific selectable part of an element (SEL-008): one
        /// variant per kind, wrapping the kind's [`Kind::Part`], so that
        /// [`PartRef`](crate::selection::PartRef) reaches the parts of every
        /// kind without naming any. Kinds without such parts wrap
        /// [`NoPart`], whose variant never occurs.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[non_exhaustive]
        pub enum KindPart {
            $($(#[$meta])* $Payload(<$Payload as Kind>::Part),)+
        }

        impl KindPart {
            /// The kind the part belongs to.
            pub fn kind(&self) -> KindTag {
                match self {
                    $($(#[$meta])* KindPart::$Payload(_) => KindTag::$Payload,)+
                }
            }
        }

        /// An element kind without its parameters: the tool that creates
        /// it (SRS 3.2).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[non_exhaustive]
        pub enum KindTag {
            $($(#[$meta])* $Payload,)+
        }

        impl KindTag {
            /// Every kind of this build, in registry order.
            pub const ALL: &'static [KindTag] = &[$($(#[$meta])* KindTag::$Payload,)+];

            /// The kind's entry in the registry.
            pub fn descriptor(self) -> &'static KindDescriptor {
                match self {
                    $($(#[$meta])* KindTag::$Payload => &<$Payload as Kind>::DESCRIPTOR,)+
                }
            }
        }

        /// The registry: one descriptor per kind, in the order of
        /// [`KindTag::ALL`].
        pub static KINDS: &[&KindDescriptor] = &[$($(#[$meta])* &<$Payload as Kind>::DESCRIPTOR,)+];

        $(
            $(#[$meta])*
            impl From<$Payload> for ElementKind {
                fn from(payload: $Payload) -> Self {
                    ElementKind::$Payload(payload)
                }
            }
        )+

        impl Element {
            $(
                $(#[$meta])*
                #[doc = concat!("The parameters of the element if it is a ", stringify!($module), ".")]
                pub fn $as_kind(&self) -> Option<&$Payload> {
                    match &self.kind {
                        ElementKind::$Payload(payload) => Some(payload),
                        _ => None,
                    }
                }

                $(#[$meta])*
                #[doc = concat!("The parameters of the element, for changing, if it is a ", stringify!($module), ".")]
                pub fn $as_kind_mut(&mut self) -> Option<&mut $Payload> {
                    match &mut self.kind {
                        ElementKind::$Payload(payload) => Some(payload),
                        _ => None,
                    }
                }
            )+
        }

        impl ElementKind {
            pub fn tag(&self) -> KindTag {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(_) => KindTag::$Payload,)+
                }
            }

            /// See [`Kind::material`].
            pub fn material(&self) -> Option<MaterialId> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.material(),)+
                }
            }

            /// See [`Kind::set_material`].
            pub fn set_material(&mut self, material: MaterialId) {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.set_material(material),)+
                }
            }

            /// See [`Kind::text_style`].
            pub fn text_style(&self) -> Option<TextStyleId> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.text_style(),)+
                }
            }

            /// See [`Kind::set_text_style`].
            pub fn set_text_style(&mut self, style: TextStyleId) {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.set_text_style(style),)+
                }
            }

            /// See [`Kind::material_from_profile`].
            pub fn material_from_profile(&self) -> bool {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.material_from_profile(),)+
                }
            }

            /// See [`Kind::profiles`].
            pub fn profiles(&self) -> Vec<ProfileId> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.profiles(),)+
                }
            }

            /// See [`Kind::replace_profile`].
            pub fn replace_profile(&mut self, from: ProfileId, to: ProfileId) -> bool {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.replace_profile(from, to),)+
                }
            }

            /// See [`Kind::accepts_profile`].
            pub fn accepts_profile(&self, usage: ProfileUsage) -> bool {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.accepts_profile(usage),)+
                }
            }

            /// See [`Kind::place_on`].
            pub fn place_on(&mut self, storey: StoreyId) {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.place_on(storey),)+
                }
            }

            /// See [`Kind::validate`].
            pub fn validate(&self, home: StoreyId, storeys: &StoreyList) -> Result<ElementKind, Message> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.validate(home, storeys).map(ElementKind::$Payload),)+
                }
            }

            /// See [`Kind::validate_repairing`].
            pub fn validate_repairing(
                &self,
                home: StoreyId,
                storeys: &StoreyList,
                thresholds: &RepairThresholds,
            ) -> Result<(ElementKind, Vec<Repair>), Message> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k
                        .validate_repairing(home, storeys, thresholds)
                        .map(|(valid, repairs)| (ElementKind::$Payload(valid), repairs)),)+
                }
            }

            /// See [`Kind::check_complete`].
            pub fn check_complete(&self) -> Result<(), Message> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.check_complete(),)+
                }
            }

            /// See [`Kind::transform`]; first rejects invalid parameters
            /// ([`Transform::validate`]). Leaves the element as it is.
            pub fn transform(&self, t: &Transform, ctx: &TransformContext<'_>) -> Result<Transformed<ElementKind>, TransformError> {
                t.validate()?;
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.transform(t, ctx).map(|r| r.map(ElementKind::$Payload)),)+
                }
            }

            /// See [`Kind::vertical_extent`].
            pub fn vertical_extent(&self, home: StoreyId, storeys: &StoreyList) -> Option<(f64, f64)> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.vertical_extent(home, storeys),)+
                }
            }

            /// See [`Kind::storey_links`].
            pub fn storey_links(&self) -> Vec<StoreyLinkRef> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.storey_links(),)+
                }
            }

            /// See [`Kind::relative_top`].
            pub fn relative_top(&self) -> Option<i32> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.relative_top(),)+
                }
            }

            /// See [`Kind::rehome`].
            pub fn rehome(&mut self, home: StoreyId, storeys: &StoreyList, target: StoreyId, target_elevation: f64) -> Option<()> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.rehome(home, storeys, target, target_elevation),)+
                }
            }

            /// See [`Kind::relink`].
            pub fn relink(&mut self, home: StoreyId, storeys: &StoreyList, target: StoreyId) -> Option<()> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.relink(home, storeys, target),)+
                }
            }

            /// See [`Kind::unlink_storey`].
            pub fn unlink_storey(&mut self, home: StoreyId, storeys: &StoreyList, storey: StoreyId) -> bool {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.unlink_storey(home, storeys, storey),)+
                }
            }

            /// See [`Kind::fix_top`].
            pub fn fix_top(&mut self, height: f64) -> bool {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.fix_top(height),)+
                }
            }

            /// See [`Kind::parts`].
            pub fn parts(&self) -> Vec<PartSpec> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.parts(),)+
                }
            }

            /// See [`Kind::part_refs`].
            pub fn part_refs(&self) -> Vec<PartRef> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.part_refs(),)+
                }
            }

            /// See [`Kind::part_ref_for_role`].
            pub fn part_ref_for_role(&self, role: &str) -> Option<PartRef> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.part_ref_for_role(role),)+
                }
            }

            /// See [`Kind::validate_part`]: `false` for a part of another
            /// kind, whatever the kind's hook says.
            pub fn validate_part(&self, part: &PartRef) -> bool {
                if let PartRef::Kind(kind_part) = part && kind_part.kind() != self.tag() {
                    return false;
                }
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.validate_part(part),)+
                }
            }

            /// See [`Kind::part_label`]; `None` for a part that does not
            /// pass [`ElementKind::validate_part`].
            pub fn part_label(&self, part: &PartRef) -> Option<Message> {
                if !self.validate_part(part) {
                    return None;
                }
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.part_label(part),)+
                }
            }

            /// See [`Kind::part_anchor`]; `None` for a part that does not
            /// pass [`ElementKind::validate_part`].
            pub fn part_anchor(&self, part: &PartRef) -> Option<DVec2> {
                if !self.validate_part(part) {
                    return None;
                }
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.part_anchor(part),)+
                }
            }

            /// See [`Kind::part_outline`]; `None` for a part that does not
            /// pass [`ElementKind::validate_part`].
            pub fn part_outline(&self, part: &PartRef) -> Option<Vec<DVec2>> {
                if !self.validate_part(part) {
                    return None;
                }
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.part_outline(part),)+
                }
            }

            /// See [`Kind::part_class`]; `None` for a part that does not
            /// pass [`ElementKind::validate_part`].
            pub fn part_class(&self, part: &PartRef) -> Option<PartClass> {
                if !self.validate_part(part) {
                    return None;
                }
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.part_class(part),)+
                }
            }

            /// See [`Kind::reshape`].
            pub fn reshape(&mut self, parts: &[PartRef], op: &ReshapeOp) -> Result<Vec<Option<PartRef>>, ReshapeError> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.reshape(parts, op),)+
                }
            }

            /// See [`Kind::offset_copy`].
            pub fn offset_copy(&self, distance: f64) -> Result<ElementKind, ReshapeError> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.offset_copy(distance).map(ElementKind::$Payload),)+
                }
            }

            /// See [`Kind::container`].
            pub fn container(&self) -> Container {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.container(),)+
                }
            }

            /// See [`Kind::plan_bounds`].
            pub fn plan_bounds(&self) -> Option<(DVec2, DVec2)> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.plan_bounds(),)+
                }
            }

            /// See [`Kind::plan_measure`].
            pub fn plan_measure(&self) -> Option<PlanMeasure> {
                match self {
                    $($(#[$meta])* ElementKind::$Payload(k) => k.plan_measure(),)+
                }
            }
        }
    };
}

// Every element kind, once. Adding a kind is a new module plus one line here.
kinds! {
    wall => Wall (as_wall, as_wall_mut),
    slab => Slab (as_slab, as_slab_mut),
    space => Space (as_space, as_space_mut),
    text => Text (as_text, as_text_mut),
    column => Column (as_column, as_column_mut),
    #[cfg(feature = "test-kinds")] dummy => Dummy (as_dummy, as_dummy_mut),
    #[cfg(feature = "test-kinds")] note => Note (as_note, as_note_mut),
}

impl KindTag {
    /// The kind with the file code `code`, if this build has it.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|k| k.code() == code)
    }

    /// Message key of the kind's label (NFR-L10N-001).
    pub fn label_key(self) -> &'static str {
        self.descriptor().label_key
    }

    /// Message key of the kind's noun in a sentence, taking a `count`
    /// argument (NFR-L10N-001).
    pub fn noun_key(self) -> &'static str {
        self.descriptor().noun_key
    }

    pub fn code(self) -> &'static str {
        self.descriptor().code
    }

    /// Prefix of automatic element names (ELM-019).
    pub fn name_prefix(self) -> &'static str {
        self.descriptor().name_prefix
    }

    /// IFC classes selectable for this kind (ELM-011).
    pub fn ifc_classes(self) -> &'static [IfcClass] {
        self.descriptor().ifc_classes
    }

    /// The predefined types an element of this kind offers with `class`
    /// (IFX-024).
    pub fn predefined_types(self, class: IfcClass) -> &'static [PredefinedType] {
        (self.descriptor().predefined_types)(class)
    }
}

impl ElementKind {
    /// The kind's entry in the registry.
    pub fn descriptor(&self) -> &'static KindDescriptor {
        self.tag().descriptor()
    }
}
