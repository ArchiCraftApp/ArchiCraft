//! Node and edge editing through `Command::Reshape` (EDT-008, EDT-009,
//! EDT-010, SLB-003, SLB-008): every operation on the outer ring and on the
//! stair hole (ring 1) of the upper floor slab of the two-storey shell,
//! each executed, undone and redone exactly, and the refusals: locked,
//! missing and stale targets, operations a part or a kind does not take,
//! and results validation rejects.

#![allow(clippy::unwrap_used)]

mod common;

use archicraft_model::command::CommandNote;
use archicraft_model::glam::DVec2;
use archicraft_model::outline::{NodeIndex, ReshapeOp, RingIndex};
use archicraft_model::selection::PartTarget;
use archicraft_model::{
    Arg, Command, CommandError, ElementId, History, Message, PartRef, Project, SelItem, Selection, samples,
};
use common::wall;

const OUTER: RingIndex = 0;
const HOLE: RingIndex = 1;

fn p(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

fn close(a: DVec2, b: DVec2) -> bool {
    a.distance(b) < 1e-9
}

/// The two-storey shell and its upper floor slab: 12 x 9 m with the stair
/// hole at 6..9 x 1..2.2.
fn shell() -> (Project, ElementId) {
    let project = samples::two_storey_shell();
    let floor = project
        .elements
        .values()
        .find(|e| e.as_slab().is_some_and(|s| s.outline.holes().len() == 1))
        .expect("the upper floor slab with the stair hole")
        .id;
    (project, floor)
}

/// The ground slab of the shell, without holes.
fn base_slab(project: &Project) -> ElementId {
    project
        .elements
        .values()
        .find(|e| e.as_slab().is_some_and(|s| s.outline.holes().is_empty()))
        .expect("the ground slab")
        .id
}

fn points(project: &Project, id: ElementId, ring: RingIndex) -> Vec<DVec2> {
    let slab = project.element(id).unwrap().as_slab().unwrap();
    slab.outline.ring(ring).unwrap().points().collect()
}

fn bounds(points: &[DVec2]) -> (DVec2, DVec2) {
    let min = points.iter().copied().reduce(DVec2::min).unwrap();
    let max = points.iter().copied().reduce(DVec2::max).unwrap();
    (min, max)
}

#[track_caller]
fn assert_bounds(points: &[DVec2], min: DVec2, max: DVec2) {
    let (lo, hi) = bounds(points);
    assert!(
        close(lo, min) && close(hi, max),
        "bounds {lo} {hi}, expected {min} {max}"
    );
}

/// The index of the node of `ring` at `at`.
fn node_at(project: &Project, id: ElementId, ring: RingIndex, at: DVec2) -> NodeIndex {
    let i = points(project, id, ring)
        .iter()
        .position(|&q| close(q, at))
        .unwrap_or_else(|| panic!("no node at {at}"));
    NodeIndex::try_from(i).unwrap()
}

/// The index of the edge of `ring` from `a` to `b`, either way round.
fn edge_between(project: &Project, id: ElementId, ring: RingIndex, a: DVec2, b: DVec2) -> NodeIndex {
    let ring_points = points(project, id, ring);
    let n = ring_points.len();
    let i = (0..n)
        .find(|&i| {
            let (s, e) = (ring_points[i], ring_points[(i + 1) % n]);
            (close(s, a) && close(e, b)) || (close(s, b) && close(e, a))
        })
        .unwrap_or_else(|| panic!("no edge from {a} to {b}"));
    NodeIndex::try_from(i).unwrap()
}

fn node(ring: RingIndex, index: NodeIndex) -> PartRef {
    PartRef::Node { ring, index }
}

fn edge(ring: RingIndex, index: NodeIndex) -> PartRef {
    PartRef::Edge { ring, index }
}

fn reshape(element: ElementId, part: PartRef, op: ReshapeOp) -> Command {
    Command::Reshape {
        targets: vec![PartTarget { element, part }],
        op,
    }
}

/// The project without its revision, which counts every change including
/// undo and redo.
fn content(project: &Project) -> Project {
    Project {
        revision: 0,
        ..project.clone()
    }
}

/// Executes `command` as one undo step, then checks that undo restores the
/// project exactly and redo reapplies it. Leaves the command applied and
/// returns the notes of executing it.
#[track_caller]
fn execute_exactly(project: &mut Project, history: &mut History, command: Command) -> Vec<CommandNote> {
    let label = command.label();
    let before = content(project);
    let depth = history.undo_len();
    history
        .execute(project, command)
        .unwrap_or_else(|e| panic!("{label}: {e}"));
    let notes = history.last_notes().to_vec();
    let after = content(project);
    assert_ne!(after, before, "{label} changes the project");
    assert_eq!(history.undo_len(), depth + 1, "{label} is one undo step");
    assert_eq!(history.undo(project).as_ref(), Some(&label));
    assert_eq!(content(project), before, "undo of {label}");
    assert_eq!(history.redo(project).as_ref(), Some(&label));
    assert_eq!(content(project), after, "redo of {label}");
    notes
}

/// The follow-up parts the notes name.
fn follow_ups(notes: &[CommandNote]) -> Vec<SelItem> {
    notes
        .iter()
        .filter_map(|note| match note {
            CommandNote::FollowUp(item) => Some(*item),
            _ => None,
        })
        .collect()
}

/// Executes `command`, expects it refused and the project unchanged, and
/// returns the error.
#[track_caller]
fn refused(project: &mut Project, command: Command) -> CommandError {
    let before = content(project);
    let mut history = History::default();
    let error = history.execute(project, command).unwrap_err();
    assert_eq!(content(project), before, "a refused command changes nothing");
    assert_eq!(history.undo_len(), 0);
    error
}

/// The reason inside an element's error, or the message itself.
fn reason(error: CommandError) -> Message {
    let CommandError::Invalid(message) = error else {
        panic!("expected CommandError::Invalid, got {error:?}");
    };
    match message.arg("reason") {
        Some(Arg::Nested(inner)) => (**inner).clone(),
        _ => message,
    }
}

/// EDT-010, SLB-008, SLB-003: offsetting the north edge of the outline by
/// 0.5 m gives 12 x 9.5 m with four nodes and keeps the edge selected;
/// offsetting the north edge of the stair hole by -0.3 m, away from the
/// slab's material, moves that edge only and enlarges the hole.
#[test]
fn offset_edge_moves_the_north_edge_of_the_outline_and_of_the_hole() {
    let (mut project, floor) = shell();
    let mut history = History::default();
    let north = edge_between(&project, floor, OUTER, p(12.0, 9.0), p(0.0, 9.0));
    let command = reshape(floor, edge(OUTER, north), ReshapeOp::OffsetEdge { distance: 0.5 });
    assert_eq!(command.label().key(), "model-label-offset-edge");
    let notes = execute_exactly(&mut project, &mut history, command);
    let outer = points(&project, floor, OUTER);
    assert_eq!(outer.len(), 4);
    assert_bounds(&outer, p(0.0, 0.0), p(12.0, 9.5));
    assert_eq!(follow_ups(&notes), [SelItem::part(floor, edge(OUTER, north))]);

    let hole_before = points(&project, floor, HOLE);
    let hole_north = edge_between(&project, floor, HOLE, p(6.0, 2.2), p(9.0, 2.2));
    execute_exactly(
        &mut project,
        &mut history,
        reshape(floor, edge(HOLE, hole_north), ReshapeOp::OffsetEdge { distance: -0.3 }),
    );
    let hole = points(&project, floor, HOLE);
    assert_eq!(hole.len(), 4);
    assert_bounds(&hole, p(6.0, 1.0), p(9.0, 2.5));
    assert_eq!(bounds(&hole_before).0, bounds(&hole).0, "the south edge stays");
}

/// EDT-010: offsetting all edges of the outline by -0.25 m gives 11.5 x
/// 8.5 m; offsetting all edges of the stair hole, addressed as ring 1, by
/// 0.1 m, into the hole, changes only the hole and shrinks it.
#[test]
fn offset_all_shrinks_the_outline_and_changes_only_the_addressed_hole() {
    let (mut project, floor) = shell();
    let mut history = History::default();
    let south = edge_between(&project, floor, OUTER, p(0.0, 0.0), p(12.0, 0.0));
    let command = reshape(floor, edge(OUTER, south), ReshapeOp::OffsetAll { distance: -0.25 });
    assert_eq!(command.label().key(), "model-label-offset-all");
    execute_exactly(&mut project, &mut history, command);
    let outer = points(&project, floor, OUTER);
    assert_eq!(outer.len(), 4);
    assert_bounds(&outer, p(0.25, 0.25), p(11.75, 8.75));

    let outer_before = outer;
    let notes = execute_exactly(
        &mut project,
        &mut history,
        reshape(
            floor,
            PartRef::Ring { ring: HOLE },
            ReshapeOp::OffsetAll { distance: 0.1 },
        ),
    );
    assert_eq!(points(&project, floor, OUTER), outer_before, "the outline stays");
    assert_bounds(&points(&project, floor, HOLE), p(6.1, 1.1), p(8.9, 2.1));
    assert_eq!(follow_ups(&notes), [SelItem::part(floor, PartRef::Ring { ring: HOLE })]);
}

/// EDT-008 move node, EDT-009: moving a node of the outline and one of the
/// hole moves exactly that vertex.
#[test]
fn move_node_moves_exactly_one_vertex() {
    let (mut project, floor) = shell();
    let mut history = History::default();
    for (ring, from, to) in [(OUTER, p(12.0, 9.0), p(13.0, 10.0)), (HOLE, p(9.0, 1.0), p(9.5, 0.8))] {
        let before = points(&project, floor, ring);
        let index = node_at(&project, floor, ring, from);
        let command = reshape(floor, node(ring, index), ReshapeOp::MoveNode { to });
        assert_eq!(command.label().key(), "model-label-move-node");
        let notes = execute_exactly(&mut project, &mut history, command);
        let after = points(&project, floor, ring);
        assert_eq!(after.len(), before.len());
        for (i, (a, b)) in before.iter().zip(&after).enumerate() {
            if i == usize::try_from(index).unwrap() {
                assert!(close(*b, to), "node {i} moved to {b}");
            } else {
                assert_eq!(a, b, "node {i} stays");
            }
        }
        assert_eq!(follow_ups(&notes), [SelItem::part(floor, node(ring, index))]);
    }
}

/// EDT-008 insert node: a node inserted into an edge of the outline and
/// into one of the hole lies between that edge's nodes and is the
/// follow-up part.
#[test]
fn insert_node_adds_a_vertex_on_the_edge_and_selects_it() {
    let (mut project, floor) = shell();
    let mut history = History::default();
    for (ring, a, b, at) in [
        (OUTER, p(0.0, 0.0), p(12.0, 0.0), p(6.0, 0.0)),
        (HOLE, p(6.0, 2.2), p(9.0, 2.2), p(7.5, 2.2)),
    ] {
        let count = points(&project, floor, ring).len();
        let index = edge_between(&project, floor, ring, a, b);
        let command = reshape(floor, edge(ring, index), ReshapeOp::InsertNode { at });
        assert_eq!(command.label().key(), "model-label-insert-node");
        let notes = execute_exactly(&mut project, &mut history, command);
        let after = points(&project, floor, ring);
        assert_eq!(after.len(), count + 1);
        let inserted = node_at(&project, floor, ring, at);
        assert_eq!(inserted, index + 1);
        let ends = [
            after[usize::try_from(index).unwrap()],
            after[(usize::try_from(inserted).unwrap() + 1) % after.len()],
        ];
        assert!(
            ends.iter().any(|&q| close(q, a)) && ends.iter().any(|&q| close(q, b)),
            "{after:?}"
        );
        assert_eq!(follow_ups(&notes), [SelItem::part(floor, node(ring, inserted))]);
    }
}

/// EDT-008 delete node: deleting a node of the outline leaves a triangle,
/// and the selection drops the node that no longer exists; deleting a
/// node of the triangle is refused with the three-points message.
#[test]
fn delete_node_keeps_three_nodes_and_makes_a_selected_node_stale() {
    let (mut project, floor) = shell();
    let mut history = History::default();
    let corner = node_at(&project, floor, OUTER, p(12.0, 9.0));
    let last = node(OUTER, 3);
    let mut selection: Selection = [SelItem::part(floor, node(OUTER, corner)), SelItem::part(floor, last)]
        .into_iter()
        .collect();
    let command = reshape(floor, node(OUTER, corner), ReshapeOp::DeleteNode);
    assert_eq!(command.label().key(), "model-label-delete-node");
    let notes = execute_exactly(&mut project, &mut history, command);
    assert_eq!(points(&project, floor, OUTER).len(), 3);
    assert!(follow_ups(&notes).is_empty(), "a deleted node has no follow-up");
    selection.retain_valid(&project);
    assert!(!selection.contains(&SelItem::part(floor, last)), "node 4 is gone");
    assert_eq!(selection.len(), usize::from(corner != 3));

    let hole_corner = node_at(&project, floor, HOLE, p(9.0, 1.0));
    execute_exactly(
        &mut project,
        &mut history,
        reshape(floor, node(HOLE, hole_corner), ReshapeOp::DeleteNode),
    );
    assert_eq!(points(&project, floor, HOLE).len(), 3);

    let error = refused(&mut project, reshape(floor, node(OUTER, 0), ReshapeOp::DeleteNode));
    assert_eq!(reason(error).key(), "model-error-polygon-points");
}

/// EDT-008 chamfer corner: a chamfer of 1.0 m replaces a corner of the
/// outline and one of the hole by two nodes 1.0 m along both edges.
#[test]
fn chamfer_replaces_a_corner_by_two_nodes() {
    let (mut project, floor) = shell();
    let mut history = History::default();
    for (ring, corner, ends) in [
        (OUTER, p(12.0, 0.0), [p(11.0, 0.0), p(12.0, 1.0)]),
        (HOLE, p(9.0, 1.0), [p(8.0, 1.0), p(9.0, 2.0)]),
    ] {
        let count = points(&project, floor, ring).len();
        let index = node_at(&project, floor, ring, corner);
        let command = reshape(floor, node(ring, index), ReshapeOp::Chamfer { distance: 1.0 });
        assert_eq!(command.label().key(), "model-label-chamfer");
        let notes = execute_exactly(&mut project, &mut history, command);
        let after = points(&project, floor, ring);
        assert_eq!(after.len(), count + 1);
        assert!(!after.iter().any(|&q| close(q, corner)), "the corner is gone");
        let chamfer = edge_between(&project, floor, ring, ends[0], ends[1]);
        assert_eq!(follow_ups(&notes), [SelItem::part(floor, edge(ring, chamfer))]);
    }
}

/// EDT-009 stretch: moving the north edge with keep_directions moves it
/// by the normal part of the drag, and the east and west edges stay
/// vertical; without it both nodes move by the whole drag.
#[test]
fn move_edge_keeps_or_translates() {
    let (mut project, floor) = shell();
    let mut history = History::default();
    let north = edge_between(&project, floor, OUTER, p(12.0, 9.0), p(0.0, 9.0));
    let delta = p(0.3, 0.5);
    let command = reshape(
        floor,
        edge(OUTER, north),
        ReshapeOp::MoveEdge {
            delta,
            keep_directions: true,
        },
    );
    assert_eq!(command.label().key(), "model-label-move-edge");
    execute_exactly(&mut project, &mut history, command);
    for corner in [p(12.0, 9.5), p(0.0, 9.5)] {
        node_at(&project, floor, OUTER, corner);
    }
    assert_bounds(&points(&project, floor, OUTER), p(0.0, 0.0), p(12.0, 9.5));

    let north = edge_between(&project, floor, OUTER, p(12.0, 9.5), p(0.0, 9.5));
    execute_exactly(
        &mut project,
        &mut history,
        reshape(
            floor,
            edge(OUTER, north),
            ReshapeOp::MoveEdge {
                delta,
                keep_directions: false,
            },
        ),
    );
    for corner in [p(12.3, 10.0), p(0.3, 10.0), p(0.0, 0.0), p(12.0, 0.0)] {
        node_at(&project, floor, OUTER, corner);
    }

    let hole_west = edge_between(&project, floor, HOLE, p(6.0, 1.0), p(6.0, 2.2));
    execute_exactly(
        &mut project,
        &mut history,
        reshape(
            floor,
            edge(HOLE, hole_west),
            ReshapeOp::MoveEdge {
                delta: p(-0.5, 0.2),
                keep_directions: true,
            },
        ),
    );
    assert_bounds(&points(&project, floor, HOLE), p(5.5, 1.0), p(9.0, 2.2));
}

/// SLB-003, EDT-018: offsetting the hole's south edge away from the
/// material until it touches or crosses the outline is refused with the
/// hole message.
#[test]
fn offsetting_a_hole_edge_onto_the_outline_is_refused() {
    let (mut project, floor) = shell();
    let south = edge_between(&project, floor, HOLE, p(6.0, 1.0), p(9.0, 1.0));
    for distance in [-1.0, -1.5] {
        let error = refused(
            &mut project,
            reshape(floor, edge(HOLE, south), ReshapeOp::OffsetEdge { distance }),
        );
        assert_eq!(reason(error).key(), "model-error-hole-outside", "{distance}");
    }
}

/// ELM-013, EDT-008: a locked element is refused as locked, a missing
/// element and a ring, node or edge that no longer exists as not found,
/// with the message that names what is gone.
#[test]
fn locked_missing_and_stale_targets_are_refused() {
    let (mut project, floor) = shell();
    let missing = refused(
        &mut project,
        reshape(ElementId::new(), node(OUTER, 0), ReshapeOp::DeleteNode),
    );
    assert!(matches!(missing, CommandError::NotFound(_)), "{missing:?}");
    for (part, op, key) in [
        (node(OUTER, 4), ReshapeOp::DeleteNode, "model-error-node-missing"),
        (
            edge(OUTER, 99),
            ReshapeOp::OffsetEdge { distance: 0.5 },
            "model-error-edge-missing",
        ),
        (
            node(5, 0),
            ReshapeOp::MoveNode { to: p(1.0, 1.0) },
            "model-error-ring-missing",
        ),
        (
            PartRef::Ring { ring: 2 },
            ReshapeOp::OffsetAll { distance: 0.1 },
            "model-error-ring-missing",
        ),
    ] {
        match refused(&mut project, reshape(floor, part, op)) {
            CommandError::NotFound(message) => assert_eq!(message.key(), key, "{part:?}"),
            other => panic!("{part:?}: {other:?}"),
        }
    }

    let mut history = History::default();
    let mut locked = project.element(floor).unwrap().clone();
    locked.locked = true;
    history
        .execute(&mut project, Command::UpdateElements(vec![locked]))
        .unwrap();
    let error = refused(
        &mut project,
        reshape(floor, edge(OUTER, 0), ReshapeOp::OffsetEdge { distance: 0.5 }),
    );
    assert!(matches!(error, CommandError::Locked(_)), "{error:?}");
}

/// EDT-008: curving an edge waits for arc geometry; straightening a
/// straight edge changes nothing.
#[test]
fn curve_edge_is_refused_and_straighten_changes_nothing() {
    let (mut project, floor) = shell();
    let curve = reshape(floor, edge(OUTER, 0), ReshapeOp::CurveEdge { through: p(6.0, -1.0) });
    assert_eq!(curve.label().key(), "model-label-curve-edge");
    assert_eq!(reason(refused(&mut project, curve)).key(), "model-error-curve-edge");
    let straighten = reshape(floor, edge(HOLE, 1), ReshapeOp::Straighten);
    assert_eq!(straighten.label().key(), "model-label-straighten-edge");
    assert_eq!(refused(&mut project, straighten), CommandError::NoChange);
}

/// EDT-008: an operation the part does not take (a node operation on an
/// edge, an edge operation on a ring, deleting a wall's end) and a kind
/// without reshaping (a text) are refused.
#[test]
fn operations_a_part_or_kind_does_not_take_are_refused() {
    let (mut project, floor) = shell();
    for (part, op) in [
        (edge(OUTER, 0), ReshapeOp::MoveNode { to: p(1.0, 1.0) }),
        (node(OUTER, 0), ReshapeOp::OffsetEdge { distance: 0.5 }),
        (PartRef::Ring { ring: HOLE }, ReshapeOp::DeleteNode),
        // EDT-015, SLB-003: the polygon operations take the outer ring as a
        // whole, deleting a hole a hole as a whole.
        (
            PartRef::Ring { ring: HOLE },
            ReshapeOp::Union {
                polygon: vec![p(11.0, 2.0), p(14.0, 2.0), p(14.0, 4.0)],
            },
        ),
        (
            edge(OUTER, 0),
            ReshapeOp::Difference {
                polygon: vec![p(10.0, 7.0), p(13.0, 7.0), p(13.0, 10.0)],
            },
        ),
        (
            node(OUTER, 0),
            ReshapeOp::AddHole {
                polygon: vec![p(2.0, 5.0), p(3.0, 5.0), p(3.0, 6.0)],
            },
        ),
        (PartRef::Ring { ring: OUTER }, ReshapeOp::DeleteHole),
        (edge(HOLE, 0), ReshapeOp::DeleteHole),
    ] {
        let error = refused(&mut project, reshape(floor, part, op.clone()));
        assert_eq!(reason(error).key(), "model-error-reshape-part", "{part:?} {op:?}");
    }

    // A wall takes node moves on its ends (WAL-033, NFR-USE-002), but not
    // the other node operations.
    let mut history = History::default();
    let w = wall(&project, (0.0, -3.0), (5.0, -3.0));
    let id = w.id;
    history.execute(&mut project, Command::AddElements(vec![w])).unwrap();
    let error = refused(&mut project, reshape(id, node(OUTER, 0), ReshapeOp::DeleteNode));
    assert_eq!(reason(error).key(), "model-error-reshape-part");

    // A kind without node and edge editing refuses, naming the kind.
    let text = project.new_text(project.storeys.ground(), p(0.0, -5.0), "A", 0);
    let id = text.id;
    history.execute(&mut project, Command::AddElements(vec![text])).unwrap();
    let error = refused(
        &mut project,
        reshape(id, node(OUTER, 0), ReshapeOp::MoveNode { to: p(0.0, -4.0) }),
    );
    let message = reason(error);
    assert_eq!(message.key(), "model-error-reshape-unsupported");
    assert!(
        matches!(message.arg("kind"), Some(Arg::Nested(kind)) if kind.key() == "model-kind-text"),
        "{message:?}"
    );
}

/// EDT-008, NFR-USE-002: two targets in one command, the north edges of
/// both slabs, change in one undo step.
#[test]
fn two_targets_change_in_one_undo_step() {
    let (mut project, floor) = shell();
    let base = base_slab(&project);
    let mut history = History::default();
    let targets = [base, floor]
        .map(|element| PartTarget {
            element,
            part: edge(OUTER, edge_between(&project, element, OUTER, p(12.0, 9.0), p(0.0, 9.0))),
        })
        .to_vec();
    let notes = execute_exactly(
        &mut project,
        &mut history,
        Command::Reshape {
            targets: targets.clone(),
            op: ReshapeOp::OffsetEdge { distance: 0.5 },
        },
    );
    for element in [base, floor] {
        assert_bounds(&points(&project, element, OUTER), p(0.0, 0.0), p(12.0, 9.5));
    }
    assert_eq!(
        follow_ups(&notes),
        targets
            .iter()
            .map(|t| SelItem::part(t.element, t.part))
            .collect::<Vec<_>>()
    );
}

/// SEL-008, EDT-008: the targets of a command are the selected parts, in
/// selection order; whole elements are no targets.
#[test]
fn part_targets_come_from_the_selection() {
    let (project, floor) = shell();
    let base = base_slab(&project);
    let selection: Selection = [
        SelItem::part(floor, edge(OUTER, 2)),
        SelItem::element(base),
        SelItem::part(base, node(OUTER, 1)),
        SelItem::part(floor, PartRef::Ring { ring: HOLE }),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        selection.part_targets(),
        [
            PartTarget {
                element: floor,
                part: edge(OUTER, 2)
            },
            PartTarget {
                element: floor,
                part: PartRef::Ring { ring: HOLE }
            },
            PartTarget {
                element: base,
                part: node(OUTER, 1)
            },
        ]
    );
}

/// SEL-008, SLB-003: the whole-ring part of the stair hole survives a serde
/// round trip, is named "Hole 1", is anchored inside the hole and outlines
/// it; the outline is ring 0; a ring that does not exist is no part.
#[test]
fn ring_parts_address_the_outline_and_the_holes() {
    let (project, floor) = shell();
    let kind = &project.element(floor).unwrap().kind;
    let hole = PartRef::Ring { ring: HOLE };
    let json = serde_json::to_string(&hole).unwrap();
    assert_eq!(serde_json::from_str::<PartRef>(&json).unwrap(), hole);

    assert!(kind.validate_part(&hole));
    let label = kind.part_label(&hole).unwrap();
    assert_eq!(label.key(), "model-part-hole");
    assert_eq!(label.arg("hole"), Some(&Arg::Count(1)));
    let anchor = kind.part_anchor(&hole).unwrap();
    assert!(
        anchor.x > 6.0 && anchor.x < 9.0 && anchor.y > 1.0 && anchor.y < 2.2,
        "{anchor}"
    );
    assert_eq!(kind.part_outline(&hole).unwrap(), points(&project, floor, HOLE));

    let outline = PartRef::Ring { ring: OUTER };
    assert_eq!(kind.part_label(&outline).unwrap().key(), "model-part-outline");
    assert_eq!(kind.part_outline(&outline).unwrap(), points(&project, floor, OUTER));
    assert!(!kind.validate_part(&PartRef::Ring { ring: 2 }));
    assert_eq!(kind.part_label(&PartRef::Ring { ring: 2 }), None);
}

/// EDT-018, EDT-008: when repair merges the moved node into its
/// neighbour, the follow-up part is the node that remains, not the index
/// the operation returned.
#[test]
fn the_follow_up_part_is_recomputed_after_repair() {
    let (mut project, floor) = shell();
    let mut history = History::default();
    let moved = node_at(&project, floor, OUTER, p(12.0, 9.0));
    let notes = execute_exactly(
        &mut project,
        &mut history,
        reshape(floor, node(OUTER, moved), ReshapeOp::MoveNode { to: p(12.0, 0.000_05) }),
    );
    let outer = points(&project, floor, OUTER);
    assert_eq!(outer.len(), 3, "{outer:?}");
    assert!(
        notes.iter().any(|n| matches!(n, CommandNote::Repair(_))),
        "the merge is reported: {notes:?}"
    );
    let survivor = outer.iter().position(|q| q.distance(p(12.0, 0.0)) < 1e-3).unwrap();
    let survivor = NodeIndex::try_from(survivor).unwrap();
    assert_eq!(follow_ups(&notes), [SelItem::part(floor, node(OUTER, survivor))]);
}

/// NFR-MNT-001: a reshape command, with a ring part and each operation,
/// survives a serde round trip, as the command journal needs.
#[test]
fn reshape_commands_round_trip_through_serde() {
    let element = ElementId::new();
    for op in [
        ReshapeOp::MoveNode { to: p(1.0, 2.0) },
        ReshapeOp::InsertNode { at: p(1.0, 2.0) },
        ReshapeOp::DeleteNode,
        ReshapeOp::MoveEdge {
            delta: p(0.5, -0.5),
            keep_directions: true,
        },
        ReshapeOp::OffsetEdge { distance: 0.5 },
        ReshapeOp::OffsetAll { distance: -0.25 },
        ReshapeOp::Chamfer { distance: 1.0 },
        ReshapeOp::CurveEdge { through: p(3.0, 4.0) },
        ReshapeOp::Straighten,
    ] {
        let command = Command::Reshape {
            targets: vec![
                PartTarget {
                    element,
                    part: PartRef::Ring { ring: 1 },
                },
                PartTarget {
                    element,
                    part: edge(0, 3),
                },
            ],
            op,
        };
        let json = serde_json::to_string(&command).unwrap();
        assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), command, "{json}");
    }
}

/// One command on several parts of one slab, as a selection of them
/// addresses them: every target means the outline as it was before.
fn on_parts(element: ElementId, parts: &[PartRef], op: ReshapeOp) -> Command {
    Command::Reshape {
        targets: parts.iter().map(|&part| PartTarget { element, part }).collect(),
        op,
    }
}

/// EDT-008: chamfering two corners of the outline in one command cuts both
/// original corners, although the first chamfer adds a node before the
/// second, and the follow-up parts name the new edges as they end up;
/// deleting two nodes deletes exactly those two.
#[test]
fn several_parts_of_one_element_are_addressed_as_before_the_command() {
    let (mut project, floor) = shell();
    let mut history = History::default();
    let corners = [p(12.0, 0.0), p(12.0, 9.0)];
    let parts = corners.map(|c| node(OUTER, node_at(&project, floor, OUTER, c)));
    let notes = execute_exactly(
        &mut project,
        &mut history,
        on_parts(floor, &parts, ReshapeOp::Chamfer { distance: 1.0 }),
    );
    let outer = points(&project, floor, OUTER);
    assert_eq!(outer.len(), 6, "{outer:?}");
    for corner in corners {
        assert!(!outer.iter().any(|&q| close(q, corner)), "{corner} is cut: {outer:?}");
    }
    let chamfers = [
        edge(OUTER, edge_between(&project, floor, OUTER, p(11.0, 0.0), p(12.0, 1.0))),
        edge(OUTER, edge_between(&project, floor, OUTER, p(12.0, 8.0), p(11.0, 9.0))),
    ];
    assert_eq!(follow_ups(&notes), chamfers.map(|part| SelItem::part(floor, part)));

    let (mut project, floor) = shell();
    let south = edge_between(&project, floor, OUTER, p(0.0, 0.0), p(12.0, 0.0));
    execute_exactly(
        &mut project,
        &mut history,
        reshape(floor, edge(OUTER, south), ReshapeOp::InsertNode { at: p(6.0, 0.0) }),
    );
    let doomed = [p(6.0, 0.0), p(12.0, 9.0)];
    let parts = doomed.map(|q| node(OUTER, node_at(&project, floor, OUTER, q)));
    execute_exactly(
        &mut project,
        &mut history,
        on_parts(floor, &parts, ReshapeOp::DeleteNode),
    );
    let outer = points(&project, floor, OUTER);
    assert_eq!(outer.len(), 3, "{outer:?}");
    for kept in [p(0.0, 0.0), p(12.0, 0.0), p(0.0, 9.0)] {
        node_at(&project, floor, OUTER, kept);
    }
}

/// EDT-010, EDT-009: two adjacent edges offset together meet at their
/// moved lines; an offset of all edges addressed through an edge and the
/// whole ring offsets the ring once; two adjacent edges dragged together
/// move their shared node by the drag, not twice.
#[test]
fn several_edges_of_one_ring_move_together() {
    let (mut project, floor) = shell();
    let mut history = History::default();
    let north = edge(OUTER, edge_between(&project, floor, OUTER, p(12.0, 9.0), p(0.0, 9.0)));
    let east = edge(OUTER, edge_between(&project, floor, OUTER, p(12.0, 0.0), p(12.0, 9.0)));
    let notes = execute_exactly(
        &mut project,
        &mut history,
        on_parts(floor, &[north, east], ReshapeOp::OffsetEdge { distance: 0.5 }),
    );
    let outer = points(&project, floor, OUTER);
    assert_eq!(outer.len(), 4);
    assert_bounds(&outer, p(0.0, 0.0), p(12.5, 9.5));
    assert_eq!(follow_ups(&notes), [north, east].map(|part| SelItem::part(floor, part)));
    history.undo(&mut project).unwrap();

    execute_exactly(
        &mut project,
        &mut history,
        on_parts(
            floor,
            &[north, PartRef::Ring { ring: OUTER }],
            ReshapeOp::OffsetAll { distance: -0.25 },
        ),
    );
    assert_bounds(&points(&project, floor, OUTER), p(0.25, 0.25), p(11.75, 8.75));
    history.undo(&mut project).unwrap();

    execute_exactly(
        &mut project,
        &mut history,
        on_parts(
            floor,
            &[north, east],
            ReshapeOp::MoveEdge {
                delta: p(0.5, 0.5),
                keep_directions: false,
            },
        ),
    );
    for corner in [p(0.0, 0.0), p(12.5, 0.5), p(12.5, 9.5), p(0.5, 9.5)] {
        node_at(&project, floor, OUTER, corner);
    }
}
