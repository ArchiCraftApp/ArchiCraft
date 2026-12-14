//! Plan drawings generated from the 3D bodies (VIEW-010, WAL-027, DSP-011,
//! DSP-012).
//!
//! A storey's plan is cut by a horizontal plane at the cut-plane height:
//! parts that the plane intersects are drawn **cut** (section outline and the
//! material's cut fill), parts below it down to the bottom of the view range
//! are drawn **projected** (their top outline), and parts above it up to the
//! top of the view range are drawn **overhead** (dashed). Cut regions of the
//! same material are merged, so joined walls show no seam. A part whose top
//! or bottom lies within the model tolerance of the cut plane is not cut
//! (NFR-ACC-003).
//!
//! A plan is also what clicks in a plan view hit (SEL-001, SEL-002): each
//! element's lines, its footprint (its bodies projected to plan) and its
//! nodes, indexed once per plan ([`PlanDrawing::candidates`]).

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::OnceLock;

use archicraft_model::units::{NumberFormat, UnitSettings, format_area};
use archicraft_model::{Element, ElementId, MODEL_TOLERANCE, MaterialId, PartRef, Project, Space, StoreyId};
use geo::coordinate_position::{CoordPos, CoordinatePosition};
use geo::line_intersection::{LineIntersection, line_intersection};
use geo::{
    BoundingRect, Centroid, Coord, InteriorPoint, Intersects, Line as GeoLine, LineString, MultiPolygon, Polygon,
};
use glam::DVec2;
use rstar::RTree;
use rstar::primitives::{GeomWithData, Line, Rectangle};
use serde::{Deserialize, Serialize};

use crate::evaluate::ModelGeometry;
use crate::slice::{loops_to_polygons, slice_loops};
use crate::triangulate::triangulate;

/// What one element contributes to a plan.
#[derive(Clone, Debug)]
pub struct PlanElement {
    pub id: ElementId,
    /// Section polygons of this element.
    pub cut: Vec<Polygon<f64>>,
    /// Uncut lines below the cut plane.
    pub projected: Vec<[DVec2; 2]>,
    /// Lines above the cut plane, drawn dashed.
    pub overhead: Vec<[DVec2; 2]>,
    /// Wall reference line (WAL-007).
    pub reference_line: Option<[DVec2; 2]>,
    /// The element's bodies projected to plan, its geometry's
    /// [`footprint`](crate::ElementGeometry::footprint): a click inside hits
    /// the body (SEL-002). Empty for an element the plan draws no body of,
    /// such as a space, which its stamp stands for.
    pub footprint: MultiPolygon<f64>,
    /// The element's nodes at their plan anchors (SEL-002, SEL-008): the
    /// [`PartRef::Node`] parts of its kind's `part_refs`, in that order, such
    /// as a wall's start and end. Empty where [`footprint`](Self::footprint)
    /// is.
    pub nodes: Vec<(DVec2, PartRef)>,
}

/// A filled triangle mesh in plan coordinates.
#[derive(Clone, Debug, Default)]
pub struct FillMesh {
    pub points: Vec<DVec2>,
    pub triangles: Vec<[u32; 3]>,
}

/// Merged cut regions of one material.
#[derive(Clone, Debug)]
pub struct CutRegion {
    pub material: MaterialId,
    pub polygons: MultiPolygon<f64>,
    pub fill: FillMesh,
}

/// The plan symbol of a space (SPC-001): its boundary and its stamp with
/// name, number and area. The boundary is no line of the plan's bodies, so
/// it bounds no region in contour detection (INP-018).
#[derive(Clone, Debug)]
pub struct PlanStamp {
    pub element: ElementId,
    /// The centre of the stamp: the boundary's interior point, which lies
    /// inside concave boundaries too, plus the space's stamp offset.
    pub anchor: DVec2,
    /// The room name (the space's long name).
    pub name: String,
    pub number: String,
    /// The net area in square metres ([`Space::net_area`]).
    pub area: f64,
    /// The boundary's rings, the outer ring first, without the repeated
    /// closing point.
    pub boundary: Vec<Vec<DVec2>>,
    /// The area inside the boundary, triangulated for the tint.
    pub fill: FillMesh,
}

impl PlanStamp {
    fn new(element: ElementId, space: &Space) -> Self {
        let (outer, holes) = space.boundary.to_points();
        let ring = |points: &[DVec2]| LineString::from(points.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>());
        let polygon = Polygon::new(ring(&outer), holes.iter().map(|h| ring(h)).collect());
        let interior = polygon
            .interior_point()
            .map_or(DVec2::ZERO, |p| DVec2::new(p.x(), p.y()));
        let fill = fill_mesh(&MultiPolygon(vec![polygon]));
        Self {
            element,
            anchor: interior + space.stamp_offset,
            name: space.long_name.clone(),
            number: space.number.clone(),
            area: space.net_area(),
            boundary: std::iter::once(outer).chain(holes).collect(),
            fill,
        }
    }

    /// The stamp's lines (SPC-001): the name, the number and the area in the
    /// project's area unit `units` and the locale's number format `nf`, one
    /// line each; an empty name or number leaves its line out.
    pub fn lines(&self, units: &UnitSettings, nf: &NumberFormat) -> Vec<String> {
        [self.name.trim(), self.number.trim()]
            .into_iter()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .chain(std::iter::once(format_area(self.area, units, nf)))
            .collect()
    }

    /// The boundary's edges.
    pub fn segments(&self) -> Vec<[DVec2; 2]> {
        self.boundary
            .iter()
            .flat_map(|ring| (0..ring.len()).map(|i| [ring[i], ring[(i + 1) % ring.len()]]))
            .collect()
    }

    /// True if `p` lies within `tolerance` of the boundary (SEL-001).
    pub fn on_boundary(&self, p: DVec2, tolerance: f64) -> bool {
        self.segments()
            .iter()
            .any(|[a, b]| segment_distance(p, *a, *b) <= tolerance)
    }

    pub fn bounds(&self) -> Option<(DVec2, DVec2)> {
        points_bounds(self.boundary.iter().flatten())
    }

    /// Whether the area selection `area` catches the space (SEL-003): by its
    /// boundary, as a click picks it (SEL-001), so that a shape inside the
    /// room catches the room's contents but not the room.
    pub fn in_shape(&self, area: &SelectionArea) -> bool {
        area.catches(&self.segments(), &[])
    }
}

/// The plan of one storey.
#[derive(Clone, Debug, Default)]
pub struct PlanDrawing {
    pub storey: Option<StoreyId>,
    /// Elements in model order (later ones are drawn on top).
    pub elements: Vec<PlanElement>,
    pub cut_regions: Vec<CutRegion>,
    /// The plan symbols of the spaces in model order (SPC-001).
    pub stamps: Vec<PlanStamp>,
    /// The lines, nodes and regions of `elements` and the boundaries of
    /// `stamps`, indexed by the first [`PlanDrawing::candidates`] and kept
    /// with the plan, so that building a plan after an edit costs nothing
    /// for picking until the pointer moves over it (NFR-PERF-006). A plan is
    /// not changed after it is built: the index would not follow.
    index: OnceLock<PickIndex>,
}

/// How a pick hits an element in plan (SEL-002), in the order candidates
/// are ranked by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Within the node tolerance of the element's node, this part.
    Node(PartRef),
    /// Within the line tolerance of one of the element's lines.
    Edge,
    /// Inside the element's body: a cut region or its footprint.
    Body,
}

impl Hit {
    fn class(self) -> u8 {
        match self {
            Hit::Node(_) => 0,
            Hit::Edge => 1,
            Hit::Body => 2,
        }
    }
}

/// What a pick may hit (SEL-002).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PickMode {
    /// Bodies, edges and nodes.
    #[default]
    BodiesEdgesNodes,
    /// Edges and nodes only: a point inside a body hits nothing.
    EdgesNodesOnly,
}

/// How far from a line or a node a pick still hits it, in metres in plan
/// (SEL-002). A view derives them from screen distances: its pick
/// tolerance for lines and the snap radius for nodes (Appendix D.1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickTolerance {
    pub line: f64,
    pub node: f64,
}

/// An element under a pick (SEL-001, SEL-002): how it is hit at best and
/// the distance from the pick to what is hit, zero for a body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub id: ElementId,
    pub hit: Hit,
    pub distance: f64,
}

/// How the plan draws a line or a body region, in the order candidates of
/// one hit class are ranked by: cut before projected before overhead.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Drawn {
    Cut,
    Projected,
    Overhead,
}

/// What an indexed line belongs to: an element by its position in
/// [`PlanDrawing::elements`], or a space's boundary by its stamp's position
/// in [`PlanDrawing::stamps`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineOwner {
    Element(u32, Drawn),
    Stamp(u32),
}

/// A body region of an element: one of its cut polygons, or one polygon of
/// its footprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Region {
    Cut(u32),
    Footprint(u32),
}

type LineEntry = GeomWithData<Line<[f64; 2]>, LineOwner>;
/// A node: the element's position and the node's position in its
/// [`PlanElement::nodes`].
type NodeEntry = GeomWithData<[f64; 2], (u32, u32)>;
/// The bounds of a body region and the element's position.
type RegionEntry = GeomWithData<Rectangle<[f64; 2]>, (u32, Region)>;

/// The R-trees [`PlanDrawing::candidates`] queries, built once per plan.
#[derive(Clone, Debug, Default)]
struct PickIndex {
    lines: RTree<LineEntry>,
    nodes: RTree<NodeEntry>,
    regions: RTree<RegionEntry>,
}

fn coords(p: DVec2) -> [f64; 2] {
    [p.x, p.y]
}

impl PickIndex {
    fn new(elements: &[PlanElement], stamps: &[PlanStamp]) -> Self {
        let mut lines: Vec<LineEntry> = Vec::new();
        let mut nodes: Vec<NodeEntry> = Vec::new();
        let mut regions: Vec<RegionEntry> = Vec::new();
        let line = |[a, b]: [DVec2; 2], owner| GeomWithData::new(Line::new(coords(a), coords(b)), owner);
        let region = |polygon: &Polygon<f64>, data| {
            let bounds = polygon.bounding_rect()?;
            let corners = [bounds.min(), bounds.max()].map(|c| [c.x, c.y]);
            Some(GeomWithData::new(Rectangle::from_corners(corners[0], corners[1]), data))
        };
        for (i, element) in (0u32..).zip(elements) {
            for polygon in &element.cut {
                for ring in polygon_rings(polygon) {
                    let n = ring.len();
                    lines.extend((0..n).map(|k| line([ring[k], ring[(k + 1) % n]], LineOwner::Element(i, Drawn::Cut))));
                }
            }
            lines.extend(
                element
                    .projected
                    .iter()
                    .map(|s| line(*s, LineOwner::Element(i, Drawn::Projected))),
            );
            lines.extend(
                element
                    .overhead
                    .iter()
                    .map(|s| line(*s, LineOwner::Element(i, Drawn::Overhead))),
            );
            nodes.extend(
                (0u32..)
                    .zip(&element.nodes)
                    .map(|(k, (p, _))| GeomWithData::new(coords(*p), (i, k))),
            );
            regions.extend(
                (0u32..)
                    .zip(&element.cut)
                    .filter_map(|(k, poly)| region(poly, (i, Region::Cut(k)))),
            );
            regions.extend(
                (0u32..)
                    .zip(&element.footprint)
                    .filter_map(|(k, poly)| region(poly, (i, Region::Footprint(k)))),
            );
        }
        for (j, stamp) in (0u32..).zip(stamps) {
            lines.extend(stamp.segments().into_iter().map(|s| line(s, LineOwner::Stamp(j))));
        }
        Self {
            lines: RTree::bulk_load(lines),
            nodes: RTree::bulk_load(nodes),
            regions: RTree::bulk_load(regions),
        }
    }
}

/// The squared search radius for `tolerance` in an R-tree query: larger by
/// the model tolerance (NFR-ACC-003), so that rounding in the tree's
/// distances drops nothing that the exact test afterwards accepts.
fn search_radius_2(tolerance: f64) -> f64 {
    (tolerance + MODEL_TOLERANCE).powi(2)
}

/// The best hit of one element during [`PlanDrawing::candidates`]: its rank
/// within the element, then the hit and its distance.
#[derive(Clone, Copy, Debug)]
struct Best {
    rank: (u8, Drawn),
    hit: Hit,
    distance: f64,
    /// The node's position in [`PlanElement::nodes`], so that equally near
    /// nodes resolve to the first.
    node: u32,
}

/// The vertical range of a plan view, relative to the storey elevation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewRange {
    pub cut: f64,
    pub bottom: f64,
    pub top: f64,
}

impl ViewRange {
    /// The default range of a storey (VIEW-010): from the storey elevation to
    /// the next storey, cut at the cut-plane height.
    pub fn for_storey(project: &Project, storey: StoreyId) -> Self {
        let height = project.storeys.get(storey).map_or(3.0, |s| s.height);
        Self {
            cut: project.cut_plane_height(storey),
            bottom: 0.0,
            top: height,
        }
    }
}

fn ring_coords(ring: &LineString<f64>) -> Vec<DVec2> {
    let mut points: Vec<DVec2> = ring.0.iter().map(|c| DVec2::new(c.x, c.y)).collect();
    if points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    points
}

fn fill_mesh(polygons: &MultiPolygon<f64>) -> FillMesh {
    let mut mesh = FillMesh::default();
    for polygon in polygons {
        let outer = ring_coords(polygon.exterior());
        let holes: Vec<Vec<DVec2>> = polygon.interiors().iter().map(ring_coords).collect();
        match triangulate(&outer, &holes) {
            Ok(triangles) => {
                let base = mesh.points.len() as u32;
                mesh.points.extend(outer.iter().chain(holes.iter().flatten()));
                mesh.triangles
                    .extend(triangles.iter().map(|t| t.map(|i| base + i as u32)));
            }
            Err(e) => tracing::debug!("cut fill not triangulated: {e}"),
        }
    }
    mesh
}

/// Generates the plan of `storey`. `shown` decides which elements appear
/// (layer visibility and view filters); elements are drawn on their home
/// storey. Elements of kinds without a body are not sliced: their views
/// draw them (ANN-002). The bodies of kinds that are no construction
/// elements, like spaces (SPC-001), add no lines: their kind draws its own
/// plan symbol, a [`PlanStamp`], and they bound no region in contour
/// detection (INP-018).
pub fn plan_drawing(
    project: &Project,
    geometry: &ModelGeometry,
    storey: StoreyId,
    range: ViewRange,
    shown: impl Fn(&Element) -> bool,
) -> PlanDrawing {
    let mut elements = Vec::new();
    let mut stamps = Vec::new();
    let mut by_material: BTreeMap<MaterialId, Vec<Polygon<f64>>> = BTreeMap::new();
    for element in project
        .elements_on(storey)
        .filter(|e| e.kind.descriptor().has_body && shown(e))
    {
        let Some(body) = geometry.get(element.id) else {
            continue;
        };
        let mut plan = PlanElement::new(element.id);
        // The parts of a compound element are classified like its own
        // body, under the element id (IFX-016). A cut part without a
        // material is not drawn: its kind draws its own plan symbol, like
        // the stamp of a space (SPC-001), and a kind that is no
        // construction element adds no lines of its body at all.
        if element.kind.descriptor().construction {
            for part in body.bodies() {
                let Some((lo, hi)) = part.mesh.bounds() else {
                    continue;
                };
                if lo.z < range.cut - MODEL_TOLERANCE && hi.z > range.cut + MODEL_TOLERANCE {
                    let Some(material) = part.material else {
                        continue;
                    };
                    let polygons = loops_to_polygons(slice_loops(&part.mesh, range.cut));
                    by_material
                        .entry(material)
                        .or_default()
                        .extend(polygons.iter().cloned());
                    plan.cut.extend(polygons);
                } else if hi.z <= range.cut + MODEL_TOLERANCE && hi.z >= range.bottom - MODEL_TOLERANCE {
                    plan.projected.extend(part.mesh.up_facing_outline());
                } else if lo.z >= range.cut - MODEL_TOLERANCE && lo.z <= range.top + MODEL_TOLERANCE {
                    plan.overhead.extend(part.mesh.down_facing_outline());
                }
            }
        }
        // A click hits the bodies the plan draws by their footprint and
        // their nodes (SEL-002); a space is hit by its stamp's boundary.
        if plan.draws_body() {
            plan.footprint.clone_from(&body.footprint);
            plan.nodes = element
                .kind
                .part_refs()
                .into_iter()
                .filter(|part| matches!(part, PartRef::Node { .. }))
                .filter_map(|part| Some((element.kind.part_anchor(&part)?, part)))
                .collect();
        }
        if let Some(wall) = element.as_wall() {
            plan.reference_line = Some([wall.start, wall.end]);
        }
        if let Some(space) = element.as_space() {
            stamps.push(PlanStamp::new(element.id, space));
        }
        elements.push(plan);
    }
    let cut_regions = by_material
        .into_iter()
        .map(|(material, polygons)| {
            let merged = geo::unary_union(&polygons);
            let fill = fill_mesh(&merged);
            CutRegion {
                material,
                polygons: merged,
                fill,
            }
        })
        .collect();
    PlanDrawing {
        storey: Some(storey),
        elements,
        cut_regions,
        stamps,
        index: OnceLock::new(),
    }
}

/// True if `p` lies inside the ring `pts` (even-odd rule).
pub(crate) fn ring_contains(pts: &[DVec2], p: DVec2) -> bool {
    if pts.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = pts.len() - 1;
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn point_in_polygon(p: DVec2, polygon: &Polygon<f64>) -> bool {
    let inside = |ring: &LineString<f64>| ring_contains(&ring_coords(ring), p);
    inside(polygon.exterior()) && !polygon.interiors().iter().any(inside)
}

/// The distance from `p` to the segment `a b`.
pub(crate) fn segment_distance(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 0.0 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + ab * t)
}

/// True if the segments `a b` and `c d` cross: the ends of each lie on
/// different sides of the other's line, an end on the line counting as right
/// of it.
pub(crate) fn segments_intersect(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> bool {
    let o = |p: DVec2, q: DVec2, r: DVec2| (q - p).perp_dot(r - p);
    let (d1, d2, d3, d4) = (o(c, d, a), o(c, d, b), o(a, b, c), o(a, b, d));
    (d1 > 0.0) != (d2 > 0.0) && (d3 > 0.0) != (d4 > 0.0)
}

fn points_bounds<'a>(points: impl IntoIterator<Item = &'a DVec2>) -> Option<(DVec2, DVec2)> {
    points.into_iter().fold(None, |acc, p| match acc {
        None => Some((*p, *p)),
        Some((lo, hi)) => Some((lo.min(*p), hi.max(*p))),
    })
}

/// The shape of an area selection (SEL-003), in plan coordinates, or in
/// screen points for what a view lays out on screen.
#[derive(Clone, Debug, PartialEq)]
pub enum SelectionShape {
    /// An axis-aligned rectangle by two opposite corners.
    Rect(DVec2, DVec2),
    /// A rectangle at any angle by its corners in order: the ends of its base
    /// edge, then the far corners ([`SelectionShape::rotated_rect`]).
    RotatedRect([DVec2; 4]),
    /// A polygon by its corners in order, without repeating the first. A
    /// polygon whose edges cross is taken by the even-odd rule.
    Polygon(Vec<DVec2>),
}

impl SelectionShape {
    /// The rotated rectangle on the base edge from `a` to `b` that reaches
    /// to the side of `c`, as far as `c` lies from the base edge's line: its
    /// width is the signed distance of `c` from that line along the edge's
    /// normal `n`, its corners `a`, `b`, `b + n w` and `a + n w`.
    pub fn rotated_rect(a: DVec2, b: DVec2, c: DVec2) -> Self {
        let n = (b - a).perp().normalize_or_zero();
        let w = n * (c - a).dot(n);
        Self::RotatedRect([a, b, b + w, a + w])
    }

    /// The corners in order, the first not repeated.
    pub fn corners(&self) -> Vec<DVec2> {
        match self {
            Self::Rect(p, q) => {
                let (lo, hi) = (p.min(*q), p.max(*q));
                vec![lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)]
            }
            Self::RotatedRect(corners) => corners.to_vec(),
            Self::Polygon(corners) => corners.clone(),
        }
    }
}

/// What an area selection takes (SEL-003): only what lies fully inside its
/// shape, also what lies partially inside it, or, by the direction of its
/// first drag edge, fully inside from left to right and partially inside
/// from right to left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Containment {
    FullyInside,
    PartiallyInside,
    #[default]
    ByDirection,
}

impl Containment {
    /// Whether a selection in this mode takes only what lies fully inside,
    /// when its first drag edge runs from left to right on screen
    /// (`left_to_right`) or not.
    pub fn fully(self, left_to_right: bool) -> bool {
        match self {
            Self::FullyInside => true,
            Self::PartiallyInside => false,
            Self::ByDirection => left_to_right,
        }
    }
}

/// An area selection made ready to test what it catches (SEL-003): its
/// shape as a polygon with its bounds, and whether it takes only what lies
/// fully inside it. The shape's boundary counts as inside. An axis-aligned
/// rectangle decides by bounds alone what bounds decide.
#[derive(Clone, Debug)]
pub struct SelectionArea {
    polygon: Polygon<f64>,
    lo: DVec2,
    hi: DVec2,
    rect: bool,
    fully: bool,
}

fn coord(p: DVec2) -> Coord<f64> {
    Coord { x: p.x, y: p.y }
}

impl SelectionArea {
    /// The area of `shape`, taking only what lies fully inside it with
    /// `fully`, else also what lies partially inside it.
    pub fn new(shape: &SelectionShape, fully: bool) -> Self {
        let corners = shape.corners();
        let (lo, hi) = points_bounds(&corners).unwrap_or((DVec2::INFINITY, DVec2::NEG_INFINITY));
        Self {
            polygon: Polygon::new(
                LineString::from(corners.iter().map(|p| coord(*p)).collect::<Vec<_>>()),
                Vec::new(),
            ),
            lo,
            hi,
            rect: matches!(shape, SelectionShape::Rect(..)),
            fully,
        }
    }

    /// Whether the area takes only what lies fully inside it.
    pub fn fully(&self) -> bool {
        self.fully
    }

    /// Whether the point `p` lies inside the shape or on its boundary.
    pub fn contains(&self, p: DVec2) -> bool {
        self.polygon.coordinate_position(&coord(p)) != CoordPos::Outside
    }

    /// Whether the area catches something drawn as the lines `segments` that
    /// covers the regions `regions`: fully inside, when every line and region
    /// lies inside the shape; partially inside, when a line meets the shape
    /// or a region overlaps it, the shape within a region included. Nothing
    /// drawn is never caught.
    pub fn catches(&self, segments: &[[DVec2; 2]], regions: &[&Polygon<f64>]) -> bool {
        let outlines = regions.iter().flat_map(|region| region.exterior().0.iter());
        let points = segments
            .iter()
            .flatten()
            .copied()
            .chain(outlines.map(|c| DVec2::new(c.x, c.y)));
        let Some((lo, hi)) = points.fold(None, |bounds, p| match bounds {
            None => Some((p, p)),
            Some((lo, hi)) => Some((p.min(lo), p.max(hi))),
        }) else {
            return false;
        };
        if self.fully {
            if lo.cmplt(self.lo).any() || hi.cmpgt(self.hi).any() {
                return false;
            }
            // Within an axis-aligned rectangle's bounds is inside it.
            self.rect
                || (segments.iter().all(|s| self.covers(*s))
                    && regions.iter().all(|region| {
                        region
                            .exterior()
                            .lines()
                            .all(|l| self.covers([l.start, l.end].map(|c| DVec2::new(c.x, c.y))))
                    }))
        } else {
            if hi.cmplt(self.lo).any() || lo.cmpgt(self.hi).any() {
                return false;
            }
            segments
                .iter()
                .any(|[a, b]| self.polygon.intersects(&GeoLine::new(coord(*a), coord(*b))))
                || regions.iter().any(|region| self.polygon.intersects(*region))
        }
    }

    /// Whether the segment from `a` to `b` lies inside the shape: neither
    /// end lies outside it, nor any piece of it between the points where it
    /// meets the shape's boundary, so that a segment across a concave
    /// shape's notch is not inside although its ends are.
    fn covers(&self, [a, b]: [DVec2; 2]) -> bool {
        if !(self.contains(a) && self.contains(b)) {
            return false;
        }
        let d = b - a;
        let length_2 = d.length_squared();
        if length_2 == 0.0 {
            return true;
        }
        let at = |c: Coord<f64>| ((DVec2::new(c.x, c.y) - a).dot(d) / length_2).clamp(0.0, 1.0);
        let line = GeoLine::new(coord(a), coord(b));
        let mut cuts = vec![0.0, 1.0];
        for edge in self.polygon.exterior().lines() {
            match line_intersection(line, edge) {
                Some(LineIntersection::SinglePoint { intersection, .. }) => cuts.push(at(intersection)),
                Some(LineIntersection::Collinear { intersection }) => {
                    cuts.extend([at(intersection.start), at(intersection.end)]);
                }
                None => {}
            }
        }
        cuts.sort_by(f64::total_cmp);
        cuts.windows(2)
            .all(|t| t[1] - t[0] <= f64::EPSILON || self.contains(a + d * ((t[0] + t[1]) / 2.0)))
    }
}

impl PlanElement {
    /// An element that the plan draws nothing of yet.
    pub fn new(id: ElementId) -> Self {
        Self {
            id,
            cut: Vec::new(),
            projected: Vec::new(),
            overhead: Vec::new(),
            reference_line: None,
            footprint: MultiPolygon(Vec::new()),
            nodes: Vec::new(),
        }
    }

    /// True if the plan draws anything of the element's bodies.
    fn draws_body(&self) -> bool {
        !(self.cut.is_empty() && self.projected.is_empty() && self.overhead.is_empty())
    }

    /// How the element is drawn at its most prominent: cut, else projected,
    /// else overhead. Ranks its node hits.
    fn drawn(&self) -> Drawn {
        if !self.cut.is_empty() {
            Drawn::Cut
        } else {
            self.uncut_drawn()
        }
    }

    /// How the element's body outside its cut regions is drawn: projected,
    /// else overhead. Ranks its footprint hits outside the cut regions.
    fn uncut_drawn(&self) -> Drawn {
        if !self.projected.is_empty() {
            Drawn::Projected
        } else if !self.overhead.is_empty() {
            Drawn::Overhead
        } else {
            Drawn::Cut
        }
    }

    /// All outline segments of this element.
    pub fn segments(&self) -> Vec<[DVec2; 2]> {
        let mut out: Vec<[DVec2; 2]> = Vec::new();
        for polygon in &self.cut {
            for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
                let pts = ring_coords(ring);
                for i in 0..pts.len() {
                    out.push([pts[i], pts[(i + 1) % pts.len()]]);
                }
            }
        }
        out.extend(self.projected.iter().chain(&self.overhead).copied());
        out
    }

    pub fn bounds(&self) -> Option<(DVec2, DVec2)> {
        points_bounds(self.segments().iter().flatten())
    }

    /// Whether the area selection `area` catches the element (SEL-003): by
    /// its lines and its body, its cut regions and its
    /// [`footprint`](Self::footprint). Fully inside, every line and the
    /// footprint lie inside the shape; partially inside, a line meets the
    /// shape, or the body overlaps it, so that a shape within a slab's
    /// footprint catches the slab as a click there picks it (SEL-002).
    pub fn in_shape(&self, area: &SelectionArea) -> bool {
        let regions: Vec<&Polygon<f64>> = self.cut.iter().chain(&self.footprint.0).collect();
        area.catches(&self.segments(), &regions)
    }
}

impl PlanDrawing {
    /// The elements under `p` (SEL-001, SEL-002), each once with its best
    /// hit, from the plan's index (built by the first call): nothing else
    /// is read.
    ///
    /// An element is hit on a node within `tolerance.node`, on a line within
    /// `tolerance.line`, or, unless `mode` is
    /// [`PickMode::EdgesNodesOnly`], on its body: a point inside a cut region
    /// or its [`footprint`](PlanElement::footprint), so that an element
    /// drawn only projected or overhead is hit inside too. Candidates are
    /// ordered by their hit, nodes before edges before bodies, then by how
    /// the hit part is drawn, cut before projected before overhead (a node
    /// by how its element is drawn at its most prominent), then topmost
    /// first (later in model order). Spaces near their boundary come last,
    /// topmost first, as edges, since they are drawn below the construction
    /// elements (SPC-001); a space's stamp is laid out by the view, which
    /// picks it.
    pub fn candidates(&self, p: DVec2, tolerance: PickTolerance, mode: PickMode) -> Vec<Candidate> {
        let q = coords(p);
        let index = self.index.get_or_init(|| PickIndex::new(&self.elements, &self.stamps));
        let mut best: BTreeMap<u32, Best> = BTreeMap::new();
        let mut offer = |element: u32, hit: Hit, drawn: Drawn, distance: f64, node: u32| {
            let offered = Best {
                rank: (hit.class(), drawn),
                hit,
                distance,
                node,
            };
            match best.entry(element) {
                Entry::Vacant(entry) => {
                    entry.insert(offered);
                }
                Entry::Occupied(mut entry) => {
                    let old = entry.get();
                    if (offered.rank, offered.distance, offered.node) < (old.rank, old.distance, old.node) {
                        entry.insert(offered);
                    }
                }
            }
        };
        for entry in index.nodes.locate_within_distance(q, search_radius_2(tolerance.node)) {
            let (i, k) = entry.data;
            let element = &self.elements[i as usize];
            let (at, part) = element.nodes[k as usize];
            let distance = at.distance(p);
            if distance <= tolerance.node {
                offer(i, Hit::Node(part), element.drawn(), distance, k);
            }
        }
        let mut spaces: BTreeMap<u32, f64> = BTreeMap::new();
        for entry in index.lines.locate_within_distance(q, search_radius_2(tolerance.line)) {
            let [a, b] = [entry.geom().from, entry.geom().to].map(|[x, y]| DVec2::new(x, y));
            let distance = segment_distance(p, a, b);
            if distance > tolerance.line {
                continue;
            }
            match entry.data {
                LineOwner::Element(i, drawn) => offer(i, Hit::Edge, drawn, distance, 0),
                LineOwner::Stamp(j) => {
                    let nearest = spaces.entry(j).or_insert(distance);
                    *nearest = nearest.min(distance);
                }
            }
        }
        if mode == PickMode::BodiesEdgesNodes {
            for entry in index.regions.locate_all_at_point(&q) {
                let (i, region) = entry.data;
                let element = &self.elements[i as usize];
                let (polygon, drawn) = match region {
                    Region::Cut(k) => (&element.cut[k as usize], Drawn::Cut),
                    Region::Footprint(k) => (&element.footprint.0[k as usize], element.uncut_drawn()),
                };
                if point_in_polygon(p, polygon) {
                    offer(i, Hit::Body, drawn, 0.0, 0);
                }
            }
        }
        let mut ranked: Vec<(u32, Best)> = best.into_iter().collect();
        ranked.sort_by_key(|(i, b)| (b.rank, Reverse(*i)));
        let mut found: Vec<Candidate> = ranked
            .into_iter()
            .map(|(i, b)| Candidate {
                id: self.elements[i as usize].id,
                hit: b.hit,
                distance: b.distance,
            })
            .collect();
        for (j, distance) in spaces.into_iter().rev() {
            let id = self.stamps[j as usize].element;
            if found.iter().all(|c| c.id != id) {
                found.push(Candidate {
                    id,
                    hit: Hit::Edge,
                    distance,
                });
            }
        }
        found
    }

    /// The ids of the [`candidates`](Self::candidates) under `p` in their
    /// order, bodies, edges and nodes all hit within `tolerance`.
    pub fn pick(&self, p: DVec2, tolerance: f64) -> Vec<ElementId> {
        let tolerance = PickTolerance {
            line: tolerance,
            node: tolerance,
        };
        self.candidates(p, tolerance, PickMode::BodiesEdgesNodes)
            .into_iter()
            .map(|c| c.id)
            .collect()
    }

    /// The elements the area selection `area` catches (SEL-003), in plan
    /// order: by their lines and bodies ([`PlanElement::in_shape`]), and
    /// spaces by their boundary ([`PlanStamp::in_shape`]).
    pub fn in_shape(&self, area: &SelectionArea) -> Vec<ElementId> {
        let elements = self.elements.iter().filter(|e| e.in_shape(area)).map(|e| e.id);
        let spaces = self.stamps.iter().filter(|s| s.in_shape(area)).map(|s| s.element);
        elements.chain(spaces).collect()
    }

    pub fn element(&self, id: ElementId) -> Option<&PlanElement> {
        self.elements.iter().find(|e| e.id == id)
    }

    /// The plan symbol of the space `id`.
    pub fn stamp(&self, id: ElementId) -> Option<&PlanStamp> {
        self.stamps.iter().find(|s| s.element == id)
    }

    /// Bounds of everything drawn, for "fit to window".
    pub fn bounds(&self) -> Option<(DVec2, DVec2)> {
        self.elements
            .iter()
            .filter_map(PlanElement::bounds)
            .chain(self.stamps.iter().filter_map(PlanStamp::bounds))
            .reduce(|(lo, hi), (l, h)| (lo.min(l), hi.max(h)))
    }
}

/// Converts a plan polygon into rings without the repeated closing point.
pub fn polygon_rings(polygon: &Polygon<f64>) -> Vec<Vec<DVec2>> {
    std::iter::once(polygon.exterior())
        .chain(polygon.interiors())
        .map(ring_coords)
        .collect()
}

fn polygon_centroid(polygon: &Polygon<f64>) -> Option<DVec2> {
    polygon.centroid().map(|c| DVec2::new(c.x(), c.y()))
}

/// The centroid of the polygon with the ring `outline` and the rings
/// `holes`, such as a slab's outline (INP-024), or `None` for a ring
/// without points.
pub fn outline_centroid(outline: &[DVec2], holes: &[Vec<DVec2>]) -> Option<DVec2> {
    let ring = |points: &[DVec2]| LineString::from(points.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>());
    polygon_centroid(&Polygon::new(ring(outline), holes.iter().map(|h| ring(h)).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_near(found: DVec2, expected: DVec2) {
        assert!(found.distance(expected) < 1e-12, "{found} is not {expected}");
    }

    /// INP-024: a slab's outline with a hole has the centroid of the polygon
    /// between them.
    #[test]
    fn centroid_of_an_outline_with_holes() {
        let square = |lo: f64, hi: f64| {
            vec![
                DVec2::new(lo, lo),
                DVec2::new(hi, lo),
                DVec2::new(hi, hi),
                DVec2::new(lo, hi),
            ]
        };
        assert_near(outline_centroid(&square(0.0, 4.0), &[]).unwrap(), DVec2::splat(2.0));
        let mut hole = square(1.0, 2.0);
        hole.reverse();
        assert_near(
            outline_centroid(&square(0.0, 4.0), &[hole]).unwrap(),
            DVec2::splat((16.0 * 2.0 - 1.5) / 15.0),
        );
        assert_eq!(outline_centroid(&[], &[]), None);
    }

    /// IFX-016, VIEW-001: the part bodies of a compound element (the test
    /// kind with parts, which stacks two half-high parts on top of its box)
    /// are classified like its own body under the element id: cut when the
    /// plane passes through them, merged into the cut regions by material,
    /// drawn overhead when above the plane, and picked.
    #[test]
    fn a_compound_elements_parts_are_cut_and_picked_under_its_id() {
        use archicraft_model::kinds::Dummy;
        use archicraft_model::template::default_metric_project;
        use archicraft_model::{Command, History};
        use geo::Area;

        let mut p = default_metric_project();
        let g = p.storeys.ground();
        // A 2 × 1 × 1 m box from (3, 1) with two 1 × 1 × 0.5 m parts on top.
        let mut dummy = Dummy::new(DVec2::new(3.0, 1.0), DVec2::new(2.0, 1.0), p.materials[0].id);
        dummy.parts = true;
        let dummy = dummy.into_element(&p, g, 0);
        let id = dummy.id;
        History::default()
            .execute(&mut p, Command::AddElements(vec![dummy]))
            .unwrap();
        let geometry = ModelGeometry::evaluate(&p);
        assert!(geometry.problems.is_empty(), "{:?}", geometry.problems);
        let range = |cut| ViewRange {
            cut,
            bottom: 0.0,
            top: 3.0,
        };

        // Cut at 1.25 m: through the parts, above the body.
        let plan = plan_drawing(&p, &geometry, g, range(1.25), |_| true);
        assert_eq!(plan.elements.len(), 1);
        let element = &plan.elements[0];
        assert_eq!(element.id, id);
        assert_eq!(element.cut.len(), 2, "one section per part");
        assert_eq!(element.projected.len(), 4, "the body's top outline");
        assert!(element.overhead.is_empty());
        assert_eq!(plan.cut_regions.len(), 1);
        let region = &plan.cut_regions[0];
        assert_eq!(region.polygons.0.len(), 1, "the two part sections merge");
        assert!((region.polygons.unsigned_area() - 2.0).abs() < 1e-9);
        assert_eq!(plan.pick(DVec2::new(4.5, 1.5), 0.01), [id], "inside a part's section");

        // Cut at 0.5 m: through the body, below the parts.
        let plan = plan_drawing(&p, &geometry, g, range(0.5), |_| true);
        let element = &plan.elements[0];
        assert_eq!(element.cut.len(), 1);
        assert!(element.projected.is_empty());
        assert_eq!(element.overhead.len(), 8, "the parts' bottom outlines, dashed");
        // Only the parts have a line at x = 4, where they meet.
        assert!(
            element
                .overhead
                .iter()
                .any(|[a, b]| (a.x - 4.0).abs() < 1e-9 && (b.x - 4.0).abs() < 1e-9)
        );
    }
}
