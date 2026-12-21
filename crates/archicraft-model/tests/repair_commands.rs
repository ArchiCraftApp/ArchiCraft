//! Outlines are validated and repaired on creation and on every edit
//! (EDT-018, EDT-019): commands store the repaired outline, report the
//! repairs as notes of the transaction, and the repair thresholds are
//! project settings changed by `Command::SetSettings`.

#![allow(clippy::unwrap_used)]

use archicraft_model::command::CommandNote;
use archicraft_model::glam::DVec2;
use archicraft_model::outline::ReshapeOp;
use archicraft_model::project::RepairThresholds;
use archicraft_model::selection::PartTarget;
use archicraft_model::template::default_metric_project;
use archicraft_model::validate::RepairKind;
use archicraft_model::{
    Command, CommandError, Element, History, MODEL_TOLERANCE, Message, PartRef, Project, ProjectSettings,
};

fn p(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

fn square() -> Vec<DVec2> {
    vec![p(0.0, 0.0), p(4.0, 0.0), p(4.0, 4.0), p(0.0, 4.0)]
}

/// The square with a 0.05 mm edge on its right side.
fn with_short_edge() -> Vec<DVec2> {
    let mut ring = square();
    ring.insert(2, p(4.0, 0.000_05));
    ring
}

fn slab(project: &Project, ring: Vec<DVec2>) -> Element {
    project.new_slab(project.storeys.ground(), ring, Vec::new(), 0)
}

fn outline_of(project: &Project, element: &Element) -> Vec<DVec2> {
    project
        .element(element.id)
        .unwrap()
        .as_slab()
        .unwrap()
        .outline
        .outer()
        .points()
        .collect()
}

/// The project without its revision, which counts every change including
/// undo and redo.
fn content(project: &Project) -> Project {
    Project {
        revision: 0,
        ..project.clone()
    }
}

/// EDT-019: an UpdateElements whose slab outline has a 0.05 mm edge
/// succeeds; the stored outline lacks the edge, the last notes name the
/// element and the repair, and undo restores the element as it was.
#[test]
fn an_edit_with_a_short_edge_is_repaired_and_reported() {
    let mut project = default_metric_project();
    let mut history = History::default();
    let original = slab(&project, square());
    history
        .execute(&mut project, Command::AddElements(vec![original.clone()]))
        .unwrap();
    assert!(history.last_notes().is_empty());
    let before = content(&project);
    let stored = project.element(original.id).unwrap().clone();

    let mut edited = stored.clone();
    edited.as_slab_mut().unwrap().outline = slab(&project, with_short_edge()).as_slab().unwrap().outline.clone();
    history
        .execute(&mut project, Command::UpdateElements(vec![edited]))
        .unwrap();
    assert_eq!(outline_of(&project, &original), square());
    let notes = history.last_notes();
    assert_eq!(notes.len(), 1, "{notes:?}");
    let CommandNote::Repair(repair) = &notes[0] else {
        panic!("{notes:?}");
    };
    assert_eq!(repair.element, Some(original.id));
    assert_eq!(repair.ring, 0);
    assert_eq!(repair.kind, RepairKind::ShortEdges(1));

    history.undo(&mut project).unwrap();
    assert_eq!(content(&project), before);
    assert_eq!(project.element(original.id), Some(&stored));
    assert!(history.last_notes().is_empty());
}

/// EDT-018: AddElements repairs as UpdateElements does: a slab created
/// with a duplicate vertex is stored without it, with a note.
#[test]
fn creating_a_slab_repairs_its_outline() {
    let mut project = default_metric_project();
    let mut history = History::default();
    let mut ring = square();
    ring.insert(1, p(0.0, 0.0));
    let created = slab(&project, ring);
    history
        .execute(&mut project, Command::AddElements(vec![created.clone()]))
        .unwrap();
    assert_eq!(outline_of(&project, &created), square());
    let notes = history.last_notes();
    assert!(
        matches!(notes, [CommandNote::Repair(r)] if r.kind == RepairKind::MergedVertices(1) && r.element == Some(created.id)),
        "{notes:?}"
    );
}

/// The bow tie of the existing space test: (0, 0), (4, 3), (4, 0), (0, 4).
fn bow_tie() -> Vec<DVec2> {
    vec![p(0.0, 0.0), p(4.0, 3.0), p(4.0, 0.0), p(0.0, 4.0)]
}

/// The reason inside an element's error.
fn reason(error: CommandError) -> Message {
    let CommandError::Invalid(message) = error else {
        panic!("expected CommandError::Invalid, got {error:?}");
    };
    match message.arg("reason") {
        Some(archicraft_model::Arg::Nested(inner)) => (**inner).clone(),
        _ => message,
    }
}

/// EDT-018, validated on creation: AddElements rejects a self-intersecting
/// slab outline with the message that says where, and changes nothing.
#[test]
fn creating_a_self_intersecting_slab_is_rejected() {
    let mut project = default_metric_project();
    let mut history = History::default();
    let before = project.clone();
    let bow_tie = slab(&project, bow_tie());
    let error = history
        .execute(&mut project, Command::AddElements(vec![bow_tie]))
        .unwrap_err();
    assert_eq!(reason(error).key(), "model-error-polygon-self-intersection-near");
    assert_eq!(project, before);
}

/// EDT-018, validated on every edit: UpdateElements rejects a slab outline
/// edited into a bow tie with the same message, and changes nothing.
#[test]
fn editing_a_slab_into_a_bow_tie_is_rejected() {
    let mut project = default_metric_project();
    let mut history = History::default();
    let original = slab(&project, square());
    history
        .execute(&mut project, Command::AddElements(vec![original]))
        .unwrap();
    let before = project.clone();
    let mut edited = project.elements.values().next().unwrap().clone();
    edited.as_slab_mut().unwrap().outline = slab(&project, bow_tie()).as_slab().unwrap().outline.clone();
    let error = history
        .execute(&mut project, Command::UpdateElements(vec![edited]))
        .unwrap_err();
    assert_eq!(reason(error).key(), "model-error-polygon-self-intersection-near");
    assert_eq!(project, before);
}

/// EDT-018, validated on every edit: Command::Reshape rejects a node moved
/// so that the outline crosses itself with the same message, and changes
/// nothing (EDT-008).
#[test]
fn reshaping_a_slab_into_a_bow_tie_is_rejected() {
    let mut project = default_metric_project();
    let mut history = History::default();
    let original = slab(&project, square());
    history
        .execute(&mut project, Command::AddElements(vec![original.clone()]))
        .unwrap();
    let before = project.clone();
    let corner = outline_of(&project, &original)
        .iter()
        .position(|q| *q == p(4.0, 4.0))
        .unwrap();
    let command = Command::Reshape {
        targets: vec![PartTarget {
            element: original.id,
            part: PartRef::Node {
                ring: 0,
                index: u32::try_from(corner).unwrap(),
            },
        }],
        op: ReshapeOp::MoveNode { to: p(-1.0, 2.0) },
    };
    let error = history.execute(&mut project, command).unwrap_err();
    assert_eq!(reason(error).key(), "model-error-polygon-self-intersection-near");
    assert_eq!(project, before);
}

fn with_thresholds(project: &Project, repair: RepairThresholds) -> ProjectSettings {
    ProjectSettings {
        repair,
        ..project.settings.clone()
    }
}

/// EDT-019: the edge threshold cannot go below the model tolerance, nor
/// above 10 mm, and the angle stays within 0.01° and 5°.
#[test]
fn set_settings_rejects_thresholds_out_of_range() {
    let mut project = default_metric_project();
    let mut history = History::default();
    let before = project.clone();
    for repair in [
        RepairThresholds {
            min_edge_length: MODEL_TOLERANCE / 2.0,
            ..RepairThresholds::default()
        },
        RepairThresholds {
            min_edge_length: 0.011,
            ..RepairThresholds::default()
        },
        RepairThresholds {
            min_edge_length: f64::NAN,
            ..RepairThresholds::default()
        },
        RepairThresholds {
            min_corner_angle_deg: 0.005,
            ..RepairThresholds::default()
        },
        RepairThresholds {
            min_corner_angle_deg: 5.5,
            ..RepairThresholds::default()
        },
    ] {
        let settings = with_thresholds(&project, repair);
        match history.execute(&mut project, Command::SetSettings(settings)) {
            Err(CommandError::Invalid(message)) => assert_eq!(message.key(), "model-error-repair-threshold-range"),
            other => panic!("{repair:?}: expected CommandError::Invalid, got {other:?}"),
        }
        assert_eq!(project, before);
    }
}

/// EDT-019: a threshold of 0.01 mm is a valid setting; it executes, the
/// 0.05 mm edge is then kept, and undo restores the default.
#[test]
fn set_settings_changes_the_threshold_and_undoes() {
    let mut project = default_metric_project();
    let mut history = History::default();
    let before = content(&project);
    let repair = RepairThresholds {
        min_edge_length: 0.000_01,
        ..RepairThresholds::default()
    };
    let lowered = with_thresholds(&project, repair);
    history
        .execute(&mut project, Command::SetSettings(lowered.clone()))
        .unwrap();
    assert_eq!(project.settings, lowered);

    let kept = slab(&project, with_short_edge());
    history
        .execute(&mut project, Command::AddElements(vec![kept.clone()]))
        .unwrap();
    assert_eq!(outline_of(&project, &kept), with_short_edge());
    assert!(history.last_notes().is_empty());
    history.undo(&mut project).unwrap();

    history.undo(&mut project).unwrap();
    assert_eq!(content(&project), before);
    assert_eq!(project.settings.repair, RepairThresholds::default());
    history.redo(&mut project).unwrap();
    assert_eq!(project.settings, lowered);
}

/// Command journal and autosave compatibility: settings saved before the
/// repair thresholds existed load with the D.1 defaults.
#[test]
fn settings_without_repair_thresholds_load_the_defaults() {
    let settings = ProjectSettings::default();
    let mut value = serde_json::to_value(&settings).unwrap();
    value.as_object_mut().unwrap().remove("repair").unwrap();
    let loaded: ProjectSettings = serde_json::from_value(value).unwrap();
    assert_eq!(loaded.repair, RepairThresholds::default());
    assert_eq!(loaded, settings);
}

/// Notes are not edits: redo applies the stored edits again without
/// repairing anew, so it reports nothing.
#[test]
fn redo_replays_the_repaired_edit_without_notes() {
    let mut project = default_metric_project();
    let mut history = History::default();
    let created = slab(&project, with_short_edge());
    history
        .execute(&mut project, Command::AddElements(vec![created.clone()]))
        .unwrap();
    assert_eq!(history.last_notes().len(), 1);
    let repaired = content(&project);
    history.undo(&mut project).unwrap();
    history.redo(&mut project).unwrap();
    assert_eq!(content(&project), repaired);
    assert!(history.last_notes().is_empty());
}
