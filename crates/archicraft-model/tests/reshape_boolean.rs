//! Union, difference and holes through `Command::Reshape` (EDT-015,
//! SLB-003, SLB-008): a drawn polygon added to or subtracted from the
//! outline of a 12 x 9 m slab (108 m²), holes added and deleted, each
//! executed, undone and redone exactly, and the refusals with their
//! messages.

#![allow(clippy::unwrap_used)]

use archicraft_model::glam::DVec2;
use archicraft_model::outline::{Outline, ReshapeOp, RingIndex};
use archicraft_model::selection::PartTarget;
use archicraft_model::template::default_metric_project;
use archicraft_model::{Arg, Command, CommandError, ElementId, History, KindTag, Message, PartRef, Project};

const OUTER: RingIndex = 0;

fn p(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

/// The corners of the rectangle from `min` to `max`, counter-clockwise.
fn rectangle(min: (f64, f64), max: (f64, f64)) -> Vec<DVec2> {
    vec![p(min.0, min.1), p(max.0, min.1), p(max.0, max.1), p(min.0, max.1)]
}

/// A project with one 12 x 9 m slab on the ground storey.
fn slab_project() -> (Project, ElementId) {
    let mut project = default_metric_project();
    let slab = project.new_slab(
        project.storeys.ground(),
        rectangle((0.0, 0.0), (12.0, 9.0)),
        Vec::new(),
        0,
    );
    let id = slab.id;
    History::default()
        .execute(&mut project, Command::AddElements(vec![slab]))
        .unwrap();
    (project, id)
}

fn outline(project: &Project, id: ElementId) -> &Outline {
    &project.element(id).unwrap().as_slab().unwrap().outline
}

fn on_ring(element: ElementId, ring: RingIndex, op: ReshapeOp) -> Command {
    Command::Reshape {
        targets: vec![PartTarget {
            element,
            part: PartRef::Ring { ring },
        }],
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
/// project exactly and redo reapplies it. Leaves the command applied.
#[track_caller]
fn execute_exactly(project: &mut Project, history: &mut History, command: Command) {
    let label = command.label();
    let before = content(project);
    let depth = history.undo_len();
    history
        .execute(project, command)
        .unwrap_or_else(|e| panic!("{label}: {e}"));
    let after = content(project);
    assert_ne!(after, before, "{label} changes the project");
    assert_eq!(history.undo_len(), depth + 1, "{label} is one undo step");
    assert_eq!(history.undo(project).as_ref(), Some(&label));
    assert_eq!(content(project), before, "undo of {label}");
    assert_eq!(history.redo(project).as_ref(), Some(&label));
    assert_eq!(content(project), after, "redo of {label}");
}

/// Executes `command`, expects it refused and the project unchanged, and
/// returns the reason inside the element's error.
#[track_caller]
fn refused(project: &mut Project, command: Command) -> Message {
    let before = content(project);
    let mut history = History::default();
    let error = history.execute(project, command).unwrap_err();
    assert_eq!(content(project), before, "a refused command changes nothing");
    assert_eq!(history.undo_len(), 0);
    let CommandError::Invalid(message) = error else {
        panic!("expected CommandError::Invalid, got {error:?}");
    };
    match message.arg("reason") {
        Some(Arg::Nested(inner)) => (**inner).clone(),
        _ => message,
    }
}

#[track_caller]
fn assert_area(outline: &Outline, expected: f64) {
    assert!(
        (outline.area() - expected).abs() < 1e-9,
        "area {}, expected {expected}",
        outline.area()
    );
}

/// EDT-015, SLB-008: the rectangle x 11..14, y 2..4 overlaps the east edge
/// by 1 m and adds 2 x 2 m: one ring of 112 m² with the four corners of the
/// slab unchanged.
#[test]
fn union_with_an_overlapping_rectangle_adds_its_area() {
    let (mut project, slab) = slab_project();
    let mut history = History::default();
    let command = on_ring(
        slab,
        OUTER,
        ReshapeOp::Union {
            polygon: rectangle((11.0, 2.0), (14.0, 4.0)),
        },
    );
    assert_eq!(command.label().key(), "model-label-union");
    execute_exactly(&mut project, &mut history, command);
    let result = outline(&project, slab);
    assert_eq!(result.rings.len(), 1);
    assert_area(result, 112.0);
    let points: Vec<DVec2> = result.outer().points().collect();
    assert_eq!(
        points,
        [
            p(0.0, 0.0),
            p(12.0, 0.0),
            p(12.0, 2.0),
            p(14.0, 2.0),
            p(14.0, 4.0),
            p(12.0, 4.0),
            p(12.0, 9.0),
            p(0.0, 9.0)
        ],
        "starts at the old node 0, corners bit-identical"
    );
}

/// EDT-015, SLB-008: the rectangle x 10..13, y 7..10 cuts a 2 x 2 m notch
/// out of the north-east corner: 104 m².
#[test]
fn difference_cuts_a_notch() {
    let (mut project, slab) = slab_project();
    let mut history = History::default();
    let command = on_ring(
        slab,
        OUTER,
        ReshapeOp::Difference {
            polygon: rectangle((10.0, 7.0), (13.0, 10.0)),
        },
    );
    assert_eq!(command.label().key(), "model-label-difference");
    execute_exactly(&mut project, &mut history, command);
    let result = outline(&project, slab);
    assert_eq!(result.rings.len(), 1);
    assert_area(result, 104.0);
    let points: Vec<DVec2> = result.outer().points().collect();
    assert_eq!(
        points,
        [
            p(0.0, 0.0),
            p(12.0, 0.0),
            p(12.0, 7.0),
            p(10.0, 7.0),
            p(10.0, 9.0),
            p(0.0, 9.0)
        ]
    );
}

/// EDT-015, SLB-003: a difference strictly inside the outline adds a hole,
/// with the same result as adding the hole explicitly.
#[test]
fn a_difference_strictly_inside_adds_a_hole_as_add_hole_does() {
    let square = rectangle((2.0, 2.0), (4.0, 4.0));
    let (mut by_difference, slab) = slab_project();
    let mut history = History::default();
    execute_exactly(
        &mut by_difference,
        &mut history,
        on_ring(
            slab,
            OUTER,
            ReshapeOp::Difference {
                polygon: square.clone(),
            },
        ),
    );
    let result = outline(&by_difference, slab);
    assert_eq!(result.rings.len(), 2, "one hole");
    assert_area(result, 104.0);
    assert!(!result.holes()[0].is_counter_clockwise(), "holes run clockwise");

    let (mut by_add_hole, other) = slab_project();
    let command = on_ring(other, OUTER, ReshapeOp::AddHole { polygon: square });
    assert_eq!(command.label().key(), "model-label-add-hole");
    execute_exactly(&mut by_add_hole, &mut History::default(), command);
    assert_eq!(outline(&by_add_hole, other), outline(&by_difference, slab));
}

/// EDT-015, SLB-003: a difference overlapping an existing hole enlarges that
/// hole instead of adding a second one.
#[test]
fn a_difference_overlapping_a_hole_enlarges_it() {
    let (mut project, slab) = slab_project();
    let mut history = History::default();
    execute_exactly(
        &mut project,
        &mut history,
        on_ring(
            slab,
            OUTER,
            ReshapeOp::AddHole {
                polygon: rectangle((2.0, 2.0), (4.0, 4.0)),
            },
        ),
    );
    execute_exactly(
        &mut project,
        &mut history,
        on_ring(
            slab,
            OUTER,
            ReshapeOp::Difference {
                polygon: rectangle((3.0, 3.0), (5.0, 5.0)),
            },
        ),
    );
    let result = outline(&project, slab);
    assert_eq!(result.rings.len(), 2, "still one hole");
    assert_area(result, 108.0 - 7.0);
    assert_eq!(result.holes()[0].len(), 8);
}

/// EDT-015, SLB-003: a union covering a hole fills it.
#[test]
fn a_union_covering_a_hole_removes_it() {
    let (mut project, slab) = slab_project();
    let mut history = History::default();
    execute_exactly(
        &mut project,
        &mut history,
        on_ring(
            slab,
            OUTER,
            ReshapeOp::AddHole {
                polygon: rectangle((2.0, 2.0), (4.0, 4.0)),
            },
        ),
    );
    execute_exactly(
        &mut project,
        &mut history,
        on_ring(
            slab,
            OUTER,
            ReshapeOp::Union {
                polygon: rectangle((1.0, 1.0), (5.0, 5.0)),
            },
        ),
    );
    let result = outline(&project, slab);
    assert_eq!(result.rings.len(), 1, "the hole is gone");
    assert_area(result, 108.0);
    let points: Vec<DVec2> = result.outer().points().collect();
    assert_eq!(points, rectangle((0.0, 0.0), (12.0, 9.0)));
}

/// EDT-015: the refusals name what is wrong and, where the slab must be
/// split or deleted instead, the kind.
#[test]
fn unions_and_differences_that_give_no_single_outline_are_refused() {
    let (mut project, slab) = slab_project();
    let disjoint = refused(
        &mut project,
        on_ring(
            slab,
            OUTER,
            ReshapeOp::Union {
                polygon: rectangle((20.0, 0.0), (22.0, 2.0)),
            },
        ),
    );
    assert_eq!(disjoint.key(), "model-error-union-disjoint");

    let split = refused(
        &mut project,
        on_ring(
            slab,
            OUTER,
            ReshapeOp::Difference {
                polygon: rectangle((5.0, -1.0), (7.0, 10.0)),
            },
        ),
    );
    assert_eq!(split.key(), "model-error-difference-split");
    assert_eq!(split.arg("kind"), Some(&Arg::Kind(KindTag::Slab)));

    let everything = refused(
        &mut project,
        on_ring(
            slab,
            OUTER,
            ReshapeOp::Difference {
                polygon: rectangle((-1.0, -1.0), (13.0, 10.0)),
            },
        ),
    );
    assert_eq!(everything.key(), "model-error-difference-everything");
    assert_eq!(everything.arg("kind"), Some(&Arg::Kind(KindTag::Slab)));

    let outside = refused(
        &mut project,
        on_ring(
            slab,
            OUTER,
            ReshapeOp::Difference {
                polygon: rectangle((20.0, 0.0), (22.0, 2.0)),
            },
        ),
    );
    assert_eq!(outside.key(), "model-error-boolean-no-change");
}

/// SLB-003: a hole must lie inside the outline without touching it or
/// another hole; the drawn polygon must be a valid ring.
#[test]
fn add_hole_touching_the_outline_or_a_hole_is_refused() {
    let (mut project, slab) = slab_project();
    let add_hole = |polygon| on_ring(slab, OUTER, ReshapeOp::AddHole { polygon });
    let touching = refused(&mut project, add_hole(rectangle((0.0, 2.0), (2.0, 4.0))));
    assert_eq!(touching.key(), "model-error-hole-outside");
    let outside = refused(&mut project, add_hole(rectangle((11.0, 2.0), (14.0, 4.0))));
    assert_eq!(outside.key(), "model-error-hole-outside");

    History::default()
        .execute(&mut project, add_hole(rectangle((2.0, 2.0), (4.0, 4.0))))
        .unwrap();
    let overlapping = refused(&mut project, add_hole(rectangle((3.0, 3.0), (5.0, 5.0))));
    assert_eq!(overlapping.key(), "model-error-holes-overlap");

    let line = refused(&mut project, add_hole(vec![p(6.0, 6.0), p(7.0, 7.0), p(8.0, 8.0)]));
    assert_eq!(line.key(), "model-error-polygon-area");
}

/// SLB-003: deleting ring 1 removes the hole and undo restores it; the
/// outer ring is no hole to delete, and a ring that is gone is not found.
#[test]
fn delete_hole_removes_the_ring_and_undo_restores_it() {
    let (mut project, slab) = slab_project();
    let mut history = History::default();
    execute_exactly(
        &mut project,
        &mut history,
        on_ring(
            slab,
            OUTER,
            ReshapeOp::AddHole {
                polygon: rectangle((2.0, 2.0), (4.0, 4.0)),
            },
        ),
    );
    let with_hole = outline(&project, slab).clone();
    let command = on_ring(slab, 1, ReshapeOp::DeleteHole);
    assert_eq!(command.label().key(), "model-label-delete-hole");
    execute_exactly(&mut project, &mut history, command);
    assert_eq!(outline(&project, slab).rings.len(), 1);
    assert_area(outline(&project, slab), 108.0);
    history.undo(&mut project).unwrap();
    assert_eq!(outline(&project, slab), &with_hole);
    history.redo(&mut project).unwrap();

    let outer = refused(&mut project, on_ring(slab, OUTER, ReshapeOp::DeleteHole));
    assert_eq!(outer.key(), "model-error-reshape-part");
    let error = History::default()
        .execute(&mut project, on_ring(slab, 1, ReshapeOp::DeleteHole))
        .unwrap_err();
    assert!(matches!(error, CommandError::NotFound(_)), "{error:?}");
}

/// SLB-003: deleting two holes in one command addresses both as they were
/// before it.
#[test]
fn two_holes_are_deleted_in_one_command() {
    let (mut project, slab) = slab_project();
    let mut history = History::default();
    for square in [
        rectangle((2.0, 2.0), (4.0, 4.0)),
        rectangle((6.0, 2.0), (8.0, 4.0)),
        rectangle((2.0, 6.0), (4.0, 8.0)),
    ] {
        history
            .execute(
                &mut project,
                on_ring(slab, OUTER, ReshapeOp::AddHole { polygon: square }),
            )
            .unwrap();
    }
    let last = outline(&project, slab).rings[3].clone();
    execute_exactly(
        &mut project,
        &mut history,
        Command::Reshape {
            targets: [1, 2]
                .map(|ring| PartTarget {
                    element: slab,
                    part: PartRef::Ring { ring },
                })
                .to_vec(),
            op: ReshapeOp::DeleteHole,
        },
    );
    assert_eq!(outline(&project, slab).rings.len(), 2);
    assert_eq!(outline(&project, slab).rings[1], last);
}

/// NFR-MNT-001: every new operation survives a serde round trip, as the
/// command journal needs.
#[test]
fn polygon_operations_round_trip_through_serde() {
    let third = 1.0 / 3.0;
    let polygon = vec![p(0.1, 0.2), p(12.0 + third, 0.7), p(5.0, 9.0 - third)];
    for op in [
        ReshapeOp::Union {
            polygon: polygon.clone(),
        },
        ReshapeOp::Difference {
            polygon: polygon.clone(),
        },
        ReshapeOp::AddHole { polygon },
        ReshapeOp::DeleteHole,
    ] {
        let command = on_ring(ElementId::new(), OUTER, op);
        let json = serde_json::to_string(&command).unwrap();
        assert_eq!(serde_json::from_str::<Command>(&json).unwrap(), command, "{json}");
    }
}
