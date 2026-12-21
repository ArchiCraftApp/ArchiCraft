//! Offset copy (EDT-010, EDT-023): `wall_chains` finds the chains of walls
//! joined end to end, `Command::OffsetCopy` copies every chain as a joined
//! chain at a typed distance and every other element through
//! `Kind::offset_copy`, as one undo step, and `offset_polyline` moves the
//! segments of an open or closed polyline with mitred joints, exactly as
//! `Outline::offset_ring` moves a ring's edges.

#![allow(clippy::unwrap_used)]

mod common;

use archicraft_model::command::CommandNote;
use archicraft_model::glam::DVec2;
use archicraft_model::kinds::Dummy;
use archicraft_model::outline::{Outline, PolylineOffset, offset_polyline};
use archicraft_model::template::default_metric_project;
use archicraft_model::wall_chain::{ChainWall, WallChain, wall_chains};
use archicraft_model::{
    Arg, Command, CommandError, Element, ElementId, History, KindTag, Message, Project, Wall, samples,
};

fn p(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

fn close(a: DVec2, b: DVec2) -> bool {
    a.distance(b) < 1e-9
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
/// returns its notes.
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

/// The message nested as `name` in `message`.
#[track_caller]
fn nested(message: &Message, name: &str) -> Message {
    match message.arg(name) {
        Some(Arg::Nested(inner)) => (**inner).clone(),
        other => panic!("{message}: {name} is not a nested message: {other:?}"),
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
    let mut project = default_metric_project();
    let walls: Vec<Element> = lines
        .iter()
        .enumerate()
        .map(|(nth, &(start, end))| {
            let mut wall = common::wall(&project, start, end);
            wall.name = project.next_element_name(KindTag::Wall, u32::try_from(nth).unwrap());
            wall
        })
        .collect();
    let ids = walls.iter().map(|w| w.id).collect();
    History::default()
        .execute(&mut project, Command::AddElements(walls))
        .unwrap();
    (project, ids)
}

fn forward(id: ElementId) -> ChainWall {
    ChainWall { id, reversed: false }
}

fn reversed(id: ElementId) -> ChainWall {
    ChainWall { id, reversed: true }
}

fn offset_copy(sources: &[ElementId], distance: f64) -> (Command, Vec<ElementId>) {
    let new_ids: Vec<ElementId> = sources.iter().map(|_| ElementId::new()).collect();
    let command = Command::OffsetCopy {
        sources: sources.to_vec(),
        distance,
        new_ids: new_ids.clone(),
    };
    (command, new_ids)
}

/// EDT-023: the four exterior walls of `storey_with_walls_and_slab` form one
/// closed chain, counter-clockwise from the first wall asked for, every wall
/// running with the chain.
#[test]
fn the_exterior_walls_of_a_storey_form_one_closed_chain() {
    let (project, [south, east, north, west]) = ring();
    let chains = wall_chains(&project, &[east, west, south, north]);
    assert_eq!(
        chains,
        vec![WallChain {
            walls: vec![forward(east), forward(north), forward(west), forward(south)],
            closed: true,
        }]
    );
}

/// EDT-023: on the ground storey of `two_storey_shell` the interior wall,
/// whose start stands on the south wall's reference line away from its
/// ends (a T junction), is its own open chain beside the closed ring; walls
/// of another storey never join a chain, although their ends lie at the
/// same plan points.
#[test]
fn a_t_stem_is_its_own_open_chain_and_storeys_do_not_chain() {
    let project = samples::two_storey_shell();
    let ground = project.storeys.ground();
    let walls_on = |storey| -> Vec<ElementId> {
        project
            .elements
            .values()
            .filter(|e| e.storey == storey && e.as_wall().is_some())
            .map(|e| e.id)
            .collect()
    };
    let ground_walls = walls_on(ground);
    assert_eq!(ground_walls.len(), 5);
    let interior = *ground_walls
        .iter()
        .find(|&&id| close(wall_of(&project, id).start, p(5.0, 0.0)))
        .unwrap();
    let chains = wall_chains(&project, &ground_walls);
    assert_eq!(chains.len(), 2, "{chains:?}");
    let ring = chains.iter().find(|c| c.closed).expect("the closed ring");
    assert_eq!(ring.walls.len(), 4);
    assert!(ring.walls.iter().all(|w| !w.reversed && w.id != interior));
    assert!(chains.contains(&WallChain {
        walls: vec![forward(interior)],
        closed: false,
    }));

    let every_wall: Vec<ElementId> = project
        .elements
        .values()
        .filter(|e| e.as_wall().is_some())
        .map(|e| e.id)
        .collect();
    let chains = wall_chains(&project, &every_wall);
    assert_eq!(chains.len(), 4, "a ring and an interior wall on each storey");
    for chain in &chains {
        let storey = project.element(chain.walls[0].id).unwrap().storey;
        assert!(
            chain
                .walls
                .iter()
                .all(|w| project.element(w.id).unwrap().storey == storey)
        );
    }
}

/// EDT-023: a node where three walls meet ends every chain through it; a
/// node of two walls continues the chain, which runs from one open end to
/// the other in the direction of the first wall asked for, marking walls
/// drawn the other way round as reversed. Elements that are not walls, and
/// ids asked for twice, are left out.
#[test]
fn a_node_of_three_walls_ends_a_chain() {
    // a and b meet c at (5, 0); d continues b at (10, 0) and is drawn
    // towards it; e continues d.
    let (mut project, ids) = project_with_walls(&[
        ((0.0, 0.0), (5.0, 0.0)),
        ((5.0, 0.0), (10.0, 0.0)),
        ((5.0, 0.0), (5.0, 4.0)),
        ((10.0, 4.0), (10.0, 0.0)),
        ((10.0, 4.0), (14.0, 4.0)),
    ]);
    let [a, b, c, d, e] = ids[..] else { unreachable!() };
    let chains = wall_chains(&project, &[a, b, c, d, e]);
    assert_eq!(
        chains,
        vec![
            WallChain {
                walls: vec![forward(a)],
                closed: false,
            },
            WallChain {
                walls: vec![forward(b), reversed(d), forward(e)],
                closed: false,
            },
            WallChain {
                walls: vec![forward(c)],
                closed: false,
            },
        ]
    );

    // Asked for with d first, the chain runs in d's direction, the other
    // way round.
    let chains = wall_chains(&project, &[d, e, b]);
    assert_eq!(
        chains,
        vec![WallChain {
            walls: vec![reversed(e), forward(d), reversed(b)],
            closed: false,
        }]
    );

    // Without c, the node at (5, 0) joins a and b.
    let slab = project.new_slab(
        project.storeys.ground(),
        vec![p(20.0, 0.0), p(24.0, 0.0), p(24.0, 3.0), p(20.0, 3.0)],
        Vec::new(),
        0,
    );
    let slab_id = slab.id;
    History::default()
        .execute(&mut project, Command::AddElements(vec![slab]))
        .unwrap();
    let chains = wall_chains(&project, &[a, slab_id, b, a, ElementId::new()]);
    assert_eq!(
        chains,
        vec![WallChain {
            walls: vec![forward(a), forward(b)],
            closed: false,
        }]
    );
}

/// EDT-010, EDT-023: an offset copy of the exterior ring by 0.3 m towards
/// the interior creates four walls with the supplied ids, named from the
/// wall counter, whose consecutive ends coincide exactly and which form the
/// 9.4 x 7.4 m ring; each copy keeps its source's direction and parameters.
/// Undo removes the copies.
#[test]
fn an_offset_copy_of_the_ring_is_a_joined_ring() {
    let (mut project, walls) = ring();
    let before = project.clone();
    let (command, new_ids) = offset_copy(&walls, 0.3);
    assert_eq!(
        command.label(),
        Message::new("model-label-offset-copy").count("count", 4)
    );
    let notes = execute_exactly(&mut project, command);
    assert!(notes.is_empty(), "{notes:?}");

    assert_eq!(project.elements.len(), before.elements.len() + 4);
    for (k, id) in walls.iter().enumerate() {
        assert_eq!(project.element(*id), before.element(*id), "the source stays");
        let copy = project.element(new_ids[k]).unwrap();
        let source = before.element(*id).unwrap();
        assert_eq!(copy.name, format!("W-{:03}", k + 5));
        assert_eq!(
            Element {
                id: source.id,
                name: source.name.clone(),
                kind: source.kind.clone(),
                ..copy.clone()
            },
            *source,
            "the copy keeps the envelope"
        );
        let (copy, source) = (wall_of(&project, new_ids[k]), wall_of(&before, *id));
        assert_eq!(
            Wall {
                start: source.start,
                end: source.end,
                ..copy.clone()
            },
            *source,
            "the copy keeps the parameters"
        );
        assert!(copy.direction().dot(source.direction()) > 0.0);
    }
    assert_eq!(project.counters.get(KindTag::Wall), 8);

    let copies: Vec<&Wall> = new_ids.iter().map(|&id| wall_of(&project, id)).collect();
    for k in 0..4 {
        let (this, next) = (copies[k], copies[(k + 1) % 4]);
        assert_eq!(
            this.end.to_array(),
            next.start.to_array(),
            "copy {k} and the next share their node bitwise"
        );
    }
    let corners = [p(0.3, 0.3), p(9.7, 0.3), p(9.7, 7.7), p(0.3, 7.7)];
    for (copy, corner) in copies.iter().zip(corners) {
        assert!(close(copy.start, corner), "{} != {corner}", copy.start);
    }
    assert!((copies[0].length() - 9.4).abs() < 1e-9);
    assert!((copies[1].length() - 7.4).abs() < 1e-9);

    let mut history = History::default();
    let (command, new_ids) = offset_copy(&walls, 0.3);
    history.execute(&mut project, command).unwrap();
    history.undo(&mut project);
    assert!(
        new_ids.iter().all(|&id| project.element(id).is_none()),
        "undo removes the copies"
    );
}

/// EDT-010: a single wall copies to one parallel wall at the distance, on
/// the left of its reference line for a positive distance and on the right
/// for a negative one; a copy of the wall through its kind's hook is the
/// same wall.
#[test]
fn a_single_wall_copies_to_one_parallel_wall() {
    let (mut project, ids) = project_with_walls(&[((1.0, 2.0), (5.0, 5.0))]);
    let source = wall_of(&project, ids[0]).clone();
    let (command, new_ids) = offset_copy(&ids, 0.5);
    execute_exactly(&mut project, command);
    let copy = wall_of(&project, new_ids[0]).clone();
    // The direction is (0.8, 0.6), its left-hand normal (-0.6, 0.8).
    assert!(
        close(copy.start, p(0.7, 2.4)) && close(copy.end, p(4.7, 5.4)),
        "{copy:?}"
    );
    assert_eq!(project.element(new_ids[0]).unwrap().name, "W-002");
    let hooked = project.element(ids[0]).unwrap().kind.offset_copy(0.5).unwrap();
    assert_eq!(hooked, archicraft_model::ElementKind::Wall(copy));

    let (command, new_ids) = offset_copy(&ids, -0.5);
    execute_exactly(&mut project, command);
    let right = wall_of(&project, new_ids[0]);
    assert!(
        close(right.start, p(1.3, 1.6)) && close(right.end, p(5.3, 4.6)),
        "{right:?}"
    );
    assert_eq!(wall_of(&project, ids[0]), &source);
}

/// EDT-023: an open chain copies with its walls joined at its inner nodes,
/// offset to the left of the chain's direction, so a wall drawn against the
/// chain moves to its own right; each copy keeps its source's direction.
#[test]
fn an_open_chain_copies_to_the_left_of_the_chain() {
    let (mut project, ids) = project_with_walls(&[((0.0, 0.0), (5.0, 0.0)), ((5.0, 4.0), (5.0, 0.0))]);
    let (command, new_ids) = offset_copy(&ids, 1.0);
    execute_exactly(&mut project, command);
    let (first, second) = (wall_of(&project, new_ids[0]), wall_of(&project, new_ids[1]));
    assert!(
        close(first.start, p(0.0, 1.0)) && close(first.end, p(4.0, 1.0)),
        "{first:?}"
    );
    assert!(
        close(second.start, p(4.0, 4.0)) && close(second.end, p(4.0, 1.0)),
        "{second:?}"
    );
    assert_eq!(first.end.to_array(), second.end.to_array());
}

/// EDT-010: an element of a kind that is not a wall copies through its
/// kind's hook `Kind::offset_copy` with the supplied id and the next name
/// of its kind, in the same step as walls.
#[test]
fn a_dummy_copies_through_its_kind_hook() {
    let (mut project, walls) = project_with_walls(&[((0.0, 0.0), (5.0, 0.0))]);
    let dummy = Dummy::new(p(10.0, 0.0), p(2.0, 1.0), project.materials[0].id).into_element(
        &project,
        project.storeys.ground(),
        0,
    );
    let dummy_id = dummy.id;
    History::default()
        .execute(&mut project, Command::AddElements(vec![dummy]))
        .unwrap();
    let (command, new_ids) = offset_copy(&[dummy_id, walls[0]], 0.5);
    execute_exactly(&mut project, command);
    let copy = project.element(new_ids[0]).unwrap();
    assert_eq!(copy.name, "X-002");
    let expected = project.element(dummy_id).unwrap().kind.offset_copy(0.5).unwrap();
    assert_eq!(copy.kind, expected);
    let moved = copy.as_dummy().unwrap();
    assert!(close(moved.origin, p(10.0, 0.5)), "{moved:?}");
    assert_eq!(project.element(new_ids[1]).unwrap().name, "W-002");
}

/// EDT-010: a slab has no offset copy (offset its edges instead): the
/// command fails as a whole with `CommandError::Unsupported`, naming the
/// slab and its kind, and copies none of the walls asked for with it.
#[test]
fn a_slab_source_fails_atomically_as_unsupported() {
    let (mut project, walls) = ring();
    let slab = project
        .elements
        .values()
        .find(|e| e.tag() == KindTag::Slab)
        .unwrap()
        .clone();
    let mut sources = walls.to_vec();
    sources.push(slab.id);
    let (command, _) = offset_copy(&sources, 0.3);
    let error = refused(&mut project, command);
    let CommandError::Unsupported(message) = &error else {
        panic!("expected CommandError::Unsupported, got {error:?}");
    };
    assert_eq!(message.key(), "model-error-element-invalid");
    assert_eq!(message.arg("name"), Some(&Arg::Text(slab.name.clone())));
    let reason = nested(message, "reason");
    assert_eq!(reason.key(), "model-error-offset-copy-unsupported");
    assert_eq!(nested(&reason, "kind"), Message::new("model-kind-slab"));
    assert_eq!(error.message(), *message);
}

/// EDT-010: a copy needs a finite distance other than zero, one new id per
/// source that no element has yet, and sources that exist; ids asked for
/// twice copy once.
#[test]
fn offset_copy_checks_its_distance_ids_and_sources() {
    let (mut project, ids) = project_with_walls(&[((0.0, 0.0), (5.0, 0.0))]);
    for distance in [0.0, f64::NAN, f64::INFINITY] {
        let (command, _) = offset_copy(&ids, distance);
        let error = refused(&mut project, command);
        assert_eq!(
            error,
            CommandError::Invalid(Message::new("model-error-invalid-distance"))
        );
    }
    let error = refused(
        &mut project,
        Command::OffsetCopy {
            sources: ids.clone(),
            distance: 0.5,
            new_ids: Vec::new(),
        },
    );
    assert_eq!(
        error,
        CommandError::Invalid(Message::new("model-error-offset-copy-ids"))
    );
    let error = refused(
        &mut project,
        Command::OffsetCopy {
            sources: ids.clone(),
            distance: 0.5,
            new_ids: ids.clone(),
        },
    );
    assert_eq!(
        error,
        CommandError::Invalid(Message::new("model-error-duplicate-element-id"))
    );
    let (command, _) = offset_copy(&[ElementId::new()], 0.5);
    let error = refused(&mut project, command);
    assert_eq!(
        error,
        CommandError::NotFound(Message::new("model-error-element-not-found"))
    );
    let (command, _) = offset_copy(&[], 0.5);
    assert_eq!(refused(&mut project, command), CommandError::NoChange);

    let (command, new_ids) = offset_copy(&[ids[0], ids[0]], 0.5);
    execute_exactly(&mut project, command);
    assert!(project.element(new_ids[0]).is_some());
    assert!(
        project.element(new_ids[1]).is_none(),
        "the second id of a repeated source is not used"
    );
    assert_eq!(project.elements.len(), 2);
}

/// EDT-010: a copy too far inside a closed chain would turn its walls
/// inside out; the command refuses it, naming a wall of the chain.
#[test]
fn an_offset_copy_larger_than_the_ring_is_refused() {
    let (mut project, walls) = ring();
    let (command, _) = offset_copy(&walls, 6.0);
    let error = refused(&mut project, command);
    let CommandError::Invalid(message) = error else {
        panic!("expected CommandError::Invalid, got {error:?}");
    };
    assert_eq!(nested(&message, "reason").key(), "model-error-offset-collapse");
}

/// A copy is a new element: it is unlocked and belongs to no group, even
/// when its source is locked or grouped (ELM-013, ELM-015).
#[test]
fn a_copy_is_unlocked_and_ungrouped() {
    let (mut project, ids) = project_with_walls(&[((0.0, 0.0), (5.0, 0.0)), ((0.0, 3.0), (5.0, 3.0))]);
    let mut history = History::default();
    history
        .execute(
            &mut project,
            Command::Group {
                group: archicraft_model::GroupId::new(),
                elements: ids.clone(),
            },
        )
        .unwrap();
    let mut locked = project.element(ids[0]).unwrap().clone();
    locked.locked = true;
    history
        .execute(&mut project, Command::UpdateElements(vec![locked]))
        .unwrap();
    let (command, new_ids) = offset_copy(&ids[..1], 0.5);
    execute_exactly(&mut project, command);
    let copy = project.element(new_ids[0]).unwrap();
    assert!(!copy.locked);
    assert_eq!(copy.group, None);
}

/// The segments of `offset` as start and end points.
fn segments(offset: &PolylineOffset) -> Vec<[DVec2; 2]> {
    (0..offset.segments.len()).map(|i| offset.segment(i).unwrap()).collect()
}

/// Distance of `q` from the line through `a` and `b`, positive on its right.
fn right_of(q: DVec2, a: DVec2, b: DVec2) -> f64 {
    (q - a).perp_dot((b - a).normalize())
}

/// EDT-010: an open polyline of three points gives two segments parallel to
/// their sources at the distance along the outward (right-hand) normal,
/// joined where their lines meet (a mitre); the free ends move straight
/// out.
#[test]
fn offset_polyline_mitres_an_open_polyline() {
    let points = [p(0.0, 0.0), p(4.0, 0.0), p(4.0, 3.0)];
    let offset = offset_polyline(&points, false, &[-0.5, -0.5]).unwrap();
    assert!(!offset.closed);
    assert_eq!(offset.points.len(), 3);
    assert_eq!(offset.segments, vec![0, 1]);
    let moved = segments(&offset);
    for (i, [start, end]) in moved.iter().enumerate() {
        let (a, b) = (points[i], points[i + 1]);
        assert!((right_of(*start, a, b) + 0.5).abs() < 1e-12, "segment {i} start");
        assert!((right_of(*end, a, b) + 0.5).abs() < 1e-12, "segment {i} end");
        assert!((*end - *start).normalize().dot((b - a).normalize()) > 1.0 - 1e-12);
    }
    assert_eq!(
        moved[0][1].to_array(),
        moved[1][0].to_array(),
        "the joint is shared bitwise"
    );
    assert!(close(offset.points[0], p(0.0, 0.5)));
    assert!(close(offset.points[1], p(3.5, 0.5)));
    assert!(close(offset.points[2], p(3.5, 3.0)));

    // Each segment by its own distance.
    let offset = offset_polyline(&points, false, &[1.0, 2.0]).unwrap();
    assert!(close(offset.points[0], p(0.0, -1.0)));
    assert!(close(offset.points[1], p(6.0, -1.0)));
    assert!(close(offset.points[2], p(6.0, 3.0)));
}

/// EDT-010: on a closed ring, offset_polyline gives exactly what
/// `Outline::offset_ring` gives, nodes and the new index of every edge,
/// including the connecting edge between parallel edges moved by different
/// distances.
#[test]
fn offset_polyline_on_a_closed_ring_equals_offset_ring() {
    let rings: [(Vec<DVec2>, Vec<f64>); 3] = [
        (
            vec![p(0.0, 0.0), p(10.0, 0.0), p(10.0, 8.0), p(0.0, 8.0)],
            vec![-0.3; 4],
        ),
        (
            vec![p(0.0, 0.0), p(6.0, 0.0), p(6.0, 2.0), p(2.5, 3.5), p(0.0, 2.0)],
            vec![0.25, -0.5, 0.75, 0.1, -0.2],
        ),
        (
            vec![p(0.0, 0.0), p(2.0, 0.0), p(4.0, 0.0), p(4.0, 3.0), p(0.0, 3.0)],
            vec![0.5, 0.2, 0.5, 0.5, 0.5],
        ),
    ];
    for (points, distances) in rings {
        let mut outline: Outline = Outline::from_point_rings([points.clone()]);
        let edges = outline.offset_ring(0, &distances).unwrap();
        let offset = offset_polyline(&points, true, &distances).unwrap();
        assert!(offset.closed);
        let ring: Vec<[f64; 2]> = outline.outer().points().map(|q| q.to_array()).collect();
        let polyline: Vec<[f64; 2]> = offset.points.iter().map(|q| q.to_array()).collect();
        assert_eq!(polyline, ring, "{points:?}");
        let edges: Vec<usize> = edges.into_iter().map(|e| usize::try_from(e).unwrap()).collect();
        assert_eq!(offset.segments, edges, "{points:?}");
    }
}

/// EDT-010: offset_polyline refuses a distance per segment that does not
/// match, fewer than two points, a non-finite distance and an offset that
/// turns a segment around.
#[test]
fn offset_polyline_refuses_bad_input_and_collapse() {
    let points = [p(0.0, 0.0), p(4.0, 0.0), p(4.0, 3.0)];
    assert!(offset_polyline(&points, false, &[0.5]).is_err());
    assert!(offset_polyline(&points, true, &[0.5, 0.5]).is_err());
    assert!(offset_polyline(&points[..1], false, &[]).is_err());
    assert!(offset_polyline(&points, false, &[f64::NAN, 0.5]).is_err());
    let square = [p(0.0, 0.0), p(1.0, 0.0), p(1.0, 1.0), p(0.0, 1.0)];
    let error = offset_polyline(&square, true, &[-0.6; 4]).unwrap_err();
    assert_eq!(error.message(), &Message::new("model-error-offset-collapse"));
}
