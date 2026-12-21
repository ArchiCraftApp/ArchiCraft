//! Union and difference of an outline with a drawn polygon, and holes
//! added or deleted (EDT-015, SLB-003, SLB-008), written once against
//! [`Outline`] like the node and edge operations (NFR-USE-002).
//!
//! The polygon operations run on geo's [`BooleanOps`] (i_overlay), whose
//! output is then brought back to the outline's terms:
//!
//! - each result node within [`MODEL_TOLERANCE`] of a node of the outline
//!   or the polygon takes that node's exact coordinates, so unchanged
//!   corners stay bit-identical, and a new node where an outline edge
//!   crosses a polygon edge is put on the exact crossing of the two;
//! - nodes of either input on a straight line between their neighbours,
//!   which i_overlay drops wherever they lie, are put back where they lie
//!   inside a result edge, and nodes on a straight line that are in
//!   neither input are dropped;
//! - the outer ring runs counter-clockwise from the node nearest the old
//!   node 0, so the palette's node numbers stay where they were, and holes
//!   that keep nodes of an old hole keep its place in the order and start
//!   nearest its node 0;
//! - each edge takes the data of the outline edge it lies on, found among
//!   the edges at an outline node it ends at, and edges from the drawn
//!   polygon get default data.
//!
//! The results are validated and repaired by the command that applies them
//! (EDT-018, EDT-019), as after every other operation.

use std::collections::{HashMap, HashSet};

use geo::BooleanOps;
use glam::DVec2;

use super::{EdgeData, OUTER_RING, Outline, Ring, RingIndex};
use crate::message::Message;
use crate::tolerance::{MODEL_TOLERANCE, Welder, cross_is_zero, is_parallel};
use crate::validate::{check_holes, check_point, clean_ring, validate_ring};

use super::edit::ReshapeError;

/// Which of the two polygon operations to run.
#[derive(Clone, Copy, PartialEq)]
enum Boolean {
    Union,
    Difference,
}

fn invalid(key: &'static str) -> ReshapeError {
    ReshapeError::Invalid(Message::new(key))
}

/// The drawn polygon, cleaned and counter-clockwise, or why it is no valid
/// ring.
fn drawn(polygon: &[DVec2]) -> Result<Vec<DVec2>, ReshapeError> {
    for &point in polygon {
        check_point(point).map_err(ReshapeError::Invalid)?;
    }
    validate_ring(polygon).map_err(ReshapeError::Invalid)
}

/// The nodes of `ring`, counter-clockwise.
fn counter_clockwise<E: EdgeData>(ring: &Ring<E>) -> Vec<DVec2> {
    let mut points: Vec<DVec2> = ring.points().collect();
    if ring.signed_area() < 0.0 {
        points.reverse();
    }
    points
}

/// Where the lines through `a b` and `c d` cross, `None` for parallel lines.
fn crossing(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> Option<DVec2> {
    let (u, v) = (b - a, d - c);
    if is_parallel(u, v) {
        return None;
    }
    Some(a + u * ((c - a).perp_dot(v) / u.perp_dot(v)))
}

/// Whether `p` lies on the segment `a b` within [`MODEL_TOLERANCE`].
fn on_segment(p: DVec2, a: DVec2, b: DVec2) -> bool {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 == 0.0 {
        return p.distance(a) <= MODEL_TOLERANCE;
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t) <= MODEL_TOLERANCE
}

/// Whether the segment `s e` lies on the segment `a b` and overlaps it by
/// more than [`MODEL_TOLERANCE`].
fn overlaps(s: DVec2, e: DVec2, a: DVec2, b: DVec2) -> bool {
    let ab = b - a;
    let length = ab.length();
    if length <= MODEL_TOLERANCE {
        return false;
    }
    let normal = ab.perp() / length;
    if (s - a).dot(normal).abs() > MODEL_TOLERANCE || (e - a).dot(normal).abs() > MODEL_TOLERANCE {
        return false;
    }
    let along = |p: DVec2| (p - a).dot(ab) / length;
    let (lo, hi) = (along(s).min(along(e)), along(s).max(along(e)));
    hi.min(length) - lo.max(0.0) > MODEL_TOLERANCE
}

/// The exact coordinates of a node, as a key.
fn bits(p: DVec2) -> (u64, u64) {
    (p.x.to_bits(), p.y.to_bits())
}

/// The inputs of a polygon operation, to bring its result back to them.
struct Inputs<'a, E> {
    old: &'a Outline<E>,
    /// The nodes of the outline, then those of the polygon.
    nodes: Welder<DVec2>,
    /// The edges of the outline, then those of the polygon.
    edges: Vec<(DVec2, DVec2)>,
    /// The ring and index of each node of the outline, by its coordinates.
    old_nodes: HashMap<(u64, u64), (usize, usize)>,
    /// The input nodes on a straight line between their neighbours, which
    /// i_overlay drops wherever they lie.
    collinear: Vec<DVec2>,
}

/// The nodes of the closed ring `points` that lie on a straight line
/// between their neighbours.
fn collinear_nodes(points: &[DVec2]) -> impl Iterator<Item = DVec2> + '_ {
    let n = points.len();
    (0..n)
        .filter(move |&i| n > 3 && cross_is_zero(points[(i + n - 1) % n], points[i], points[(i + 1) % n]))
        .map(|i| points[i])
}

impl<'a, E: EdgeData> Inputs<'a, E> {
    fn new(old: &'a Outline<E>, polygon: &[DVec2]) -> Self {
        let mut nodes = Welder::new();
        let mut edges = Vec::new();
        let mut old_nodes = HashMap::new();
        let mut collinear = Vec::new();
        for (r, ring) in old.rings.iter().enumerate() {
            for (i, p) in ring.points().enumerate() {
                nodes.weld(p);
                old_nodes.entry(bits(p)).or_insert((r, i));
            }
            edges.extend(ring.segments().map(|s| (s.start, s.end)));
            let points: Vec<DVec2> = ring.points().collect();
            collinear.extend(collinear_nodes(&points));
        }
        polygon.iter().for_each(|&p| {
            nodes.weld(p);
        });
        edges.extend((0..polygon.len()).map(|i| (polygon[i], polygon[(i + 1) % polygon.len()])));
        collinear.extend(collinear_nodes(polygon));
        Self {
            old,
            nodes,
            edges,
            old_nodes,
            collinear,
        }
    }

    /// The input node `p` coincides with, if any.
    fn node(&self, p: DVec2) -> Option<DVec2> {
        self.nodes.find(p).map(|group| self.nodes.points()[group])
    }

    /// `p` on exact input coordinates: an input node it coincides with, or
    /// the crossing of two input edges it lies on, or `p` itself.
    fn snap(&self, p: DVec2) -> DVec2 {
        if let Some(node) = self.node(p) {
            return node;
        }
        let on: Vec<(DVec2, DVec2)> = self
            .edges
            .iter()
            .copied()
            .filter(|&(a, b)| on_segment(p, a, b))
            .collect();
        on.iter()
            .enumerate()
            .find_map(|(i, &(a, b))| {
                on[i + 1..]
                    .iter()
                    .find_map(|&(c, d)| crossing(a, b, c, d).filter(|x| x.distance(p) <= MODEL_TOLERANCE))
            })
            .unwrap_or(p)
    }

    /// `points` with every input node on a straight line put back where it
    /// lies inside one of their edges: i_overlay drops such nodes even
    /// where the polygon does not reach them.
    fn restore_collinear(&self, points: Vec<DVec2>) -> Vec<DVec2> {
        let present: HashSet<(u64, u64)> = points.iter().copied().map(bits).collect();
        let n = points.len();
        // The edge each missing node lies inside and how far along it.
        let mut inserts: Vec<(usize, f64, DVec2)> = Vec::new();
        for &q in &self.collinear {
            if present.contains(&bits(q)) || inserts.iter().any(|&(_, _, r)| bits(r) == bits(q)) {
                continue;
            }
            let inside = (0..n).find(|&i| {
                let (a, b) = (points[i], points[(i + 1) % n]);
                on_segment(q, a, b) && q.distance(a) > MODEL_TOLERANCE && q.distance(b) > MODEL_TOLERANCE
            });
            if let Some(i) = inside {
                inserts.push((i, q.distance(points[i]), q));
            }
        }
        if inserts.is_empty() {
            return points;
        }
        inserts.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut out = Vec::with_capacity(n + inserts.len());
        let mut next = inserts.iter().peekable();
        for (i, &p) in points.iter().enumerate() {
            out.push(p);
            while let Some(&&(_, _, q)) = next.peek().filter(|insert| insert.0 == i) {
                out.push(q);
                next.next();
            }
        }
        out
    }

    /// The outline edge the result edge `s e` lies on, if any: one of the
    /// edges at an outline node it ends at, otherwise any.
    fn source(&self, s: DVec2, e: DVec2) -> Option<&'a super::Edge<E>> {
        let old = self.old;
        let lies_on = |seg: &super::Segment<'a, E>| overlaps(s, e, seg.start, seg.end);
        let at_ends: Vec<(usize, usize)> = [s, e]
            .iter()
            .filter_map(|&end| self.old_nodes.get(&bits(end)).copied())
            .collect();
        for &(r, i) in &at_ends {
            let ring = &old.rings[r];
            let before = (i + ring.len() - 1) % ring.len();
            for k in [i, before] {
                let seg = ring.edge(super::edit::node_index(k));
                if lies_on(&seg) {
                    return Some(seg.edge);
                }
            }
        }
        if !at_ends.is_empty() {
            return None;
        }
        let (lo, hi) = (s.min(e) - MODEL_TOLERANCE, s.max(e) + MODEL_TOLERANCE);
        old.rings
            .iter()
            .flat_map(Ring::segments)
            .filter(|seg| seg.start.min(seg.end).cmple(hi).all() && lo.cmple(seg.start.max(seg.end)).all())
            .find(lies_on)
            .map(|seg| seg.edge)
    }

    /// The old ring that `ring` keeps a node of, if any.
    fn old_ring(&self, ring: &Ring<E>) -> Option<usize> {
        ring.points()
            .find_map(|p| self.old_nodes.get(&bits(p)).map(|&(r, _)| r))
    }

    /// A ring of the result as the outline's ring: snapped, with the input
    /// nodes on straight lines i_overlay dropped put back, without nodes
    /// on a straight line that are in neither input, oriented, with the
    /// data of the outline edges it lies on.
    fn ring(&self, line: &geo::LineString<f64>, outer: bool) -> Ring<E> {
        let snapped: Vec<DVec2> = line.coords().map(|c| self.snap(DVec2::new(c.x, c.y))).collect();
        let mut points = self.restore_collinear(clean_ring(&snapped));
        let mut i = 0;
        while points.len() > 3 && i < points.len() {
            let n = points.len();
            let (before, p, after) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
            if self.node(p).is_none() && cross_is_zero(before, p, after) {
                points.remove(i);
                i = i.saturating_sub(1);
            } else {
                i += 1;
            }
        }
        let mut ring = Ring::from_points(points);
        ring.orient(outer);
        let spans: Vec<(DVec2, DVec2)> = ring.segments().map(|s| (s.start, s.end)).collect();
        for (vertex, (s, e)) in ring.vertices.iter_mut().zip(spans) {
            if let Some(edge) = self.source(s, e) {
                vertex.next = edge.clone();
            }
        }
        ring
    }
}

/// Turns `ring` so that it starts at its node nearest `start`.
fn start_near<E: EdgeData>(ring: &mut Ring<E>, start: DVec2) {
    let nearest = ring
        .points()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.distance_squared(start).total_cmp(&b.distance_squared(start)))
        .map(|(i, _)| i);
    if let Some(i) = nearest {
        ring.vertices.rotate_left(i);
    }
}

impl<E: EdgeData> Outline<E> {
    /// Adds the drawn `polygon` to the outline (EDT-015 union). A polygon
    /// over a hole fills it where it covers it.
    ///
    /// Refused when the polygon is no valid ring, when it neither overlaps
    /// nor touches the outline (`model-error-union-disjoint`) and when it
    /// changes nothing (`model-error-boolean-no-change`).
    pub fn union(&mut self, polygon: &[DVec2]) -> Result<(), ReshapeError> {
        let polygon = drawn(polygon)?;
        self.combine(&polygon, Boolean::Union)
    }

    /// Subtracts the drawn `polygon` from the outline (EDT-015 difference).
    /// A polygon strictly inside the outline and apart from its holes adds
    /// a hole, as [`Outline::add_hole`] does; one overlapping a hole
    /// enlarges it.
    ///
    /// Refused when the polygon is no valid ring, when it would split the
    /// outline into several parts (`model-error-difference-split`, which
    /// points to Split), when it covers all of it
    /// (`model-error-difference-everything`) and when it changes nothing
    /// (`model-error-boolean-no-change`). The messages name the kind once
    /// [`ReshapeError::with_kind`] gave it.
    pub fn difference(&mut self, polygon: &[DVec2]) -> Result<(), ReshapeError> {
        let polygon = drawn(polygon)?;
        let mut with_hole = self.clone();
        if with_hole.add_hole(&polygon).is_ok() {
            *self = with_hole;
            return Ok(());
        }
        self.combine(&polygon, Boolean::Difference)
    }

    /// Adds the drawn `polygon` as a new hole, the last ring, clockwise
    /// (SLB-003). Returns its ring index.
    ///
    /// Refused when the polygon is no valid ring, when it does not lie
    /// strictly inside the outer ring (`model-error-hole-outside`) and when
    /// it touches or overlaps another hole (`model-error-holes-overlap`).
    pub fn add_hole(&mut self, polygon: &[DVec2]) -> Result<RingIndex, ReshapeError> {
        let hole = drawn(polygon)?;
        if self.rings.is_empty() {
            return Err(ReshapeError::NotFound(Message::new("model-error-ring-missing")));
        }
        let mut rings: Vec<Vec<DVec2>> = self.rings.iter().map(counter_clockwise).collect();
        rings.push(hole.clone());
        let rings: Vec<&[DVec2]> = rings.iter().map(Vec::as_slice).collect();
        check_holes(&rings).map_err(ReshapeError::Invalid)?;
        let mut ring = Ring::from_points(hole);
        ring.orient(false);
        self.rings.push(ring);
        Ok(RingIndex::try_from(self.rings.len() - 1).unwrap_or(RingIndex::MAX))
    }

    /// Removes hole `ring` (SLB-003); the holes after it move up by one.
    /// The outer ring is no hole and is refused.
    pub fn delete_hole(&mut self, ring: RingIndex) -> Result<(), ReshapeError> {
        if ring == OUTER_RING {
            return Err(invalid("model-error-reshape-part"));
        }
        if self.ring(ring).is_none() {
            return Err(ReshapeError::NotFound(Message::new("model-error-ring-missing")));
        }
        self.rings.remove(usize::from(ring));
        Ok(())
    }

    /// Runs `op` on the outline and the cleaned, counter-clockwise
    /// `polygon` and replaces the outline by the result.
    fn combine(&mut self, polygon: &[DVec2], op: Boolean) -> Result<(), ReshapeError> {
        if self.rings.is_empty() {
            return Err(ReshapeError::NotFound(Message::new("model-error-ring-missing")));
        }
        let subject = self.to_geo();
        let clip = geo::Polygon::new(Ring::<()>::from_points(polygon.iter().copied()).to_geo(), Vec::new());
        let result = match op {
            Boolean::Union => subject.union(&clip),
            Boolean::Difference => subject.difference(&clip),
        };
        let part = match (result.0.as_slice(), op) {
            ([part], _) => part,
            ([], _) => return Err(invalid("model-error-difference-everything")),
            (_, Boolean::Union) => return Err(invalid("model-error-union-disjoint")),
            (_, Boolean::Difference) => return Err(invalid("model-error-difference-split")),
        };
        let inputs = Inputs::new(self, polygon);
        let mut outer = inputs.ring(part.exterior(), true);
        start_near(&mut outer, self.outer().node(0));
        // Each hole with the old hole whose nodes it keeps, if any.
        let mut holes: Vec<(usize, Ring<E>)> = part
            .interiors()
            .iter()
            .map(|line| {
                let mut hole = inputs.ring(line, false);
                let old = inputs.old_ring(&hole).filter(|&r| r != usize::from(OUTER_RING));
                if let Some(old) = old {
                    start_near(&mut hole, self.rings[old].node(0));
                }
                (old.unwrap_or(usize::MAX), hole)
            })
            .collect();
        holes.sort_by_key(|(old, _)| *old);
        let result = Outline {
            rings: std::iter::once(outer)
                .chain(holes.into_iter().map(|(_, hole)| hole))
                .collect(),
        };
        if result == *self {
            return Err(invalid("model-error-boolean-no-change"));
        }
        *self = result;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TestEdge, rectangle, shell};
    use super::*;

    fn p(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    /// The shell slab with every edge tagged `100 * ring + index + 1`, so no
    /// edge carries the default tag 0.
    fn tagged() -> Outline<TestEdge> {
        let mut outline: Outline<TestEdge> = shell();
        for (r, ring) in outline.rings.iter_mut().enumerate() {
            for (i, vertex) in ring.vertices.iter_mut().enumerate() {
                vertex.next.data.tag = (100 * r + i + 1) as u32;
            }
        }
        outline
    }

    /// Each edge of `ring` as its start, end and tag.
    fn edges(ring: &Ring<TestEdge>) -> Vec<(DVec2, DVec2, u32)> {
        ring.segments().map(|s| (s.start, s.end, s.edge.data.tag)).collect()
    }

    /// EDT-015, NFR-USE-002: the parts of the east edge left on either side
    /// of the added rectangle keep its tag, the other outline edges and the
    /// hole keep theirs, and the polygon's edges get default data.
    #[test]
    fn union_keeps_the_data_of_untouched_edges() {
        let before = tagged();
        let mut outline = before.clone();
        outline.union(&rectangle(p(11.0, 2.0), p(14.0, 4.0))).expect("unites");
        assert_eq!(
            edges(outline.outer()),
            [
                (p(0.0, 0.0), p(12.0, 0.0), 1),
                (p(12.0, 0.0), p(12.0, 2.0), 2),
                (p(12.0, 2.0), p(14.0, 2.0), 0),
                (p(14.0, 2.0), p(14.0, 4.0), 0),
                (p(14.0, 4.0), p(12.0, 4.0), 0),
                (p(12.0, 4.0), p(12.0, 9.0), 2),
                (p(12.0, 9.0), p(0.0, 9.0), 3),
                (p(0.0, 9.0), p(0.0, 0.0), 4),
            ]
        );
        assert_eq!(outline.holes(), before.holes(), "the stair hole as it was");
    }

    /// EDT-015, NFR-USE-002: a notch keeps the data of the edges it cuts
    /// short; its own edges get default data.
    #[test]
    fn difference_keeps_the_data_of_untouched_edges() {
        let before = tagged();
        let mut outline = before.clone();
        outline
            .difference(&rectangle(p(10.0, 7.0), p(13.0, 10.0)))
            .expect("subtracts");
        assert_eq!(
            edges(outline.outer()),
            [
                (p(0.0, 0.0), p(12.0, 0.0), 1),
                (p(12.0, 0.0), p(12.0, 7.0), 2),
                (p(12.0, 7.0), p(10.0, 7.0), 0),
                (p(10.0, 7.0), p(10.0, 9.0), 0),
                (p(10.0, 9.0), p(0.0, 9.0), 3),
                (p(0.0, 9.0), p(0.0, 0.0), 4),
            ]
        );
        assert_eq!(outline.holes(), before.holes());
    }

    /// SLB-003: a difference over the stair hole enlarges it; the hole's
    /// edges that remain keep their data and the hole stays ring 1,
    /// clockwise.
    #[test]
    fn a_difference_over_a_hole_keeps_its_edge_data() {
        let mut outline = tagged();
        outline
            .difference(&rectangle(p(8.0, 1.5), p(10.0, 3.0)))
            .expect("subtracts");
        assert_eq!(outline.rings.len(), 2);
        let hole = &outline.rings[1];
        assert!(!hole.is_counter_clockwise());
        assert_eq!(hole.len(), 8);
        assert!((outline.area() - (108.0 - 3.6 - 2.0 * 1.5 + 1.0 * 0.7)).abs() < 1e-9);
        let tags: Vec<u32> = edges(hole).iter().map(|e| e.2).collect();
        for tag in [101, 102, 103, 104] {
            assert!(tags.contains(&tag), "{tag} in {tags:?}");
        }
        assert_eq!(tags.iter().filter(|&&t| t == 0).count(), 4, "{tags:?}");
    }

    /// EDT-015: corners the polygon does not touch keep their coordinates
    /// to the bit, however they round.
    #[test]
    fn unchanged_corners_are_bit_identical() {
        let third = 1.0 / 3.0;
        let outer = vec![
            p(0.1 + 0.2, third),
            p(12.0 + third, 0.7 + 0.1),
            p(12.0 - third, 9.0 + 1e-9),
            p(third, 9.0 - third),
        ];
        let hole = vec![
            p(2.0 + third, 2.0 + third),
            p(4.0 + 0.1, 2.0 + 0.2),
            p(3.0, 4.0 + third),
        ];
        let before: Outline<TestEdge> = Outline::from_rings(outer, [hole]);
        let bits = |q: DVec2| (q.x.to_bits(), q.y.to_bits());
        let old: Vec<(u64, u64)> = before.rings.iter().flat_map(Ring::points).map(bits).collect();
        for (polygon, union) in [
            (rectangle(p(11.0, 3.0), p(15.0, 5.0)), true),
            (rectangle(p(8.0, 7.0), p(13.0, 11.0)), false),
        ] {
            let mut outline = before.clone();
            if union {
                outline.union(&polygon).expect("unites");
            } else {
                outline.difference(&polygon).expect("subtracts");
            }
            let new: Vec<(u64, u64)> = outline.rings.iter().flat_map(Ring::points).map(bits).collect();
            let kept = old.iter().filter(|q| new.contains(q)).count();
            assert_eq!(kept, if union { 7 } else { 6 }, "{:?}", outline.rings);
            assert_eq!(outline.rings[1], before.rings[1], "the hole as it was");
        }
    }

    /// EDT-015, NFR-USE-002: a node inserted on the south edge, far from
    /// the polygon, stays with the data of both its edges, although
    /// i_overlay drops nodes on straight lines; and a polygon apart from
    /// the outline still changes nothing.
    #[test]
    fn a_node_on_a_straight_edge_survives() {
        let mut before = tagged();
        before.insert_node(OUTER_RING, 0, p(6.0, 0.0)).expect("inserts");
        before.rings[0].vertices[1].next.data.tag = 9;
        let mut outline = before.clone();
        outline.union(&rectangle(p(11.0, 2.0), p(14.0, 4.0))).expect("unites");
        let south: Vec<_> = edges(outline.outer()).into_iter().take(2).collect();
        assert_eq!(south, [(p(0.0, 0.0), p(6.0, 0.0), 1), (p(6.0, 0.0), p(12.0, 0.0), 9)]);
        assert_eq!(outline.outer().len(), 9);

        let mut outline = before.clone();
        assert_eq!(
            outline.difference(&rectangle(p(20.0, 0.0), p(22.0, 2.0))),
            Err(invalid("model-error-boolean-no-change"))
        );
        assert_eq!(outline, before);
    }

    /// EDT-015: a polygon sharing an edge with the outline leaves no sliver:
    /// the union and the difference along the east edge give clean rings,
    /// and the parts of the east edge keep its data.
    #[test]
    fn a_polygon_sharing_an_edge_leaves_no_sliver() {
        let mut outline = tagged();
        outline.union(&rectangle(p(12.0, 2.0), p(14.0, 4.0))).expect("unites");
        assert!((outline.area() - (112.0 - 3.6)).abs() < 1e-9);
        assert_eq!(
            edges(outline.outer()),
            [
                (p(0.0, 0.0), p(12.0, 0.0), 1),
                (p(12.0, 0.0), p(12.0, 2.0), 2),
                (p(12.0, 2.0), p(14.0, 2.0), 0),
                (p(14.0, 2.0), p(14.0, 4.0), 0),
                (p(14.0, 4.0), p(12.0, 4.0), 0),
                (p(12.0, 4.0), p(12.0, 9.0), 2),
                (p(12.0, 9.0), p(0.0, 9.0), 3),
                (p(0.0, 9.0), p(0.0, 0.0), 4),
            ]
        );

        let mut outline = tagged();
        outline
            .difference(&rectangle(p(10.0, 2.0), p(12.0, 4.0)))
            .expect("subtracts");
        assert!((outline.area() - (104.0 - 3.6)).abs() < 1e-9);
        assert_eq!(
            edges(outline.outer()),
            [
                (p(0.0, 0.0), p(12.0, 0.0), 1),
                (p(12.0, 0.0), p(12.0, 2.0), 2),
                (p(12.0, 2.0), p(10.0, 2.0), 0),
                (p(10.0, 2.0), p(10.0, 4.0), 0),
                (p(10.0, 4.0), p(12.0, 4.0), 0),
                (p(12.0, 4.0), p(12.0, 9.0), 2),
                (p(12.0, 9.0), p(0.0, 9.0), 3),
                (p(0.0, 9.0), p(0.0, 0.0), 4),
            ]
        );
    }

    /// EDT-015: only the refusals that name the kind get it.
    #[test]
    fn with_kind_names_the_kind_only_where_the_text_does() {
        use crate::kinds::KindTag;
        use crate::message::Arg;
        let named = invalid("model-error-difference-split").with_kind(KindTag::Slab);
        assert_eq!(named.message().arg("kind"), Some(&Arg::Kind(KindTag::Slab)));
        let plain = invalid("model-error-hole-outside").with_kind(KindTag::Slab);
        assert_eq!(plain, invalid("model-error-hole-outside"));
    }

    #[test]
    fn delete_hole_refuses_the_outer_ring_and_missing_holes() {
        let mut outline = tagged();
        assert_eq!(
            outline.delete_hole(OUTER_RING),
            Err(invalid("model-error-reshape-part"))
        );
        assert!(matches!(outline.delete_hole(2), Err(ReshapeError::NotFound(_))));
        outline.delete_hole(1).expect("deletes the stair hole");
        assert!(outline.holes().is_empty());
    }
}
