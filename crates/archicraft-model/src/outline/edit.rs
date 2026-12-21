//! Node and edge operations on outlines (EDT-008, EDT-009, EDT-010,
//! SLB-003, SLB-008), written once against [`Outline`] so that every
//! polygon-based kind edits its outline and holes alike (NFR-USE-002).
//!
//! An operation addresses a ring by its [`RingIndex`] and a node or edge by
//! its [`NodeIndex`], checks that they exist (the user interface may hold
//! indices from before an edit) and returns the part to select afterwards
//! where there is one. Per-edge data stays with its edge: an inserted node
//! splits the data of its edge ([`EdgeData::split`]), a removed node merges
//! the data of the two edges it joined ([`EdgeData::merge`]), and edges that
//! an operation creates (a chamfer, the connecting edge of an offset next to
//! a parallel edge) get default data.
//!
//! The operations check only what they need to compute their result. The
//! command that applies them validates and repairs the edited element
//! (EDT-018, EDT-019), which rejects self-intersections and holes touching
//! the outline and merges nodes that came too close.
//!
//! Offsets are measured along the outward normal of an edge, to the right of
//! its direction. With the outer ring counter-clockwise and the holes
//! clockwise that normal points away from the material for both, so a
//! positive distance enlarges the element and a negative one shrinks it,
//! whether the edge belongs to the outline or to a hole.

use geo::algorithm::buffer::{Buffer, BufferStyle, LineJoin};
use glam::DVec2;
use serde::{Deserialize, Serialize};

use super::{Edge, EdgeData, EdgeShape, NodeIndex, OUTER_RING, Outline, Ring, RingIndex, Vertex};
use crate::kinds::KindTag;
use crate::message::Message;
use crate::selection::PartRef;
use crate::tolerance::{coincident, is_parallel};
use crate::validate::{MIN_EDGE_LENGTH, check_point, clean_ring, validate_ring};

/// The smallest corner angle, in radians, that the buffer fallback of
/// [`Outline::offset_all`] still mitres (the smallest geo accepts); sharper
/// corners are bevelled.
const BUFFER_MITRE_MIN_ANGLE: f64 = 0.01 * std::f64::consts::PI;

/// An edit of a node, an edge or a ring of an outline (EDT-008, EDT-009,
/// EDT-010, EDT-015, SLB-003), or of a part a kind has beside them, such
/// as a wall's face or reference line (WAL-033), as a reshape command
/// carries it. Serialisable for the command journal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ReshapeOp {
    /// Moves a node to `to` ([`Outline::move_node`]).
    MoveNode { to: DVec2 },
    /// Inserts a node at `at` into an edge ([`Outline::insert_node`]).
    InsertNode { at: DVec2 },
    /// Removes a node, joining its two edges ([`Outline::delete_node`]).
    DeleteNode,
    /// Moves an edge by `delta`: along its normal with the neighbouring
    /// edges keeping their directions, or both nodes by the whole `delta`
    /// ([`Outline::move_edge`]).
    MoveEdge { delta: DVec2, keep_directions: bool },
    /// Moves an edge along its outward normal ([`Outline::offset_edge`]).
    OffsetEdge { distance: f64 },
    /// Moves every edge of a ring along its outward normal
    /// ([`Outline::offset_all`]).
    OffsetAll { distance: f64 },
    /// Cuts a corner by an edge `distance` along both of its edges
    /// ([`Outline::chamfer`]).
    Chamfer { distance: f64 },
    /// Bends an edge into an arc through `through`; arcs arrive with curved
    /// geometry.
    CurveEdge { through: DVec2 },
    /// Turns a curved edge back into a straight line.
    Straighten,
    /// Moves a wall's face to `offset` from its reference line, measured
    /// along the line's left-hand normal, towards the interior side, so the
    /// exterior face usually lies at a negative offset (WAL-033). The
    /// thickness follows and the reference line stays where it is
    /// (WAL-004); outlines do not take it.
    MoveFace { offset: f64 },
    /// Moves a wall's reference line by `distance` along its left-hand
    /// normal, towards the interior side (WAL-033). With `keep_joined`, the
    /// walls joined to it at its ends or standing on it follow onto the new
    /// line; outlines do not take it.
    OffsetWall { distance: f64, keep_joined: bool },
    /// Adds the drawn `polygon` to the outline ([`Outline::union`]).
    Union { polygon: Vec<DVec2> },
    /// Subtracts the drawn `polygon` from the outline
    /// ([`Outline::difference`]).
    Difference { polygon: Vec<DVec2> },
    /// Adds the drawn `polygon` as a hole ([`Outline::add_hole`]): a
    /// difference strictly inside the outline, kept as its own operation
    /// so that the intent stays explicit in the journal.
    AddHole { polygon: Vec<DVec2> },
    /// Removes a hole ([`Outline::delete_hole`]).
    DeleteHole,
}

impl ReshapeOp {
    /// Message key of the operation's name as a command label, for example
    /// `model-label-offset-edge` ("Offset edge") (NFR-L10N-001).
    pub fn label_key(&self) -> &'static str {
        match self {
            ReshapeOp::MoveNode { .. } => "model-label-move-node",
            ReshapeOp::InsertNode { .. } => "model-label-insert-node",
            ReshapeOp::DeleteNode => "model-label-delete-node",
            ReshapeOp::MoveEdge { .. } => "model-label-move-edge",
            ReshapeOp::OffsetEdge { .. } => "model-label-offset-edge",
            ReshapeOp::OffsetAll { .. } => "model-label-offset-all",
            ReshapeOp::Chamfer { .. } => "model-label-chamfer",
            ReshapeOp::CurveEdge { .. } => "model-label-curve-edge",
            ReshapeOp::Straighten => "model-label-straighten-edge",
            ReshapeOp::MoveFace { .. } => "model-label-move-face",
            ReshapeOp::OffsetWall { .. } => "model-label-offset-wall",
            ReshapeOp::Union { .. } => "model-label-union",
            ReshapeOp::Difference { .. } => "model-label-difference",
            ReshapeOp::AddHole { .. } => "model-label-add-hole",
            ReshapeOp::DeleteHole => "model-label-delete-hole",
        }
    }
}

/// Why an outline operation was refused.
#[derive(Clone, Debug, PartialEq)]
pub enum ReshapeError {
    /// The addressed ring, node or edge does not exist, for example because
    /// an earlier edit renumbered the ring.
    NotFound(Message),
    /// The operation cannot give a valid ring, or does not apply to the
    /// addressed part.
    Invalid(Message),
    /// The element's kind has no outline to reshape
    /// ([`Kind::reshape`](crate::kinds::Kind::reshape)); the message names
    /// the kind.
    Unsupported(Message),
}

impl ReshapeError {
    /// The text for the user.
    pub fn message(&self) -> &Message {
        match self {
            ReshapeError::NotFound(message) | ReshapeError::Invalid(message) | ReshapeError::Unsupported(message) => {
                message
            }
        }
    }

    /// The error with the element's kind as the argument `kind` of the
    /// [`ReshapeError::Invalid`] messages that name it, such as "Delete the
    /// slab instead." (EDT-015); every other error is returned as it is. A
    /// kind hook calls it, since the outline does not know whose it is.
    pub fn with_kind(self, kind: KindTag) -> Self {
        match self {
            ReshapeError::Invalid(message) if NAMES_KIND.contains(&message.key()) => {
                ReshapeError::Invalid(message.kind("kind", kind))
            }
            other => other,
        }
    }
}

/// The keys of the outline errors whose text names the element's kind
/// ([`ReshapeError::with_kind`]).
const NAMES_KIND: [&str; 2] = ["model-error-difference-split", "model-error-difference-everything"];

fn ring_missing() -> ReshapeError {
    ReshapeError::NotFound(Message::new("model-error-ring-missing"))
}

fn node_missing() -> ReshapeError {
    ReshapeError::NotFound(Message::new("model-error-node-missing"))
}

fn edge_missing() -> ReshapeError {
    ReshapeError::NotFound(Message::new("model-error-edge-missing"))
}

fn collapses() -> ReshapeError {
    ReshapeError::Invalid(Message::new("model-error-offset-collapse"))
}

fn check_distance(distance: f64) -> Result<(), ReshapeError> {
    if distance.is_finite() {
        Ok(())
    } else {
        Err(ReshapeError::Invalid(Message::new("model-error-invalid-distance")))
    }
}

fn check_target(point: DVec2) -> Result<(), ReshapeError> {
    check_point(point).map_err(ReshapeError::Invalid)
}

pub(super) fn node_index(i: usize) -> NodeIndex {
    NodeIndex::try_from(i).unwrap_or(NodeIndex::MAX)
}

/// The outward normal of the direction `u`: `u` turned clockwise.
fn outward(u: DVec2) -> DVec2 {
    DVec2::new(u.y, -u.x)
}

/// The unit direction of edge `i` of `ring`, zero for an edge without
/// length.
fn direction<E: EdgeData>(ring: &Ring<E>, i: usize) -> DVec2 {
    let edge = ring.edge(node_index(i));
    (edge.end - edge.start).normalize_or_zero()
}

/// The nodes of a ring whose edges were moved along their normals.
struct Offset<E> {
    vertices: Vec<Vertex<E>>,
    /// The index in `vertices` of the node that starts each old edge.
    edges: Vec<usize>,
    /// Whether an edge longer than [`MIN_EDGE_LENGTH`] now runs against its
    /// old direction: the mitre construction turned it inside out.
    collapsed: bool,
}

/// The moved node between an edge with the unit direction `u0`, moved by
/// `d0` along its outward normal, and the next edge, with `u1` moved by
/// `d1`, at `point`: where their moved lines meet (a mitre), as the second
/// value. Where the edges are parallel the lines do not meet: the second
/// value is then the point beside `point` on the next edge's line, and the
/// first the point beside it on the edge's own line, joined to it by a
/// connecting edge across the difference of the distances, unless the two
/// coincide.
fn mitre(point: DVec2, (u0, d0): (DVec2, f64), (u1, d1): (DVec2, f64)) -> (Option<DVec2>, DVec2) {
    // A point on the moved line of each edge at this node.
    let a = point + d0 * outward(u0);
    let b = point + d1 * outward(u1);
    if is_parallel(u0, u1) {
        ((!coincident(a, b)).then_some(a), b)
    } else {
        let t = (b - a).perp_dot(u1) / u0.perp_dot(u1);
        (None, a + t * u0)
    }
}

/// Whether a moved edge from `start` to `end` that is longer than
/// [`MIN_EDGE_LENGTH`] runs against its old unit direction `u`: the mitre
/// construction turned it inside out.
fn turned_around(start: DVec2, end: DVec2, u: DVec2) -> bool {
    let v = end - start;
    v.length() >= MIN_EDGE_LENGTH && v.dot(u) < 0.0
}

/// Moves the supporting line of each edge `i` of `ring` by `distances[i]`
/// along its outward normal and puts each node where the lines of its two
/// edges meet ([`mitre`]).
fn offset_vertices<E: EdgeData>(ring: &Ring<E>, distances: &[f64]) -> Offset<E> {
    let n = ring.len();
    let directions: Vec<DVec2> = (0..n).map(|i| direction(ring, i)).collect();
    let mut vertices = Vec::with_capacity(n);
    let mut edges = Vec::with_capacity(n);
    for (j, vertex) in ring.vertices.iter().enumerate() {
        let before = (j + n - 1) % n;
        let (step, point) = mitre(
            vertex.point,
            (directions[before], distances[before]),
            (directions[j], distances[j]),
        );
        if let Some(step) = step {
            vertices.push(Vertex::new(step));
        }
        vertices.push(Vertex {
            point,
            next: vertex.next.clone(),
        });
        edges.push(vertices.len() - 1);
    }
    let m = vertices.len();
    let collapsed = edges
        .iter()
        .zip(&directions)
        .any(|(&k, &u)| turned_around(vertices[k].point, vertices[(k + 1) % m].point, u));
    Offset {
        vertices,
        edges,
        collapsed,
    }
}

/// A polyline whose segments [`offset_polyline`] moved along their normals.
#[derive(Clone, Debug, PartialEq)]
pub struct PolylineOffset {
    /// The nodes of the moved polyline, a connecting node included where
    /// two parallel segments moved by different distances.
    pub points: Vec<DVec2>,
    /// The index in `points` of the start of each old segment, in order;
    /// the segment ends at the next point, the first one after the last
    /// for a closed polyline.
    pub segments: Vec<usize>,
    /// Whether the polyline is closed, its last point joined to its first.
    pub closed: bool,
}

impl PolylineOffset {
    /// The start and end of moved segment `index`, `None` past the last.
    /// Consecutive segments that meet share the very same point.
    pub fn segment(&self, index: usize) -> Option<[DVec2; 2]> {
        let start = *self.segments.get(index)?;
        let end = (start + 1) % self.points.len();
        Some([self.points[start], self.points[end]])
    }
}

/// Moves each segment `i` of the polyline through `points` by
/// `distances[i]` along its outward normal, to the right of its direction,
/// as [`Outline::offset_ring`] moves the edges of a ring (EDT-010): each
/// inner node goes where the moved lines of its two segments meet (a
/// mitre), computed once, so the segments on either side share it
/// bitwise; where they are parallel, a connecting segment joins them across
/// the difference of their distances, unless that is zero. A closed
/// polyline has a segment from its last point back to its first and gives
/// exactly what [`Outline::offset_ring`] gives for the same ring; an open
/// one moves its free ends straight out from their segments. Shared by the
/// offset copies of wall chains (EDT-023) and of 2D polylines.
///
/// Refused when `distances` does not hold one distance per segment, with
/// fewer than two points, for a distance that is not finite, and when a
/// segment would run against its old direction: the distances are larger
/// than the polyline allows.
pub fn offset_polyline(points: &[DVec2], closed: bool, distances: &[f64]) -> Result<PolylineOffset, ReshapeError> {
    let n = points.len();
    let segment_count = if closed { n } else { n.saturating_sub(1) };
    if n < 2 || distances.len() != segment_count {
        return Err(edge_missing());
    }
    for &distance in distances {
        check_distance(distance)?;
    }
    let directions: Vec<DVec2> = (0..segment_count)
        .map(|i| (points[(i + 1) % n] - points[i]).normalize_or_zero())
        .collect();
    let mut moved = Vec::with_capacity(n);
    let mut segments = Vec::with_capacity(segment_count);
    for (j, &point) in points.iter().enumerate() {
        let before = if closed {
            Some((j + n - 1) % n)
        } else {
            j.checked_sub(1)
        };
        let after = (j < segment_count).then_some(j);
        match (before, after) {
            (Some(before), Some(after)) => {
                let (step, node) = mitre(
                    point,
                    (directions[before], distances[before]),
                    (directions[after], distances[after]),
                );
                moved.extend(step);
                moved.push(node);
            }
            (None, Some(after)) => moved.push(point + distances[after] * outward(directions[after])),
            (Some(before), None) => moved.push(point + distances[before] * outward(directions[before])),
            (None, None) => {}
        }
        if after.is_some() {
            segments.push(moved.len() - 1);
        }
    }
    let offset = PolylineOffset {
        points: moved,
        segments,
        closed,
    };
    let collapsed = directions.iter().enumerate().any(|(i, &u)| {
        offset
            .segment(i)
            .is_some_and(|[start, end]| turned_around(start, end, u))
    });
    if collapsed {
        return Err(collapses());
    }
    Ok(offset)
}

/// `ring` with every edge moved by `distance` along its outward normal,
/// computed by geo's buffer with mitred corners: the fallback of
/// [`Outline::offset_all`] where the mitre construction collapses an edge.
/// The result keeps the direction of `ring`; each of its edges takes the
/// data of the old edge whose moved line it lies on, or default data.
fn buffer_ring<E: EdgeData>(ring: &Ring<E>, distance: f64) -> Result<Ring<E>, ReshapeError> {
    let counter_clockwise = ring.is_counter_clockwise();
    let polygon = geo::Polygon::new(ring.to_geo(), Vec::new());
    // geo orients the polygon itself and grows it for a positive distance;
    // the outward normal points out of a counter-clockwise ring only.
    let grow = if counter_clockwise { distance } else { -distance };
    let style = BufferStyle::new(grow).line_join(LineJoin::Miter(BUFFER_MITRE_MIN_ANGLE));
    let buffered = polygon.buffer_with_style(style);
    let [part] = buffered.0.as_slice() else {
        return Err(collapses());
    };
    if !part.interiors().is_empty() {
        return Err(collapses());
    }
    let points: Vec<DVec2> = part.exterior().coords().map(|c| DVec2::new(c.x, c.y)).collect();
    let points = clean_ring(&points);
    if points.len() < 3 {
        return Err(collapses());
    }
    let mut result = Ring::<E>::from_points(points);
    result.orient(counter_clockwise);
    let old: Vec<(DVec2, DVec2, &Edge<E>)> = ring
        .segments()
        .map(|s| (s.start, (s.end - s.start).normalize_or_zero(), s.edge))
        .collect();
    let new: Vec<(DVec2, DVec2)> = result.segments().map(|s| (s.start, s.end)).collect();
    for (vertex, (start, end)) in result.vertices.iter_mut().zip(new) {
        let (middle, v) = ((start + end) / 2.0, end - start);
        let off_line = |&(p, u, _): &(DVec2, DVec2, &Edge<E>)| ((middle - p).dot(outward(u)) - distance).abs();
        let source = old
            .iter()
            .filter(|&&(_, u, _)| u != DVec2::ZERO && is_parallel(u, v) && u.dot(v) > 0.0)
            .min_by(|a, b| off_line(a).total_cmp(&off_line(b)));
        if let Some(&(_, _, edge)) = source {
            vertex.next = edge.clone();
        }
    }
    Ok(result)
}

impl<E: EdgeData> Outline<E> {
    /// Ring `ring` and the position of its node or edge `index`, or the
    /// `missing` error when the ring has no such index.
    fn locate(
        &mut self,
        ring: RingIndex,
        index: NodeIndex,
        missing: fn() -> ReshapeError,
    ) -> Result<(&mut Ring<E>, usize), ReshapeError> {
        let r = self.ring_mut(ring).ok_or_else(ring_missing)?;
        let i = usize::try_from(index)
            .ok()
            .filter(|&i| i < r.len())
            .ok_or_else(missing)?;
        Ok((r, i))
    }

    /// Moves node `index` of ring `ring` to `to`, leaving every other node
    /// where it is (EDT-008 move node, EDT-009). Returns the node.
    pub fn move_node(&mut self, ring: RingIndex, index: NodeIndex, to: DVec2) -> Result<PartRef, ReshapeError> {
        check_target(to)?;
        let (r, i) = self.locate(ring, index, node_missing)?;
        r.vertices[i].point = to;
        Ok(PartRef::Node { ring, index })
    }

    /// Inserts a node at `at` into edge `edge` of ring `ring`, between its
    /// two nodes (EDT-008 insert node). The edge's data is split between its
    /// two halves. `at` is taken as given: a point off the edge bends it
    /// there, as inserting and dragging a node in one step does. Returns
    /// the new node.
    pub fn insert_node(&mut self, ring: RingIndex, edge: NodeIndex, at: DVec2) -> Result<PartRef, ReshapeError> {
        check_target(at)?;
        let (r, i) = self.locate(ring, edge, edge_missing)?;
        let (first, second) = r.vertices[i].next.data.split();
        let shape = r.vertices[i].next.shape;
        r.vertices[i].next.data = first;
        r.vertices.insert(
            i + 1,
            Vertex {
                point: at,
                next: Edge { shape, data: second },
            },
        );
        Ok(PartRef::Node {
            ring,
            index: node_index(i + 1),
        })
    }

    /// Removes node `index` of ring `ring`, joining its two edges into one
    /// with their merged data (EDT-008 delete node). A ring keeps at least
    /// three nodes.
    pub fn delete_node(&mut self, ring: RingIndex, index: NodeIndex) -> Result<(), ReshapeError> {
        let (r, i) = self.locate(ring, index, node_missing)?;
        let n = r.len();
        if n <= 3 {
            return Err(ReshapeError::Invalid(Message::new("model-error-polygon-points")));
        }
        let before = (i + n - 1) % n;
        let merged = E::merge(&r.vertices[before].next.data, &r.vertices[i].next.data);
        r.vertices[before].next.data = merged;
        r.vertices.remove(i);
        Ok(())
    }

    /// Moves the edges of ring `ring` along their outward normals, edge `i`
    /// by `distances[i]` (EDT-010), and puts each node where the moved lines
    /// of its two edges meet. Where those edges are parallel, a new edge
    /// joins them across the difference of their distances. Returns the new
    /// index of each old edge, which a connecting edge may have shifted.
    ///
    /// Refused, leaving the ring as it was, when an edge would run against
    /// its old direction: the distances are larger than the ring.
    pub fn offset_ring(&mut self, ring: RingIndex, distances: &[f64]) -> Result<Vec<NodeIndex>, ReshapeError> {
        let r = self.ring_mut(ring).ok_or_else(ring_missing)?;
        if distances.len() != r.len() {
            return Err(edge_missing());
        }
        for &distance in distances {
            check_distance(distance)?;
        }
        let offset = offset_vertices(r, distances);
        if offset.collapsed {
            return Err(collapses());
        }
        r.vertices = offset.vertices;
        Ok(offset.edges.into_iter().map(node_index).collect())
    }

    /// Moves edge `edge` of ring `ring` by `distance` along its outward
    /// normal; the neighbouring edges keep their directions and stretch or
    /// shrink to meet it (EDT-010 offset edge). A parallel neighbour is
    /// joined by a new edge `distance` long. Returns the moved edge.
    pub fn offset_edge(&mut self, ring: RingIndex, edge: NodeIndex, distance: f64) -> Result<PartRef, ReshapeError> {
        let (r, i) = self.locate(ring, edge, edge_missing)?;
        let mut distances = vec![0.0; r.len()];
        distances[i] = distance;
        let edges = self.offset_ring(ring, &distances)?;
        Ok(PartRef::Edge { ring, index: edges[i] })
    }

    /// Moves every edge of ring `ring` by `distance` along its outward
    /// normal (EDT-010 offset all edges). Where the mitre construction of
    /// [`Self::offset_ring`] does not give a valid ring ([`validate_ring`]),
    /// because an edge collapses as when shrinking cuts off a narrow part,
    /// or edges cross as when growing closes a gap, geo's buffer computes
    /// the ring instead, and its edges keep the data of the edges they lie
    /// parallel to. Refused when that result is empty, falls apart into
    /// several rings or is not valid either.
    pub fn offset_all(&mut self, ring: RingIndex, distance: f64) -> Result<(), ReshapeError> {
        check_distance(distance)?;
        let r = self.ring_mut(ring).ok_or_else(ring_missing)?;
        let offset = offset_vertices(r, &vec![distance; r.len()]);
        let points: Vec<DVec2> = offset.vertices.iter().map(|v| v.point).collect();
        if !offset.collapsed && validate_ring(&points).is_ok() {
            r.vertices = offset.vertices;
            return Ok(());
        }
        let buffered = buffer_ring(r, distance)?;
        let points: Vec<DVec2> = buffered.points().collect();
        if validate_ring(&points).is_err() {
            return Err(collapses());
        }
        *r = buffered;
        Ok(())
    }

    /// Moves edge `edge` of ring `ring` by `delta` (EDT-009 stretch). With
    /// `keep_directions` the neighbouring edges keep their directions and
    /// the edge moves by the part of `delta` along its normal, as
    /// [`Self::offset_edge`]; otherwise both of its nodes move by `delta`.
    /// Returns the moved edge.
    pub fn move_edge(
        &mut self,
        ring: RingIndex,
        edge: NodeIndex,
        delta: DVec2,
        keep_directions: bool,
    ) -> Result<PartRef, ReshapeError> {
        if !delta.is_finite() {
            return Err(ReshapeError::Invalid(Message::new("model-error-invalid-distance")));
        }
        let (r, i) = self.locate(ring, edge, edge_missing)?;
        if keep_directions {
            let distance = delta.dot(outward(direction(r, i)));
            return self.offset_edge(ring, edge, distance);
        }
        let n = r.len();
        for k in [i, (i + 1) % n] {
            let to = r.vertices[k].point + delta;
            check_target(to)?;
        }
        for k in [i, (i + 1) % n] {
            r.vertices[k].point += delta;
        }
        Ok(PartRef::Edge { ring, index: edge })
    }

    /// Cuts the corner at node `index` of ring `ring` by a new edge from
    /// `distance` along the edge before it to `distance` along the edge
    /// after it (EDT-008 chamfer corner). `distance` must be positive and
    /// shorter than both edges by at least [`MIN_EDGE_LENGTH`]. Returns the new edge, which has default
    /// data.
    pub fn chamfer(&mut self, ring: RingIndex, index: NodeIndex, distance: f64) -> Result<PartRef, ReshapeError> {
        check_distance(distance)?;
        let (r, i) = self.locate(ring, index, node_missing)?;
        let n = r.len();
        let before = (i + n - 1) % n;
        let corner = r.vertices[i].point;
        let (to_before, to_after) = (
            r.vertices[before].point - corner,
            r.vertices[(i + 1) % n].point - corner,
        );
        // A chamfer that reaches the next node leaves an edge too short to keep.
        let longest = to_before.length().min(to_after.length()) - MIN_EDGE_LENGTH;
        if distance <= 0.0 || distance >= longest {
            return Err(ReshapeError::Invalid(Message::new("model-error-chamfer-length")));
        }
        let start = corner + distance * to_before.normalize();
        let end = corner + distance * to_after.normalize();
        r.vertices[i].point = end;
        r.vertices.insert(i, Vertex::new(start));
        Ok(PartRef::Edge {
            ring,
            index: node_index(i),
        })
    }
}

impl<E: EdgeData> Outline<E> {
    /// Applies `op` to `part` (EDT-008, EDT-009, EDT-010): the operations
    /// above, each on the parts it takes. A node takes [`ReshapeOp::MoveNode`],
    /// [`ReshapeOp::DeleteNode`] and [`ReshapeOp::Chamfer`]; an edge
    /// [`ReshapeOp::InsertNode`], [`ReshapeOp::MoveEdge`],
    /// [`ReshapeOp::OffsetEdge`], [`ReshapeOp::OffsetAll`] (of its ring),
    /// [`ReshapeOp::CurveEdge`] and [`ReshapeOp::Straighten`]; a whole ring
    /// [`ReshapeOp::OffsetAll`]; the outer ring as a whole the polygon
    /// operations [`ReshapeOp::Union`], [`ReshapeOp::Difference`] and
    /// [`ReshapeOp::AddHole`] (EDT-015, SLB-003), which act on all rings;
    /// a hole as a whole [`ReshapeOp::DeleteHole`]. Every other pairing is
    /// refused.
    ///
    /// Returns the part to select afterwards: the moved node or edge, the
    /// inserted node, the chamfer's edge, the offset ring; `None` after a
    /// node is deleted or all edges are offset from one of them, which may
    /// renumber the ring, and after a hole is deleted. After a union or a
    /// difference it is the outer ring, after [`ReshapeOp::AddHole`] the new
    /// hole. Curved edges arrive with arc geometry, so
    /// [`ReshapeOp::CurveEdge`] is refused, and [`ReshapeOp::Straighten`]
    /// leaves the straight edges of today as they are.
    pub fn reshape(&mut self, part: &PartRef, op: &ReshapeOp) -> Result<Option<PartRef>, ReshapeError> {
        match (*part, op.clone()) {
            (PartRef::Node { ring, index }, ReshapeOp::MoveNode { to }) => self.move_node(ring, index, to).map(Some),
            (PartRef::Node { ring, index }, ReshapeOp::DeleteNode) => self.delete_node(ring, index).map(|()| None),
            (PartRef::Node { ring, index }, ReshapeOp::Chamfer { distance }) => {
                self.chamfer(ring, index, distance).map(Some)
            }
            (PartRef::Edge { ring, index }, ReshapeOp::InsertNode { at }) => {
                self.insert_node(ring, index, at).map(Some)
            }
            (PartRef::Edge { ring, index }, ReshapeOp::MoveEdge { delta, keep_directions }) => {
                self.move_edge(ring, index, delta, keep_directions).map(Some)
            }
            (PartRef::Edge { ring, index }, ReshapeOp::OffsetEdge { distance }) => {
                self.offset_edge(ring, index, distance).map(Some)
            }
            (PartRef::Edge { ring, index }, ReshapeOp::OffsetAll { distance }) => {
                self.locate(ring, index, edge_missing)?;
                self.offset_all(ring, distance).map(|()| None)
            }
            (PartRef::Ring { ring }, ReshapeOp::OffsetAll { distance }) => {
                self.offset_all(ring, distance).map(|()| Some(*part))
            }
            (PartRef::Edge { ring, index }, ReshapeOp::CurveEdge { through }) => {
                check_target(through)?;
                self.locate(ring, index, edge_missing)?;
                Err(ReshapeError::Invalid(Message::new("model-error-curve-edge")))
            }
            (PartRef::Edge { ring, index }, ReshapeOp::Straighten) => {
                let (r, i) = self.locate(ring, index, edge_missing)?;
                r.vertices[i].next.shape = EdgeShape::Line;
                Ok(Some(*part))
            }
            (PartRef::Ring { ring: OUTER_RING }, ReshapeOp::Union { polygon }) => {
                self.union(&polygon).map(|()| Some(*part))
            }
            (PartRef::Ring { ring: OUTER_RING }, ReshapeOp::Difference { polygon }) => {
                self.difference(&polygon).map(|()| Some(*part))
            }
            (PartRef::Ring { ring: OUTER_RING }, ReshapeOp::AddHole { polygon }) => {
                self.add_hole(&polygon).map(|ring| Some(PartRef::Ring { ring }))
            }
            (PartRef::Ring { ring }, ReshapeOp::DeleteHole) => self.delete_hole(ring).map(|()| None),
            _ => Err(ReshapeError::Invalid(Message::new("model-error-reshape-part"))),
        }
    }
}

/// The ring a node, edge or ring part lies on.
fn ring_of(part: &PartRef) -> Option<RingIndex> {
    match *part {
        PartRef::Node { ring, .. } | PartRef::Edge { ring, .. } | PartRef::Ring { ring } => Some(ring),
        PartRef::Kind(_) => None,
    }
}

/// The ring and position of a node or edge part, `None` for any other.
fn ring_position(part: &PartRef) -> Option<(RingIndex, usize)> {
    match *part {
        PartRef::Node { ring, index } | PartRef::Edge { ring, index } => Some((ring, usize::try_from(index).ok()?)),
        PartRef::Ring { .. } | PartRef::Kind(_) => None,
    }
}

impl<E: EdgeData> Outline<E> {
    /// Applies `op` to every one of `parts` at once, each part addressed in
    /// the outline as it is before the call, as a selection of several
    /// parts of one element addresses them (EDT-008, EDT-009, EDT-010).
    /// Returns the part to select afterwards for each of `parts`, in its
    /// order, as [`Outline::reshape`] does for one, renumbered where a later
    /// operation shifted it (`None` where it no longer lies where the
    /// operation put it).
    ///
    /// Each part is first checked on its own against the outline as it is,
    /// so a missing or stale part, or one the operation does not take,
    /// refuses the whole call, leaving the outline as it was. Then:
    /// offsets of edges ([`ReshapeOp::OffsetEdge`], and
    /// [`ReshapeOp::MoveEdge`] keeping the directions) move all the edges
    /// of a ring in one [`Outline::offset_ring`], so that neighbouring
    /// edges meet as their moved lines do; [`ReshapeOp::OffsetAll`] offsets
    /// each ring once, however many of its parts are given; a translating
    /// [`ReshapeOp::MoveEdge`] moves every node of the given edges once,
    /// so that two edges sharing a node move it by the drag, not twice;
    /// [`ReshapeOp::DeleteHole`] removes the holes from the highest ring
    /// down, so that each is the hole it addressed; the
    /// other operations apply part by part from the highest ring and index
    /// down, so that a node they insert or remove does not renumber a part
    /// still to come. A part given twice is applied once.
    pub fn reshape_parts(&mut self, parts: &[PartRef], op: &ReshapeOp) -> Result<Vec<Option<PartRef>>, ReshapeError> {
        for part in parts {
            self.clone().reshape(part, op)?;
        }
        match *op {
            ReshapeOp::DeleteHole => {
                let mut rings: Vec<RingIndex> = parts.iter().filter_map(ring_of).collect();
                rings.sort_unstable_by(|a, b| b.cmp(a));
                rings.dedup();
                for ring in rings {
                    self.delete_hole(ring)?;
                }
                Ok(vec![None; parts.len()])
            }
            ReshapeOp::OffsetAll { distance } => {
                let mut done: Vec<RingIndex> = Vec::new();
                for ring in parts.iter().filter_map(ring_of) {
                    if !done.contains(&ring) {
                        self.offset_all(ring, distance)?;
                        done.push(ring);
                    }
                }
                Ok(parts
                    .iter()
                    .map(|part| matches!(part, PartRef::Ring { .. }).then_some(*part))
                    .collect())
            }
            ReshapeOp::OffsetEdge { .. }
            | ReshapeOp::MoveEdge {
                keep_directions: true, ..
            } => self.offset_edges(parts, op),
            ReshapeOp::MoveEdge {
                delta,
                keep_directions: false,
            } => {
                let mut moved: Vec<(RingIndex, usize)> = Vec::new();
                for (ring, i) in parts.iter().filter_map(ring_position) {
                    let n = self.ring(ring).map_or(0, Ring::len);
                    for node in [(ring, i), (ring, (i + 1) % n)] {
                        if !moved.contains(&node) {
                            moved.push(node);
                        }
                    }
                }
                for &(ring, i) in &moved {
                    if let Some(r) = self.ring_mut(ring) {
                        r.vertices[i].point += delta;
                    }
                }
                Ok(parts.iter().map(|part| Some(*part)).collect())
            }
            _ => {
                let mut order: Vec<usize> = (0..parts.len()).collect();
                order.sort_by_key(|&k| std::cmp::Reverse(ring_position(&parts[k])));
                let mut placed: Vec<Option<(PartRef, Vec<DVec2>)>> = vec![None; parts.len()];
                let mut applied: Vec<usize> = Vec::new();
                for k in order {
                    if let Some(&same) = applied.iter().find(|&&j| parts[j] == parts[k]) {
                        placed[k] = placed[same].clone();
                        continue;
                    }
                    let follow_up = self.reshape(&parts[k], op)?;
                    placed[k] = follow_up.and_then(|part| self.part_outline(&part).map(|points| (part, points)));
                    applied.push(k);
                }
                Ok(placed
                    .into_iter()
                    .map(|placed| placed.and_then(|(part, points)| self.find_part(part, &points)))
                    .collect())
            }
        }
    }

    /// Offsets the edges `parts` by the distance `op` gives each (EDT-010),
    /// all edges of a ring in one [`Outline::offset_ring`]. Returns each
    /// edge's new index.
    fn offset_edges(&mut self, parts: &[PartRef], op: &ReshapeOp) -> Result<Vec<Option<PartRef>>, ReshapeError> {
        let mut rings: Vec<(RingIndex, Vec<f64>)> = Vec::new();
        for (ring, i) in parts.iter().filter_map(ring_position) {
            let r = self.ring(ring).ok_or_else(ring_missing)?;
            let distance = match *op {
                ReshapeOp::OffsetEdge { distance } => distance,
                ReshapeOp::MoveEdge { delta, .. } => delta.dot(outward(direction(r, i))),
                _ => 0.0,
            };
            let len = r.len();
            let k = match rings.iter().position(|(other, _)| *other == ring) {
                Some(k) => k,
                None => {
                    rings.push((ring, vec![0.0; len]));
                    rings.len() - 1
                }
            };
            rings[k].1[i] = distance;
        }
        let mut renumbered: Vec<(RingIndex, Vec<NodeIndex>)> = Vec::with_capacity(rings.len());
        for (ring, distances) in rings {
            renumbered.push((ring, self.offset_ring(ring, &distances)?));
        }
        Ok(parts
            .iter()
            .map(|part| {
                let (ring, i) = ring_position(part)?;
                let (_, edges) = renumbered.iter().find(|(other, _)| *other == ring)?;
                Some(PartRef::Edge { ring, index: edges[i] })
            })
            .collect())
    }

    /// The part of the same sort and ring as `part` whose
    /// [`Outline::part_outline`] is `points`: `part` itself if it still
    /// is, otherwise the one a later operation renumbered it to.
    fn find_part(&self, part: PartRef, points: &[DVec2]) -> Option<PartRef> {
        let lies_there = |candidate: &PartRef| self.part_outline(candidate).is_some_and(|other| other == points);
        if let PartRef::Ring { .. } = part {
            return self.has_part(&part).then_some(part);
        }
        if lies_there(&part) {
            return Some(part);
        }
        let ring = ring_of(&part)?;
        self.part_refs()
            .into_iter()
            .filter(|candidate| {
                ring_of(candidate) == Some(ring) && std::mem::discriminant(candidate) == std::mem::discriminant(&part)
            })
            .find(lies_there)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{TestEdge, shell, tagged};
    use super::*;

    fn close(a: DVec2, b: DVec2) -> bool {
        a.distance(b) < 1e-9
    }

    fn assert_bounds<E: EdgeData>(ring: &Ring<E>, min: DVec2, max: DVec2) {
        let (lo, hi) = ring.bounds().expect("a ring with nodes");
        assert!(
            close(lo, min) && close(hi, max),
            "bounds {lo} {hi}, expected {min} {max}"
        );
    }

    fn assert_points<E: EdgeData>(ring: &Ring<E>, expected: &[DVec2]) {
        let points: Vec<DVec2> = ring.points().collect();
        assert_eq!(points.len(), expected.len(), "{points:?}");
        assert!(
            points.iter().zip(expected).all(|(&a, &b)| close(a, b)),
            "{points:?} != {expected:?}"
        );
    }

    /// A 10 x 4 m rectangle with a 0.4 m wide, 2 m long tab on its north
    /// edge, counter-clockwise: shrinking by 0.25 turns the tab's end edge
    /// inside out.
    fn tabbed<E: EdgeData>() -> Outline<E> {
        let outer = [
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 4.0),
            (5.2, 4.0),
            (5.2, 6.0),
            (4.8, 6.0),
            (4.8, 4.0),
            (0.0, 4.0),
        ];
        Outline::from_rings(outer.map(|(x, y)| DVec2::new(x, y)), Vec::<Vec<DVec2>>::new())
    }

    /// The operation tests, written once and run for every edge data type.
    /// The shell is 12 x 9 m with the stair hole at 6..9 x 1..2.2: the outer
    /// ring runs (0, 0), (12, 0), (12, 9), (0, 9), so its edge 2 is the
    /// north edge; the hole runs clockwise (6, 2.2), (9, 2.2), (9, 1),
    /// (6, 1), so its edge 0 is its north edge.
    mod ops {
        use super::*;

        /// EDT-010: the north edge moves 0.5 m out, the slab is 12 x 9.5 m
        /// with 4 nodes; a hole edge moves away from the material, into the
        /// hole.
        pub fn offset_edge_moves_one_edge_along_its_outward_normal<E: EdgeData>() {
            let mut outline: Outline<E> = shell();
            let part = outline.offset_edge(0, 2, 0.5).expect("offsets");
            assert_eq!(part, PartRef::Edge { ring: 0, index: 2 });
            assert_eq!(outline.outer().len(), 4);
            assert_bounds(outline.outer(), DVec2::ZERO, DVec2::new(12.0, 9.5));
            assert_eq!(outline.holes()[0], shell::<E>().holes()[0], "the hole stays");

            let mut outline: Outline<E> = shell();
            outline.offset_edge(1, 0, 0.5).expect("offsets the hole edge");
            assert_eq!(outline.holes()[0].len(), 4);
            assert_bounds(&outline.holes()[0], DVec2::new(6.0, 1.0), DVec2::new(9.0, 1.7));
            assert!(
                (outline.area() - (108.0 - 3.0 * 0.7)).abs() < 1e-9,
                "{}",
                outline.area()
            );
        }

        /// EDT-010: a neighbour parallel to the offset edge is joined by a
        /// new edge as long as the offset.
        pub fn offset_edge_joins_a_parallel_neighbour<E: EdgeData>() {
            let outer = [(0.0, 0.0), (6.0, 0.0), (12.0, 0.0), (12.0, 9.0), (0.0, 9.0)];
            let mut outline: Outline<E> =
                Outline::from_rings(outer.map(|(x, y)| DVec2::new(x, y)), Vec::<Vec<DVec2>>::new());
            let part = outline.offset_edge(0, 0, 0.5).expect("offsets");
            assert_eq!(part, PartRef::Edge { ring: 0, index: 0 });
            let expected = [
                (0.0, -0.5),
                (6.0, -0.5),
                (6.0, 0.0),
                (12.0, 0.0),
                (12.0, 9.0),
                (0.0, 9.0),
            ];
            assert_points(outline.outer(), &expected.map(|(x, y)| DVec2::new(x, y)));
            let joint = outline.outer().edge(1);
            assert!((joint.start.distance(joint.end) - 0.5).abs() < 1e-12);
        }

        /// EDT-010: shrinking all edges by 0.25 m gives 11.5 x 8.5 m; on the
        /// hole the same distance enlarges the hole and leaves the outline.
        pub fn offset_all_moves_every_edge_of_one_ring<E: EdgeData>() {
            let mut outline: Outline<E> = shell();
            outline.offset_all(0, -0.25).expect("offsets");
            assert_eq!(outline.outer().len(), 4);
            assert_bounds(outline.outer(), DVec2::splat(0.25), DVec2::new(11.75, 8.75));
            assert_eq!(outline.holes()[0], shell::<E>().holes()[0]);

            let mut outline: Outline<E> = shell();
            outline.offset_all(1, -0.25).expect("offsets the hole");
            assert_eq!(outline.outer(), shell::<E>().outer());
            assert_bounds(&outline.holes()[0], DVec2::new(5.75, 0.75), DVec2::new(9.25, 2.45));
            assert!(!outline.holes()[0].is_counter_clockwise(), "still a hole");
        }

        /// EDT-008: moving a node moves exactly that vertex.
        pub fn move_node_moves_exactly_one_vertex<E: EdgeData>() {
            for (ring, index) in [(0, 2), (1, 1)] {
                let mut outline: Outline<E> = shell();
                let before = outline.clone();
                let to = DVec2::new(10.5, 8.5);
                let part = outline.move_node(ring, index, to).expect("moves");
                assert_eq!(part, PartRef::Node { ring, index });
                assert_eq!(outline.ring(ring).expect("ring").node(index), to);
                let changed: Vec<(RingIndex, usize)> = outline
                    .indexed_rings()
                    .flat_map(|(r, ring)| {
                        let old = before.ring(r).expect("same rings");
                        (0..ring.len())
                            .filter(move |&i| ring.vertices[i] != old.vertices[i])
                            .map(move |i| (r, i))
                    })
                    .collect();
                assert_eq!(changed, [(ring, index as usize)]);
            }
        }

        /// EDT-008: the new node lies on the addressed edge and is returned
        /// for the selection; inserting into the closing edge appends.
        pub fn insert_node_adds_a_vertex_on_the_edge<E: EdgeData>() {
            let mut outline: Outline<E> = shell();
            let part = outline.insert_node(0, 0, DVec2::new(5.0, 0.0)).expect("inserts");
            assert_eq!(part, PartRef::Node { ring: 0, index: 1 });
            let expected = [(0.0, 0.0), (5.0, 0.0), (12.0, 0.0), (12.0, 9.0), (0.0, 9.0)];
            assert_points(outline.outer(), &expected.map(|(x, y)| DVec2::new(x, y)));

            let part = outline
                .insert_node(0, 4, DVec2::new(0.0, 4.0))
                .expect("inserts into the closing edge");
            assert_eq!(part, PartRef::Node { ring: 0, index: 5 });
            assert_eq!(outline.outer().edge(5).end, DVec2::ZERO);

            let part = outline
                .insert_node(1, 0, DVec2::new(7.0, 2.2))
                .expect("inserts into the hole");
            assert_eq!(part, PartRef::Node { ring: 1, index: 1 });
            assert_eq!(outline.holes()[0].len(), 5);
            assert!((outline.area() - 104.4).abs() < 1e-9, "nodes on edges change no area");
        }

        /// EDT-008, EDT-018: a ring keeps three nodes; a fourth can go.
        pub fn delete_node_keeps_three_nodes<E: EdgeData>() {
            let triangle = [DVec2::ZERO, DVec2::new(4.0, 0.0), DVec2::new(0.0, 3.0)];
            let mut outline: Outline<E> = Outline::from_rings(triangle, Vec::<Vec<DVec2>>::new());
            let error = outline.delete_node(0, 1).expect_err("a triangle keeps its nodes");
            assert_eq!(error, ReshapeError::Invalid(Message::new("model-error-polygon-points")));
            assert_eq!(outline.outer().len(), 3);

            let mut outline: Outline<E> = shell();
            outline.delete_node(1, 0).expect("deletes a hole node");
            let expected = [(9.0, 2.2), (9.0, 1.0), (6.0, 1.0)];
            assert_points(&outline.holes()[0], &expected.map(|(x, y)| DVec2::new(x, y)));
        }

        /// EDT-008: a 1 m chamfer replaces the corner by two nodes 1 m along
        /// both edges; it must be shorter than both edges.
        pub fn chamfer_replaces_a_corner_by_two_nodes<E: EdgeData>() {
            let mut outline: Outline<E> = shell();
            let part = outline.chamfer(0, 1, 1.0).expect("chamfers");
            assert_eq!(part, PartRef::Edge { ring: 0, index: 1 });
            let expected = [(0.0, 0.0), (11.0, 0.0), (12.0, 1.0), (12.0, 9.0), (0.0, 9.0)];
            assert_points(outline.outer(), &expected.map(|(x, y)| DVec2::new(x, y)));

            let mut outline: Outline<E> = shell();
            outline.chamfer(1, 0, 1.0).expect("chamfers a hole corner");
            let expected = [(6.0, 1.2), (7.0, 2.2), (9.0, 2.2), (9.0, 1.0), (6.0, 1.0)];
            assert_points(&outline.holes()[0], &expected.map(|(x, y)| DVec2::new(x, y)));

            let mut outline: Outline<E> = shell();
            for distance in [1.2, 2.0, 0.0, -0.5] {
                let error = outline.chamfer(1, 0, distance).expect_err("too long or not positive");
                assert_eq!(error, ReshapeError::Invalid(Message::new("model-error-chamfer-length")));
            }
            assert_eq!(outline, shell());
        }

        /// EDT-009: dragging an edge with keep_directions moves it along its
        /// normal and keeps the neighbours' directions; without, both nodes
        /// move by the whole delta.
        pub fn move_edge_keeps_or_translates<E: EdgeData>() {
            let mut outline: Outline<E> = shell();
            let before: Vec<DVec2> = outline
                .outer()
                .segments()
                .map(|s| (s.end - s.start).normalize())
                .collect();
            let part = outline.move_edge(0, 1, DVec2::new(0.7, 3.0), true).expect("moves");
            assert_eq!(part, PartRef::Edge { ring: 0, index: 1 });
            let after: Vec<DVec2> = outline
                .outer()
                .segments()
                .map(|s| (s.end - s.start).normalize())
                .collect();
            assert!(before.iter().zip(&after).all(|(&a, &b)| close(a, b)), "directions kept");
            assert_bounds(outline.outer(), DVec2::ZERO, DVec2::new(12.7, 9.0));

            let mut outline: Outline<E> = shell();
            outline
                .move_edge(0, 1, DVec2::new(0.7, 3.0), false)
                .expect("translates");
            let expected = [(0.0, 0.0), (12.7, 3.0), (12.7, 12.0), (0.0, 9.0)];
            assert_points(outline.outer(), &expected.map(|(x, y)| DVec2::new(x, y)));
        }

        /// EDT-010: shrinking the tabbed rectangle by 0.25 m turns the tab's
        /// 0.4 m end inside out; the buffer fallback drops the tab and gives
        /// a valid 9.5 x 3.5 m ring. Growing a notched one closes the notch.
        pub fn offset_all_falls_back_to_the_buffer<E: EdgeData>() {
            let mut outline: Outline<E> = tabbed();
            let error = outline
                .offset_ring(0, &[-0.25; 8])
                .expect_err("the mitre collapses the tab");
            assert_eq!(error, collapses());
            assert_eq!(outline, tabbed(), "unchanged");

            outline.offset_all(0, -0.25).expect("the buffer offsets");
            let ring = outline.outer();
            assert_eq!(ring.len(), 4, "{ring:?}");
            assert!(ring.is_counter_clockwise());
            assert_bounds(ring, DVec2::splat(0.25), DVec2::new(9.75, 3.75));
            let points: Vec<DVec2> = ring.points().collect();
            assert!(validate_ring(&points).is_ok());

            // Growing closes a 0.4 m wide notch in the north edge.
            let notched = [
                (0.0, 0.0),
                (10.0, 0.0),
                (10.0, 4.0),
                (5.2, 4.0),
                (5.2, 2.0),
                (4.8, 2.0),
                (4.8, 4.0),
                (0.0, 4.0),
            ];
            let mut outline: Outline<E> =
                Outline::from_rings(notched.map(|(x, y)| DVec2::new(x, y)), Vec::<Vec<DVec2>>::new());
            outline.offset_all(0, 0.25).expect("the buffer offsets");
            assert_eq!(outline.outer().len(), 4, "{:?}", outline.outer());
            assert_bounds(outline.outer(), DVec2::splat(-0.25), DVec2::new(10.25, 4.25));
        }

        /// EDT-010: an offset that leaves nothing or several pieces is
        /// refused and changes nothing.
        pub fn offset_all_refuses_empty_and_split_results<E: EdgeData>() {
            let mut outline: Outline<E> = shell();
            assert_eq!(outline.offset_all(0, -5.0), Err(collapses()));
            assert_eq!(outline, shell());

            // Two 4 x 4 m squares joined by a 0.4 m wide bridge.
            let dumbbell = [
                (0.0, 0.0),
                (4.0, 0.0),
                (4.0, 1.8),
                (6.0, 1.8),
                (6.0, 0.0),
                (10.0, 0.0),
                (10.0, 4.0),
                (6.0, 4.0),
                (6.0, 2.2),
                (4.0, 2.2),
                (4.0, 4.0),
                (0.0, 4.0),
            ];
            let mut outline: Outline<E> =
                Outline::from_rings(dumbbell.map(|(x, y)| DVec2::new(x, y)), Vec::<Vec<DVec2>>::new());
            let before = outline.clone();
            assert_eq!(outline.offset_all(0, -0.5), Err(collapses()));
            assert_eq!(outline, before);
        }

        /// An offset that turns a neighbouring edge inside out is refused.
        pub fn offset_edge_refuses_to_collapse_a_neighbour<E: EdgeData>() {
            let mut outline: Outline<E> = shell();
            assert_eq!(outline.offset_edge(1, 0, 1.5), Err(collapses()));
            assert_eq!(outline, shell());
        }

        /// Stale indices from the user interface are reported, not wrapped.
        pub fn stale_indices_are_not_found<E: EdgeData>() {
            let mut outline: Outline<E> = shell();
            let node = ReshapeError::NotFound(Message::new("model-error-node-missing"));
            let edge = ReshapeError::NotFound(Message::new("model-error-edge-missing"));
            let ring = ReshapeError::NotFound(Message::new("model-error-ring-missing"));
            assert_eq!(outline.move_node(0, 4, DVec2::ONE), Err(node.clone()));
            assert_eq!(outline.delete_node(1, 7), Err(node.clone()));
            assert_eq!(outline.chamfer(0, NodeIndex::MAX, 0.5), Err(node));
            assert_eq!(outline.insert_node(0, 4, DVec2::ONE), Err(edge.clone()));
            assert_eq!(outline.offset_edge(1, 4, 0.1), Err(edge.clone()));
            assert_eq!(outline.move_edge(0, 9, DVec2::ONE, true), Err(edge.clone()));
            assert_eq!(outline.offset_ring(0, &[0.1; 3]), Err(edge));
            assert_eq!(outline.offset_all(2, 0.1), Err(ring.clone()));
            assert_eq!(outline.move_node(2, 0, DVec2::ONE), Err(ring));
            assert_eq!(outline, shell());
        }

        /// Distances and points that are not finite are refused.
        pub fn non_finite_inputs_are_refused<E: EdgeData>() {
            let mut outline: Outline<E> = shell();
            let distance = ReshapeError::Invalid(Message::new("model-error-invalid-distance"));
            assert_eq!(outline.offset_all(0, f64::NAN), Err(distance.clone()));
            assert_eq!(outline.offset_edge(0, 0, f64::INFINITY), Err(distance.clone()));
            assert_eq!(outline.chamfer(0, 0, f64::NAN), Err(distance.clone()));
            assert_eq!(outline.move_edge(0, 0, DVec2::new(f64::NAN, 0.0), false), Err(distance));
            assert!(matches!(
                outline.move_node(0, 0, DVec2::new(f64::INFINITY, 0.0)),
                Err(ReshapeError::Invalid(_))
            ));
            assert_eq!(outline, shell());
        }
    }

    /// Runs every operation test for one edge data type.
    macro_rules! op_tests {
        ($module:ident, $edge:ty, [$($test:ident),* $(,)?]) => {
            mod $module {
                $(
                    #[test]
                    fn $test() {
                        super::ops::$test::<$edge>();
                    }
                )*
            }
        };
    }

    macro_rules! all_op_tests {
        ($module:ident, $edge:ty) => {
            op_tests!(
                $module,
                $edge,
                [
                    offset_edge_moves_one_edge_along_its_outward_normal,
                    offset_edge_joins_a_parallel_neighbour,
                    offset_all_moves_every_edge_of_one_ring,
                    move_node_moves_exactly_one_vertex,
                    insert_node_adds_a_vertex_on_the_edge,
                    delete_node_keeps_three_nodes,
                    chamfer_replaces_a_corner_by_two_nodes,
                    move_edge_keeps_or_translates,
                    offset_all_falls_back_to_the_buffer,
                    offset_all_refuses_empty_and_split_results,
                    offset_edge_refuses_to_collapse_a_neighbour,
                    stale_indices_are_not_found,
                    non_finite_inputs_are_refused,
                ]
            );
        };
    }

    all_op_tests!(without_data, ());
    all_op_tests!(with_test_edges, crate::outline::tests::TestEdge);

    fn tags(ring: &Ring<TestEdge>) -> Vec<u32> {
        ring.vertices.iter().map(|v| v.next.data.tag).collect()
    }

    /// NFR-USE-002: inserting a node gives both halves the edge's data,
    /// deleting one keeps the data of the edge before it (the defaults of
    /// EdgeData::split and merge).
    #[test]
    fn edge_data_survives_insert_and_delete() {
        let mut outline = tagged(shell());
        outline.insert_node(0, 1, DVec2::new(12.0, 4.0)).expect("inserts");
        assert_eq!(tags(outline.outer()), [0, 1, 1, 2, 3]);
        outline.delete_node(0, 2).expect("deletes the new node");
        assert_eq!(tags(outline.outer()), [0, 1, 2, 3]);
        outline.delete_node(1, 0).expect("deletes a hole node");
        assert_eq!(
            tags(&outline.holes()[0]),
            [101, 102, 103],
            "hole edge 3 merged into the first"
        );
    }

    /// Edge data that splits and merges in a way the tests can trace.
    #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
    struct Traced(Vec<u32>);

    impl EdgeData for Traced {
        fn split(&self) -> (Self, Self) {
            let mut second = self.clone();
            second.0.push(2);
            (self.clone(), second)
        }

        fn merge(first: &Self, second: &Self) -> Self {
            Traced([first.0.as_slice(), second.0.as_slice()].concat())
        }
    }

    /// A kind that overrides EdgeData::split and merge gets its halves and
    /// its merged edge.
    #[test]
    fn insert_and_delete_use_the_kinds_split_and_merge() {
        let mut outline: Outline<Traced> = shell();
        for (i, vertex) in outline.rings[0].vertices.iter_mut().enumerate() {
            vertex.next.data = Traced(vec![10 * i as u32]);
        }
        outline.insert_node(0, 1, DVec2::new(12.0, 4.0)).expect("inserts");
        let data: Vec<Traced> = outline.outer().vertices.iter().map(|v| v.next.data.clone()).collect();
        assert_eq!(data[1..3], [Traced(vec![10]), Traced(vec![10, 2])]);
        outline.delete_node(0, 3).expect("deletes");
        assert_eq!(outline.outer().vertices[2].next.data, Traced(vec![10, 2, 20]));
    }

    /// Offsets and chamfers keep each edge's data on its edge; new edges
    /// get default data, and the buffer fallback maps data by direction.
    #[test]
    fn edge_data_follows_offsets_and_chamfers() {
        let mut outline = tagged(shell());
        outline.offset_all(0, 0.5).expect("offsets");
        outline.offset_edge(1, 2, 0.2).expect("offsets a hole edge");
        assert_eq!(tags(outline.outer()), [0, 1, 2, 3]);
        assert_eq!(tags(&outline.holes()[0]), [100, 101, 102, 103]);

        let mut outline = tagged(shell());
        outline.chamfer(0, 2, 1.0).expect("chamfers");
        assert_eq!(
            tags(outline.outer()),
            [0, 1, 0, 2, 3],
            "the chamfer edge has default data"
        );

        let outer = [(0.0, 0.0), (6.0, 0.0), (12.0, 0.0), (12.0, 9.0), (0.0, 9.0)];
        let mut outline = tagged(Outline::from_rings(
            outer.map(|(x, y)| DVec2::new(x, y)),
            Vec::<Vec<DVec2>>::new(),
        ));
        outline.offset_edge(0, 0, 0.5).expect("offsets");
        assert_eq!(
            tags(outline.outer()),
            [0, 0, 1, 2, 3, 4],
            "the connecting edge has default data"
        );

        let mut outline = tagged(tabbed());
        outline.offset_all(0, -0.25).expect("the buffer offsets");
        let ring = outline.outer();
        let south = ring
            .segments()
            .find(|s| s.start.y < 1.0 && s.end.y < 1.0)
            .expect("a south edge");
        assert_eq!(south.edge.data.tag, 0);
        let north = ring
            .segments()
            .find(|s| s.start.y > 3.0 && s.end.y > 3.0)
            .expect("a north edge");
        assert!([2, 6].contains(&north.edge.data.tag), "{}", north.edge.data.tag);
        let tags = tags(ring);
        assert!(
            tags.contains(&1) && tags.contains(&7),
            "east and west keep theirs: {tags:?}"
        );
    }

    /// The command journal records the operations: every variant round-trips
    /// through JSON.
    #[test]
    fn every_reshape_op_survives_a_json_round_trip() {
        let third = 1.0 / 3.0;
        let ops = [
            ReshapeOp::MoveNode {
                to: DVec2::new(third, -2.5),
            },
            ReshapeOp::InsertNode {
                at: DVec2::new(1e5 - third, 0.1 + 0.2),
            },
            ReshapeOp::DeleteNode,
            ReshapeOp::MoveEdge {
                delta: DVec2::new(0.7, -third),
                keep_directions: true,
            },
            ReshapeOp::MoveEdge {
                delta: DVec2::new(-1.0, 0.0),
                keep_directions: false,
            },
            ReshapeOp::OffsetEdge { distance: 0.5 },
            ReshapeOp::OffsetAll { distance: -0.25 },
            ReshapeOp::Chamfer { distance: third },
            ReshapeOp::CurveEdge {
                through: DVec2::new(6.0, 9.0 + third),
            },
            ReshapeOp::Straighten,
            ReshapeOp::Union {
                polygon: vec![DVec2::new(third, 0.1 + 0.2), DVec2::new(1e5 - third, 0.0), DVec2::ONE],
            },
            ReshapeOp::Difference {
                polygon: vec![DVec2::ZERO, DVec2::new(third, 0.0), DVec2::new(0.0, 0.7)],
            },
            ReshapeOp::AddHole {
                polygon: vec![DVec2::ONE, DVec2::new(2.0, 1.0), DVec2::new(1.5, 2.0 + third)],
            },
            ReshapeOp::DeleteHole,
        ];
        for op in ops {
            let json = serde_json::to_string(&op).expect("serialises");
            assert_eq!(
                serde_json::from_str::<ReshapeOp>(&json).expect("deserialises"),
                op,
                "{json}"
            );
        }
    }
}
