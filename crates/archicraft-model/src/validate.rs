//! Validation of element parameters and polygons (ELM-017, EDT-018, EDT-019,
//! NFR-REL-005, NFR-ACC-003).
//!
//! Errors are [`Message`]s (NFR-L10N-001): numeric limits are length or angle
//! arguments, so the application shows them in the project units.

mod overlap;
mod sweep;

use glam::DVec2;

use crate::element::{Element, TopLink};
use crate::ids::ElementId;
use crate::kinds::{BoundarySource, ReferenceLine, Slab, Space, VerticalLink, Wall};
use crate::message::Message;
use crate::outline::{EdgeData, NodeIndex, OUTER_RING, Outline, Ring, RingIndex, Vertex, point_bounds};
use crate::profile::{ParametricShape, Profile, ProfileDimension, ProfileRegion, ProfileShape};
use crate::project::{Project, RepairThresholds};

/// Geometric coincidence tolerance: 0.01 mm (NFR-ACC-003), defined in
/// [`crate::tolerance`] and re-exported here for existing users.
pub use crate::tolerance::MODEL_TOLERANCE;

/// Edges shorter than this are removed or reported: 0.1 mm (EDT-019). The
/// default of [`RepairThresholds::min_edge_length`], and the fixed
/// threshold of [`validate_ring`].
pub const MIN_EDGE_LENGTH: f64 = 1e-4;
/// Corners sharper than this are slivers: 0.1° (EDT-019). The default of
/// [`RepairThresholds::min_corner_angle_deg`], and the fixed threshold of
/// [`validate_ring`], which rejects them.
pub const MIN_CORNER_ANGLE_DEG: f64 = 0.1;
/// The largest edge-length repair threshold a project may set: 10 mm
/// (EDT-019). The smallest is the model tolerance.
pub const MAX_REPAIR_EDGE_LENGTH: f64 = 0.01;
/// The smallest sliver-angle repair threshold a project may set: 0.01°
/// (EDT-019).
pub const MIN_REPAIR_ANGLE_DEG: f64 = 0.01;
/// The largest sliver-angle repair threshold a project may set: 5°
/// (EDT-019).
pub const MAX_REPAIR_ANGLE_DEG: f64 = 5.0;
/// Model coordinates must stay within ±100 km of the project origin
/// (NFR-ACC-001, NFR-ACC-004).
pub const MAX_COORDINATE: f64 = 100_000.0;
/// Smallest wall or slab thickness: 1 mm.
pub const MIN_THICKNESS: f64 = 0.001;
/// Largest wall or slab thickness: 10 m.
pub const MAX_THICKNESS: f64 = 10.0;
/// Smallest wall height: 1 mm.
pub const MIN_HEIGHT: f64 = 0.001;
/// Largest wall height: 1000 m.
pub const MAX_HEIGHT: f64 = 1000.0;
/// Largest base, top or slab offset: ±1000 m.
pub const MAX_OFFSET: f64 = 1000.0;
/// Largest number of storeys a wall top may be linked across.
pub const MAX_LINKED_STOREYS: usize = 200;
/// Largest number of decimals the length and angle display may use.
pub const MAX_DECIMALS: u8 = 8;

/// Most points a slab may have in its outline and holes together (SLB-003,
/// SRS Appendix D.9). The polygon checks take O(n log n) steps (a sweep
/// line), so a slab at the limit validates in milliseconds; the limit keeps a
/// crafted file from loading one slab of millions of points (NFR-SEC-003).
pub const MAX_SLAB_POINTS: usize = 10_000;

/// Smallest dimension of a parametric profile other than a radius, and
/// the shortest edge of a profile: 0.1 mm (PRF-005, EDT-019).
pub const MIN_PROFILE_DIMENSION: f64 = MIN_EDGE_LENGTH;
/// Smallest diameter of a solid circle profile, about 0.14 mm: √2 times
/// [`MIN_PROFILE_DIMENSION`], so that a quarter of the circle has a chord
/// of [`MIN_EDGE_LENGTH`] and the circle a section of four points; no
/// polygon inscribed in a smaller circle has edges that long (PRF-005,
/// EDT-019).
pub const MIN_CIRCLE_DIAMETER: f64 = MIN_PROFILE_DIMENSION * std::f64::consts::SQRT_2;
/// Largest dimension of a profile: of each dimension of a parametric shape
/// and of the width and height of custom regions together. Also the largest
/// distance of a profile's origin from its zero, and of a custom profile's
/// regions from its zero along each axis: 10 m (PRF-004, PRF-005).
pub const MAX_PROFILE_DIMENSION: f64 = MAX_THICKNESS;
/// Most regions a custom profile may have (PRF-004). The overlap check is
/// one sweep over the points of all regions, in which each point finds its
/// place among the edges of every region whose x-range it lies in
/// (`validate/overlap.rs`), so it grows with the regions times the points
/// and with the crossings, which [`MAX_PROFILE_CROSSINGS`] limits: a profile
/// of [`MAX_SLAB_POINTS`] points and this many regions validates in tens of
/// milliseconds, where thousands of regions took seconds (NFR-SEC-003).
pub const MAX_PROFILE_REGIONS: usize = 32;
/// Most places in which the outlines of a custom profile's regions may
/// cross each other less than [`MODEL_TOLERANCE`] deep: 10 per point at
/// [`MAX_SLAB_POINTS`] (PRF-004, user decision of 2026-11-11). Regions that
/// touch cross a few times per point they share; regions that copy each
/// other within the tolerance could cross millions of times, and the
/// overlap check visits each crossing, so the limit bounds its time for
/// every profile (NFR-SEC-003).
pub const MAX_PROFILE_CROSSINGS: usize = 10 * MAX_SLAB_POINTS;

/// Smallest chordal deviation of the curve tessellation: 0.025 mm
/// (IFX-034). At this deviation the largest circle a profile may have
/// ([`MAX_PROFILE_DIMENSION`] across) needs 994 segments, within the
/// geometry's cap of 1024 per full turn, so the cap never overrides a
/// setting the project accepts.
pub const MIN_CHORD_DEVIATION: f64 = 0.000_025;
/// Largest chordal deviation of the curve tessellation: 1 m (IFX-034).
pub const MAX_CHORD_DEVIATION: f64 = 1.0;
/// Smallest angle per tessellation segment: 0.5°, 720 segments per full
/// turn, within the geometry's cap of 1024 (IFX-034).
pub const MIN_SEGMENT_ANGLE_DEG: f64 = 0.5;
/// Largest angle per tessellation segment: 90° (IFX-034).
pub const MAX_SEGMENT_ANGLE_DEG: f64 = 90.0;

/// Whether a chordal deviation lies in
/// [`MIN_CHORD_DEVIATION`]..=[`MAX_CHORD_DEVIATION`] (IFX-034).
pub fn valid_chord_deviation(deviation: f64) -> bool {
    (MIN_CHORD_DEVIATION..=MAX_CHORD_DEVIATION).contains(&deviation)
}

/// Whether an angle per segment, in degrees, lies in
/// [`MIN_SEGMENT_ANGLE_DEG`]..=[`MAX_SEGMENT_ANGLE_DEG`] (IFX-034).
pub fn valid_segment_angle(degrees: f64) -> bool {
    (MIN_SEGMENT_ANGLE_DEG..=MAX_SEGMENT_ANGLE_DEG).contains(&degrees)
}

/// Largest step or spacing of a drafting grid, in metres (INP-013).
pub const MAX_GRID_SPACING: f64 = 1000.0;

/// Whether both components of a grid step or spacing are finite, positive and
/// at most [`MAX_GRID_SPACING`] (INP-013).
pub fn valid_grid_spacing(spacing: DVec2) -> bool {
    spacing.is_finite() && spacing.cmpgt(DVec2::ZERO).all() && spacing.cmple(DVec2::splat(MAX_GRID_SPACING)).all()
}

/// Whether a drafting grid origin lies within [`MAX_COORDINATE`] (INP-013).
pub fn valid_grid_origin(origin: DVec2) -> bool {
    origin.is_finite() && origin.abs().cmple(DVec2::splat(MAX_COORDINATE)).all()
}

/// Removes consecutive duplicates (closer than [`MIN_EDGE_LENGTH`]),
/// including a repeated first point at the end.
pub fn clean_ring(ring: &[DVec2]) -> Vec<DVec2> {
    let mut out: Vec<DVec2> = Vec::with_capacity(ring.len());
    for &p in ring {
        if out.last().is_none_or(|q| q.distance(p) >= MIN_EDGE_LENGTH) {
            out.push(p);
        }
    }
    while out.len() > 1 && out[0].distance(out[out.len() - 1]) < MIN_EDGE_LENGTH {
        out.pop();
    }
    out
}

fn orient(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    (b - a).perp_dot(c - a)
}

fn on_segment(a: DVec2, b: DVec2, p: DVec2) -> bool {
    p.x >= a.x.min(b.x) - MODEL_TOLERANCE
        && p.x <= a.x.max(b.x) + MODEL_TOLERANCE
        && p.y >= a.y.min(b.y) - MODEL_TOLERANCE
        && p.y <= a.y.max(b.y) + MODEL_TOLERANCE
}

pub(crate) fn point_segment_distance(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 == 0.0 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// True if the closed segments `ab` and `cd` intersect or touch within the
/// model tolerance. Segments cross only where their bounding boxes overlap:
/// for collinear segments, as on a straight wall turned by 30°, the signs of
/// the orientations are rounding noise (EDT-018).
pub fn segments_touch(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> bool {
    let d1 = orient(c, d, a);
    let d2 = orient(c, d, b);
    let d3 = orient(a, b, c);
    let d4 = orient(a, b, d);
    let boxes_overlap = a.min(b).cmple(c.max(d)).all() && c.min(d).cmple(a.max(b)).all();
    if boxes_overlap
        && ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
    {
        return true;
    }
    point_segment_distance(a, c, d) < MODEL_TOLERANCE && on_segment(c, d, a)
        || point_segment_distance(b, c, d) < MODEL_TOLERANCE && on_segment(c, d, b)
        || point_segment_distance(c, a, b) < MODEL_TOLERANCE && on_segment(a, b, c)
        || point_segment_distance(d, a, b) < MODEL_TOLERANCE && on_segment(a, b, d)
}

fn check_coordinates(points: &[DVec2]) -> Result<(), Message> {
    if points
        .iter()
        .any(|p| !p.is_finite() || p.x.abs() > MAX_COORDINATE || p.y.abs() > MAX_COORDINATE)
    {
        return Err(Message::new("model-error-coordinates-range").length("max", MAX_COORDINATE));
    }
    Ok(())
}

/// Cleans and validates a closed ring (EDT-018) against the fixed
/// thresholds [`MIN_EDGE_LENGTH`] and [`MIN_CORNER_ANGLE_DEG`], rejecting
/// slivers rather than repairing them. Returns the cleaned ring,
/// counter-clockwise. A thin wrapper of the ring steps of
/// [`repair_outline`] for callers without project settings.
pub fn validate_ring(ring: &[DVec2]) -> Result<Vec<DVec2>, Message> {
    let ring = prepare_ring(ring)?;
    // Edges that do not follow each other must not touch (NFR-SEC-003).
    if sweep::nesting(&sweep::Rings::new(&[&ring])).is_err() {
        return Err(Message::new("model-error-polygon-self-intersection"));
    }
    Ok(ring)
}

/// [`validate_ring`] up to the test for touching edges.
fn prepare_ring(ring: &[DVec2]) -> Result<Vec<DVec2>, Message> {
    let ring = Ring::<()>::from_points(ring.iter().copied());
    let repaired = repair_ring(&ring, &RepairThresholds::default(), Slivers::Reject)?;
    Ok(repaired.ring.points().collect())
}

/// What a repair of an outline did (EDT-018, EDT-019).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairKind {
    /// This many vertices lay within the model tolerance of the vertex
    /// before them and were merged into it (NFR-ACC-003).
    MergedVertices(usize),
    /// This many edges were shorter than
    /// [`RepairThresholds::min_edge_length`] and collapsed onto their first
    /// vertex.
    ShortEdges(usize),
    /// This many sliver spikes, corners sharper than
    /// [`RepairThresholds::min_corner_angle_deg`], were removed.
    Slivers(usize),
}

/// A repair [`repair_outline`] made to one ring of an outline: what it did,
/// the nodes it removed and a message for the user (EDT-018, EDT-019).
/// Repairs are reported, not stored: commands pass them on as notes of the
/// transaction.
#[derive(Clone, Debug, PartialEq)]
pub struct Repair {
    /// The element whose outline was repaired; `None` until a command
    /// fills it in.
    pub element: Option<ElementId>,
    /// The repaired ring.
    pub ring: RingIndex,
    pub kind: RepairKind,
    /// The indices of the removed nodes in the ring as it was given,
    /// ascending, so the application can retarget a selection of parts.
    pub removed: Vec<NodeIndex>,
    pub message: Message,
}

/// What [`repair_ring`] does with a sliver corner.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slivers {
    /// Reject the ring, as [`validate_ring`] does.
    Reject,
    /// Remove the sliver's node while the ring keeps three nodes and an
    /// area, as [`repair_outline`] does.
    Remove,
}

/// A ring after [`repair_ring`]: counter-clockwise, and what was removed,
/// by node index in the ring as given.
struct RepairedRing<E> {
    ring: Ring<E>,
    merged: Vec<NodeIndex>,
    short: Vec<NodeIndex>,
    slivers: Vec<NodeIndex>,
}

/// The corner angle at node `i` of `nodes`, in radians, from 0 for a spike
/// to π for a straight node.
fn corner_angle<E>(nodes: &[(Vertex<E>, NodeIndex)], i: usize) -> f64 {
    let n = nodes.len();
    let p = nodes[i].0.point;
    let prev = nodes[(i + n - 1) % n].0.point;
    let next = nodes[(i + 1) % n].0.point;
    (prev - p).angle_to(next - p).abs()
}

/// The signed area of `nodes`, positive counter-clockwise.
fn nodes_area<E: EdgeData>(nodes: &[(Vertex<E>, NodeIndex)]) -> f64 {
    Ring::<()>::from_points(nodes.iter().map(|(v, _)| v.point)).signed_area()
}

/// Removes node `i`: the edges before and after it merge into one, with
/// [`EdgeData::merge`] of their data. Returns the node's index in the ring
/// as given.
fn remove_node<E: EdgeData>(nodes: &mut Vec<(Vertex<E>, NodeIndex)>, i: usize) -> NodeIndex {
    let (vertex, origin) = nodes.remove(i);
    let before = if i == 0 { nodes.len() - 1 } else { i - 1 };
    let edge = &mut nodes[before].0.next;
    edge.data = E::merge(&edge.data, &vertex.next.data);
    origin
}

/// The ring steps of the repair pipeline (EDT-018, EDT-019): (1) the
/// coordinate check, (2) merging vertices within the model tolerance and
/// (3) removing edges shorter than the threshold, in one pass that keeps
/// the earlier node of each pair, as [`clean_ring`] does, (4) the checks
/// for three nodes and an area, (5) sliver corners, removed while the ring
/// keeps them or rejected, and (6) the counter-clockwise orientation. The
/// test for touching edges follows in the callers.
fn repair_ring<E: EdgeData>(
    ring: &Ring<E>,
    thresholds: &RepairThresholds,
    slivers: Slivers,
) -> Result<RepairedRing<E>, Message> {
    check_coordinates(&ring.points().collect::<Vec<_>>())?;
    let min_edge = thresholds.min_edge_length.max(MODEL_TOLERANCE);
    let mut merged = Vec::new();
    let mut short = Vec::new();
    let mut record = |origin: NodeIndex, distance: f64| {
        if distance < MODEL_TOLERANCE {
            merged.push(origin);
        } else {
            short.push(origin);
        }
    };
    let mut nodes: Vec<(Vertex<E>, NodeIndex)> = Vec::with_capacity(ring.len());
    for (i, vertex) in ring.vertices.iter().enumerate() {
        let origin = NodeIndex::try_from(i).unwrap_or(NodeIndex::MAX);
        match nodes.last_mut() {
            Some((last, _)) if last.point.distance(vertex.point) < min_edge => {
                record(origin, last.point.distance(vertex.point));
                last.next.data = E::merge(&last.next.data, &vertex.next.data);
            }
            _ => nodes.push((vertex.clone(), origin)),
        }
    }
    while nodes.len() > 1 && nodes[0].0.point.distance(nodes[nodes.len() - 1].0.point) < min_edge {
        let distance = nodes[0].0.point.distance(nodes[nodes.len() - 1].0.point);
        let last = nodes.len() - 1;
        let origin = remove_node(&mut nodes, last);
        record(origin, distance);
    }
    if nodes.len() < 3 {
        return Err(Message::new("model-error-polygon-points"));
    }
    if nodes_area(&nodes).abs() < MIN_EDGE_LENGTH * MIN_EDGE_LENGTH {
        return Err(Message::new("model-error-polygon-area"));
    }
    let min_angle = thresholds.min_corner_angle_deg.to_radians();
    let sliver = || Message::new("model-error-polygon-sliver").angle("min", min_angle);
    let mut removed_slivers = Vec::new();
    // Removing a node changes the corners next to it, so the pass repeats
    // until it finds no sliver.
    loop {
        let found = removed_slivers.len();
        let mut i = 0;
        while i < nodes.len() {
            if corner_angle(&nodes, i) >= min_angle {
                i += 1;
                continue;
            }
            if slivers == Slivers::Reject {
                return Err(sliver());
            }
            removed_slivers.push(remove_node(&mut nodes, i));
            if nodes.len() < 3 || nodes_area(&nodes).abs() < MIN_EDGE_LENGTH * MIN_EDGE_LENGTH {
                return Err(sliver());
            }
            i = i.saturating_sub(1);
        }
        if removed_slivers.len() == found {
            break;
        }
    }
    removed_slivers.sort_unstable();
    let mut ring = Ring {
        vertices: nodes.into_iter().map(|(vertex, _)| vertex).collect(),
    };
    ring.orient(true);
    Ok(RepairedRing {
        ring,
        merged,
        short,
        slivers: removed_slivers,
    })
}

/// The approximate place where the edges `ab` and `cd` touch: their
/// crossing, or the end point of one closest to the other.
fn touching_point(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> DVec2 {
    let (r, s) = (b - a, d - c);
    let denominator = r.perp_dot(s);
    if denominator != 0.0 {
        let t = (c - a).perp_dot(s) / denominator;
        let u = (c - a).perp_dot(r) / denominator;
        if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
            return a + r * t;
        }
    }
    [(a, c, d), (b, c, d), (c, a, b), (d, a, b)]
        .into_iter()
        .map(|(p, start, end)| (p, point_segment_distance(p, start, end)))
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .map_or(a, |(p, _)| p)
}

/// The repairs of one ring, one per kind that happened, with messages that
/// name the thresholds.
fn ring_repairs<E>(index: RingIndex, repaired: &RepairedRing<E>, thresholds: &RepairThresholds) -> Vec<Repair> {
    let repair = |kind, removed: &Vec<NodeIndex>, message: Message| Repair {
        element: None,
        ring: index,
        kind,
        removed: removed.clone(),
        message: message.count("count", removed.len()),
    };
    let mut repairs = Vec::new();
    if !repaired.merged.is_empty() {
        repairs.push(repair(
            RepairKind::MergedVertices(repaired.merged.len()),
            &repaired.merged,
            Message::new("model-repair-merged-vertices"),
        ));
    }
    if !repaired.short.is_empty() {
        repairs.push(repair(
            RepairKind::ShortEdges(repaired.short.len()),
            &repaired.short,
            Message::new("model-repair-short-edges").length("min", thresholds.min_edge_length),
        ));
    }
    if !repaired.slivers.is_empty() {
        repairs.push(repair(
            RepairKind::Slivers(repaired.slivers.len()),
            &repaired.slivers,
            Message::new("model-repair-slivers").angle("min", thresholds.min_corner_angle_deg.to_radians()),
        ));
    }
    repairs
}

/// Validates and repairs an outline on creation and on every edit
/// (EDT-018, EDT-019): every ring goes through the ring steps of
/// [`repair_ring`] with the project's `thresholds`, which merge vertices
/// within the model tolerance, drop short edges (their data merged into
/// the edge before by [`EdgeData::merge`]) and remove sliver spikes; then
/// no ring may touch itself, and the holes must lie inside the outer ring
/// without touching it or each other. A self-intersection is never
/// repaired: the message names the ring and the approximate place. Other
/// violations keep the messages of [`validate_slab_polygon`].
///
/// Returns the outline with the outer ring counter-clockwise and the holes
/// clockwise, and a [`Repair`] for each kind of repair in each ring.
pub fn repair_outline<E: EdgeData>(
    outline: &Outline<E>,
    thresholds: &RepairThresholds,
) -> Result<(Outline<E>, Vec<Repair>), Message> {
    let mut rings = Vec::with_capacity(outline.rings.len());
    let mut repairs = Vec::new();
    for (index, ring) in outline.indexed_rings() {
        let in_hole = |e: Message| {
            if index == OUTER_RING {
                e
            } else {
                Message::new("model-error-hole").nested("reason", e)
            }
        };
        let repaired = repair_ring(ring, thresholds, Slivers::Remove).map_err(in_hole)?;
        let points: Vec<DVec2> = repaired.ring.points().collect();
        let swept = sweep::Rings::new(&[&points]);
        if let Err((e, f)) = sweep::nesting(&swept) {
            let ((a, b), (c, d)) = (swept.segment(e), swept.segment(f));
            let at = touching_point(a, b, c, d);
            let message = if index == OUTER_RING {
                Message::new("model-error-polygon-self-intersection-near")
            } else {
                Message::new("model-error-hole-self-intersection").count("number", usize::from(index))
            };
            return Err(message.length("x", at.x).length("y", at.y));
        }
        repairs.extend(ring_repairs(index, &repaired, thresholds));
        rings.push((points, repaired.ring));
    }
    let Some((outer, holes)) = rings.split_first() else {
        return Err(Message::new("model-error-polygon-points"));
    };
    if !holes.is_empty() {
        let points: Vec<&[DVec2]> = rings.iter().map(|(points, _)| points.as_slice()).collect();
        check_holes(&points)?;
    }
    let mut out = Outline {
        rings: std::iter::once(outer.1.clone())
            .chain(holes.iter().map(|(_, ring)| ring.clone()))
            .collect(),
    };
    for hole in out.rings.iter_mut().skip(1) {
        hole.reverse();
    }
    Ok((out, repairs))
}

/// Validates a slab outline with holes. Returns the outline counter-clockwise
/// and the holes clockwise (SLB-001, SLB-003, EDT-018). It has at most
/// [`MAX_SLAB_POINTS`] points (NFR-SEC-003).
///
/// The outline is checked first, then each hole on its own, then how they
/// lie: no hole may touch the outline or lie outside it, and no two holes may
/// touch or lie in each other. When several holes are wrong, the message
/// names touching rings before a hole outside and that before nested holes.
pub fn validate_slab_polygon(
    outline: &[DVec2],
    holes: &[Vec<DVec2>],
) -> Result<(Vec<DVec2>, Vec<Vec<DVec2>>), Message> {
    if outline.len() + holes.iter().map(Vec::len).sum::<usize>() > MAX_SLAB_POINTS {
        return Err(Message::new("model-error-slab-points").count("max", MAX_SLAB_POINTS));
    }
    let outline = validate_ring(outline)?;
    let holes = holes
        .iter()
        .map(|hole| validate_ring(hole).map_err(|e| Message::new("model-error-hole").nested("reason", e)))
        .collect::<Result<Vec<_>, _>>()?;
    if holes.is_empty() {
        return Ok((outline, holes));
    }
    let rings: Vec<&[DVec2]> = std::iter::once(&outline).chain(&holes).map(Vec::as_slice).collect();
    check_holes(&rings)?;
    let holes = holes
        .into_iter()
        .map(|mut hole| {
            hole.reverse();
            hole
        })
        .collect();
    Ok((outline, holes))
}

/// Checks how the holes lie (SLB-003): `rings` are the outer ring and the
/// holes, each valid on its own and counter-clockwise. No hole may touch
/// the outer ring or lie outside it, and no two holes may touch or lie in
/// each other.
pub(crate) fn check_holes(rings: &[&[DVec2]]) -> Result<(), Message> {
    let rings = sweep::Rings::new(rings);
    // Ring 0 is the outline, ring i the hole i - 1.
    let parents = sweep::nesting(&rings).map_err(|(e, f)| {
        Message::new(if rings.ring(e) == 0 || rings.ring(f) == 0 {
            "model-error-hole-outside"
        } else {
            "model-error-holes-overlap"
        })
    })?;
    // A hole around nothing lies outside the outline (or around it). If no
    // hole does, all lie in the outline, and one that lies in another hole
    // overlaps it.
    if parents[1..].contains(&None) {
        return Err(Message::new("model-error-hole-outside"));
    }
    if parents[1..].iter().any(|&parent| parent != Some(0)) {
        return Err(Message::new("model-error-holes-overlap"));
    }
    Ok(())
}

/// Checks a wall or slab thickness against [`MIN_THICKNESS`] and
/// [`MAX_THICKNESS`].
pub fn check_thickness(thickness: f64) -> Result<(), Message> {
    if !thickness.is_finite() || !(MIN_THICKNESS..=MAX_THICKNESS).contains(&thickness) {
        return Err(Message::new("model-error-thickness-range")
            .length("min", MIN_THICKNESS)
            .length("max", MAX_THICKNESS));
    }
    Ok(())
}

/// Checks an offset against [`MAX_OFFSET`]; `key` names the offset in the
/// message.
pub fn check_offset(value: f64, key: &'static str) -> Result<(), Message> {
    if !value.is_finite() || value.abs() > MAX_OFFSET {
        return Err(Message::new(key).length("max", MAX_OFFSET));
    }
    Ok(())
}

/// Checks a plan point against [`MAX_COORDINATE`] (NFR-ACC-001).
pub fn check_point(point: DVec2) -> Result<(), Message> {
    check_coordinates(&[point])
}

/// Range checks for a wall (ELM-017, NFR-REL-005).
pub fn validate_wall(wall: &Wall) -> Result<(), Message> {
    check_coordinates(&[wall.start, wall.end])?;
    if wall.length() < MIN_EDGE_LENGTH {
        return Err(Message::new("model-error-wall-length").length("min", MIN_EDGE_LENGTH));
    }
    check_thickness(wall.thickness)?;
    if let ReferenceLine::Custom(offset) = wall.reference_line
        && (!offset.is_finite() || offset.abs() > MAX_THICKNESS)
    {
        return Err(Message::new("model-error-reference-line-range").length("max", MAX_THICKNESS));
    }
    check_vertical_link(&wall.link())
}

/// Range checks for the base offset and top of a vertical element (ELM-006).
/// A storey the top is linked to is checked by the kind, and the resulting
/// extent by [`validate_element`]. The fixed-height message names walls: a
/// kind with a fixed-height message of its own, as spaces and columns have,
/// checks a fixed height before it calls this.
pub fn check_vertical_link(link: &VerticalLink) -> Result<(), Message> {
    check_offset(link.base_offset, "model-error-base-offset-range")?;
    match link.top {
        TopLink::Fixed { height } => {
            if !height.is_finite() || !(MIN_HEIGHT..=MAX_HEIGHT).contains(&height) {
                return Err(Message::new("model-error-wall-height-range")
                    .length("min", MIN_HEIGHT)
                    .length("max", MAX_HEIGHT));
            }
        }
        TopLink::Storey { offset, .. } => check_offset(offset, "model-error-top-offset-range")?,
        TopLink::Relative { storeys, offset } => {
            if storeys.unsigned_abs() as usize > MAX_LINKED_STOREYS {
                return Err(Message::new("model-error-linked-storey-range").count("max", MAX_LINKED_STOREYS));
            }
            check_offset(offset, "model-error-top-offset-range")?;
        }
    }
    Ok(())
}

/// Range checks for a slab, returning the slab with a normalised polygon:
/// its outline repaired with the default thresholds of Appendix D.1, see
/// [`repair_slab`].
pub fn validate_slab(slab: &Slab) -> Result<Slab, Message> {
    repair_slab(slab, &RepairThresholds::default()).map(|(slab, _)| slab)
}

/// Range checks for a slab, returning the slab with its outline validated
/// and repaired by [`repair_outline`] with the project's `thresholds`, and
/// the repairs (EDT-018, EDT-019). The outline has at most
/// [`MAX_SLAB_POINTS`] points (NFR-SEC-003).
pub fn repair_slab(slab: &Slab, thresholds: &RepairThresholds) -> Result<(Slab, Vec<Repair>), Message> {
    check_thickness(slab.thickness)?;
    check_offset(slab.offset, "model-error-slab-offset-range")?;
    if slab.outline.node_count() > MAX_SLAB_POINTS {
        return Err(Message::new("model-error-slab-points").count("max", MAX_SLAB_POINTS));
    }
    let (outline, repairs) = repair_outline(&slab.outline, thresholds)?;
    Ok((
        Slab {
            outline,
            ..slab.clone()
        },
        repairs,
    ))
}

/// Range checks for a space (SPC-001), returning the space with a
/// normalised boundary: its rings validated like a slab's outline by
/// [`validate_slab_polygon`], ring 0 as the outer ring and the others as
/// holes. Its height must be positive, which [`validate_element`] checks
/// against the storeys.
pub fn validate_space(space: &Space) -> Result<Space, Message> {
    if let TopLink::Fixed { height } = space.link.top
        && !(height.is_finite() && (MIN_HEIGHT..=MAX_HEIGHT).contains(&height))
    {
        return Err(Message::new("model-error-space-height-range")
            .length("min", MIN_HEIGHT)
            .length("max", MAX_HEIGHT));
    }
    check_vertical_link(&space.link)?;
    check_point(space.stamp_offset)?;
    if let BoundarySource::Detected { seed, .. } = space.source {
        check_point(seed)?;
    }
    if space.boundary.node_count() > MAX_SLAB_POINTS {
        return Err(Message::new("model-error-space-points").count("max", MAX_SLAB_POINTS));
    }
    let (outer, holes) = space.boundary.to_points();
    let (outer, holes) = validate_slab_polygon(&outer, &holes)?;
    Ok(Space {
        boundary: Outline::from_point_rings(std::iter::once(outer).chain(holes)),
        ..space.clone()
    })
}

/// Validates a profile against the project (PRF-004, PRF-005) and returns
/// it normalised: the rings of custom regions as [`validate_slab_polygon`]
/// returns them, outer rings counter-clockwise and holes clockwise.
///
/// The name must not be blank, the origin within
/// [`MAX_PROFILE_DIMENSION`] of zero and every material must exist. A
/// parametric shape's dimensions must lie in their ranges
/// ([`MIN_PROFILE_DIMENSION`]..=[`MAX_PROFILE_DIMENSION`], radii from zero,
/// a solid circle's diameter from [`MIN_CIRCLE_DIAMETER`]) and fit together
/// ([`check_parametric_shape`]). A custom profile has one
/// to [`MAX_PROFILE_REGIONS`] regions, at most [`MAX_SLAB_POINTS`] points
/// in all, is at most [`MAX_PROFILE_DIMENSION`] wide and tall, lies within
/// [`MAX_PROFILE_DIMENSION`] of zero along each axis, and its regions do
/// not overlap; they may touch, for example share an edge, in up
/// to [`MAX_PROFILE_CROSSINGS`] places where their outlines cross within
/// the tolerance.
pub fn validate_profile(project: &Project, profile: &Profile) -> Result<Profile, Message> {
    if profile.name.trim().is_empty() {
        return Err(Message::new("model-error-profile-name"));
    }
    if !profile.origin.is_finite() || profile.origin.length() > MAX_PROFILE_DIMENSION {
        return Err(Message::new("model-error-profile-origin").length("max", MAX_PROFILE_DIMENSION));
    }
    if profile.materials().iter().any(|&m| project.material(m).is_none()) {
        return Err(Message::new("model-error-profile-material-missing"));
    }
    let shape = match &profile.shape {
        ProfileShape::Parametric { shape, material } => {
            check_parametric_shape(shape)?;
            ProfileShape::Parametric {
                shape: *shape,
                material: *material,
            }
        }
        ProfileShape::Custom { regions } => ProfileShape::Custom {
            regions: validate_profile_regions(regions)?,
        },
    };
    Ok(Profile {
        shape,
        ..profile.clone()
    })
}

/// Checks the dimensions of a parametric shape (PRF-005): each in its
/// range (radii from zero, the diameter of a solid circle from
/// [`MIN_CIRCLE_DIAMETER`], every other dimension from
/// [`MIN_PROFILE_DIMENSION`]), then that they fit together. Plates leave a gap of at least
/// [`MIN_PROFILE_DIMENSION`] in the space they lie in, so the section can
/// draw it (the bore of a circular hollow section, the hole of a
/// rectangular one within half its smaller side, the web height between
/// two flanges or below a T's flange, the flange outstand beside a web, an
/// angle's inner leg face) and fillets fit
/// between the plates they join (a root radius between the web and the
/// flange tip, and between the flange and the middle or end of the web; an
/// angle's root and toe radii together within the inner face of the shorter
/// leg, the toe radius at most the thickness). The message names the
/// dimension and its limit.
pub fn check_parametric_shape(shape: &ParametricShape) -> Result<(), Message> {
    use ProfileDimension as D;
    for (dimension, value) in shape.dimensions() {
        let min = if dimension.is_radius() {
            0.0
        } else if matches!(shape, ParametricShape::Circle { .. }) {
            MIN_CIRCLE_DIAMETER
        } else {
            MIN_PROFILE_DIMENSION
        };
        if !value.is_finite() || !(min..=MAX_PROFILE_DIMENSION).contains(&value) {
            return Err(Message::new("model-error-profile-dimension-range")
                .nested("dimension", Message::new(dimension.label_key()))
                .length("min", min)
                .length("max", MAX_PROFILE_DIMENSION));
        }
    }
    // A plate leaves a gap of at least MIN_PROFILE_DIMENSION, compared as
    // the gap itself (as the section measures it), so that the plate's
    // limit rounding up cannot leave a gap a bit below the minimum; a fillet
    // radius at most its limit.
    let min = MIN_PROFILE_DIMENSION;
    let plate = |dimension: D, gap: f64, limit: f64| {
        if gap >= min {
            Ok(())
        } else {
            Err(Message::new("model-error-profile-dimension-limit")
                .nested("dimension", Message::new(dimension.label_key()))
                .length("max", limit)
                .length("gap", min))
        }
    };
    let at_most = |dimension: D, value: f64, limit: f64| {
        if value <= limit {
            Ok(())
        } else {
            Err(Message::new("model-error-profile-radius-limit")
                .nested("dimension", Message::new(dimension.label_key()))
                .length("max", limit))
        }
    };
    match *shape {
        ParametricShape::Rectangle { .. } | ParametricShape::Circle { .. } => Ok(()),
        ParametricShape::RectangularHollow {
            width,
            height,
            thickness,
            outer_radius,
        } => {
            // The inner box, min(b, h)/2 - t to either side.
            let half = width.min(height) / 2.0;
            plate(D::Thickness, half - thickness, half - min)?;
            at_most(D::OuterRadius, outer_radius, half)
        }
        // The bore, D/2 - t.
        ParametricShape::CircularHollow { diameter, thickness } => {
            plate(D::Thickness, diameter / 2.0 - thickness, diameter / 2.0 - min)
        }
        ParametricShape::IShape {
            height,
            width,
            web,
            flange,
            root_radius,
        } => {
            // The web height h - 2 tf and the flange outstand (b - tw)/2.
            plate(D::Flange, height - 2.0 * flange, (height - min) / 2.0)?;
            plate(D::Web, (width - web) / 2.0, width - 2.0 * min)?;
            at_most(
                D::RootRadius,
                root_radius,
                ((width - web) / 2.0).min(height / 2.0 - flange),
            )
        }
        ParametricShape::TShape {
            height,
            width,
            web,
            flange,
            root_radius,
        } => {
            // The web height h - tf and the flange outstand (b - tw)/2.
            plate(D::Flange, height - flange, height - min)?;
            plate(D::Web, (width - web) / 2.0, width - 2.0 * min)?;
            at_most(D::RootRadius, root_radius, ((width - web) / 2.0).min(height - flange))
        }
        ParametricShape::UShape {
            height,
            width,
            web,
            flange,
            root_radius,
        } => {
            // The web height h - 2 tf and the flange outstand b - tw.
            plate(D::Flange, height - 2.0 * flange, (height - min) / 2.0)?;
            plate(D::Web, width - web, width - min)?;
            at_most(D::RootRadius, root_radius, (width - web).min(height / 2.0 - flange))
        }
        ParametricShape::ZShape {
            height,
            width,
            web,
            flange,
        } => {
            // The web height h - 2 tf and the flange outstand (b - tw)/2.
            plate(D::Flange, height - 2.0 * flange, (height - min) / 2.0)?;
            plate(D::Web, (width - web) / 2.0, width - 2.0 * min)
        }
        ParametricShape::LShape {
            height,
            width,
            thickness,
            root_radius,
            toe_radius,
        } => {
            // The inner face of the shorter leg, leg - t.
            let leg = height.min(width);
            plate(D::Thickness, leg - thickness, leg - min)?;
            at_most(D::RootRadius, root_radius, leg - thickness)?;
            // Both fillets lie on the inner face of a leg, leg - t long.
            at_most(D::ToeRadius, toe_radius, thickness.min(leg - thickness - root_radius))
        }
    }
}

/// The regions of a custom profile, checked by [`validate_profile_rings`]
/// and then for their size together and against each other (PRF-004).
fn validate_profile_regions(regions: &[ProfileRegion]) -> Result<Vec<ProfileRegion>, Message> {
    let regions = validate_profile_rings(regions)?;
    // Holes lie in their outer rings, and a region has at least one point.
    let (min, max) = point_bounds(regions.iter().flat_map(|r| r.outer.iter().copied())).unwrap_or_default();
    if (max - min).max_element() > MAX_PROFILE_DIMENSION {
        return Err(Message::new("model-error-profile-size").length("max", MAX_PROFILE_DIMENSION));
    }
    // A column body lies near its insertion point: the regions' box lies
    // within MAX_PROFILE_DIMENSION of zero along each axis.
    if min.min_element() < -MAX_PROFILE_DIMENSION || max.max_element() > MAX_PROFILE_DIMENSION {
        return Err(Message::new("model-error-profile-position").length("max", MAX_PROFILE_DIMENSION));
    }
    // Regions overlap when an edge of one crosses an edge of the other
    // more than MODEL_TOLERANCE to either side, or when their intersection
    // is more than a strip MODEL_TOLERANCE wide along the shorter outer
    // ring; regions that only touch, sharing an edge or a point or lying in
    // the other's hole, do not.
    let grids = grid_regions(&regions, min);
    let boundaries: Vec<f64> = regions
        .iter()
        .map(|r| {
            (0..r.outer.len())
                .map(|i| r.outer[i].distance(r.outer[(i + 1) % r.outer.len()]))
                .sum()
        })
        .collect();
    let strip = |i: usize, j: usize| MODEL_TOLERANCE * boundaries[i].min(boundaries[j]);
    match overlap::first_overlap(&grids, MAX_PROFILE_CROSSINGS, strip) {
        overlap::Overlap::None => Ok(regions),
        overlap::Overlap::Regions(i, j) => Err(Message::new("model-error-profile-regions-overlap")
            .count("first", i + 1)
            .count("second", j + 1)),
        overlap::Overlap::TooManyCrossings => {
            Err(Message::new("model-error-profile-crossings").count("max", MAX_PROFILE_CROSSINGS))
        }
    }
}

/// The first checks [`validate_profile`] makes on the regions of a custom
/// profile (PRF-004), shared with the profile sections of the geometry
/// crate: one to [`MAX_PROFILE_REGIONS`] regions, at most
/// [`MAX_SLAB_POINTS`] points in all, and each region a valid polygon with
/// holes ([`validate_slab_polygon`]), normalised. The size, the position
/// and the overlap of the regions are left to [`validate_profile`].
pub fn validate_profile_rings(regions: &[ProfileRegion]) -> Result<Vec<ProfileRegion>, Message> {
    if regions.is_empty() {
        return Err(Message::new("model-error-profile-no-regions"));
    }
    if regions.len() > MAX_PROFILE_REGIONS {
        return Err(Message::new("model-error-profile-regions").count("max", MAX_PROFILE_REGIONS));
    }
    let points: usize = regions
        .iter()
        .map(|r| r.outer.len() + r.holes.iter().map(Vec::len).sum::<usize>())
        .sum();
    if points > MAX_SLAB_POINTS {
        return Err(Message::new("model-error-profile-points").count("max", MAX_SLAB_POINTS));
    }
    regions
        .iter()
        .enumerate()
        .map(|(i, region)| {
            let (outer, holes) = validate_slab_polygon(&region.outer, &region.holes).map_err(|e| {
                Message::new("model-error-profile-region")
                    .count("number", i + 1)
                    .nested("reason", e)
            })?;
            Ok(ProfileRegion {
                outer,
                holes,
                material: region.material,
            })
        })
        .collect()
}

/// Valid `regions`, whose points lie right of and above `origin`, on the
/// grid of [`overlap`].
fn grid_regions(regions: &[ProfileRegion], origin: DVec2) -> Vec<overlap::GridRegion> {
    regions
        .iter()
        .map(|region| {
            let rings = std::iter::once(&region.outer).chain(&region.holes).map(Vec::as_slice);
            overlap::GridRegion::new(rings, origin)
        })
        .collect()
}

/// Validates an element against the project it is placed in: references to
/// storey, layer, material, text style and profiles (PRF-004), its
/// parameters, what placing it adds to its tool's defaults
/// ([`crate::kinds::Kind::check_complete`]) and its vertical extent. On
/// success, returns the element with normalised geometry. An element without
/// a body has no height to check: its extent is flat by design (ANN-002).
pub fn validate_element(project: &Project, element: &Element) -> Result<Element, Message> {
    validate_element_repairing(project, element).map(|(element, _)| element)
}

/// [`validate_element`] that also returns the repairs it made to the
/// element's outlines with the project's repair thresholds (EDT-018,
/// EDT-019), each naming the element. Commands pass them on as notes.
pub fn validate_element_repairing(project: &Project, element: &Element) -> Result<(Element, Vec<Repair>), Message> {
    let (element, repairs) = validate_prototype_repairing(project, element)?;
    element.kind.check_complete()?;
    match project.vertical_extent(&element) {
        Some((bottom, top)) if top - bottom < MIN_HEIGHT && element.kind.descriptor().has_body => {
            Err(Message::new("model-error-top-below-base"))
        }
        _ => Ok((element, repairs)),
    }
}

/// [`validate_element`] for a tool's prototype (ELM-001): everything but the
/// height, which depends on the storey the tool draws on, and what the user
/// adds when placing the element, such as a text's content
/// ([`crate::kinds::Kind::check_complete`]). The extent must be
/// determinable, so linked storeys must exist (ELM-006).
pub fn validate_prototype(project: &Project, element: &Element) -> Result<Element, Message> {
    validate_prototype_repairing(project, element).map(|(element, _)| element)
}

/// [`validate_prototype`] with the repairs, as
/// [`validate_element_repairing`] returns them.
fn validate_prototype_repairing(project: &Project, element: &Element) -> Result<(Element, Vec<Repair>), Message> {
    if element.name.trim().is_empty() {
        return Err(Message::new("model-error-element-name"));
    }
    if project.storeys.get(element.storey).is_none() {
        return Err(Message::new("model-error-home-storey-missing"));
    }
    if project.layer(element.layer).is_none() {
        return Err(Message::new("model-error-element-layer-missing"));
    }
    if element.kind.material().is_some_and(|m| project.material(m).is_none()) {
        return Err(Message::new("model-error-element-material-missing"));
    }
    if element
        .kind
        .text_style()
        .is_some_and(|s| project.text_style(s).is_none())
    {
        return Err(Message::new("model-error-text-style-missing"));
    }
    // PRF-004: every profile exists and allows the element's kind.
    for id in element.kind.profiles() {
        let Some(profile) = project.profile(id) else {
            return Err(Message::new("model-error-element-profile-missing"));
        };
        if !element.kind.accepts_profile(profile.usage) {
            return Err(Message::new("model-error-profile-usage")
                .text("name", &profile.name)
                .kind("kind", element.tag()));
        }
    }
    // ELM-011: the class must be one of the kind's selectable classes.
    let descriptor = element.kind.descriptor();
    if !descriptor.ifc_classes.contains(&element.ifc_class) {
        return Err(Message::new("model-error-ifc-class-not-allowed")
            .text("class", element.ifc_class.code())
            .kind("kind", element.tag()));
    }
    // IFX-024: the type must be one the kind offers with the class.
    if let Some(predefined) = element.predefined_type
        && !element.tag().predefined_types(element.ifc_class).contains(&predefined)
    {
        return Err(Message::new("model-error-predefined-type-not-allowed")
            .nested("type", Message::new(predefined.label_key()))
            .text("class", element.ifc_class.code()));
    }
    let (kind, mut repairs) =
        element
            .kind
            .validate_repairing(element.storey, &project.storeys, &project.settings.repair)?;
    for repair in &mut repairs {
        repair.element = Some(element.id);
    }
    let element = Element {
        kind,
        ..element.clone()
    };
    if project.vertical_extent(&element).is_none() {
        return Err(Message::new("model-error-vertical-extent"));
    }
    Ok((element, repairs))
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::test_outlines::{comb, long_comb, rectangle_with_holes};

    /// The signed area of a ring of points, positive counter-clockwise.
    fn signed_area(ring: &[DVec2]) -> f64 {
        Ring::<()>::from_points(ring.iter().copied()).signed_area()
    }

    /// Whether `p` lies inside the ring of points (even-odd rule).
    fn point_in_ring(p: DVec2, ring: &[DVec2]) -> bool {
        Ring::<()>::from_points(ring.iter().copied()).contains(p)
    }

    fn square(size: f64) -> Vec<DVec2> {
        vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(size, 0.0),
            DVec2::new(size, size),
            DVec2::new(0.0, size),
        ]
    }

    #[test]
    fn ring_cleanup_and_orientation() {
        let mut ring = square(1.0);
        ring.insert(1, DVec2::new(0.0, 0.0));
        ring.push(DVec2::new(0.0, 0.0));
        ring.reverse();
        let cleaned = validate_ring(&ring).unwrap();
        assert_eq!(cleaned.len(), 4);
        assert!(signed_area(&cleaned) > 0.0);
    }

    #[test]
    fn rejects_degenerate_rings() {
        assert!(validate_ring(&[DVec2::ZERO, DVec2::X]).is_err());
        assert!(validate_ring(&[DVec2::ZERO, DVec2::X, DVec2::new(2.0, 0.0)]).is_err());
        let bow_tie = vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(1.0, 1.0),
            DVec2::new(1.0, 0.0),
            DVec2::new(0.0, 1.0),
        ];
        assert!(validate_ring(&bow_tie).is_err());
    }

    #[test]
    fn holes_must_be_inside() {
        let hole: Vec<DVec2> = square(1.0).into_iter().map(|p| p + DVec2::splat(1.0)).collect();
        let (outline, holes) = validate_slab_polygon(&square(4.0), &[hole]).unwrap();
        assert!(signed_area(&outline) > 0.0);
        assert!(signed_area(&holes[0]) < 0.0);
        let outside: Vec<DVec2> = square(1.0).into_iter().map(|p| p + DVec2::splat(5.0)).collect();
        assert!(validate_slab_polygon(&square(4.0), &[outside]).is_err());
        let touching: Vec<DVec2> = square(1.0);
        assert!(validate_slab_polygon(&square(4.0), &[touching]).is_err());
    }

    /// `ring` turned by `degrees` about the origin.
    fn turned(ring: &[DVec2], degrees: f64) -> Vec<DVec2> {
        let rotation = DVec2::from_angle(degrees.to_radians());
        ring.iter().map(|&p| rotation.rotate(p)).collect()
    }

    /// `ring` moved by `offset`.
    fn moved(ring: &[DVec2], offset: DVec2) -> Vec<DVec2> {
        ring.iter().map(|&p| p + offset).collect()
    }

    /// The points of the ring of [`yardstick`], a quarter of the point
    /// limit: testing every pair of edges at the limit tests 16 times as
    /// many pairs.
    const YARDSTICK_POINTS: usize = MAX_SLAB_POINTS / 4;

    /// The time a slab or custom profile at the point limit may take to
    /// validate, in [`yardstick`]s. The sweeps take up to about 0.3 for a
    /// slab and 1.7 for a profile, in test and release builds alike, and
    /// under 4 with three to six busy threads for each core, while
    /// testing every pair of edges at the limit takes about 16
    /// (`the_budget_catches_testing_every_pair_of_edges`).
    const BUDGET_IN_YARDSTICKS: u32 = 6;

    /// How many times [`timed`] runs a validation at most.
    const ATTEMPTS: usize = 5;

    /// How long testing every pair of edges of a ring of
    /// [`YARDSTICK_POINTS`] takes in this build on this machine, the median
    /// of three runs (about 40 ms in a test build on an M4 Pro). A machine
    /// or build that is slower at the polygon checks, or busier, is about as
    /// much slower at this, so a budget in yardsticks holds on a slow or
    /// loaded CI runner as on a fast developer machine, where a fixed one
    /// fails or misses a regression. Each run takes about as long as the
    /// slowest validations at the limit, so both see the same share of a
    /// loaded machine, which a run within one time slice would not.
    fn yardstick() -> Duration {
        let circle = (0..YARDSTICK_POINTS).map(|i| DVec2::from_angle(TAU * i as f64 / YARDSTICK_POINTS as f64));
        let ring = validate_ring(&circle.collect::<Vec<_>>()).unwrap();
        let rings = sweep::Rings::new(&[&ring]);
        let run = || {
            let start = Instant::now();
            assert!(sweep::every_pair(&rings).is_ok());
            start.elapsed()
        };
        let mut times: Vec<Duration> = (0..3).map(|_| run()).collect();
        times.sort();
        times[1]
    }

    /// [`BUDGET_IN_YARDSTICKS`] on this machine.
    fn time_budget() -> Duration {
        BUDGET_IN_YARDSTICKS * yardstick()
    }

    /// Runs `run` until a run takes less than `budget`, at most
    /// [`ATTEMPTS`] times, and returns the last result and the time of each
    /// run. Load on the machine, as from tests running in parallel or a busy
    /// CI runner, only adds time to a run, while a regression in the cost of
    /// `run` slows down every run, so the fastest of a few shows the cost.
    fn timed<T>(budget: Duration, mut run: impl FnMut() -> T) -> (T, Vec<Duration>) {
        let mut times = Vec::with_capacity(ATTEMPTS);
        loop {
            let start = Instant::now();
            let result = run();
            let elapsed = start.elapsed();
            times.push(elapsed);
            if elapsed < budget || times.len() == ATTEMPTS {
                return (result, times);
            }
        }
    }

    /// The result of `run` after asserting that one of up to [`ATTEMPTS`]
    /// runs of it ([`timed`]) took less than `budget`.
    fn within_budget<T>(budget: Duration, name: &str, run: impl FnMut() -> T) -> T {
        let (result, times) = timed(budget, run);
        assert!(
            times.iter().any(|&time| time < budget),
            "{name} took {times:?}, over the budget of {budget:?} each time"
        );
        result
    }

    /// A run slowed down once, as by load on the machine, runs again and
    /// counts with its second time; a run within the budget runs once; a
    /// run over the budget every time, as after a regression in its cost,
    /// runs [`ATTEMPTS`] times and fails.
    #[test]
    fn a_run_over_the_budget_runs_again() {
        let budget = Duration::from_millis(50);
        let mut runs = 0;
        let slow_once = || {
            runs += 1;
            if runs == 1 {
                std::thread::sleep(2 * budget);
            }
        };
        let (_, times) = timed(budget, slow_once);
        assert_eq!(times.len(), 2, "{times:?}");
        assert!(times[0] >= 2 * budget && times[1] < budget, "{times:?}");
        let (_, times) = timed(budget, || ());
        assert_eq!(times.len(), 1, "{times:?}");
        let slow = || std::thread::sleep(Duration::from_millis(2));
        let (_, times) = timed(Duration::from_millis(1), slow);
        assert_eq!(times.len(), ATTEMPTS, "{times:?}");
        assert!(times.iter().all(|&time| time >= Duration::from_millis(2)), "{times:?}");
        // The default panic hook prints the message of this caught panic to
        // the test output; that is expected and not a failure.
        let failed = std::panic::catch_unwind(|| within_budget(Duration::from_millis(1), "a slow run", slow));
        let message = failed.unwrap_err().downcast::<String>().unwrap();
        assert!(message.starts_with("a slow run took ["), "{message}");
        assert!(message.ends_with("over the budget of 1ms each time"), "{message}");
    }

    /// NFR-SEC-003: the time budget catches a regression to testing every
    /// pair of edges, as the polygon checks did before the sweep
    /// (archicraft-91jj): for the comb at the point limit that takes about
    /// 16 yardsticks, more than [`BUDGET_IN_YARDSTICKS`], on any machine.
    /// Load only adds time, so the run is compared with the smaller of two
    /// budgets measured just before and just after it: a burst of load
    /// during one yardstick alone, as while other tests still run in
    /// parallel, inflates that budget but not both (archicraft-m84ph).
    #[test]
    fn the_budget_catches_testing_every_pair_of_edges() {
        let before = time_budget();
        let ring = validate_ring(&comb((MAX_SLAB_POINTS - 3) / 4)).unwrap();
        let rings = sweep::Rings::new(&[&ring]);
        let start = Instant::now();
        assert!(sweep::every_pair(&rings).is_ok());
        let elapsed = start.elapsed();
        let after = time_budget();
        let budget = before.min(after);
        assert!(
            elapsed > budget,
            "testing every pair took {elapsed:?}, within the budget of {budget:?} \
             (the smaller of {before:?} before and {after:?} after it)"
        );
    }

    /// NFR-SEC-003, SLB-003: a slab may have up to 10,000 points in its
    /// outline and holes together (SRS Appendix D.9); a slab with more is
    /// rejected with a message before the polygon checks run.
    #[test]
    fn slab_polygons_are_limited_to_max_slab_points() {
        assert_eq!(MAX_SLAB_POINTS, 10_000);
        let largest = comb((MAX_SLAB_POINTS - 3) / 4);
        assert!(largest.len() <= MAX_SLAB_POINTS);
        assert!(validate_slab_polygon(&largest, &[]).is_ok());
        let too_large = comb((MAX_SLAB_POINTS - 3) / 4 + 1);
        assert!(too_large.len() > MAX_SLAB_POINTS);
        let error = validate_slab_polygon(&too_large, &[]).unwrap_err();
        assert_eq!(error, Message::new("model-error-slab-points").count("max", 10_000));
        // The holes count too.
        let hole = moved(&square(0.5), DVec2::new(0.25, -0.75));
        let holes = vec![hole; MAX_SLAB_POINTS / 4];
        let error = validate_slab_polygon(&comb(10), &holes).unwrap_err();
        assert_eq!(error.key(), "model-error-slab-points");
    }

    type Holes = Vec<Vec<DVec2>>;

    /// Valid slabs at the point limit that are hard for the polygon checks:
    /// the comb outline, a rectangle with 2,499 holes, a comb with holes in
    /// its base, and combs with teeth 1 km long turned by 30° and by 90°, so
    /// that thousands of long edges are side by side.
    fn slabs_at_the_limit() -> Vec<(&'static str, Vec<DVec2>, Holes)> {
        let teeth = (MAX_SLAB_POINTS - 3) / 4;
        let (rectangle, grid_holes) = rectangle_with_holes(teeth);
        let base_holes: Vec<Vec<DVec2>> = (0..teeth / 2)
            .map(|i| moved(&square(0.5), DVec2::new(2.0 * i as f64 + 0.25, -0.75)))
            .collect();
        vec![
            ("comb", comb(teeth), Vec::new()),
            ("rectangle with holes", rectangle, grid_holes),
            ("comb with holes", comb(teeth / 2 + 1), base_holes),
            (
                "long comb turned by 30°",
                turned(&long_comb(teeth, 1000.0), 30.0),
                Vec::new(),
            ),
            (
                "long comb turned by 90°",
                turned(&long_comb(teeth, 1000.0), 90.0),
                Vec::new(),
            ),
        ]
    }

    /// NFR-SEC-003, SLB-003: the polygon checks grow little faster than the
    /// points, not with their square, so each slab of [`slabs_at_the_limit`]
    /// validates within [`BUDGET_IN_YARDSTICKS`] (up to about 0.3
    /// yardsticks, 10 ms in a test build on an M4 Pro; testing every pair of
    /// edges takes about 16).
    #[test]
    fn slabs_at_the_point_limit_validate_quickly() {
        let budget = time_budget();
        for (name, outline, holes) in slabs_at_the_limit() {
            let points = outline.len() + holes.iter().map(Vec::len).sum::<usize>();
            assert!(
                (MAX_SLAB_POINTS - 10..=MAX_SLAB_POINTS).contains(&points),
                "{name}: {points} points"
            );
            let result = within_budget(budget, name, || validate_slab_polygon(&outline, &holes));
            assert!(result.is_ok(), "{name}: {result:?}");
        }
    }

    /// NFR-SEC-003: the sweep tests a few pairs of edges per point, whatever
    /// the shape: at most five for each slab of [`slabs_at_the_limit`],
    /// where testing every pair takes about 50 million.
    #[test]
    fn the_sweep_tests_a_few_pairs_of_edges_per_point() {
        for (name, outline, holes) in slabs_at_the_limit() {
            let rings: Vec<Vec<DVec2>> = std::iter::once(&outline)
                .chain(&holes)
                .map(|ring| validate_ring(ring).unwrap())
                .collect();
            let points: usize = rings.iter().map(Vec::len).sum();
            let rings: Vec<&[DVec2]> = rings.iter().map(Vec::as_slice).collect();
            let rings = sweep::Rings::new(&rings);
            assert!(sweep::by_sweep(&rings).is_ok(), "{name}");
            let tested = rings.tested.get();
            assert!(
                tested <= 5 * points,
                "{name}: {tested} pairs tested for {points} points"
            );
        }
    }

    /// A ring with a spike from the left whose tip, at the origin, points
    /// into a slot between x = -1 and the right side `right` (points listed
    /// downwards). Counter-clockwise, simple apart from what `right` brings
    /// close to the tip.
    fn spike_into_slot(right: &[DVec2]) -> Vec<DVec2> {
        let mut ring = vec![DVec2::new(-3.0, -3.0), DVec2::new(3.0, -3.0), DVec2::new(3.0, 3.0)];
        ring.extend_from_slice(right);
        ring.extend([
            DVec2::new(-1.0, -2.0),
            DVec2::new(-1.0, -0.5),
            DVec2::ZERO,
            DVec2::new(-1.0, 0.5),
            DVec2::new(-1.0, 3.0),
            DVec2::new(-3.0, 3.0),
        ]);
        ring
    }

    /// Runs the sweep and the test of every pair on `rings` (as
    /// [`prepare_ring`] leaves them), asserts that they agree on whether
    /// edges touch and, if none do, on how the rings nest, and returns
    /// whether edges touch.
    fn sweep_agrees(rings: &[Vec<DVec2>]) -> bool {
        let slices: Vec<&[DVec2]> = rings.iter().map(Vec::as_slice).collect();
        let rings = sweep::Rings::new(&slices);
        let (swept, every) = (sweep::by_sweep(&rings), sweep::every_pair(&rings));
        match (&swept, &every) {
            (Ok(a), Ok(b)) => assert_eq!(a, b, "nesting of {slices:?}"),
            _ => assert_eq!(swept.is_err(), every.is_err(), "touching edges in {slices:?}"),
        }
        swept.is_err()
    }

    /// EDT-018, NFR-ACC-003: an edge within the model tolerance of a point
    /// it does not end at is found whatever its direction: a steep edge that
    /// does not reach the vertical through the point, an edge ending next to
    /// the point that reaches neither the vertical nor the horizontal through
    /// it, and two long edges crossing far from every point. A little further
    /// away than the tolerance, the same rings are valid. The sweep finds
    /// them as testing every pair does, here and far from the origin.
    #[test]
    fn touching_edges_are_found_in_every_direction() {
        for away in [0.9, 1.1] {
            let d = away * MODEL_TOLERANCE;
            let touch = away < 1.0;
            // The slot's right side is a steep edge from (d, -2) to (d + tol/100, 3).
            let steep = spike_into_slot(&[DVec2::new(d + MODEL_TOLERANCE / 100.0, 3.0), DVec2::new(d, -2.0)]);
            // A second spike from the right ends d from the first one's tip, diagonally.
            let tip = DVec2::splat(d / 2.0_f64.sqrt());
            let tips = spike_into_slot(&[
                DVec2::new(1.0, 3.0),
                DVec2::new(1.0, 1.0),
                tip,
                DVec2::new(1.0, 0.5),
                DVec2::new(1.0, -2.0),
            ]);
            for ring in [steep, tips] {
                assert_eq!(validate_ring(&ring).is_err(), touch, "{away}: {ring:?}");
                assert_eq!(sweep_agrees(&[prepare_ring(&ring).unwrap()]), touch, "{away}: {ring:?}");
                let far = moved(&turned(&ring, 37.0), DVec2::new(-54_321.0, 76_543.0));
                sweep_agrees(&[prepare_ring(&far).unwrap()]);
            }
        }
        let crossing = [
            DVec2::new(0.0, 0.0),
            DVec2::new(10.0, 10.0),
            DVec2::new(10.0, 0.0),
            DVec2::new(0.0, 4.0),
        ];
        assert_eq!(
            validate_ring(&crossing),
            Err(Message::new("model-error-polygon-self-intersection"))
        );
        assert!(sweep_agrees(&[prepare_ring(&crossing).unwrap()]));
    }

    /// SLB-003: holes must not touch or lie in each other, whichever comes
    /// first, and a hole around the outline lies outside it.
    #[test]
    fn holes_must_not_touch_or_contain_each_other() {
        let outline = square(10.0);
        let left = moved(&square(2.0), DVec2::splat(1.0));
        for (away, valid) in [(0.9, false), (1.1, true)] {
            let right = moved(&square(2.0), DVec2::new(3.0 + away * MODEL_TOLERANCE, 1.0));
            let result = validate_slab_polygon(&outline, &[left.clone(), right]);
            assert_eq!(result.is_ok(), valid, "{away}: {result:?}");
            if !valid {
                assert_eq!(result.unwrap_err().key(), "model-error-holes-overlap");
            }
        }
        let big = moved(&square(6.0), DVec2::splat(1.0));
        let small = moved(&square(1.0), DVec2::splat(3.0));
        // The sweep finds that the small hole lies in the big one.
        let rings = [&outline, &big, &small].map(|ring| prepare_ring(ring).unwrap());
        let slices: Vec<&[DVec2]> = rings.iter().map(Vec::as_slice).collect();
        let nesting = sweep::by_sweep(&sweep::Rings::new(&slices));
        assert_eq!(nesting, Ok(vec![None, Some(0), Some(1)]));
        for holes in [[big.clone(), small.clone()], [small, big]] {
            let error = validate_slab_polygon(&outline, &holes).unwrap_err();
            assert_eq!(error.key(), "model-error-holes-overlap");
        }
        let error = validate_slab_polygon(&moved(&square(1.0), DVec2::splat(5.0)), &[outline]).unwrap_err();
        assert_eq!(error.key(), "model-error-hole-outside");
    }

    /// A small deterministic random generator (splitmix64) for the random
    /// rings below.
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }

        /// A number in [0, 1).
        fn unit(&mut self) -> f64 {
            (self.next() >> 11) as f64 / (1_u64 << 53) as f64
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }

        fn pick<T: Copy>(&mut self, items: &[T]) -> T {
            items[self.below(items.len())]
        }

        /// A direction at a random angle.
        fn direction(&mut self) -> DVec2 {
            DVec2::from_angle(self.unit() * TAU)
        }
    }

    /// Distances around the model tolerance, as multiples of it.
    const SPACINGS: [f64; 12] = [0.0, 0.3, 0.7, 0.9, 0.99, 0.999, 1.001, 1.01, 1.1, 1.3, 1.45, 1.6];

    /// A star of 4 to 123 points about the origin, `scale` in radius at most,
    /// valid but for the rare crossing; sometimes two of its points are
    /// swapped, which makes edges cross.
    fn star(random: &mut Random, scale: f64) -> Vec<DVec2> {
        let most = random.pick(&[8, 28, 120]);
        let n = 4 + random.below(most);
        let mut angles: Vec<f64> = (0..n).map(|_| random.unit() * TAU).collect();
        angles.sort_by(f64::total_cmp);
        let mut ring: Vec<DVec2> = angles
            .iter()
            .map(|&a| DVec2::from_angle(a) * scale * (0.2 + 0.8 * random.unit()))
            .collect();
        if random.below(4) == 0 {
            let (i, j) = (random.below(n), random.below(n));
            ring.swap(i, j);
        }
        ring
    }

    /// A [`star`] at a random scale, from 1 mm to 1 km.
    fn random_star(random: &mut Random) -> Vec<DVec2> {
        let scale = random.pick(&[0.001, 0.1, 10.0, 1000.0]);
        star(random, scale)
    }

    /// A ring with a spike whose tip lies a distance around the model
    /// tolerance from the slot's right side: a straight side leaning by a
    /// random amount (steep to shallow), or a second spike whose tip lies in
    /// a random direction from the first one's.
    fn random_spike(random: &mut Random) -> Vec<DVec2> {
        let away = random.pick(&SPACINGS) * MODEL_TOLERANCE;
        let mut ring = if random.below(2) == 0 {
            let lean = random.pick(&[0.0, MODEL_TOLERANCE / 100.0, 0.01, 0.2, 0.45]);
            let (bottom, top) = (DVec2::new(0.5 - lean, -2.0), DVec2::new(0.5 + lean, 3.0));
            let height = -1.5 + 4.0 * random.unit();
            let side = bottom.lerp(top, (height + 2.0) / 5.0);
            let into_slot = (top - bottom).perp().normalize();
            let tip = side + into_slot * away;
            let mut ring = spike_into_slot(&[top, bottom]);
            // The spike's base and tip follow the height of the tip.
            ring[6] = DVec2::new(-1.0, height - 0.5);
            ring[7] = tip;
            ring[8] = DVec2::new(-1.0, height + 0.5);
            ring
        } else {
            let mut direction = random.direction();
            direction.x = direction.x.abs();
            let tip = direction * away;
            spike_into_slot(&[
                DVec2::new(1.0, 3.0),
                DVec2::new(1.0, tip.y + 0.5 + random.unit()),
                tip,
                DVec2::new(1.0, tip.y - 0.5 - random.unit()),
                DVec2::new(1.0, -2.0),
            ])
        };
        if random.below(3) == 0 {
            ring.reverse();
        }
        ring
    }

    /// A ring of 4 to 11 points on a coarse integer grid: often crossing
    /// itself, with points on other edges, edges lying on each other and
    /// points repeated.
    fn random_grid_ring(random: &mut Random) -> Vec<DVec2> {
        let n = 4 + random.below(8);
        (0..n)
            .map(|_| DVec2::new(random.below(5) as f64, random.below(5) as f64))
            .collect()
    }

    /// `ring` turned by a random angle (often a right one) and moved, often
    /// far from the origin, where rounding is coarser.
    fn randomly_placed(random: &mut Random, ring: &[DVec2]) -> Vec<DVec2> {
        let any = random.unit() * 360.0;
        let degrees = random.pick(&[0.0, 90.0, 180.0, 30.0, 45.0, any]);
        let offset = random.pick(&[
            DVec2::ZERO,
            DVec2::new(54_321.125, -76_543.375),
            DVec2::new(-98_765.5, 87_654.25),
        ]);
        moved(&turned(ring, degrees), offset)
    }

    /// The polygon checks as they were before the sweep line
    /// (archicraft-91jj), testing every pair of edges: the reference the
    /// sweep must agree with.
    mod pairwise {
        use super::super::*;
        use super::{point_in_ring, signed_area};

        pub fn validate_ring(ring: &[DVec2]) -> Result<Vec<DVec2>, Message> {
            check_coordinates(ring)?;
            let mut ring = clean_ring(ring);
            if ring.len() < 3 {
                return Err(Message::new("model-error-polygon-points"));
            }
            let area = signed_area(&ring);
            if area.abs() < MIN_EDGE_LENGTH * MIN_EDGE_LENGTH {
                return Err(Message::new("model-error-polygon-area"));
            }
            if area < 0.0 {
                ring.reverse();
            }
            let n = ring.len();
            let min_angle = MIN_CORNER_ANGLE_DEG.to_radians();
            for i in 0..n {
                let prev = ring[(i + n - 1) % n];
                let p = ring[i];
                let next = ring[(i + 1) % n];
                let angle = (prev - p).angle_to(next - p).abs();
                if angle < min_angle {
                    return Err(Message::new("model-error-polygon-sliver").angle("min", min_angle));
                }
            }
            for i in 0..n {
                let (a, b) = (ring[i], ring[(i + 1) % n]);
                for j in (i + 1)..n {
                    if j == i + 1 || (i == 0 && j == n - 1) {
                        continue;
                    }
                    let (c, d) = (ring[j], ring[(j + 1) % n]);
                    if segments_touch(a, b, c, d) {
                        return Err(Message::new("model-error-polygon-self-intersection"));
                    }
                }
            }
            Ok(ring)
        }

        fn rings_touch(a: &[DVec2], b: &[DVec2]) -> bool {
            let (na, nb) = (a.len(), b.len());
            (0..na).any(|i| (0..nb).any(|j| segments_touch(a[i], a[(i + 1) % na], b[j], b[(j + 1) % nb])))
        }

        pub fn validate_slab_polygon(
            outline: &[DVec2],
            holes: &[Vec<DVec2>],
        ) -> Result<(Vec<DVec2>, Vec<Vec<DVec2>>), Message> {
            let outline = validate_ring(outline)?;
            let mut cleaned_holes: Vec<Vec<DVec2>> = Vec::with_capacity(holes.len());
            for hole in holes {
                let mut hole = validate_ring(hole).map_err(|e| Message::new("model-error-hole").nested("reason", e))?;
                if !point_in_ring(hole[0], &outline) || rings_touch(&hole, &outline) {
                    return Err(Message::new("model-error-hole-outside"));
                }
                if cleaned_holes.iter().any(|other| {
                    rings_touch(&hole, other) || point_in_ring(hole[0], other) || point_in_ring(other[0], &hole)
                }) {
                    return Err(Message::new("model-error-holes-overlap"));
                }
                hole.reverse();
                cleaned_holes.push(hole);
            }
            Ok((outline, cleaned_holes))
        }
    }

    /// EDT-018, NFR-SEC-003: the sweep finds touching edges exactly where
    /// testing every pair does, and rings validate as they did with every
    /// pair tested: random stars, spikes whose tips lie around the model
    /// tolerance from another edge or end point, and rings on a coarse grid
    /// that touch themselves in every way, at random angles and often far
    /// from the origin.
    #[test]
    fn rings_validate_as_with_every_pair_of_edges_tested() {
        let mut random = Random(91);
        let (mut apart, mut touching) = (0, 0);
        for case in 0..6000 {
            let ring = match case % 3 {
                0 => random_star(&mut random),
                1 => random_spike(&mut random),
                _ => random_grid_ring(&mut random),
            };
            let ring = randomly_placed(&mut random, &ring);
            assert_eq!(
                validate_ring(&ring),
                pairwise::validate_ring(&ring),
                "case {case}: {ring:?}"
            );
            if let Ok(prepared) = prepare_ring(&ring) {
                if sweep_agrees(&[prepared]) {
                    touching += 1;
                } else {
                    apart += 1;
                }
            }
        }
        // Both outcomes are common, so the comparison means something.
        assert!(apart > 1500 && touching > 1500, "{apart} apart, {touching} touching");
    }

    /// SLB-003, NFR-SEC-003: the sweep finds touching edges and nested rings
    /// as testing every pair does, and slabs validate as they did with every
    /// pair tested: an outline with up to three holes, each placed at random, next
    /// to the outline or another hole at a distance around the model
    /// tolerance, or around another hole. With one hole the message is the
    /// same; with several, a slab with two problems may name the other one.
    #[test]
    fn slabs_validate_as_with_every_pair_of_edges_tested() {
        let mut random = Random(9_100);
        let (mut valid, mut invalid, mut apart, mut touching) = (0, 0, 0, 0);
        for case in 0..3000 {
            let outline = if random.below(3) > 0 {
                square(10.0)
            } else {
                moved(&star(&mut random, 6.0), DVec2::splat(5.0))
            };
            let mut holes: Vec<Vec<DVec2>> = Vec::new();
            for _ in 0..1 + random.below(3) {
                let size = random.pick(&[0.5, 1.0, 2.0, 12.0]);
                let corner = match random.below(4) {
                    // Anywhere.
                    0 | 1 => DVec2::new(random.unit(), random.unit()) * 6.0 + 1.0,
                    // Next to an outline point.
                    2 => {
                        outline[random.below(outline.len())]
                            + random.direction() * random.pick(&SPACINGS) * MODEL_TOLERANCE
                    }
                    // Next to the last hole's right side.
                    _ => {
                        holes.last().map_or(DVec2::splat(1.0), |h: &Vec<DVec2>| h[1])
                            + DVec2::new(random.pick(&SPACINGS) * MODEL_TOLERANCE, 0.0)
                    }
                };
                holes.push(moved(&square(size), corner));
            }
            let degrees = random.pick(&[0.0, 30.0, 90.0]);
            let outline = turned(&outline, degrees);
            let holes: Vec<Vec<DVec2>> = holes.iter().map(|h| turned(h, degrees)).collect();
            let expected = pairwise::validate_slab_polygon(&outline, &holes);
            let result = validate_slab_polygon(&outline, &holes);
            if holes.len() == 1 {
                assert_eq!(result, expected, "case {case}: {outline:?} {holes:?}");
            } else {
                assert_eq!(result.is_ok(), expected.is_ok(), "case {case}: {outline:?} {holes:?}");
            }
            if expected.is_ok() {
                valid += 1;
            } else {
                invalid += 1;
            }
            let rings: Result<Vec<_>, _> = std::iter::once(&outline)
                .chain(&holes)
                .map(|r| prepare_ring(r))
                .collect();
            if let Ok(rings) = rings {
                if sweep_agrees(&rings) {
                    touching += 1;
                } else {
                    apart += 1;
                }
            }
        }
        assert!(valid > 500 && invalid > 500, "{valid} valid, {invalid} invalid");
        assert!(apart > 500 && touching > 500, "{apart} apart, {touching} touching");
    }

    mod profiles {
        use super::*;
        use crate::Arg;
        use crate::ids::MaterialId;
        use crate::profile::{ParametricShape, Profile, ProfileDimension as D, ProfileRegion, ProfileShape};
        use crate::template::default_metric_project;

        const MM: f64 = 0.001;

        /// The default shape of [`ParametricShape::ALL`] with `code`, so a
        /// reorder of `ALL` changes no test.
        fn standard(code: &str) -> ParametricShape {
            ParametricShape::ALL
                .into_iter()
                .find(|shape| shape.code() == code)
                .unwrap_or_else(|| panic!("no standard shape {code}"))
        }

        fn ipe_200() -> ParametricShape {
            ParametricShape::IShape {
                height: 200.0 * MM,
                width: 100.0 * MM,
                web: 5.6 * MM,
                flange: 8.5 * MM,
                root_radius: 12.0 * MM,
            }
        }

        /// The project and a parametric profile of `shape` made of its
        /// first material.
        fn parametric(shape: ParametricShape) -> (Project, Profile) {
            let project = default_metric_project();
            let material = project.materials[0].id;
            (project, Profile::parametric("P", shape, material))
        }

        fn check(shape: ParametricShape) -> Result<Profile, Message> {
            let (project, profile) = parametric(shape);
            validate_profile(&project, &profile)
        }

        /// `shape` with `dimension` set to `value`.
        fn with(mut shape: ParametricShape, dimension: D, value: f64) -> ParametricShape {
            *shape.dimension_mut(dimension).unwrap() = value;
            shape
        }

        /// The dimension a message names.
        fn named_dimension(message: &Message) -> &'static str {
            match message.arg("dimension") {
                Some(Arg::Nested(name)) => name.key(),
                other => panic!("{message} names no dimension: {other:?}"),
            }
        }

        /// PRF-005: every standard shape accepts typical dimensions: IPE 200
        /// (h 200, b 100, tw 5.6, tf 8.5, r 12 mm), CHS 168.3 × 8, L 100 ×
        /// 100 × 10 with r1 12 and r2 6 mm, and the defaults of each
        /// variant. A parametric profile comes back unchanged.
        #[test]
        fn parametric_shapes_accept_typical_dimensions() {
            let typical = [
                ipe_200(),
                ParametricShape::CircularHollow {
                    diameter: 168.3 * MM,
                    thickness: 8.0 * MM,
                },
                ParametricShape::LShape {
                    height: 100.0 * MM,
                    width: 100.0 * MM,
                    thickness: 10.0 * MM,
                    root_radius: 12.0 * MM,
                    toe_radius: 6.0 * MM,
                },
            ];
            for shape in typical.into_iter().chain(ParametricShape::ALL) {
                let (project, profile) = parametric(shape);
                assert_eq!(validate_profile(&project, &profile), Ok(profile), "{}", shape.code());
            }
        }

        /// PRF-005: a dimension that is zero, negative, NaN or above
        /// MAX_PROFILE_DIMENSION is rejected with a message naming it; a
        /// radius may be zero.
        #[test]
        fn out_of_range_dimensions_are_rejected_naming_the_dimension() {
            for shape in ParametricShape::ALL {
                for (dimension, _) in shape.dimensions() {
                    let mut bad = vec![-MM, f64::NAN, MAX_PROFILE_DIMENSION * 1.01, f64::INFINITY];
                    if dimension.is_radius() {
                        assert!(
                            check(with(shape, dimension, 0.0)).is_ok(),
                            "{} {:?} 0",
                            shape.code(),
                            dimension
                        );
                    } else {
                        bad.push(0.0);
                    }
                    for value in bad {
                        let error = check(with(shape, dimension, value)).unwrap_err();
                        assert_eq!(
                            error.key(),
                            "model-error-profile-dimension-range",
                            "{} {dimension:?} {value}",
                            shape.code()
                        );
                        assert_eq!(named_dimension(&error), dimension.label_key());
                    }
                }
            }
        }

        /// PRF-005, EDT-019: a circle needs a diameter of at least
        /// MIN_CIRCLE_DIAMETER, √2 times MIN_PROFILE_DIMENSION, for a
        /// section: its quarter chord is then MIN_EDGE_LENGTH. A smaller
        /// diameter, MIN_PROFILE_DIMENSION included, is rejected naming the
        /// diameter and that minimum; the bore of a circular hollow section
        /// is a gap and keeps MIN_PROFILE_DIMENSION.
        #[test]
        fn circles_too_small_for_a_section_are_rejected_naming_the_diameter() {
            let circle = |diameter| ParametricShape::Circle { diameter };
            let r = MIN_CIRCLE_DIAMETER / 2.0;
            assert!(DVec2::new(r, 0.0).distance(DVec2::new(0.0, r)) >= MIN_EDGE_LENGTH);
            assert!(check(circle(MIN_CIRCLE_DIAMETER)).is_ok());
            for diameter in [
                MIN_CIRCLE_DIAMETER.next_down(),
                1.4 * MIN_PROFILE_DIMENSION,
                MIN_PROFILE_DIMENSION,
            ] {
                let error = check(circle(diameter)).unwrap_err();
                assert_eq!(error.key(), "model-error-profile-dimension-range", "{diameter}");
                assert_eq!(named_dimension(&error), D::Diameter.label_key());
                assert_eq!(error.arg("min"), Some(&Arg::Length(MIN_CIRCLE_DIAMETER)));
            }
        }

        /// The key and the named dimension of the error for `shape`.
        fn limit_error(shape: ParametricShape) -> (&'static str, &'static str) {
            let error = check(shape).unwrap_err();
            (error.key(), named_dimension(&error))
        }

        /// PRF-005: dimensions that do not fit together are rejected naming
        /// the dimension: two flanges as deep as the height, a hollow
        /// section's wall of half its smaller side, a web as wide as the
        /// flange, and a root radius that does not fit between the web and
        /// the flange tip.
        #[test]
        fn inconsistent_dimensions_are_rejected_naming_the_dimension() {
            let limit = "model-error-profile-dimension-limit";
            let radius = "model-error-profile-radius-limit";
            // 2 × flange >= height, also for the channel and the Z.
            for shape in [standard("i"), standard("u"), standard("z")] {
                let half_height = shape.size().y / 2.0;
                assert_eq!(
                    limit_error(with(shape, D::Flange, half_height)),
                    (limit, D::Flange.label_key()),
                    "{}",
                    shape.code()
                );
                let width = shape.size().x;
                assert_eq!(limit_error(with(shape, D::Web, width)), (limit, D::Web.label_key()));
            }
            // A T's flange as deep as the whole height.
            let t = standard("t");
            assert_eq!(
                limit_error(with(t, D::Flange, t.size().y)),
                (limit, D::Flange.label_key())
            );
            // RHS 200 × 100: the wall must be thinner than 50 mm.
            let rhs = standard("rectangular_hollow");
            assert!(check(with(with(rhs, D::OuterRadius, 0.0), D::Thickness, 49.0 * MM)).is_ok());
            assert_eq!(
                limit_error(with(with(rhs, D::OuterRadius, 0.0), D::Thickness, 50.0 * MM)),
                (limit, D::Thickness.label_key())
            );
            assert_eq!(
                limit_error(with(rhs, D::OuterRadius, 51.0 * MM)),
                (radius, D::OuterRadius.label_key())
            );
            // CHS 168.3: the wall must be thinner than half the diameter.
            let chs = standard("circular_hollow");
            assert_eq!(
                limit_error(with(chs, D::Thickness, 168.3 * MM / 2.0)),
                (limit, D::Thickness.label_key())
            );
            // IPE 200: the root radius fits in (100 - 5.6) / 2 = 47.2 mm.
            assert!(check(with(ipe_200(), D::RootRadius, 47.2 * MM)).is_ok());
            let error = check(with(ipe_200(), D::RootRadius, 47.3 * MM)).unwrap_err();
            assert_eq!(error.key(), radius);
            assert_eq!(named_dimension(&error), D::RootRadius.label_key());
            assert_eq!(error.arg("max"), Some(&Arg::Length((100.0 * MM - 5.6 * MM) / 2.0)));
            // The angle's legs: thickness below the shorter leg, the root
            // radius in the leg beyond the other leg, the toe radius at most
            // the thickness.
            let l = standard("l");
            assert_eq!(
                limit_error(with(l, D::Thickness, 100.0 * MM)),
                (limit, D::Thickness.label_key())
            );
            assert_eq!(
                limit_error(with(l, D::RootRadius, 91.0 * MM)),
                (radius, D::RootRadius.label_key())
            );
            assert_eq!(
                limit_error(with(l, D::ToeRadius, 11.0 * MM)),
                (radius, D::ToeRadius.label_key())
            );
            // L 100 × 100 × 10: r1 + r2 must fit on the 90 mm inner face, so
            // r1 85 mm leaves room for an r2 of 5 mm, not 10 mm.
            let tight = with(l, D::RootRadius, 85.0 * MM);
            assert!(check(with(tight, D::ToeRadius, 5.0 * MM)).is_ok());
            let error = check(with(tight, D::ToeRadius, 10.0 * MM)).unwrap_err();
            assert_eq!(error.key(), radius);
            assert_eq!(named_dimension(&error), D::ToeRadius.label_key());
        }

        /// PRF-005: every gap a plate leaves is at least
        /// MIN_PROFILE_DIMENSION: the bore of a CHS (D/2 - t), the inner box
        /// of an RHS (min(b, h)/2 - t), the web height of I/H, U/C and Z
        /// (h - 2 tf) and of a T (h - tf), the flange outstands
        /// ((b - tw)/2, for a U/C b - tw) and an angle's inner leg face
        /// (leg - t). A plate leaving 1.001 times the minimum is accepted,
        /// one leaving 0.999 times it is rejected naming the plate, its
        /// limit and the gap. The limit to the last bit is checked by
        /// `every_accepted_limit_has_a_section` in archicraft-geometry.
        #[test]
        fn plates_leave_gaps_of_at_least_the_minimum_dimension() {
            let min = MIN_PROFILE_DIMENSION;
            let sharp = |mut shape: ParametricShape| {
                for radius in [D::OuterRadius, D::RootRadius, D::ToeRadius] {
                    if let Some(value) = shape.dimension_mut(radius) {
                        *value = 0.0;
                    }
                }
                shape
            };
            let size = |code: &str| standard(code).size();
            let leg = size("l").min_element();
            // (shape, plate, its largest value, the value per unit of gap lost)
            let cases = [
                (
                    "circular_hollow",
                    D::Thickness,
                    size("circular_hollow").x / 2.0 - min,
                    1.0,
                ),
                (
                    "rectangular_hollow",
                    D::Thickness,
                    size("rectangular_hollow").min_element() / 2.0 - min,
                    1.0,
                ),
                ("i", D::Flange, (size("i").y - min) / 2.0, 0.5),
                ("i", D::Web, size("i").x - 2.0 * min, 1.0),
                ("u", D::Flange, (size("u").y - min) / 2.0, 0.5),
                ("u", D::Web, size("u").x - min, 1.0),
                ("z", D::Flange, (size("z").y - min) / 2.0, 0.5),
                ("z", D::Web, size("z").x - 2.0 * min, 1.0),
                ("t", D::Flange, size("t").y - min, 1.0),
                ("t", D::Web, size("t").x - 2.0 * min, 1.0),
                ("l", D::Thickness, leg - min, 1.0),
            ];
            for (code, plate, largest, per_gap) in cases {
                let shape = sharp(standard(code));
                let what = format!("{code} {plate:?}");
                // The plate leaving a gap of `gap`.
                let leaving = |gap: f64| with(shape, plate, largest + per_gap * (min - gap));
                assert_eq!(check_parametric_shape(&leaving(1.001 * min)), Ok(()), "{what}");
                let thick = leaving(0.999 * min);
                assert_eq!(
                    check_parametric_shape(&thick),
                    Err(Message::new("model-error-profile-dimension-limit")
                        .nested("dimension", Message::new(plate.label_key()))
                        .length("max", largest)
                        .length("gap", min)),
                    "{what}"
                );
            }
        }

        /// PRF-004: a profile needs a name, its materials must exist and
        /// its origin must lie within MAX_PROFILE_DIMENSION of zero, as a
        /// distance: (8 m, 8 m) lies farther, 11.3 m.
        #[test]
        fn names_materials_and_origins_are_checked() {
            let (project, profile) = parametric(ipe_200());
            let blank = Profile {
                name: "  ".into(),
                ..profile.clone()
            };
            assert_eq!(
                validate_profile(&project, &blank).unwrap_err().key(),
                "model-error-profile-name"
            );
            let missing = Profile {
                shape: ProfileShape::Parametric {
                    shape: ipe_200(),
                    material: MaterialId::new(),
                },
                ..profile.clone()
            };
            assert_eq!(
                validate_profile(&project, &missing).unwrap_err().key(),
                "model-error-profile-material-missing"
            );
            let offset = Profile {
                origin: DVec2::new(0.05, -0.1),
                ..profile.clone()
            };
            assert!(validate_profile(&project, &offset).is_ok());
            let edge = Profile {
                origin: DVec2::new(0.0, -MAX_PROFILE_DIMENSION),
                ..profile.clone()
            };
            assert!(validate_profile(&project, &edge).is_ok());
            for origin in [
                DVec2::new(MAX_PROFILE_DIMENSION * 1.01, 0.0),
                DVec2::splat(0.8 * MAX_PROFILE_DIMENSION),
                DVec2::new(0.0, f64::NAN),
            ] {
                let far = Profile {
                    origin,
                    ..profile.clone()
                };
                assert_eq!(
                    validate_profile(&project, &far).unwrap_err().key(),
                    "model-error-profile-origin"
                );
            }
        }

        fn rect(min: DVec2, size: DVec2) -> Vec<DVec2> {
            vec![
                min,
                min + DVec2::new(size.x, 0.0),
                min + size,
                min + DVec2::new(0.0, size.y),
            ]
        }

        /// The outer ring and the holes of a custom region.
        type Region = (Vec<DVec2>, Vec<Vec<DVec2>>);

        /// The project and a custom profile of `regions` (outer ring and
        /// holes), each of the project's first material.
        fn custom(regions: Vec<Region>) -> (Project, Profile) {
            let project = default_metric_project();
            let material = project.materials[0].id;
            let regions = regions
                .into_iter()
                .map(|(outer, holes)| ProfileRegion { outer, holes, material })
                .collect();
            (project, Profile::custom("Custom", regions))
        }

        fn check_custom(regions: Vec<Region>) -> Result<Profile, Message> {
            let (project, profile) = custom(regions);
            validate_profile(&project, &profile)
        }

        /// The nested reason of a region error, after checking its number.
        fn region_reason(error: &Message, number: usize) -> &'static str {
            assert_eq!(error.key(), "model-error-profile-region");
            assert_eq!(error.arg("number"), Some(&Arg::Count(number as u64)));
            match error.arg("reason") {
                Some(Arg::Nested(reason)) => reason.key(),
                other => panic!("no reason: {other:?}"),
            }
        }

        /// PRF-004: a custom profile without regions, with a
        /// self-intersecting ring, with a hole outside its region or with
        /// two overlapping regions is rejected.
        #[test]
        fn invalid_custom_profiles_are_rejected() {
            assert_eq!(
                check_custom(Vec::new()).unwrap_err().key(),
                "model-error-profile-no-regions"
            );
            let block = rect(DVec2::ZERO, DVec2::splat(0.2));
            // A figure eight with lobes of different sizes.
            let bow_tie = vec![
                DVec2::new(0.0, 0.0),
                DVec2::new(0.2, 0.2),
                DVec2::new(0.2, 0.0),
                DVec2::new(0.0, 0.1),
            ];
            let error = check_custom(vec![(block.clone(), Vec::new()), (bow_tie, Vec::new())]).unwrap_err();
            assert_eq!(region_reason(&error, 2), "model-error-polygon-self-intersection");
            let outside = rect(DVec2::splat(0.3), DVec2::splat(0.05));
            let error = check_custom(vec![(block.clone(), vec![outside])]).unwrap_err();
            assert_eq!(region_reason(&error, 1), "model-error-hole-outside");
            let overlapping = rect(DVec2::splat(0.1), DVec2::splat(0.2));
            let error = check_custom(vec![(block.clone(), Vec::new()), (overlapping, Vec::new())]).unwrap_err();
            assert_eq!(error.key(), "model-error-profile-regions-overlap");
            assert_eq!(error.arg("first"), Some(&Arg::Count(1)));
            assert_eq!(error.arg("second"), Some(&Arg::Count(2)));
            // The same region twice, and one inside another, overlap too.
            let error = check_custom(vec![(block.clone(), Vec::new()), (block.clone(), Vec::new())]).unwrap_err();
            assert_eq!(error.key(), "model-error-profile-regions-overlap");
            let inner = rect(DVec2::splat(0.05), DVec2::splat(0.1));
            let error = check_custom(vec![(block, Vec::new()), (inner, Vec::new())]).unwrap_err();
            assert_eq!(error.key(), "model-error-profile-regions-overlap");
            // Two plates 10 m long and 1 mm thick crossing at right angles
            // share 1 mm², far less than the strip along either outline,
            // but their edges cross deeply.
            let across = rect(DVec2::new(0.0, 4.9995), DVec2::new(10.0, 0.001));
            let upright = rect(DVec2::new(4.9995, 0.0), DVec2::new(0.001, 10.0));
            let error = check_custom(vec![(across, Vec::new()), (upright, Vec::new())]).unwrap_err();
            assert_eq!(error.key(), "model-error-profile-regions-overlap");
        }

        /// PRF-004: regions may touch: two sharing an edge, one sharing
        /// part of an edge or a corner, and a core filling another's hole
        /// are accepted.
        #[test]
        fn touching_regions_are_accepted() {
            let block = rect(DVec2::ZERO, DVec2::splat(0.2));
            let beside = rect(DVec2::new(0.2, 0.0), DVec2::splat(0.2));
            let partly = rect(DVec2::new(0.2, 0.1), DVec2::new(0.1, 0.3));
            let corner = rect(DVec2::splat(0.2), DVec2::splat(0.1));
            let regions = vec![(block.clone(), Vec::new()), (beside, Vec::new()), (corner, Vec::new())];
            assert!(check_custom(regions).is_ok());
            assert!(check_custom(vec![(block.clone(), Vec::new()), (partly, Vec::new())]).is_ok());
            // A tube with a core of another material in its hole.
            let hole = rect(DVec2::splat(0.05), DVec2::splat(0.1));
            assert!(check_custom(vec![(block, vec![hole.clone()]), (hole, Vec::new())]).is_ok());
        }

        /// PRF-004: valid custom regions come back with their outer rings
        /// counter-clockwise and their holes clockwise, whatever the input.
        #[test]
        fn custom_rings_are_normalised() {
            let mut outer = rect(DVec2::ZERO, DVec2::splat(0.2));
            outer.reverse();
            let hole = rect(DVec2::splat(0.05), DVec2::splat(0.1));
            let second = rect(DVec2::new(0.2, 0.0), DVec2::splat(0.2));
            let profile = check_custom(vec![(outer, vec![hole]), (second, Vec::new())]).unwrap();
            let ProfileShape::Custom { regions } = &profile.shape else {
                panic!("custom");
            };
            for region in regions {
                assert!(signed_area(&region.outer) > 0.0);
                for hole in &region.holes {
                    assert!(signed_area(hole) < 0.0);
                }
            }
            assert_eq!(regions[0].holes.len(), 1);
        }

        /// PRF-004: a custom profile has at most MAX_SLAB_POINTS points in
        /// all its regions.
        #[test]
        fn custom_profiles_are_limited_in_points() {
            let comb = comb((MAX_SLAB_POINTS - 3) / 4);
            let far = moved(&square(1.0), DVec2::new(0.0, -10.0));
            let error = check_custom(vec![(comb, Vec::new()), (far, Vec::new())]).unwrap_err();
            assert_eq!(
                error,
                Message::new("model-error-profile-points").count("max", MAX_SLAB_POINTS)
            );
        }

        /// PRF-004: a custom profile has at most MAX_PROFILE_REGIONS
        /// regions.
        #[test]
        fn custom_profiles_are_limited_in_regions() {
            let squares = |n: usize| {
                (0..n)
                    .map(|i| (rect(DVec2::new(0.2 * i as f64, 0.0), DVec2::splat(0.1)), Vec::new()))
                    .collect::<Vec<_>>()
            };
            assert!(check_custom(squares(MAX_PROFILE_REGIONS)).is_ok());
            assert_eq!(
                check_custom(squares(MAX_PROFILE_REGIONS + 1)).unwrap_err(),
                Message::new("model-error-profile-regions").count("max", MAX_PROFILE_REGIONS)
            );
        }

        /// PRF-004, NFR-SEC-003: the outlines of a custom profile's regions
        /// cross less than the tolerance deep in at most
        /// MAX_PROFILE_CROSSINGS places. Copies of a zigzag region, each
        /// moved by less than the tolerance, cross 310 times per pair: 25 of
        /// them, 93,000 crossings, are found to overlap, and 26, 100,750,
        /// are rejected for their crossings.
        #[test]
        fn custom_profiles_are_limited_in_crossings() {
            let copies = |n: usize| {
                (0..n)
                    .map(|k| {
                        let by = DVec2::new(0.25e-6, 0.125e-6) * k as f64;
                        let ring: Vec<DVec2> = under(&zigzag(310, 9.9, 0.2)).into_iter().map(|p| p + by).collect();
                        (ring, Vec::new())
                    })
                    .collect::<Vec<_>>()
            };
            let error = check_custom(copies(25)).unwrap_err();
            assert_eq!(error.key(), "model-error-profile-regions-overlap");
            assert_eq!(
                check_custom(copies(26)).unwrap_err(),
                Message::new("model-error-profile-crossings").count("max", MAX_PROFILE_CROSSINGS)
            );
        }

        /// PRF-004: custom regions together are at most
        /// MAX_PROFILE_DIMENSION wide and tall: one region 10 m wide is
        /// accepted, one wider, one taller and two small ones farther apart
        /// are rejected naming the limit.
        #[test]
        fn custom_profiles_are_limited_in_size() {
            let far = DVec2::splat(-5.0);
            let wide = rect(far, DVec2::new(MAX_PROFILE_DIMENSION, 0.1));
            assert!(check_custom(vec![(wide, Vec::new())]).is_ok());
            let too_large = Message::new("model-error-profile-size").length("max", MAX_PROFILE_DIMENSION);
            for size in [DVec2::new(10.01, 0.1), DVec2::new(0.1, 10.01)] {
                let error = check_custom(vec![(rect(far, size), Vec::new())]).unwrap_err();
                assert_eq!(error, too_large, "{size}");
            }
            let small = DVec2::splat(0.1);
            let apart = vec![
                (rect(DVec2::ZERO, small), Vec::new()),
                (rect(DVec2::new(0.0, 9.95), small), Vec::new()),
            ];
            assert_eq!(check_custom(apart).unwrap_err(), too_large);
        }

        /// PRF-004: the regions of a custom profile lie within
        /// MAX_PROFILE_DIMENSION of the profile's zero along each axis, so
        /// a column body stays near its insertion point: regions reaching
        /// exactly to ±10 m are accepted, a small one beyond on any side, or
        /// far away, is rejected naming the limit.
        #[test]
        fn custom_profiles_are_limited_in_position() {
            let small = DVec2::splat(0.1);
            for min in [
                DVec2::splat(-MAX_PROFILE_DIMENSION),
                DVec2::splat(MAX_PROFILE_DIMENSION) - small,
            ] {
                assert!(check_custom(vec![(rect(min, small), Vec::new())]).is_ok(), "{min}");
            }
            let outside = Message::new("model-error-profile-position").length("max", MAX_PROFILE_DIMENSION);
            for min in [
                DVec2::new(9.95, 0.0),
                DVec2::new(0.0, 9.95),
                DVec2::new(-10.05, 0.0),
                DVec2::new(0.0, -10.05),
                DVec2::splat(1000.0),
                DVec2::new(-54_321.0, 76_543.0),
            ] {
                let error = check_custom(vec![(rect(min, small), Vec::new())]).unwrap_err();
                assert_eq!(error, outside, "{min}");
            }
        }

        /// `n` points on the arc of `radius` about zero from angle `from`
        /// to `to`, both included.
        fn arc(radius: f64, from: f64, to: f64, n: usize) -> Vec<DVec2> {
            (0..n)
                .map(|i| DVec2::from_angle(from + (to - from) * i as f64 / (n - 1) as f64) * radius)
                .collect()
        }

        /// A full circle of `n` points.
        fn circle(radius: f64, n: usize) -> Vec<DVec2> {
            let mut ring = arc(radius, 0.0, TAU, n + 1);
            ring.pop();
            ring
        }

        /// A comb of `teeth` teeth `width` wide every `pitch`, `length`
        /// long, on a base 5 mm deep: `4 * teeth + 3` points.
        fn fine_comb(teeth: usize, pitch: f64, width: f64, length: f64) -> Vec<DVec2> {
            let mut ring = Vec::new();
            for i in 0..teeth {
                let x = pitch * i as f64;
                ring.extend([
                    DVec2::new(x, 0.0),
                    DVec2::new(x, length),
                    DVec2::new(x + width, length),
                    DVec2::new(x + width, 0.0),
                ]);
            }
            let end = pitch * teeth as f64;
            ring.extend([DVec2::new(end, 0.0), DVec2::new(end, -0.005), DVec2::new(0.0, -0.005)]);
            ring
        }

        /// A comb of `teeth` teeth `width` wide every `pitch`, hanging from
        /// a base 5 mm deep at the top, 9.9 m high, down to height `tip`,
        /// each leaning `lean` to the right: `4 * teeth + 2` points.
        fn slanted_comb(teeth: usize, pitch: f64, width: f64, tip: f64, lean: f64) -> Vec<DVec2> {
            let top = 9.895;
            let mut ring = vec![DVec2::new(pitch * teeth as f64, 9.9), DVec2::new(0.0, 9.9)];
            for i in 0..teeth {
                let x = pitch * i as f64;
                ring.extend([
                    DVec2::new(x, top),
                    DVec2::new(x + lean, tip),
                    DVec2::new(x + lean + width, tip),
                    DVec2::new(x + width, top),
                ]);
            }
            ring
        }

        /// `n` points from x 0 to `length`, alternately at heights 0.5 -
        /// `amplitude` and 0.5 + `amplitude`, the first one low.
        fn zigzag(n: usize, length: f64, amplitude: f64) -> Vec<DVec2> {
            (0..n)
                .map(|i| {
                    let up = if i % 2 == 0 { -amplitude } else { amplitude };
                    DVec2::new(length * i as f64 / (n - 1) as f64, 0.5 + up)
                })
                .collect()
        }

        /// The region below or above a zigzag from x 0 to 9.9 m.
        fn under(zigzag: &[DVec2]) -> Vec<DVec2> {
            let mut ring = vec![DVec2::new(0.0, 0.0), DVec2::new(9.9, 0.0)];
            ring.extend(zigzag.iter().rev());
            ring
        }

        fn over(zigzag: &[DVec2]) -> Vec<DVec2> {
            let mut ring = zigzag.to_vec();
            ring.extend([DVec2::new(9.9, 1.0), DVec2::new(0.0, 1.0)]);
            ring
        }

        /// A named custom profile and the error it gives, if any: the
        /// numbers of the first two of its regions that overlap, or none for
        /// too many crossings.
        type Layout = (&'static str, Vec<Region>, Option<Option<(u64, u64)>>);

        /// Custom profiles of about MAX_SLAB_POINTS points at the worst for
        /// the overlap check, with the regions each finds overlapping, if any.
        ///
        /// MAX_PROFILE_REGIONS regions whose boxes all overlap, so every
        /// pair is checked: a fan of wedges about one point, each with an
        /// arc of points; a tube of thousands of points around a fan of
        /// triangles in its hole, each checked against the tube; the same
        /// with the last triangle overlapping its neighbour, which is
        /// rejected at the last pair; rings in rings, each against all; and
        /// 32 copies of one region, each moved by less than the tolerance,
        /// whose 496 pairs all stay open: moved or bent so that they cross
        /// 154,000 or 306,000 times, rejected once MAX_PROFILE_CROSSINGS
        /// crossings are found, and moved on 200 of their points only, 99,000
        /// crossings, found to overlap after the sweep met every point.
        /// A comb of thousands of leaning teeth, edges that all cross the
        /// sweep line at once, with 31 small triangles in its box below its
        /// teeth or 31 slivers in its gaps, whose boxes span most of the
        /// comb: each pair costs no sweep of its own.
        ///
        /// Two regions of 5,000 points whose outlines cross millions of
        /// times: a comb of 1,249 teeth and the same comb turned by 90°,
        /// also with the first comb 5 µm lower or higher, so that each
        /// tooth first crosses the turned comb's first tooth less than the
        /// tolerance deep, and two zigzags of opposite phase. Their
        /// intersections have millions of points; the sweep for crossings
        /// finds a deep one instead. Two regions on either side of one
        /// zigzag of 5,000 points only touch, and so do a comb of 2,498
        /// teeth leaning by 6 m whose tips reach 5 µm into a block, 4,996
        /// shallow crossings, and two combs of such teeth whose teeth lie
        /// between each other's, all overlapping in x.
        fn profiles_at_the_limit() -> Vec<Layout> {
            // The first two regions that overlap, if any, by number.
            let (overlap, crossings) = (Some(Some((1, 2))), Some(None));
            let last = Some(Some((MAX_PROFILE_REGIONS as u64 - 1, MAX_PROFILE_REGIONS as u64)));
            let n = MAX_PROFILE_REGIONS;
            let step = TAU / n as f64;
            let fan = (0..n)
                .map(|k| {
                    let from = step * k as f64;
                    let mut wedge = vec![DVec2::ZERO];
                    wedge.extend(arc(4.0, from, from + 0.9 * step, MAX_SLAB_POINTS / n - 1));
                    (wedge, Vec::new())
                })
                .collect();
            let triangles = n - 1;
            let tube_points = (MAX_SLAB_POINTS - 3 * triangles) / 2;
            let step = TAU / triangles as f64;
            let triangle = |from: f64, angle: f64| {
                vec![
                    DVec2::ZERO,
                    DVec2::from_angle(from) * 2.0,
                    DVec2::from_angle(from + angle) * 2.0,
                ]
            };
            let tube = (circle(3.5, tube_points), vec![circle(3.0, tube_points)]);
            let tube_fan: Vec<_> = std::iter::once(tube)
                .chain((0..triangles).map(|k| (triangle(step * k as f64, 0.5 * step), Vec::new())))
                .collect();
            // From the middle of the previous triangle's gap back into it.
            let mut overlapping = tube_fan.clone();
            overlapping[n - 1].0 = triangle(step * (triangles as f64 - 1.75), 1.25 * step);
            let comb = fine_comb(1249, 0.0079, 0.004, 9.9);
            let turned: Vec<DVec2> = comb.iter().map(|p| DVec2::new(p.y, p.x)).collect();
            let moved = |ring: &[DVec2], by: DVec2| ring.iter().map(|&p| p + by).collect::<Vec<_>>();
            let lower = moved(&comb, DVec2::new(0.0, -5e-6));
            let higher = moved(&comb, DVec2::new(0.0, 5e-6));
            let leaning = slanted_comb(2498, 0.0015, 0.0005, 0.5 - 5e-6, 6.0);
            let block = rect(DVec2::ZERO, DVec2::new(9.8, 0.5));
            let (pitch, width, lean) = (0.003, 0.0005, 5.5);
            let first = slanted_comb(1248, pitch, width, 0.5, lean);
            // Turned by 180° about half of `centre`, which puts the second
            // comb's base below the first's tips and each of its teeth in
            // the middle of a gap.
            let centre = DVec2::new(lean * 9.89 / 9.395 + pitch / 2.0 + width + 1150.0 * pitch, 9.9);
            let second: Vec<DVec2> = first.iter().map(|&p| centre - p).collect();
            let low = zigzag(4998, 9.9, 0.2);
            let high: Vec<DVec2> = low.iter().map(|p| DVec2::new(p.x, 1.0 - p.y)).collect();
            vec![
                ("fan", fan, None),
                ("tube around a fan", tube_fan, None),
                ("tube around an overlapping fan", overlapping, last),
                (
                    "crossed combs",
                    vec![(comb, Vec::new()), (turned.clone(), Vec::new())],
                    overlap,
                ),
                (
                    "crossed combs, the first 5 µm lower",
                    vec![(lower, Vec::new()), (turned.clone(), Vec::new())],
                    overlap,
                ),
                (
                    "crossed combs, the first 5 µm higher",
                    vec![(higher, Vec::new()), (turned, Vec::new())],
                    overlap,
                ),
                (
                    "a leaning comb touching a block",
                    vec![(leaning, Vec::new()), (block, Vec::new())],
                    None,
                ),
                (
                    "a leaning comb around triangles",
                    std::iter::once((slanted_comb(2476, 0.0015, 0.0005, 0.5, 6.0), Vec::new()))
                        .chain((0..31).map(|k| {
                            let at = DVec2::new(0.1 + 0.035 * k as f64, 0.6);
                            (
                                vec![at, at + DVec2::new(0.03, 0.0), at + DVec2::new(0.0, 1.1)],
                                Vec::new(),
                            )
                        }))
                        .collect(),
                    None,
                ),
                (
                    "a leaning comb around slivers in its gaps",
                    std::iter::once((slanted_comb(2468, 0.0015, 0.0005, 0.5, 6.0), Vec::new()))
                        .chain((0..31).map(|k| {
                            // The middle of the gap after tooth 40 k, at
                            // height y.
                            let gap = |y: f64| 0.0015 * (40 * k) as f64 + 0.001 + 6.0 * (9.895 - y) / 9.395;
                            let half = DVec2::new(0.0002, 0.0);
                            let (top, bottom) = (DVec2::new(gap(9.8), 9.8), DVec2::new(gap(0.6), 0.6));
                            (vec![bottom - half, bottom + half, top + half, top - half], Vec::new())
                        }))
                        .collect(),
                    None,
                ),
                (
                    "rings in rings",
                    (0..n)
                        .map(|k| {
                            let r = 0.5 + 0.14 * k as f64;
                            let points = MAX_SLAB_POINTS / n / 2;
                            (circle(r + 0.1, points), vec![circle(r, points)])
                        })
                        .collect(),
                    None,
                ),
                (
                    "leaning combs between each other",
                    vec![(first, Vec::new()), (second, Vec::new())],
                    None,
                ),
                (
                    "crossing zigzags",
                    vec![(under(&low), Vec::new()), (over(&high), Vec::new())],
                    overlap,
                ),
                (
                    "copies of a region moved by less than the tolerance",
                    (0..n)
                        .map(|k| {
                            let by = DVec2::new(0.25e-6, 0.125e-6) * k as f64;
                            (
                                under(&zigzag(310, 9.9, 0.2)).into_iter().map(|p| p + by).collect(),
                                Vec::new(),
                            )
                        })
                        .collect(),
                    crossings,
                ),
                (
                    "copies of a region bent by less than the tolerance",
                    (0..n)
                        .map(|k| {
                            let bend = |(i, p): (usize, DVec2)| {
                                let by = DVec2::new(0.2e-6, 0.5e-6) * k as f64;
                                if i % 2 == 0 { p - by } else { p + by }
                            };
                            let ring = zigzag(310, 9.9, 0.2)
                                .into_iter()
                                .enumerate()
                                .map(bend)
                                .collect::<Vec<_>>();
                            (under(&ring), Vec::new())
                        })
                        .collect(),
                    crossings,
                ),
                (
                    "copies of a region crossing just within the limit",
                    (0..n)
                        .map(|k| {
                            let by = DVec2::new(0.25e-6, 0.125e-6) * k as f64;
                            let ring = zigzag(310, 9.9, 0.2).into_iter().enumerate();
                            let ring: Vec<DVec2> = ring.map(|(i, p)| if i < 200 { p + by } else { p }).collect();
                            (under(&ring), Vec::new())
                        })
                        .collect(),
                    overlap,
                ),
                (
                    "regions sharing a zigzag",
                    vec![(under(&low), Vec::new()), (over(&low), Vec::new())],
                    None,
                ),
            ]
        }

        /// NFR-SEC-003, PRF-004: the sweep for overlapping regions tests a
        /// few pairs of edges for each point and region whose x-range it
        /// lies in, and for each crossing it finds, whatever the layout: at
        /// most 4 per point and region and 9 per crossing for each profile
        /// of [`profiles_at_the_limit`] (up to 2.9 per point and region for
        /// rings in rings), where testing every pair of edges takes up to
        /// 50 million. So a regression shows without timing.
        #[test]
        fn the_region_sweep_tests_a_few_pairs_of_edges_per_point_and_crossing() {
            for (name, regions, _) in profiles_at_the_limit() {
                let points: usize = regions
                    .iter()
                    .map(|(outer, holes)| outer.len() + holes.iter().map(Vec::len).sum::<usize>())
                    .sum();
                let material = default_metric_project().materials[0].id;
                let regions: Vec<ProfileRegion> = regions
                    .iter()
                    .map(|(outer, holes)| {
                        let (outer, holes) = validate_slab_polygon(outer, holes).unwrap();
                        ProfileRegion { outer, holes, material }
                    })
                    .collect();
                let (min, _) = point_bounds(regions.iter().flat_map(|r| r.outer.iter().copied())).unwrap();
                let grids = grid_regions(&regions, min);
                let (tested, crossings) = overlap::sweep_work(&grids, MAX_PROFILE_CROSSINGS);
                let bound = 4 * regions.len() * points + 9 * crossings;
                assert!(
                    tested <= bound,
                    "{name}: {tested} pairs tested for {points} points in {} regions and {crossings} crossings",
                    regions.len()
                );
            }
        }

        /// NFR-SEC-003, PRF-004: the region checks grow with the regions
        /// times the points and with the crossings of their outlines up to
        /// [`MAX_PROFILE_CROSSINGS`], so
        /// each profile of [`profiles_at_the_limit`] validates, or is
        /// rejected, within the time budget of
        /// `slabs_at_the_point_limit_validate_quickly`,
        /// [`BUDGET_IN_YARDSTICKS`] (up to about 1.7 yardsticks, 50 ms in a
        /// test build on an M4 Pro). A fan of 2,500
        /// wedges, whose 3 million pairs took about 2 s to intersect, is
        /// rejected for its number of regions before any is checked.
        #[test]
        fn custom_profiles_at_the_limit_validate_quickly() {
            let budget = time_budget();
            let wedges = 2500;
            let step = TAU / wedges as f64;
            let slivers = (0..wedges)
                .map(|k| (arc(1.0, step * k as f64, step * (k as f64 + 0.9), 2), Vec::new()))
                .map(|(mut wedge, holes): (Vec<DVec2>, _)| {
                    wedge.insert(0, DVec2::ZERO);
                    (wedge, holes)
                })
                .collect();
            let (project, profile) = custom(slivers);
            let result = within_budget(budget, "slivers", || validate_profile(&project, &profile));
            assert_eq!(result.unwrap_err().key(), "model-error-profile-regions");
            for (name, regions, expected) in profiles_at_the_limit() {
                let points: usize = regions
                    .iter()
                    .map(|(outer, holes)| outer.len() + holes.iter().map(Vec::len).sum::<usize>())
                    .sum();
                assert!(
                    (MAX_SLAB_POINTS - 40..=MAX_SLAB_POINTS).contains(&points),
                    "{name}: {points} points"
                );
                let (project, profile) = custom(regions);
                let result = within_budget(budget, name, || validate_profile(&project, &profile));
                match expected {
                    Some(Some((first, second))) => {
                        let error = result.unwrap_err();
                        assert_eq!(error.key(), "model-error-profile-regions-overlap", "{name}");
                        assert_eq!(error.arg("first"), Some(&Arg::Count(first)), "{name}");
                        assert_eq!(error.arg("second"), Some(&Arg::Count(second)), "{name}");
                    }
                    Some(None) => assert_eq!(
                        result.unwrap_err(),
                        Message::new("model-error-profile-crossings").count("max", MAX_PROFILE_CROSSINGS),
                        "{name}"
                    ),
                    None => assert!(result.is_ok(), "{name}: {result:?}"),
                }
            }
        }
    }
}
