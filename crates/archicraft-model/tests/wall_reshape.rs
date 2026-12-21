//! Direct manipulation of walls through `Command::Reshape` (WAL-033,
//! WAL-004, NFR-USE-002): moving an end with the node command slabs share,
//! dragging a face to change the thickness while the reference line stays,
//! and offsetting the whole wall in parallel, alone or with the walls joined
//! to it following onto the new line, each as one exact undo step.

#![allow(clippy::unwrap_used)]

mod common;

use archicraft_model::command::CommandNote;
use archicraft_model::fields::FieldValue;
use archicraft_model::glam::DVec2;
use archicraft_model::outline::ReshapeOp;
use archicraft_model::selection::PartTarget;
use archicraft_model::{
    Arg, Command, CommandError, Element, ElementId, History, KindPart, KindTag, Message, PartRef, Project,
    ReferenceLine, SelItem, Wall, WallPart, WallSide, samples,
};

fn p(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

fn close(a: DVec2, b: DVec2) -> bool {
    a.distance(b) < 1e-9
}

const START: PartRef = PartRef::Node { ring: 0, index: 0 };
const END: PartRef = PartRef::Node { ring: 0, index: 1 };
const REFERENCE_LINE: PartRef = PartRef::Edge { ring: 0, index: 0 };

fn face(side: WallSide) -> PartRef {
    PartRef::Kind(KindPart::from(WallPart::Face { side }))
}

fn reshape(element: ElementId, part: PartRef, op: ReshapeOp) -> Command {
    Command::Reshape {
        targets: vec![PartTarget { element, part }],
        op,
    }
}

fn offset_wall(element: ElementId, distance: f64, keep_joined: bool) -> Command {
    reshape(element, REFERENCE_LINE, ReshapeOp::OffsetWall { distance, keep_joined })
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
fn execute_exactly(project: &mut Project, command: Command) -> Vec<CommandNote> {
    let mut history = History::default();
    let label = command.label();
    let before = content(project);
    history
        .execute(project, command)
        .unwrap_or_else(|e| panic!("{label}: {e}"));
    let notes = history.last_notes().to_vec();
    let after = content(project);
    assert_ne!(after, before, "{label} changes the project");
    assert_eq!(history.undo_len(), 1, "{label} is one undo step");
    assert_eq!(history.undo(project).as_ref(), Some(&label));
    assert_eq!(content(project), before, "undo of {label}");
    assert_eq!(history.redo(project).as_ref(), Some(&label));
    assert_eq!(content(project), after, "redo of {label}");
    notes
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

fn wall_of(project: &Project, id: ElementId) -> &Wall {
    project.element(id).unwrap().as_wall().unwrap()
}

/// The wall of `project` from `start` to `end`.
fn wall_from(project: &Project, start: DVec2, end: DVec2) -> ElementId {
    project
        .elements
        .values()
        .find(|e| e.as_wall().is_some_and(|w| close(w.start, start) && close(w.end, end)))
        .unwrap_or_else(|| panic!("no wall from {start} to {end}"))
        .id
}

/// The four exterior walls of `storey_with_walls_and_slab`, counter-clockwise
/// around 0..10 x 0..8: south, east, north, west.
fn ring() -> (Project, [ElementId; 4]) {
    let project = samples::storey_with_walls_and_slab();
    let corners = [p(0.0, 0.0), p(10.0, 0.0), p(10.0, 8.0), p(0.0, 8.0)];
    let walls = std::array::from_fn(|i| wall_from(&project, corners[i], corners[(i + 1) % 4]));
    (project, walls)
}

/// A wall's reference line from `(x, y)` to `(x, y)`.
type Line = ((f64, f64), (f64, f64));

/// Adds walls from each `(start, end)` to the ground storey of the default
/// project with the wall tool's defaults.
fn project_with_walls(lines: &[Line]) -> (Project, Vec<ElementId>) {
    let mut project = archicraft_model::template::default_metric_project();
    let walls: Vec<Element> = lines
        .iter()
        .map(|&(start, end)| common::wall(&project, start, end))
        .collect();
    let ids = walls.iter().map(|w| w.id).collect();
    History::default()
        .execute(&mut project, Command::AddElements(walls))
        .unwrap();
    (project, ids)
}

/// Sets every listed wall's thickness and reference line, through one
/// `UpdateElements`.
fn set_walls(project: &mut Project, ids: &[ElementId], thickness: f64, reference_line: ReferenceLine) {
    let updated = ids
        .iter()
        .map(|&id| {
            let mut element = project.element(id).unwrap().clone();
            let wall = element.as_wall_mut().unwrap();
            wall.thickness = thickness;
            wall.reference_line = reference_line;
            element
        })
        .collect();
    History::default()
        .execute(project, Command::UpdateElements(updated))
        .unwrap();
}

/// Every wall except `except` is as it was in `before`.
#[track_caller]
fn others_unchanged(before: &Project, after: &Project, except: &[ElementId]) {
    for (id, element) in &before.elements {
        if !except.contains(id) {
            assert_eq!(after.element(*id), Some(element), "{} changed", element.name);
        }
    }
}

/// WAL-033, NFR-USE-002: the node command slabs use moves a wall's end
/// (node 1 of ring 0) and leaves its start, its other parameters and the
/// joined walls as they were; the end stays selected. Both ends addressed
/// at once move together.
#[test]
fn move_node_moves_only_the_addressed_wall_end() {
    let (mut project, [south, east, ..]) = ring();
    let before = project.clone();
    let notes = execute_exactly(
        &mut project,
        reshape(east, END, ReshapeOp::MoveNode { to: p(11.0, 9.0) }),
    );
    let (old, new) = (wall_of(&before, east), wall_of(&project, east));
    assert_eq!(new.start.to_array(), old.start.to_array(), "the start is bit-identical");
    assert_eq!(new.end, p(11.0, 9.0));
    assert_eq!(
        Wall {
            end: old.end,
            ..new.clone()
        },
        *old,
        "only the end changed"
    );
    others_unchanged(&before, &project, &[east]);
    assert!(
        notes.contains(&CommandNote::FollowUp(SelItem::part(east, END))),
        "{notes:?}"
    );

    let command = Command::Reshape {
        targets: vec![
            PartTarget {
                element: south,
                part: START,
            },
            PartTarget {
                element: south,
                part: END,
            },
        ],
        op: ReshapeOp::MoveNode { to: p(3.0, -2.0) },
    };
    // Both ends on one point leave no wall.
    assert_eq!(reason(refused(&mut project, command)).key(), "model-error-wall-length");
}

/// The thickness, both face offsets and the ends of `wall`.
fn faces(wall: &Wall) -> (f64, f64, f64) {
    let (exterior, interior) = wall.reference_line.face_offsets(wall.thickness);
    (wall.thickness, exterior, interior)
}

#[track_caller]
fn assert_near(actual: f64, expected: f64, what: &str) {
    assert!((actual - expected).abs() < 1e-12, "{what}: {actual} != {expected}");
}

/// WAL-033, WAL-004: dragging a face to a signed offset from the reference
/// line (along its left normal, the interior side) changes the thickness
/// and keeps start and end bit-identical for every reference-line location:
/// an Outside wall's interior face gives the offset as thickness, a Center
/// wall twice the offset with both faces moving, an Inside wall's exterior
/// face the negated offset, and a Custom wall moves the dragged face while
/// the other stays.
#[test]
fn move_face_keeps_start_and_end_for_every_reference_line() {
    // (location, dragged face, target offset, thickness, exterior, interior)
    let cases = [
        (ReferenceLine::Outside, WallSide::Interior, 0.4, 0.4, 0.0, 0.4),
        (ReferenceLine::Center, WallSide::Exterior, -0.2, 0.4, -0.2, 0.2),
        (ReferenceLine::Center, WallSide::Interior, 0.25, 0.5, -0.25, 0.25),
        (ReferenceLine::Inside, WallSide::Exterior, -0.4, 0.4, -0.4, 0.0),
        (ReferenceLine::Custom(0.1), WallSide::Exterior, -0.3, 0.5, -0.3, 0.2),
        (ReferenceLine::Custom(0.1), WallSide::Interior, 0.35, 0.45, -0.1, 0.35),
    ];
    for (location, side, offset, thickness, exterior, interior) in cases {
        let (mut project, ids) = project_with_walls(&[((1.0, 2.0), (5.0, 5.0))]);
        set_walls(&mut project, &ids, 0.3, location);
        let before = wall_of(&project, ids[0]).clone();
        let what = format!("{location:?} {side:?} to {offset}");
        let notes = execute_exactly(
            &mut project,
            reshape(ids[0], face(side), ReshapeOp::MoveFace { offset }),
        );
        let after = wall_of(&project, ids[0]);
        assert_eq!(after.start.to_array(), before.start.to_array(), "{what}: start");
        assert_eq!(after.end.to_array(), before.end.to_array(), "{what}: end");
        let (t, e, i) = faces(after);
        assert_near(t, thickness, &format!("{what}: thickness"));
        assert_near(e, exterior, &format!("{what}: exterior face"));
        assert_near(i, interior, &format!("{what}: interior face"));
        assert_eq!(
            std::mem::discriminant(&after.reference_line),
            std::mem::discriminant(&location),
            "{what}: the location stays"
        );
        assert!(
            notes.contains(&CommandNote::FollowUp(SelItem::part(ids[0], face(side)))),
            "{what}: {notes:?}"
        );
    }
}

/// WAL-004: a face that carries the reference line, the exterior face of an
/// Outside wall and the interior face of an Inside wall, cannot be dragged:
/// the reference line would move with it.
#[test]
fn dragging_the_face_on_the_reference_line_is_refused() {
    for (location, side) in [
        (ReferenceLine::Outside, WallSide::Exterior),
        (ReferenceLine::Inside, WallSide::Interior),
    ] {
        let (mut project, ids) = project_with_walls(&[((0.0, 0.0), (4.0, 0.0))]);
        set_walls(&mut project, &ids, 0.3, location);
        let error = refused(
            &mut project,
            reshape(ids[0], face(side), ReshapeOp::MoveFace { offset: -0.2 }),
        );
        assert_eq!(
            reason(error).key(),
            "model-error-face-on-reference-line",
            "{location:?} {side:?}"
        );
    }
}

/// WAL-033: wall operations take only the parts they address, and slabs
/// refuse them: a face drag on an end, an offset on a face, a node move on
/// the reference line, and both on a slab's edge.
#[test]
fn wall_operations_take_only_their_parts() {
    let (mut project, ids) = project_with_walls(&[((0.0, 0.0), (4.0, 0.0))]);
    let w = ids[0];
    for (part, op) in [
        (START, ReshapeOp::MoveFace { offset: 0.5 }),
        (
            face(WallSide::Interior),
            ReshapeOp::OffsetWall {
                distance: 0.5,
                keep_joined: false,
            },
        ),
        (REFERENCE_LINE, ReshapeOp::MoveNode { to: p(1.0, 1.0) }),
        (START, ReshapeOp::DeleteNode),
        (REFERENCE_LINE, ReshapeOp::OffsetEdge { distance: 0.5 }),
    ] {
        let error = refused(&mut project, reshape(w, part, op.clone()));
        assert_eq!(reason(error).key(), "model-error-reshape-part", "{part:?} {op:?}");
    }
    for missing in [PartRef::Node { ring: 0, index: 2 }, PartRef::Edge { ring: 0, index: 1 }] {
        let error = refused(
            &mut project,
            reshape(w, missing, ReshapeOp::MoveNode { to: p(1.0, 1.0) }),
        );
        assert!(matches!(error, CommandError::NotFound(_)), "{missing:?}: {error:?}");
    }

    let slab = samples::storey_with_walls_and_slab()
        .elements
        .values()
        .find(|e| e.as_slab().is_some())
        .unwrap()
        .clone();
    let mut project = samples::storey_with_walls_and_slab();
    for op in [
        ReshapeOp::MoveFace { offset: 0.5 },
        ReshapeOp::OffsetWall {
            distance: 0.5,
            keep_joined: true,
        },
    ] {
        let error = refused(&mut project, reshape(slab.id, REFERENCE_LINE, op.clone()));
        assert_eq!(reason(error).key(), "model-error-reshape-part", "{op:?}");
    }
}

/// WAL-033: offsetting the east wall of the walls-and-slab storey by 0.5 m
/// along its left normal (into the building) with `keep_joined` moves its
/// reference line to x = 9.5 and puts the coincident ends of the south and
/// north walls on the new line, bit-identical with the east wall's ends, so
/// both L junctions stay closed: every corner is shared by exactly two
/// walls. One undo step; the west wall and the slab stay.
#[test]
fn offset_wall_with_keep_joined_moves_the_joined_ends_onto_the_new_line() {
    let (mut project, [south, east, north, west]) = ring();
    let before = project.clone();
    let notes = execute_exactly(&mut project, offset_wall(east, 0.5, true));
    let (s, e, n) = (
        wall_of(&project, south),
        wall_of(&project, east),
        wall_of(&project, north),
    );
    assert_eq!((e.start, e.end), (p(9.5, 0.0), p(9.5, 8.0)));
    assert_eq!(s.end.to_array(), e.start.to_array(), "south-east corner");
    assert_eq!(e.end.to_array(), n.start.to_array(), "north-east corner");
    assert_eq!(s.start, wall_of(&before, south).start);
    assert_eq!(n.end, wall_of(&before, north).end);
    others_unchanged(&before, &project, &[south, east, north]);
    let _ = west;

    // L junctions: each corner is the end of exactly two walls.
    let ends: Vec<DVec2> = project
        .elements
        .values()
        .filter_map(Element::as_wall)
        .flat_map(|w| [w.start, w.end])
        .collect();
    for corner in [p(0.0, 0.0), p(9.5, 0.0), p(9.5, 8.0), p(0.0, 8.0)] {
        let sharing = ends.iter().filter(|&&q| q == corner).count();
        assert_eq!(sharing, 2, "corner {corner}");
    }
    assert!(
        notes.contains(&CommandNote::FollowUp(SelItem::part(east, REFERENCE_LINE))),
        "{notes:?}"
    );
}

/// WAL-033: without `keep_joined` the offset moves only the addressed wall,
/// exactly as a plan move by the same vector does (the wall's transform hook).
#[test]
fn offset_wall_without_keep_joined_moves_only_that_wall() {
    let (mut project, [_, east, ..]) = ring();
    let before = project.clone();
    let mut moved = project.clone();
    execute_exactly(&mut project, offset_wall(east, 0.5, false));
    let e = wall_of(&project, east);
    assert_eq!((e.start, e.end), (p(9.5, 0.0), p(9.5, 8.0)));
    others_unchanged(&before, &project, &[east]);

    History::default()
        .execute(
            &mut moved,
            Command::MoveElements {
                ids: vec![east],
                delta: p(-0.5, 0.0),
            },
        )
        .unwrap();
    assert_eq!(project.element(east), moved.element(east), "the same as a plan move");
}

/// WAL-033, ELM-013: a locked joined wall refuses the offset with
/// `keep_joined`, which would change it, and does not matter without it.
#[test]
fn a_locked_neighbour_refuses_keep_joined() {
    let (mut project, [_, east, north, _]) = ring();
    let mut locked = project.element(north).unwrap().clone();
    locked.locked = true;
    History::default()
        .execute(&mut project, Command::UpdateElements(vec![locked]))
        .unwrap();
    let error = refused(&mut project, offset_wall(east, 0.5, true));
    assert!(matches!(error, CommandError::Locked(_)), "{error:?}");
    execute_exactly(&mut project, offset_wall(east, 0.5, false));
}

/// WAL-033: offsetting the south wall of the two-storey shell's ground
/// storey by 0.3 m with `keep_joined` moves the joined ends of the west and
/// east walls and trims the interior T stem standing on it onto the new
/// line; the walls of the upper storey, joined in plan at the same points,
/// stay.
#[test]
fn keep_joined_trims_t_stems_and_stays_on_the_storey() {
    let mut project = samples::two_storey_shell();
    let ground = project.storeys.ground();
    let on_ground = |project: &Project, start, end| {
        project
            .elements
            .values()
            .find(|e| e.storey == ground && e.as_wall().is_some_and(|w| close(w.start, start) && close(w.end, end)))
            .unwrap()
            .id
    };
    let south = on_ground(&project, p(0.0, 0.0), p(12.0, 0.0));
    let east = on_ground(&project, p(12.0, 0.0), p(12.0, 9.0));
    let west = on_ground(&project, p(0.0, 9.0), p(0.0, 0.0));
    let stem = on_ground(&project, p(5.0, 0.0), p(5.0, 6.0));
    let before = project.clone();
    execute_exactly(&mut project, offset_wall(south, 0.3, true));
    let s = wall_of(&project, south);
    assert!(
        close(s.start, p(0.0, 0.3)) && close(s.end, p(12.0, 0.3)),
        "{} {}",
        s.start,
        s.end
    );
    assert_eq!(wall_of(&project, west).end.to_array(), s.start.to_array());
    assert_eq!(wall_of(&project, east).start.to_array(), s.end.to_array());
    let t = wall_of(&project, stem);
    assert!(
        close(t.start, p(5.0, 0.3)),
        "the stem is trimmed onto the new line: {}",
        t.start
    );
    assert_eq!(t.end, p(5.0, 6.0));
    others_unchanged(&before, &project, &[south, east, west, stem]);
}

/// WAL-033: at an oblique L junction the joined wall's end goes where its
/// own line meets the offset line, and the offset wall's end slides along
/// the offset line to the same point, bit-identical, so the junction stays
/// closed and both walls keep their directions. An offset wall standing as
/// a T stem on another wall slides its end along the offset line onto that
/// wall's line.
#[test]
fn oblique_junctions_stay_closed() {
    let (mut project, ids) = project_with_walls(&[((0.0, 0.0), (4.0, 0.0)), ((4.0, 0.0), (6.0, 3.0))]);
    let (a, b) = (ids[0], ids[1]);
    execute_exactly(&mut project, offset_wall(a, 0.5, true));
    let (wa, wb) = (wall_of(&project, a), wall_of(&project, b));
    assert_eq!(wa.end.to_array(), wb.start.to_array(), "the junction stays closed");
    assert!(close(wa.end, p(4.0 + 1.0 / 3.0, 0.5)), "{}", wa.end);
    assert!(close(wa.start, p(0.0, 0.5)), "{}", wa.start);
    assert_eq!(wb.end, p(6.0, 3.0));
    assert!(
        wb.direction().perp_dot(p(2.0, 3.0).normalize()).abs() < 1e-12,
        "b keeps its direction"
    );

    let (mut project, ids) = project_with_walls(&[((0.0, 0.0), (10.0, 0.0)), ((5.0, 0.0), (7.0, 4.0))]);
    let stem = ids[1];
    let before = project.clone();
    execute_exactly(&mut project, offset_wall(stem, 0.5, true));
    let t = wall_of(&project, stem);
    assert!(
        t.start.y.abs() < 1e-12,
        "the stem's start stays on the through wall: {}",
        t.start
    );
    let normal = p(2.0, 4.0).normalize().perp();
    let moved_line = p(5.0, 0.0) + normal * 0.5;
    assert!(
        (t.start - moved_line).perp_dot(p(2.0, 4.0).normalize()).abs() < 1e-12,
        "on the offset line"
    );
    assert!(close(t.end, p(7.0, 4.0) + normal * 0.5), "{}", t.end);
    others_unchanged(&before, &project, &[stem]);
}

/// WAL-033: a joined wall running parallel to the offset wall, its
/// collinear continuation, cannot follow onto the offset line: it is left
/// alone and a note says so.
#[test]
fn a_parallel_neighbour_is_left_alone_with_a_note() {
    let (mut project, ids) = project_with_walls(&[((0.0, 0.0), (4.0, 0.0)), ((4.0, 0.0), (8.0, 0.0))]);
    let (a, c) = (ids[0], ids[1]);
    let before = project.clone();
    let notes = execute_exactly(&mut project, offset_wall(a, 0.5, true));
    let wa = wall_of(&project, a);
    assert_eq!((wa.start, wa.end), (p(0.0, 0.5), p(4.0, 0.5)));
    assert_eq!(project.element(c), before.element(c));
    assert!(notes.contains(&CommandNote::NotFollowed { element: c }), "{notes:?}");
}

/// WAL-033: an offset that would turn a joined wall around, its end pushed
/// past its other end, is refused, naming that wall.
#[test]
fn an_offset_that_turns_a_joined_wall_around_is_refused() {
    let (mut project, ids) = project_with_walls(&[((0.0, 0.0), (4.0, 0.0)), ((4.0, 0.0), (4.0, 1.0))]);
    let CommandError::Invalid(message) = refused(&mut project, offset_wall(ids[0], 2.0, true)) else {
        panic!("expected CommandError::Invalid");
    };
    let name = &project.element(ids[1]).unwrap().name;
    assert!(
        matches!(message.arg("name"), Some(Arg::Text(n)) if n == name),
        "{message:?}"
    );
    assert_eq!(
        reason(CommandError::Invalid(message)).key(),
        "model-error-joined-wall-reversed"
    );
}

/// WAL-004 regression: changing the thickness through `UpdateElements`, as
/// the properties strip does with the thickness field's setter, keeps start
/// and end bit-identical for all four reference-line locations, and moves
/// the faces as the location says.
#[test]
fn thickness_edits_keep_start_and_end_for_every_reference_line() {
    let thickness = KindTag::Wall
        .descriptor()
        .fields
        .iter()
        .find(|f| f.key == "thickness")
        .unwrap();
    for location in [
        ReferenceLine::Outside,
        ReferenceLine::Center,
        ReferenceLine::Inside,
        ReferenceLine::Custom(0.1),
    ] {
        let (mut project, ids) = project_with_walls(&[((1.0, 2.0), (5.0, 5.0))]);
        set_walls(&mut project, &ids, 0.3, location);
        let before = wall_of(&project, ids[0]).clone();
        let mut element = project.element(ids[0]).unwrap().clone();
        (thickness.set)(&mut element, &FieldValue::Length(0.5), &project);
        History::default()
            .execute(&mut project, Command::UpdateElements(vec![element]))
            .unwrap();
        let after = wall_of(&project, ids[0]);
        assert_eq!(after.start.to_array(), before.start.to_array(), "{location:?}: start");
        assert_eq!(after.end.to_array(), before.end.to_array(), "{location:?}: end");
        assert_eq!(after.reference_line, location, "{location:?}");
        assert_eq!(after.thickness, 0.5);
        let (exterior, interior) = after.reference_line.face_offsets(after.thickness);
        let expected = match location {
            ReferenceLine::Outside => (0.0, 0.5),
            ReferenceLine::Center => (-0.25, 0.25),
            ReferenceLine::Inside => (-0.5, 0.0),
            ReferenceLine::Custom(_) => (-0.1, 0.4),
        };
        assert_near(exterior, expected.0, &format!("{location:?}: exterior face"));
        assert_near(interior, expected.1, &format!("{location:?}: interior face"));
    }
}

/// The new operations survive a JSON round trip, ready for the journal.
#[test]
fn wall_reshape_commands_round_trip_through_serde() {
    let element = ElementId::new();
    for (part, op) in [
        (face(WallSide::Exterior), ReshapeOp::MoveFace { offset: -0.3 }),
        (
            REFERENCE_LINE,
            ReshapeOp::OffsetWall {
                distance: 0.5,
                keep_joined: true,
            },
        ),
    ] {
        let command = reshape(element, part, op);
        let json = serde_json::to_string(&command).unwrap();
        assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), command, "{json}");
    }
}
