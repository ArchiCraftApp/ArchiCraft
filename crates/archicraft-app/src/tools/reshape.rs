//! The reshape tool (EDT-009, WAL-033, NFR-USE-002): dragging a node of an
//! outline or the end of a wall to a new position, with snapping, typed
//! input, the tracker and the Esc ladder of the creation tools, since it
//! is a point-input consumer like them (INP-001).
//!
//! The edit palette's Move node and Move endpoint start it on their part,
//! and so does a press-drag on such a handle
//! ([`crate::tools::palette::drag`]). Its one step takes the node's new
//! position, clicked, released at the end of the drag or typed as a
//! distance from the node in the pointer's direction. That runs one
//! [`Command::Reshape`] with [`ReshapeOp::MoveNode`], slab nodes and wall
//! ends alike, on the node and on the coincident nodes of the other
//! selected elements on the same storey, so that dragging the shared corner
//! of two selected walls keeps it closed in one undo step; an element that
//! is not selected stays as it is, so the corner of a wall left unselected
//! opens.

use archicraft_model::glam::DVec2;
use archicraft_model::outline::ReshapeOp;
use archicraft_model::tolerance::coincident;
use archicraft_model::{Command, ElementId, PartClass, PartTarget, Project, StoreyId};

use super::handles::Handle;
use crate::input::{Expect, InputConsumer, KeyHint, Outcome, Preview, Resolved, StepSpec};
use crate::tr;

/// The consumer moving a node or a wall end (EDT-009, WAL-033).
#[derive(Clone, Debug, PartialEq)]
pub struct ReshapeTool {
    /// The storey whose plan it was started in; points of other storeys
    /// are not taken.
    pub storey: StoreyId,
    /// The class of the dragged part: a node of an outline or a wall end,
    /// which names the step.
    class: PartClass,
    /// Where the node is: typed distances, the tracker and the angle
    /// constraint start there.
    from: DVec2,
    /// The parts the move applies to, the dragged one first.
    targets: Vec<PartTarget>,
    /// The project's revision when it started. A change of the model, an
    /// undo or a redo, may renumber the targets, so the tool then ends
    /// ([`ReshapeTool::is_stale`]).
    revision: u64,
}

impl ReshapeTool {
    /// Moves the node of `handle` in the plan of `storey`, together with the
    /// coincident nodes of the other elements in `selected`
    /// ([`node_targets`]). `None` for a handle that is no node or wall end,
    /// or whose element is gone.
    pub fn move_node(project: &Project, storey: StoreyId, handle: &Handle, selected: &[ElementId]) -> Option<Self> {
        if !handle.class.is_node() {
            return None;
        }
        let element = project.element(handle.element)?;
        let from = element.kind.part_anchor(&handle.part)?;
        Some(Self {
            storey,
            class: handle.class,
            from,
            targets: node_targets(project, handle.target(), from, selected),
            revision: project.revision,
        })
    }

    /// The parts the move applies to, the dragged one first.
    pub fn targets(&self) -> &[PartTarget] {
        &self.targets
    }

    /// Whether the model changed since the tool started, so that its
    /// targets may name other parts now.
    pub fn is_stale(&self, project: &Project) -> bool {
        self.revision != project.revision
    }

    /// The command moving the targets to `to`.
    fn command(&self, to: DVec2) -> Command {
        Command::Reshape {
            targets: self.targets.clone(),
            op: ReshapeOp::MoveNode { to },
        }
    }
}

/// The parts a move of the node `target` at `at` applies to: the node
/// itself, then every node or wall end of the other elements in `selected`
/// that lies at the same point on the same storey, an editable element's
/// only. The selection is shared by all views, so it may hold an element
/// of another storey standing above the node, which this plan does not
/// show: it stays. A locked element's coincident node is left out rather
/// than refusing the move.
fn node_targets(project: &Project, target: PartTarget, at: DVec2, selected: &[ElementId]) -> Vec<PartTarget> {
    let mut targets = vec![target];
    let Some(storey) = project.element(target.element).map(|e| e.storey) else {
        return targets;
    };
    for &id in selected.iter().filter(|&&id| id != target.element) {
        let Some(element) = project
            .element(id)
            .filter(|e| e.storey == storey && project.is_editable(e))
        else {
            continue;
        };
        targets.extend(
            element
                .kind
                .part_refs()
                .into_iter()
                .filter(|part| element.kind.part_class(part).is_some_and(PartClass::is_node))
                .filter(|part| element.kind.part_anchor(part).is_some_and(|p| coincident(p, at)))
                .map(|part| PartTarget { element: id, part }),
        );
    }
    targets
}

impl InputConsumer for ReshapeTool {
    fn step(&self) -> Option<StepSpec> {
        let prompt = match self.class {
            PartClass::WallEnd => tr!("prompt-reshape-move-endpoint"),
            _ => tr!("prompt-reshape-move-node"),
        };
        let hints = vec![
            KeyHint::new("0–9", tr!("prompt-reshape-key-distance")),
            KeyHint::new("Tab", tr!("prompt-reshape-key-next-field")),
            KeyHint::new("Shift", tr!("prompt-reshape-key-constrain")),
            KeyHint::new("Esc", tr!("prompt-reshape-key-cancel")),
        ];
        Some(StepSpec {
            hints,
            ..StepSpec::new(prompt, Expect::Distance { from: self.from })
        })
    }

    fn reference_point(&self) -> Option<DVec2> {
        Some(self.from)
    }

    /// The edges of every target's element as they would be with the node
    /// at the pointer: an outline's edges, a wall's faces and reference
    /// line; and the line the node travels along.
    fn preview(&self, project: &Project, resolved: &Resolved) -> Preview {
        let mut outlines = vec![(vec![self.from, resolved.point], false)];
        let op = ReshapeOp::MoveNode { to: resolved.point };
        let mut seen = Vec::new();
        for target in &self.targets {
            if seen.contains(&target.element) {
                continue;
            }
            seen.push(target.element);
            let Some(element) = project.element(target.element) else {
                continue;
            };
            let parts: Vec<_> = self
                .targets
                .iter()
                .filter(|t| t.element == target.element)
                .map(|t| t.part)
                .collect();
            let mut kind = element.kind.clone();
            if kind.reshape(&parts, &op).is_err() {
                continue;
            }
            outlines.extend(
                kind.part_refs()
                    .iter()
                    .filter(|part| kind.part_class(part).is_some_and(|class| !class.is_node()))
                    .filter_map(|part| kind.part_outline(part))
                    .map(|line| (line, false)),
            );
        }
        Preview {
            outlines,
            ..Preview::default()
        }
    }

    /// The node's new position: the move as one command. The workspace ends
    /// the tool once the command ran ([`Workspace::finish_reshape`]); a
    /// point of another storey's plan is not taken.
    ///
    /// [`Workspace::finish_reshape`]: crate::workspace::Workspace::finish_reshape
    fn commit(&mut self, _project: &Project, storey: StoreyId, point: DVec2) -> Outcome {
        if storey != self.storey {
            return Outcome::Continue;
        }
        Outcome::Execute(self.command(point))
    }

    /// The one step has nothing to go back to: Esc ends the tool (INP-003).
    fn cancel_step(&mut self) -> bool {
        false
    }

    fn backspace(&mut self) -> bool {
        false
    }

    fn finish(&mut self, _project: &Project) -> Outcome {
        Outcome::Continue
    }
}

#[cfg(test)]
mod tests {
    use archicraft_model::samples::FixtureBuilder;
    use archicraft_model::{History, PartRef};

    use super::*;
    use crate::views::handles::HandleStyle;

    fn handle(element: ElementId, index: u32, class: PartClass, at: DVec2) -> Handle {
        Handle {
            element,
            part: PartRef::Node { ring: 0, index },
            class,
            at,
            dir: None,
            style: HandleStyle::Active,
        }
    }

    fn end(project: &Project, id: ElementId, index: u32) -> DVec2 {
        project
            .element(id)
            .unwrap()
            .kind
            .part_anchor(&PartRef::Node { ring: 0, index })
            .unwrap()
    }

    /// EDT-009, WAL-033: dragging the shared corner of two selected walls
    /// moves both ends, as one command, so the corner stays closed; a third
    /// wall at the corner that is not selected stays, a locked selected one
    /// is left out rather than refusing the move, and so is a selected wall
    /// of the storey above whose end stands over the corner.
    #[test]
    fn the_coincident_nodes_of_the_other_selected_elements_move_along() {
        let mut b = FixtureBuilder::new("reshape-corner");
        let ground = b.storey(0);
        let upper = b.storey(1);
        let corner = DVec2::new(4.0, 0.0);
        let a = b.wall(ground, DVec2::ZERO, corner);
        let c = b.wall(ground, corner, DVec2::new(4.0, 3.0));
        let unselected = b.wall(ground, corner, DVec2::new(8.0, 0.0));
        let locked = b.wall(ground, corner, DVec2::new(4.0, -3.0));
        b.edit(locked, |e| e.locked = true);
        let above = b.wall(upper, DVec2::ZERO, corner);
        b.commit();
        let mut project = b.finish();

        let selected = [a, c, locked, above];
        let tool =
            ReshapeTool::move_node(&project, ground, &handle(a, 1, PartClass::WallEnd, corner), &selected).unwrap();
        assert_eq!(
            tool.targets(),
            [
                PartTarget {
                    element: a,
                    part: PartRef::Node { ring: 0, index: 1 }
                },
                PartTarget {
                    element: c,
                    part: PartRef::Node { ring: 0, index: 0 }
                },
            ]
        );
        assert_eq!(tool.reference_point(), Some(corner));
        assert_eq!(tool.step().unwrap().expects, Expect::Distance { from: corner });

        let mut tool = tool;
        let to = DVec2::new(4.5, 0.5);
        let Outcome::Execute(command) = tool.commit(&project, ground, to) else {
            panic!("a command")
        };
        let mut history = History::default();
        history.execute(&mut project, command).unwrap();
        assert_eq!(end(&project, a, 1), to);
        assert_eq!(end(&project, c, 0), to, "the corner stays closed");
        assert_eq!(end(&project, unselected, 0), corner, "not selected");
        assert_eq!(end(&project, locked, 0), corner, "locked");
        assert_eq!(end(&project, above, 1), corner, "another storey");
        assert!(tool.is_stale(&project));
        history.undo(&mut project).unwrap();
        assert_eq!(end(&project, a, 1), corner, "one undo step");
        assert_eq!(end(&project, c, 0), corner);
    }

    fn resolved(p: DVec2) -> Resolved {
        Resolved {
            point: p,
            snap: crate::input::Snap {
                point: p,
                kind: crate::input::SnapKind::Free,
            },
            candidates: Vec::new(),
            guides: Vec::new(),
            hovered: None,
        }
    }

    /// EDT-009: the preview draws the line the node travels along and the
    /// element as it would be with the node at the pointer: a slab's edges
    /// meeting at the moved node, a wall's faces and reference line ending
    /// at the moved end. The model stays as it is.
    #[test]
    fn the_preview_shows_the_element_with_the_node_moved() {
        let mut b = FixtureBuilder::new("reshape-preview");
        let ground = b.storey(0);
        let square = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)].map(|(x, y)| DVec2::new(x, y));
        let slab = b.slab(ground, square.to_vec(), Vec::new());
        let wall = b.wall(ground, DVec2::new(10.0, 0.0), DVec2::new(14.0, 0.0));
        b.commit();
        let project = b.finish();
        let before = project.clone();

        let node =
            ReshapeTool::move_node(&project, ground, &handle(slab, 2, PartClass::Node, square[2]), &[slab]).unwrap();
        let to = DVec2::new(5.0, 6.0);
        let outlines = node.preview(&project, &resolved(to)).outlines;
        assert_eq!(outlines[0], (vec![square[2], to], false), "the travel line");
        let edges = &outlines[1..];
        assert_eq!(edges.len(), 4, "the slab's four edges");
        assert!(edges.iter().all(|(_, closed)| !closed));
        assert!(edges.contains(&(vec![square[1], to], false)), "{edges:?}");
        assert!(edges.contains(&(vec![to, square[3]], false)), "{edges:?}");

        let end = DVec2::new(15.0, 1.0);
        let wall_end = ReshapeTool::move_node(
            &project,
            ground,
            &handle(wall, 1, PartClass::WallEnd, DVec2::new(14.0, 0.0)),
            &[wall],
        )
        .unwrap();
        let outlines = wall_end.preview(&project, &resolved(end)).outlines;
        assert_eq!(outlines[0], (vec![DVec2::new(14.0, 0.0), end], false));
        let lines = &outlines[1..];
        assert_eq!(lines.len(), 3, "two faces and the reference line: {lines:?}");
        assert!(lines.contains(&(vec![DVec2::new(10.0, 0.0), end], false)), "{lines:?}");
        assert_eq!(project, before, "the preview changes no model");
    }

    /// EDT-009: the tool takes no point of another storey's plan, and Esc
    /// finds no step of its own to cancel, so the ladder ends it; a handle
    /// that is no node starts none.
    #[test]
    fn other_storeys_and_edges_are_not_taken() {
        let mut b = FixtureBuilder::new("reshape-storeys");
        let ground = b.storey(0);
        let upper = b.storey(1);
        let wall = b.wall(ground, DVec2::ZERO, DVec2::X);
        b.commit();
        let project = b.finish();
        let mut tool = ReshapeTool::move_node(
            &project,
            ground,
            &handle(wall, 0, PartClass::WallEnd, DVec2::ZERO),
            &[wall],
        )
        .unwrap();
        assert_eq!(tool.commit(&project, upper, DVec2::ONE), Outcome::Continue);
        assert!(!tool.cancel_step());
        let edge = Handle {
            part: PartRef::Edge { ring: 0, index: 0 },
            class: PartClass::WallBody,
            ..handle(wall, 0, PartClass::WallBody, DVec2::new(0.5, 0.0))
        };
        assert_eq!(ReshapeTool::move_node(&project, ground, &edge, &[wall]), None);
    }
}
