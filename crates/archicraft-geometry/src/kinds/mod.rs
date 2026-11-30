//! Geometry generators per element kind and their registry (SRS 3.2,
//! IFX-016, NFR-MNT-002, NFR-MNT-004).
//!
//! The model declares the kinds and, for compound elements, their parts
//! ([`archicraft_model::kinds::Kind::parts`]); this crate generates the
//! bodies. Each kind's generator is one module here implementing
//! [`GeometryKind`] for the model's payload, listed once in the
//! `generators!` invocation below, which generates [`GENERATORS`] and the
//! dispatch of [`local_extent`], [`evaluate`] and [`plan_footprint`].
//! Adding a kind's geometry is one module plus one line, as in the model's
//! registry, and [`crate::evaluate`] stays generic. The IFCX writer joins
//! the model's part classes and the part bodies by role.
//!
//! A registry of its own, because the model must not depend on geometry
//! (NFR-MNT-002, NFR-MNT-004). Test builds register the test kinds too (cargo
//! feature `test-kinds`), so nothing outside this module iterates the table
//! to produce output that reaches golden files.
//!
//! Neighbour data a generator needs from other elements, such as the
//! junction footprint of a wall, is resolved before the kinds run and handed
//! in through [`EvalContext`], so that evaluation can later become
//! incremental.

use archicraft_model::tolerance::cross_is_zero;
use archicraft_model::{Element, ElementKind, KindTag, Project};
use geo::{LineString, MultiPolygon, Polygon};
use glam::DVec2;

use crate::GeometryError;
use crate::evaluate::ElementGeometry;
use crate::wall::Footprint;

/// What a generator evaluates one element from.
#[derive(Clone, Copy, Debug)]
pub struct EvalContext<'a> {
    pub project: &'a Project,
    pub element: &'a Element,
    /// The junction-resolved footprint of a wall, if one was computed
    /// ([`crate::wall::footprints`]); `None` for other kinds. A slot for
    /// other neighbour data arrives with incremental evaluation.
    pub footprint: Option<&'a Footprint>,
}

impl EvalContext<'_> {
    /// The elevation of the element's home storey.
    pub fn home_elevation(&self) -> Result<f64, GeometryError> {
        self.project
            .storeys
            .get(self.element.storey)
            .map(|storey| storey.elevation)
            .ok_or(GeometryError::MissingHomeStorey)
    }

    /// Absolute bottom and top of the element (ELM-006), resolved through
    /// the kind's vertical extent hook.
    pub fn vertical_extent(&self) -> Result<(f64, f64), GeometryError> {
        self.home_elevation()?;
        self.project
            .vertical_extent(self.element)
            .ok_or(GeometryError::MissingLinkedStorey)
    }

    /// Bottom and top of the element relative to its home storey: the
    /// default of [`GeometryKind::local_extent`].
    pub fn storey_relative_extent(&self) -> Result<(f64, f64), GeometryError> {
        let home = self.home_elevation()?;
        let (bottom, top) = self.vertical_extent()?;
        Ok((bottom - home, top - home))
    }
}

/// The geometry of one element kind, implemented for the model's payload.
/// Bodies are in the coordinates of the element's home storey (see
/// [`crate::evaluate`]).
pub trait GeometryKind {
    /// Bottom and top of the element relative to its home storey. An element
    /// lower than the model tolerance gets no body: [`GeometryKind::evaluate`]
    /// is not called for it (NFR-ACC-003).
    fn local_extent(&self, ctx: &EvalContext<'_>) -> Result<(f64, f64), GeometryError> {
        ctx.storey_relative_extent()
    }

    /// The element's bodies: its own parts and axis, and one
    /// [`PartGeometry`](crate::evaluate::PartGeometry) per entry of the
    /// model's `Kind::parts`, in that order and with those roles (IFX-016).
    fn evaluate(&self, ctx: &EvalContext<'_>) -> Result<ElementGeometry, GeometryError>;

    /// The element's bodies `geometry`, just evaluated from `ctx`, projected
    /// to plan (SEL-002): the region in which a click in a plan view hits
    /// its body, kept as [`ElementGeometry::footprint`]. By default the
    /// union of the faces of every body that look down
    /// ([`bodies_footprint`]). Asked only of a generator that leaves the
    /// footprint empty: one that knows the outline its body is extruded
    /// from, such as the wall's, slab's and space's, sets it in
    /// [`GeometryKind::evaluate`] instead, so that it is neither computed
    /// twice nor unioned from triangles.
    fn plan_footprint(&self, _ctx: &EvalContext<'_>, geometry: &ElementGeometry) -> MultiPolygon<f64> {
        bodies_footprint(geometry)
    }
}

/// The union of the faces of `geometry`'s bodies that look down, projected
/// to plan: the default of [`GeometryKind::plan_footprint`] (SEL-002). A
/// body seen from below shows these faces only, so their union is the
/// body's outline in plan, holes included; faces that are vertical up to
/// rounding add nothing.
pub fn bodies_footprint(geometry: &ElementGeometry) -> MultiPolygon<f64> {
    let triangles: Vec<Polygon<f64>> = geometry
        .bodies()
        .flat_map(|part| part.mesh.triangles())
        .filter(|[a, b, c]| (*b - *a).cross(*c - *a).z < 0.0)
        // Seen from above a face that looks down turns clockwise.
        .map(|[a, b, c]| [a, c, b].map(|p| p.truncate()))
        .filter(|[a, b, c]| !cross_is_zero(*a, *b, *c))
        .map(|t| polygon(&t, &[]))
        .collect();
    geo::unary_union(&triangles)
}

/// The polygon with the ring `outer` and the rings `holes`, each without
/// its closing point.
pub(crate) fn polygon(outer: &[DVec2], holes: &[Vec<DVec2>]) -> Polygon<f64> {
    let ring = |points: &[DVec2]| LineString::from(points.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>());
    Polygon::new(ring(outer), holes.iter().map(|h| ring(h)).collect())
}

/// Generates the registry from one list of `module => Payload` entries, each
/// optionally behind attributes such as `#[cfg(…)]`; see the module
/// documentation.
macro_rules! generators {
    ($($(#[$meta:meta])* $module:ident => $Payload:ident),+ $(,)?) => {
        $($(#[$meta])* pub mod $module;)+

        /// The kinds with a generator, in registry order.
        pub static GENERATORS: &[KindTag] = &[$($(#[$meta])* KindTag::$Payload,)+];

        /// See [`GeometryKind::local_extent`]. `ElementKind` is
        /// non-exhaustive, so a kind without a generator is an error here;
        /// `tests/kinds.rs` checks that this build has none.
        pub fn local_extent(ctx: &EvalContext<'_>) -> Result<(f64, f64), GeometryError> {
            match &ctx.element.kind {
                $($(#[$meta])* ElementKind::$Payload(kind) => kind.local_extent(ctx),)+
                _ => Err(GeometryError::UnsupportedKind(ctx.element.tag())),
            }
        }

        /// See [`GeometryKind::evaluate`].
        pub fn evaluate(ctx: &EvalContext<'_>) -> Result<ElementGeometry, GeometryError> {
            match &ctx.element.kind {
                $($(#[$meta])* ElementKind::$Payload(kind) => kind.evaluate(ctx),)+
                _ => Err(GeometryError::UnsupportedKind(ctx.element.tag())),
            }
        }

        /// See [`GeometryKind::plan_footprint`]; [`bodies_footprint`] for a
        /// kind without a generator.
        pub fn plan_footprint(ctx: &EvalContext<'_>, geometry: &ElementGeometry) -> MultiPolygon<f64> {
            match &ctx.element.kind {
                $($(#[$meta])* ElementKind::$Payload(kind) => kind.plan_footprint(ctx, geometry),)+
                _ => bodies_footprint(geometry),
            }
        }
    };
}

// Every kind's generator, once. Adding a kind is a new module plus one line here.
generators! {
    wall => Wall,
    slab => Slab,
    space => Space,
    text => Text,
    column => Column,
    #[cfg(feature = "test-kinds")] dummy => Dummy,
    #[cfg(feature = "test-kinds")] note => Note,
}
