//! Chains of walls joined end to end and their offset copies (EDT-023,
//! EDT-010).
//!
//! Walls chain where their reference lines meet end to end: wall ends of one
//! storey closer than [`MODEL_TOLERANCE`](crate::tolerance::MODEL_TOLERANCE) form a node ([`Welder`]), as the
//! L junctions of the geometry's footprints are found. A node of exactly two
//! wall ends continues a chain through it; every other node ends the chains
//! that reach it: a free end, a T stem standing on another wall's reference
//! line away from its ends, and a node of three or more walls. Only the
//! walls asked for count, so two of them chain through a node where a wall
//! that was not asked for also ends.
//!
//! A chain runs in the direction of its first wall asked for, from one free
//! end to the other, or round from that wall for a closed chain; walls drawn
//! the other way round are marked reversed. Its offset copy moves every
//! wall's reference line to the left of the chain's direction with a mitred
//! offset of the chain's polyline ([`offset_polyline`]): each node of the
//! copy is computed once and shared by the copies on either side, so their
//! ends are bit-identical and the geometry's contact test joins them again
//! (EDT-023). Each copy keeps its source's direction, so its exterior side
//! stays on the same side as its source's.

use std::collections::{HashMap, HashSet};

use glam::DVec2;

use crate::element::Element;
use crate::ids::{ElementId, StoreyId};
use crate::kinds::Wall;
use crate::message::Message;
use crate::outline::{ReshapeError, offset_polyline};
use crate::project::Project;
use crate::tolerance::{Welder, coincident};

/// A wall in a [`WallChain`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChainWall {
    pub id: ElementId,
    /// Whether the wall runs against the chain, from its end to its start.
    pub reversed: bool,
}

impl ChainWall {
    /// The wall's end the chain enters it at, and the end it leaves it at.
    fn ends(self, wall: &Wall) -> (DVec2, DVec2) {
        if self.reversed {
            (wall.end, wall.start)
        } else {
            (wall.start, wall.end)
        }
    }
}

/// Walls joined end to end, in order along the chain (EDT-023).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WallChain {
    pub walls: Vec<ChainWall>,
    /// Whether the last wall joins the first, closing the chain into a ring.
    pub closed: bool,
}

impl WallChain {
    /// The copies of the chain's walls at `distance` to the left of the
    /// chain's direction, a negative distance to the right, in the order of
    /// [`WallChain::walls`] (EDT-010, EDT-023): each source wall with its
    /// reference line moved and every other parameter kept, consecutive
    /// copies sharing their node bitwise (see the module documentation).
    /// Where two consecutive walls are parallel their copies keep their own
    /// lines, which meet only if the walls run the same way. Not validated
    /// yet. Refused when a wall of the chain is not in `project`, for a
    /// distance that is not finite, and when the offset turns a wall around
    /// ([`offset_polyline`]).
    pub fn offset_copies(&self, project: &Project, distance: f64) -> Result<Vec<Wall>, ReshapeError> {
        let walls = self
            .walls
            .iter()
            .map(|link| {
                project
                    .element(link.id)
                    .and_then(Element::as_wall)
                    .ok_or_else(|| ReshapeError::NotFound(Message::new("model-error-element-not-found")))
            })
            .collect::<Result<Vec<&Wall>, _>>()?;
        let mut points: Vec<DVec2> = self
            .walls
            .iter()
            .zip(&walls)
            .map(|(link, wall)| link.ends(wall).0)
            .collect();
        if !self.closed
            && let (Some(link), Some(wall)) = (self.walls.last(), walls.last())
        {
            points.push(link.ends(wall).1);
        }
        // The outward normal of offset_polyline lies on the right.
        let offset = offset_polyline(&points, self.closed, &vec![-distance; walls.len()])?;
        Ok(self
            .walls
            .iter()
            .zip(walls)
            .enumerate()
            .filter_map(|(k, (link, wall))| {
                let [start, end] = offset.segment(k)?;
                let (start, end) = if link.reversed { (end, start) } else { (start, end) };
                Some(Wall {
                    start,
                    end,
                    ..wall.clone()
                })
            })
            .collect())
    }
}

/// A node of the chain graph: a group of coincident wall ends on a storey.
type Node = (StoreyId, usize);

/// An end of the wall with an index into the walls asked for: its start
/// (`false`) or its end (`true`).
type End = (usize, bool);

/// The walls asked for and the nodes their ends form.
struct Graph<'a> {
    walls: Vec<(ElementId, &'a Wall)>,
    /// The node of each wall's start and end; `None` for both ends of a wall
    /// whose ends coincide, which joins nothing.
    nodes: Vec<Option<[Node; 2]>>,
    ends_at: HashMap<Node, Vec<End>>,
}

impl<'a> Graph<'a> {
    fn new(project: &'a Project, ids: &[ElementId]) -> Self {
        let mut seen = HashSet::new();
        let mut walls = Vec::new();
        let mut storeys = Vec::new();
        for &id in ids {
            let Some(element) = project.element(id) else {
                continue;
            };
            if let Some(wall) = element.as_wall()
                && seen.insert(id)
            {
                walls.push((id, wall));
                storeys.push(element.storey);
            }
        }
        let mut welders: HashMap<StoreyId, Welder<DVec2>> = HashMap::new();
        let mut ends_at: HashMap<Node, Vec<End>> = HashMap::new();
        let nodes = walls
            .iter()
            .zip(storeys)
            .enumerate()
            .map(|(i, ((_, wall), storey))| {
                if coincident(wall.start, wall.end) {
                    return None;
                }
                let welder = welders.entry(storey).or_default();
                let nodes = [wall.start, wall.end].map(|p| (storey, welder.weld(p)));
                for (at_end, node) in [false, true].into_iter().zip(nodes) {
                    ends_at.entry(node).or_default().push((i, at_end));
                }
                Some(nodes)
            })
            .collect();
        Self { walls, nodes, ends_at }
    }

    /// The other wall end at the node of `end`, if that node joins exactly
    /// two wall ends.
    fn through(&self, (wall, at_end): End) -> Option<End> {
        let node = self.nodes[wall]?[usize::from(at_end)];
        match self.ends_at.get(&node)?.as_slice() {
            [a, b] if *a == (wall, at_end) => Some(*b),
            [a, _] => Some(*a),
            _ => None,
        }
    }

    /// The chain through wall `first`, in its direction.
    fn chain(&self, first: usize) -> (Vec<(usize, bool)>, bool) {
        // Walk back from `first` to the chain's free end, or round to
        // `first` itself for a closed chain. A wall is (index, reversed);
        // it is entered at its end `reversed` and left at `!reversed`.
        let mut start = (first, false);
        for _ in 0..self.walls.len() {
            match self.through((start.0, start.1)) {
                Some((wall, _)) if wall == first => {
                    start = (first, false);
                    break;
                }
                // The previous wall is left at its end `at_end`.
                Some((wall, at_end)) => start = (wall, !at_end),
                None => break,
            }
        }
        let mut chain = vec![start];
        let mut closed = false;
        let mut current = start;
        for _ in 0..self.walls.len() {
            match self.through((current.0, !current.1)) {
                Some((wall, _)) if wall == start.0 => {
                    closed = true;
                    break;
                }
                // The next wall is entered at its end `at_end`.
                Some((wall, at_end)) => {
                    current = (wall, at_end);
                    chain.push(current);
                }
                None => break,
            }
        }
        (chain, closed)
    }
}

/// The chains the walls among `ids` form (EDT-023), see the module
/// documentation: every wall asked for in exactly one chain, the chains in
/// the order of their first wall in `ids`. Ids of elements that are not
/// walls or do not exist are left out, and so are repeated ids.
pub fn wall_chains(project: &Project, ids: &[ElementId]) -> Vec<WallChain> {
    let graph = Graph::new(project, ids);
    let mut visited = vec![false; graph.walls.len()];
    let mut chains = Vec::new();
    for first in 0..graph.walls.len() {
        if visited[first] {
            continue;
        }
        let (walls, closed) = graph.chain(first);
        for &(wall, _) in &walls {
            visited[wall] = true;
        }
        chains.push(WallChain {
            walls: walls
                .into_iter()
                .map(|(wall, reversed)| ChainWall {
                    id: graph.walls[wall].0,
                    reversed,
                })
                .collect(),
            closed,
        });
    }
    chains
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tolerance::MODEL_TOLERANCE;

    /// The welded nodes use the model tolerance: ends closer than it chain,
    /// ends farther apart do not.
    #[test]
    fn ends_within_the_model_tolerance_chain() {
        let mut project = crate::template::default_metric_project();
        let storey = project.storeys.ground();
        let near = MODEL_TOLERANCE / 2.0;
        let far = MODEL_TOLERANCE * 2.0;
        let walls = [
            project.new_wall(storey, DVec2::ZERO, DVec2::X, 0),
            project.new_wall(storey, DVec2::new(1.0, near), DVec2::new(1.0, 1.0), 1),
            project.new_wall(storey, DVec2::new(1.0 + far, 1.0), DVec2::new(2.0, 1.0), 2),
        ];
        let ids: Vec<ElementId> = walls.iter().map(|w| w.id).collect();
        for wall in walls {
            project.elements.insert(wall.id, wall);
        }
        let chains = wall_chains(&project, &ids);
        let lengths: Vec<usize> = chains.iter().map(|c| c.walls.len()).collect();
        assert_eq!(lengths, vec![2, 1]);
    }
}
