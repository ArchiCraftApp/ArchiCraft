//! Walls that follow an offset wall (WAL-033): [`ReshapeOp::OffsetWall`]
//! with `keep_joined` moves the walls joined to the offset walls along with
//! them, so their junctions stay closed.
//!
//! Joins are found the way the geometry's junctions are, from
//! reference-line contact within [`MODEL_TOLERANCE`] between walls of one
//! storey, on the walls as they were before the command:
//!
//! * A wall with an end at an end of an offset wall (an L junction, or a
//!   node of several walls) gets that end moved to where its own reference
//!   line meets the offset line. Where it is the offset wall's only joined
//!   wall at that end, the offset wall's end slides along the offset line to
//!   the same point, so both ends are bit-identical and the junction stays
//!   closed even when the walls are not at right angles.
//! * A wall with an end on an offset wall's line, away from its ends (a T
//!   stem), gets that end extended or trimmed onto the offset line.
//! * An offset wall whose end stands on exactly one other wall's line (it
//!   is a T stem itself) slides that end along the offset line onto that
//!   line.
//!
//! A joined wall parallel to the offset wall cannot reach the offset line:
//! it stays as it is and [`CommandNote::NotFollowed`] says so. Where two
//! offset walls are joined, both use each other's offset line, and the
//! meeting point is computed in the order of their identities, so both get
//! the same bits. A wall the follow would turn around is refused.
//!
//! [`ReshapeOp::OffsetWall`]: crate::outline::ReshapeOp::OffsetWall

use std::collections::HashMap;

use glam::DVec2;
use indexmap::IndexMap;

use crate::command::{CommandError, CommandNote, element_invalid};
use crate::element::Element;
use crate::ids::{ElementId, StoreyId};
use crate::kinds::Wall;
use crate::message::Message;
use crate::project::Project;
use crate::tolerance::{MODEL_TOLERANCE, coincident, is_parallel, near_zero};
use crate::validate::point_segment_distance;

/// An end of a wall: its start (`false`) or its end (`true`).
type End = (ElementId, bool);

fn endpoint(wall: &Wall, at_end: bool) -> DVec2 {
    if at_end { wall.end } else { wall.start }
}

/// Whether `p` lies on the reference line of `wall` away from its ends.
fn on_body(p: DVec2, wall: &Wall) -> bool {
    !coincident(p, wall.start)
        && !coincident(p, wall.end)
        && point_segment_distance(p, wall.start, wall.end) < MODEL_TOLERANCE
}

/// Where the line through `a` meets the line through `b`, as a point on the
/// line through `a`; `None` where they are parallel.
fn meet(a: &Wall, b: &Wall) -> Option<DVec2> {
    let (u, v) = (a.direction(), b.direction());
    let denom = u.perp_dot(v);
    if near_zero(denom, 1.0) {
        return None;
    }
    let t = (b.start - a.start).perp_dot(v) / denom;
    Some(a.start + u * t)
}

/// The walls of one storey, as they were and as the offset leaves them.
struct Walls<'a> {
    before: Vec<(ElementId, &'a Wall)>,
    /// The offset walls after the offset, by identity.
    offset: HashMap<ElementId, Wall>,
}

impl Walls<'_> {
    /// The wall `id` as the follow sees it: offset if it is an offset wall.
    fn current(&self, id: ElementId, before: &Wall) -> Wall {
        self.offset.get(&id).cloned().unwrap_or_else(|| before.clone())
    }

    /// Where the offset wall `id` meets the wall `other`, both as the offset
    /// leaves them: on the offset line of `id`, or, between two offset
    /// walls, in the order of their identities.
    fn meeting(&self, id: ElementId, other: ElementId, other_before: &Wall) -> Option<DVec2> {
        let line = &self.offset[&id];
        let other_line = self.current(other, other_before);
        if self.offset.contains_key(&other) && other < id {
            meet(&other_line, line)
        } else {
            meet(line, &other_line)
        }
    }
}

/// Moves the walls joined to the offset walls of `elements` onto their
/// offset lines, adding each changed wall to `elements` after the offset
/// ones, and slides the offset walls' own ends where that keeps a junction
/// closed (see the module documentation). `elements` holds the elements of
/// a reshape with [`crate::outline::ReshapeOp::OffsetWall`], already offset;
/// those that are not walls are left alone. The command validates every
/// element afterwards and refuses locked ones (ELM-013).
pub(crate) fn follow_offset(
    project: &Project,
    elements: &mut IndexMap<ElementId, Element>,
    notes: &mut Vec<CommandNote>,
) -> Result<(), CommandError> {
    let offset_walls: Vec<(ElementId, StoreyId)> = elements
        .values()
        .filter(|e| e.as_wall().is_some())
        .map(|e| (e.id, e.storey))
        .collect();
    let mut ends: IndexMap<End, DVec2> = IndexMap::new();
    let mut not_followed: Vec<ElementId> = Vec::new();
    for &(id, storey) in &offset_walls {
        let walls = Walls {
            before: project
                .elements
                .values()
                .filter(|e| e.storey == storey)
                .filter_map(|e| e.as_wall().map(|w| (e.id, w)))
                .collect(),
            offset: elements
                .values()
                .filter(|e| e.storey == storey)
                .filter_map(|e| e.as_wall().map(|w| (e.id, w.clone())))
                .collect(),
        };
        let Some(old) = project.element(id).and_then(Element::as_wall) else {
            continue;
        };
        let others = || walls.before.iter().filter(move |(other, _)| *other != id);
        for at_end in [false, true] {
            let p = endpoint(old, at_end);
            let mut joined: Vec<DVec2> = Vec::new();
            let mut stands_on: Vec<(ElementId, &Wall)> = Vec::new();
            for &(other, wall) in others() {
                if on_body(p, wall) {
                    stands_on.push((other, wall));
                }
                for other_at_end in [false, true] {
                    if !coincident(endpoint(wall, other_at_end), p) {
                        continue;
                    }
                    if is_parallel(old.direction(), wall.direction()) {
                        not_followed.push(other);
                        continue;
                    }
                    let Some(at) = walls.meeting(id, other, wall) else {
                        continue;
                    };
                    joined.push(at);
                    if !walls.offset.contains_key(&other) {
                        ends.insert((other, other_at_end), at);
                    }
                }
            }
            let slide_to = match (joined.as_slice(), stands_on.as_slice()) {
                ([at], []) => Some(*at),
                ([], [(other, wall)]) if !is_parallel(old.direction(), wall.direction()) => {
                    walls.meeting(id, *other, wall)
                }
                _ => None,
            };
            if let Some(at) = slide_to {
                ends.insert((id, at_end), at);
            }
        }
        // T stems standing on the offset wall.
        for &(other, wall) in others() {
            if walls.offset.contains_key(&other) {
                continue;
            }
            for other_at_end in [false, true] {
                if !on_body(endpoint(wall, other_at_end), old) {
                    continue;
                }
                if is_parallel(old.direction(), wall.direction()) {
                    not_followed.push(other);
                } else if let Some(at) = walls.meeting(id, other, wall) {
                    ends.insert((other, other_at_end), at);
                }
            }
        }
    }
    for ((id, at_end), at) in ends {
        if !elements.contains_key(&id) {
            let Some(element) = project.element(id) else {
                continue;
            };
            elements.insert(id, element.clone());
        }
        if let Some(wall) = elements.get_mut(&id).and_then(Element::as_wall_mut) {
            if at_end {
                wall.end = at;
            } else {
                wall.start = at;
            }
        }
    }
    for element in elements.values() {
        let (Some(after), Some(before)) = (
            element.as_wall(),
            project.element(element.id).and_then(Element::as_wall),
        ) else {
            continue;
        };
        if (after.end - after.start).dot(before.end - before.start) <= 0.0 {
            return Err(element_invalid(
                element,
                Message::new("model-error-joined-wall-reversed"),
            ));
        }
    }
    not_followed.sort();
    not_followed.dedup();
    notes.extend(
        not_followed
            .into_iter()
            .filter(|id| !elements.contains_key(id))
            .map(|element| CommandNote::NotFollowed { element }),
    );
    Ok(())
}
