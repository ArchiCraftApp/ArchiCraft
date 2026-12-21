//! The English catalogue covers every message key archicraft-model emits,
//! with the arguments the model passes (NFR-L10N-001).

#![allow(clippy::unwrap_used)]

mod catalogue_check;

use std::collections::BTreeSet;

use archicraft_app::i18n::{self, Localizer};
use archicraft_model::drawing::ScaleError;
use archicraft_model::fields::COMMON_FIELDS;
use archicraft_model::glam::DVec2;
use archicraft_model::kinds::{Anchor, CrossSection, Dummy, KINDS};
use archicraft_model::message::ALL_KEYS;
use archicraft_model::outline::ReshapeOp;
use archicraft_model::template::default_metric_project;
use archicraft_model::transform::{TransformClass, TransformError};
use archicraft_model::units::{
    AngleUnit, AreaUnit, LengthUnit, NumberFormat, ParseError, SlopeFormat, UnitSettings, VolumeUnit, format_length,
};
use archicraft_model::{
    AnchorPos, Command, ElementId, ElementKind, IfcClass, KindTag, Message, ParametricShape, PartRef, Position,
    PredefinedType, ProfileDimension, ReferenceLine, RepairThresholds, SlabReference, StructuralFunction, WallSide,
};
use catalogue_check::{assert_catalogue_matches, variables_of_pattern};
use fluent_syntax::ast::Entry;
use fluent_syntax::parser;

/// The refusals of transformations (EDT-007), as the model builds them: one
/// per class and the profile column's own.
fn transform_representatives() -> Vec<Message> {
    let wall = KindTag::Wall.descriptor();
    let mut messages: Vec<Message> = TransformClass::ALL
        .into_iter()
        .map(|class| TransformError::unsupported(wall, class).message().clone())
        .collect();
    let column = KindTag::Column.descriptor();
    messages.push(
        TransformError::refused(column, "model-transform-refused-profile-mirror")
            .message()
            .clone(),
    );
    messages
}

/// A representative message for every key in `ALL_KEYS`, with the arguments
/// the model passes.
fn representatives() -> Vec<Message> {
    let count = |key| Message::new(key).count("count", 2);
    let mut messages = vec![
        Message::new("model-label-create-kind").kind("kind", KindTag::Wall),
        count("model-label-create-elements"),
        count("model-label-delete-elements"),
        count("model-label-edit-elements"),
        count("model-label-inject-settings"),
        count("model-label-move-elements"),
    ];
    messages.extend(
        [
            "model-label-insert-storey",
            "model-label-delete-storey",
            "model-label-rename-storey",
            "model-label-storey-elevation",
            "model-label-storey-height",
            "model-label-cut-plane",
            "model-label-new-layer",
            "model-label-change-layer",
            "model-label-delete-layer",
            "model-label-new-material",
            "model-label-change-material",
            "model-label-delete-material",
            "model-label-new-profile",
            "model-label-change-profile",
            "model-label-delete-profile",
            "model-label-tool-settings",
            "model-label-project-settings",
            "model-label-project-info",
            "model-label-spatial-names",
            "model-label-location",
            "model-label-group",
            "model-label-ungroup",
            "model-label-rename-group",
            "model-label-insert-relation",
            "model-label-remove-relation",
            "model-label-pick-up-settings",
            "model-label-save-camera",
            "model-label-update-camera",
            "model-label-rename-view",
            "model-label-delete-view",
        ]
        .map(Message::new),
    );
    messages.extend(reshape_representatives());
    messages.extend(offset_copy_representatives());
    for &kind in KindTag::ALL {
        messages.push(Message::new(kind.label_key()));
        // The noun takes a plain count for its plural, rendered by the
        // sentence around it; see i18n::model.
        messages.push(Message::new(kind.noun_key()));
    }
    messages.extend(error_representatives());
    messages.extend(label_representatives());
    messages.extend(part_representatives());
    messages.extend(transform_representatives());
    messages
}

/// The labels of the reshape operations (EDT-008, EDT-010, EDT-015,
/// WAL-033), one per operation, the refusal of a kind without node and edge
/// editing, the wall's own refusals: a face that carries the reference line,
/// and a joined wall that would turn around to follow an offset, and the
/// polygon refusals that name the kind.
fn reshape_representatives() -> Vec<Message> {
    let at = DVec2::ONE;
    let mut messages: Vec<Message> = [
        ReshapeOp::MoveNode { to: at },
        ReshapeOp::InsertNode { at },
        ReshapeOp::DeleteNode,
        ReshapeOp::MoveEdge {
            delta: at,
            keep_directions: true,
        },
        ReshapeOp::OffsetEdge { distance: 0.5 },
        ReshapeOp::OffsetAll { distance: 0.5 },
        ReshapeOp::Chamfer { distance: 0.5 },
        ReshapeOp::CurveEdge { through: at },
        ReshapeOp::Straighten,
        ReshapeOp::MoveFace { offset: 0.5 },
        ReshapeOp::OffsetWall {
            distance: 0.5,
            keep_joined: true,
        },
        ReshapeOp::Union { polygon: vec![at] },
        ReshapeOp::Difference { polygon: vec![at] },
        ReshapeOp::AddHole { polygon: vec![at] },
        ReshapeOp::DeleteHole,
    ]
    .iter()
    .map(|op| Message::new(op.label_key()))
    .collect();
    let project = default_metric_project();
    let mut text = project.new_text(project.storeys.ground(), DVec2::ZERO, "A", 0).kind;
    let start = PartRef::Node { ring: 0, index: 0 };
    messages.push(
        text.reshape(&[start], &ReshapeOp::DeleteNode)
            .unwrap_err()
            .message()
            .clone(),
    );
    let wall = project.new_wall(project.storeys.ground(), DVec2::ZERO, DVec2::X, 0);
    let exterior = wall.as_wall().unwrap().with_face_at(WallSide::Exterior, -0.5);
    messages.push(exterior.unwrap_err());
    // The reshape command wraps it in model-error-element-invalid, which
    // the error representatives cover.
    messages.push(Message::new("model-error-joined-wall-reversed"));
    messages.extend(
        ["model-error-difference-split", "model-error-difference-everything"]
            .map(|key| Message::new(key).kind("kind", KindTag::Slab)),
    );
    messages
}

/// The label of an offset copy (EDT-010) and its refusals, as the model
/// builds them: a kind without offset copies, named by the slab's hook (the
/// command wraps it in model-error-element-invalid), and new identities that
/// do not match the sources.
fn offset_copy_representatives() -> Vec<Message> {
    let project = default_metric_project();
    let storey = project.storeys.ground();
    let wall = project.new_wall(storey, DVec2::ZERO, DVec2::X, 0);
    let label = Command::OffsetCopy {
        sources: vec![wall.id],
        distance: 0.5,
        new_ids: vec![ElementId::new()],
    }
    .label();
    let square = vec![DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y];
    let slab = project.new_slab(storey, square, Vec::new(), 0);
    let unsupported = slab.kind.offset_copy(0.5).unwrap_err().message().clone();
    vec![label, unsupported, Message::new("model-error-offset-copy-ids")]
}

/// The names of units, IFC classes, predefined types, structural functions
/// and wall reference lines, and the parse errors of typed lengths and angles (units.rs,
/// element.rs, kinds/wall.rs).
fn label_representatives() -> Vec<Message> {
    let mut keys: Vec<&'static str> = Vec::new();
    keys.extend(LengthUnit::ALL.map(LengthUnit::label_key));
    keys.extend(AngleUnit::ALL.map(AngleUnit::label_key));
    keys.extend(SlopeFormat::ALL.map(SlopeFormat::label_key));
    keys.extend(AreaUnit::ALL.map(AreaUnit::label_key));
    keys.extend(VolumeUnit::ALL.map(VolumeUnit::label_key));
    keys.extend(IfcClass::ALL.map(IfcClass::label_key));
    keys.extend(PredefinedType::ALL.map(PredefinedType::label_key));
    keys.extend(StructuralFunction::ALL.map(StructuralFunction::label_key));
    keys.extend(ParametricShape::ALL.iter().map(ParametricShape::label_key));
    keys.extend(ProfileDimension::ALL.map(ProfileDimension::label_key));
    keys.extend(ReferenceLine::ALL.map(ReferenceLine::label_key));
    keys.extend(field_label_keys());
    let mut messages: Vec<Message> = keys.into_iter().map(Message::new).collect();
    messages.push(Message::new("model-top-linked-storey").text("storeys", "+1"));
    messages.extend(
        [
            ParseError::Empty,
            ParseError::InvalidLength("3 furlongs".into()),
            ParseError::InvalidAngle("north".into()),
            ParseError::InvalidSlope("steep".into()),
        ]
        .iter()
        .map(ParseError::message),
    );
    messages.extend(
        [ScaleError::Invalid("1:-5".into()), ScaleError::OutOfRange]
            .iter()
            .map(ScaleError::message),
    );
    messages
}

/// The labels of the selectable parts (SEL-008), as the kinds produce them:
/// the nodes and edges of a slab's outline and hole and the whole outline
/// and hole, a wall's skin and the test kind's part of every category.
fn part_representatives() -> Vec<Message> {
    let project = default_metric_project();
    let storey = project.storeys.ground();
    let square = |low: DVec2| vec![low, low + DVec2::X, low + DVec2::ONE, low + DVec2::Y];
    let slab = project.new_slab(
        storey,
        vec![
            DVec2::ZERO,
            DVec2::new(4.0, 0.0),
            DVec2::splat(4.0),
            DVec2::new(0.0, 4.0),
        ],
        vec![square(DVec2::splat(0.5))],
        0,
    );
    let wall = project.new_wall(storey, DVec2::ZERO, DVec2::X, 0);
    let dummy = ElementKind::from(Dummy {
        parts: true,
        ..Dummy::without_material(DVec2::ZERO, DVec2::ONE)
    });
    let mut messages = Vec::new();
    for kind in [&slab.kind, &wall.kind, &dummy] {
        let rings = [PartRef::Ring { ring: 0 }, PartRef::Ring { ring: 1 }];
        let whole_rings = rings.into_iter().filter(|ring| kind.validate_part(ring));
        for part in kind.part_refs().into_iter().chain(whole_rings) {
            let label = kind.part_label(&part).unwrap();
            if !messages.iter().any(|m: &Message| m.key() == label.key()) {
                messages.push(label);
            }
        }
    }
    messages
}

/// The labels of every declared field (fields.rs, KindDescriptor::fields)
/// and the option labels without arguments.
fn field_label_keys() -> Vec<&'static str> {
    let mut keys: Vec<&'static str> = Vec::new();
    for spec in KINDS.iter().flat_map(|k| k.fields).chain(COMMON_FIELDS) {
        keys.push(spec.label);
        keys.extend(spec.defaults_label);
    }
    keys.extend(Position::ALL.map(Position::label_key));
    keys.extend(SlabReference::ALL.map(SlabReference::label_key));
    keys.extend(AnchorPos::ALL.map(AnchorPos::label_key));
    // COL-001, COL-003: the member anchors (the nine are the text anchors'
    // labels), the section kinds, the cut kinds and the materials remark.
    keys.push(Anchor::ProfileOrigin.label_key());
    keys.extend(
        CrossSection::CODES
            .iter()
            .filter_map(|code| CrossSection::label_key(code)),
    );
    keys.extend([
        "model-column-cut-horizontal",
        "model-column-cut-angle",
        "model-field-material-from-profile",
        "model-predefined-type-none",
        "model-top-mode-fixed",
        "model-top-mode-storey",
        "model-top-mode-relative",
    ]);
    keys
}

/// A representative message for every error and problem key, with the
/// arguments the model passes (CommandError, validation, storeys,
/// materials, plan grid, locks and integrity problems).
fn error_representatives() -> Vec<Message> {
    let mut messages: Vec<Message> = [
        "model-error-no-change",
        "model-error-invalid-distance",
        "model-error-ring-missing",
        "model-error-node-missing",
        "model-error-edge-missing",
        "model-error-offset-collapse",
        "model-error-chamfer-length",
        "model-error-curve-edge",
        "model-error-reshape-part",
        "model-error-union-disjoint",
        "model-error-boolean-no-change",
        "model-error-element-not-found",
        "model-error-duplicate-element-id",
        "model-error-kind-change",
        "model-error-duplicate-storey-id",
        "model-error-move-target-same",
        "model-error-target-storey-not-found",
        "model-error-duplicate-layer-id",
        "model-error-layer-not-found",
        "model-error-layer-name",
        "model-error-reassign-layer",
        "model-error-duplicate-material-id",
        "model-error-material-not-found",
        "model-error-replacement-material",
        "model-error-duplicate-profile-id",
        "model-error-profile-not-found",
        "model-error-replacement-profile",
        "model-error-tessellation-range",
        "model-error-project-name",
        "model-error-spatial-names",
        "model-error-location-invalid",
        "model-error-duplicate-group-id",
        "model-error-group-not-found",
        "model-error-group-name",
        "model-error-view-not-found",
        "model-error-view-name",
        "model-error-view-camera",
        "model-error-duplicate-view-id",
        "model-error-group-change",
        "model-error-relation-derived",
        "model-error-relation-not-found",
        "model-error-polygon-points",
        "model-error-polygon-area",
        "model-error-polygon-self-intersection",
        "model-error-hole-outside",
        "model-error-holes-overlap",
        "model-error-wall-top-storey-missing",
        "model-error-column-rotation",
        "model-error-column-top-storey-missing",
        "model-error-element-name",
        "model-error-home-storey-missing",
        "model-error-element-layer-missing",
        "model-error-element-material-missing",
        "model-error-element-profile-missing",
        "model-error-vertical-extent",
        "model-error-top-below-base",
        "model-error-view-storey-missing",
        "model-error-text-content-empty",
        "model-error-text-angle",
        "model-error-text-size",
        "model-error-text-style-missing",
        "model-error-text-style-name",
        "model-error-no-storeys",
        "model-error-ground-not-in-list",
        "model-error-storey-name",
        "model-error-storey-unknown",
        "model-error-last-storey",
        "model-error-no-ground-left",
        "model-error-invalid-elevation",
        "model-error-storey-below",
        "model-error-storey-above",
        "model-error-storey-collision",
        "model-error-material-name",
        "model-error-opacity-range",
        "model-error-colour-range",
        "model-error-auxiliary-spacing",
        "model-error-grid-rotation",
    ]
    .map(Message::new)
    .to_vec();
    let max = |key, meters| Message::new(key).length("max", meters);
    let range = |key, min, max| Message::new(key).length("min", min).length("max", max);
    let named = |key| Message::new(key).text("name", "W-001");
    messages.extend([
        max("model-error-cut-plane-range", 100.0),
        max("model-error-coordinates-range", 100_000.0),
        max("model-error-base-offset-range", 1000.0),
        max("model-error-top-offset-range", 1000.0),
        max("model-error-slab-offset-range", 1000.0),
        max("model-error-reference-line-range", 10.0),
        max("model-error-snap-grid-range", 1000.0),
        max("model-error-construction-grid-range", 1000.0),
        max("model-error-grid-origin", 100_000.0),
        range("model-error-thickness-range", 0.001, 10.0),
        range("model-error-wall-height-range", 0.001, 1000.0),
        range("model-error-space-height-range", 0.001, 1000.0),
        range("model-error-column-section-range", 0.001, 10.0),
        range("model-error-column-height-range", 0.001, 1000.0),
        Message::new("model-error-column-cut-angle").angle("max", 60_f64.to_radians()),
        Message::new("model-error-wall-length").length("min", 0.0001),
        Message::new("model-error-storey-height-min").length("min", 0.01),
        Message::new("model-error-polygon-sliver").angle("min", 0.1_f64.to_radians()),
        Message::new("model-error-polygon-self-intersection-near")
            .length("x", 2.0)
            .length("y", 1.5),
        Message::new("model-error-hole-self-intersection")
            .count("number", 2)
            .length("x", 2.0)
            .length("y", 1.5),
        RepairThresholds {
            min_edge_length: 0.0,
            ..RepairThresholds::default()
        }
        .check()
        .unwrap_err(),
        Message::new("model-repair-merged-vertices").count("count", 1),
        Message::new("model-repair-short-edges")
            .count("count", 2)
            .length("min", 0.0001),
        Message::new("model-repair-slivers")
            .count("count", 1)
            .angle("min", 0.1_f64.to_radians()),
        Message::new("model-error-display-precision").count("max", 8),
        Message::new("model-error-linked-storey-range").count("max", 200),
        Message::new("model-error-slab-points").count("max", 1000),
        Message::new("model-error-space-points").count("max", 1000),
        Message::new("model-error-priority-range")
            .count("min", 1)
            .count("max", 999),
        named("model-error-element-invalid").nested("reason", Message::new("model-error-element-name")),
        Message::new("model-error-default-missing").kind("kind", KindTag::Slab),
        Message::new("model-error-default-invalid")
            .kind("kind", KindTag::Wall)
            .nested("reason", Message::new("model-error-element-layer-missing")),
        Message::new("model-error-hole").nested("reason", Message::new("model-error-polygon-area")),
        named("model-error-element-not-movable"),
        named("model-error-linked-element-too-low")
            .count("count", 1)
            .length("min", 0.001),
        named("model-error-linked-element-too-high")
            .count("count", 1)
            .length("max", 1000.0),
        named("model-error-transform-unsupported").nested(
            "reason",
            Message::new("model-transform-refused-tilted")
                .nested("kinds", Message::new("model-kind-wall-noun").count("count", 2)),
        ),
        Message::new("model-error-transfer-unsupported"),
        Message::new("model-transform-not-finite"),
        Message::new("model-transform-scale-not-positive"),
        Message::new("model-transform-mirror-points-coincide"),
        Message::new("model-transform-axis-zero"),
        Message::new("model-error-relation-end-missing").nested("relation", Message::new("model-relation-trim")),
        named("model-error-relation-self").nested("relation", Message::new("model-relation-junction")),
        named("model-error-relation-duplicate").nested("relation", Message::new("model-relation-host")),
        named("model-error-host-twice"),
        named("model-error-host-cycle"),
        named("model-error-element-locked"),
        named("model-error-layer-locked").text("layer", "Walls"),
        named("model-problem-home-storey-missing"),
        named("model-problem-layer-missing"),
        named("model-problem-material-missing"),
        named("model-problem-text-style-missing"),
        named("model-problem-relation-end-missing").nested("relation", Message::new("model-relation-host")),
        Message::new("model-problem-relation-ends-missing").nested("relation", Message::new("model-relation-trim")),
        Message::new("model-relation-storey-link"),
        Message::new("model-relation-host"),
        Message::new("model-relation-junction"),
        Message::new("model-relation-trim"),
        Message::new("model-relation-solid-operation"),
        Message::new("model-relation-annotation-binding"),
        Message::new("model-error-ifc-class-not-allowed")
            .text("class", "IfcCovering")
            .kind("kind", KindTag::Wall),
        Message::new("model-error-predefined-type-not-allowed")
            .nested("type", Message::new(PredefinedType::Floor.label_key()))
            .text("class", "IfcWall"),
        Message::new("model-error-storeys-too-close")
            .text("lower", "00")
            .text("upper", "01")
            .length("min", 0.01),
        Message::new("model-error-storey-invalid-values").text("name", "00"),
        Message::new("model-error-view-not-home-storey")
            .text("view", "01")
            .text("home", "00"),
        Message::new("model-error-text-style-size").text("name", "Standard 2.5 mm"),
        Message::new("model-error-text-style-line-spacing").text("name", "Standard 2.5 mm"),
        Message::new("model-error-text-style-duplicate-name").text("name", "Standard 2.5 mm"),
        Message::new("model-error-duplicate-text-style-id").text("name", "Standard 2.5 mm"),
        Message::new("model-error-storey-cut-plane")
            .text("name", "00")
            .length("max", 100.0),
        Message::new("model-problem-profile-material-missing").text("name", "IPE 200"),
        Message::new("model-error-profile-name"),
        max("model-error-profile-origin", 10.0),
        Message::new("model-error-profile-material-missing"),
        Message::new("model-error-profile-dimension-range")
            .nested("dimension", Message::new(ProfileDimension::Web.label_key()))
            .length("min", 0.0001)
            .length("max", 10.0),
        Message::new("model-error-profile-dimension-limit")
            .nested("dimension", Message::new(ProfileDimension::Flange.label_key()))
            .length("max", 0.1)
            .length("gap", 0.0001),
        Message::new("model-error-profile-radius-limit")
            .nested("dimension", Message::new(ProfileDimension::RootRadius.label_key()))
            .length("max", 0.047),
        Message::new("model-error-profile-no-regions"),
        Message::new("model-error-profile-points").count("max", 10_000),
        Message::new("model-error-profile-regions").count("max", 32),
        max("model-error-profile-size", 10.0),
        max("model-error-profile-position", 10.0),
        Message::new("model-error-profile-crossings").count("max", 100_000),
        Message::new("model-error-profile-region")
            .count("number", 2)
            .nested("reason", Message::new("model-error-polygon-self-intersection")),
        Message::new("model-error-profile-regions-overlap")
            .count("first", 1)
            .count("second", 2),
        Message::new("model-error-profile-in-use")
            .text("name", "IPE 300")
            .count("count", 3),
        Message::new("model-error-profile-usage")
            .text("name", "IPE 300")
            .kind("kind", KindTag::Wall),
    ]);
    messages
}

/// Fluent variables that a message may use without a model argument.
fn implicit_variables(key: &str) -> BTreeSet<String> {
    if KindTag::ALL.iter().any(|k| k.noun_key() == key) {
        BTreeSet::from(["count".to_owned()])
    } else {
        BTreeSet::new()
    }
}

#[test]
fn the_variable_scan_follows_selectors_and_variants() {
    let resource = parser::parse("k = { $a ->\n    [one] { $b }\n   *[other] { NUMBER($c) }\n}\n").unwrap();
    let Entry::Message(m) = &resource.body[0] else { panic!() };
    let mut vars = BTreeSet::new();
    variables_of_pattern(m.value.as_ref().unwrap(), &mut vars);
    assert_eq!(vars, BTreeSet::from(["a".into(), "b".into(), "c".into()]));
}

/// NFR-L10N-001: every key the model emits is in model.ftl, model.ftl has no
/// other keys, and each message uses exactly the arguments the model passes
/// (a count also as `<name>_text`).
#[test]
fn model_ftl_matches_the_model_keys_and_arguments() {
    assert_catalogue_matches("en/model.ftl", ALL_KEYS, &representatives(), implicit_variables);
}

/// NFR-L10N-001: labels render as English sentences, the kind as a noun and
/// counts with the user's number format.
#[test]
fn model_messages_render_in_english() {
    let units = UnitSettings::default();
    let nf = NumberFormat {
        decimal_separator: ',',
        grouping: Some('.'),
    };
    let render = |m: &Message| i18n::with(std::rc::Rc::new(Localizer::english()), || i18n::render(m, &units, &nf));
    assert_eq!(
        render(&Message::new("model-label-create-kind").kind("kind", KindTag::Wall)),
        "Create wall"
    );
    assert_eq!(
        render(&Message::new("model-label-create-kind").kind("kind", KindTag::Slab)),
        "Create slab"
    );
    assert_eq!(
        render(&Message::new("model-label-delete-elements").count("count", 1)),
        "Delete 1 element"
    );
    assert_eq!(
        render(&Message::new("model-label-move-elements").count("count", 1500)),
        "Move 1.500 elements"
    );
    assert_eq!(render(&Message::new("model-label-new-layer")), "New layer");
    assert_eq!(render(&Message::new(KindTag::Wall.label_key())), "Wall");
    assert_eq!(
        render(&Message::new("model-label-offset-copy").count("count", 4)),
        "Offset copy of 4 elements"
    );
}

/// NFR-L10N-001: error messages render as English sentences with lengths in
/// the project unit, kinds as nouns, nested reasons in place and counts in
/// their plural variants.
#[test]
fn model_errors_render_in_english_with_project_units() {
    let units = UnitSettings {
        length: LengthUnit::Millimeter,
        ..UnitSettings::default()
    };
    let nf = NumberFormat {
        decimal_separator: '.',
        grouping: None,
    };
    let render = |m: &Message| i18n::with(std::rc::Rc::new(Localizer::english()), || i18n::render(m, &units, &nf));
    let thickness = Message::new("model-error-thickness-range")
        .length("min", 0.001)
        .length("max", 10.0);
    assert_eq!(
        render(&thickness),
        format!(
            "Thickness must be between {} and {}.",
            format_length(0.001, &units, &nf, true),
            format_length(10.0, &units, &nf, true)
        )
    );
    assert!(render(&thickness).contains("10000"), "{}", render(&thickness));
    let element = Message::new("model-error-element-invalid")
        .text("name", "W-001")
        .nested("reason", Message::new("model-error-polygon-area"));
    assert_eq!(render(&element), "W-001: The polygon has no area.");
    let class = Message::new("model-error-ifc-class-not-allowed")
        .text("class", "IfcCovering")
        .kind("kind", KindTag::Wall);
    assert_eq!(render(&class), "IfcCovering is not an allowed IFC class for a wall.");
    let predefined = Message::new("model-error-predefined-type-not-allowed")
        .nested("type", Message::new(PredefinedType::PadFooting.label_key()))
        .text("class", "IfcSlab");
    assert_eq!(render(&predefined), "Pad footing is not a predefined type of IfcSlab.");
    assert_eq!(render(&Message::new("model-error-no-change")), "Nothing to change.");
    // WAL-033, WAL-004: the face on the reference line points to the offset,
    // and a joined wall that cannot follow is named.
    let face = Message::new("model-error-element-invalid")
        .text("name", "W-002")
        .nested("reason", Message::new("model-error-face-on-reference-line"));
    assert_eq!(
        render(&face),
        "W-002: This face carries the reference line; use Offset wall."
    );
    // EDT-010: a kind without offset copies is named with the element.
    let unsupported = Message::new("model-error-element-invalid")
        .text("name", "S-001")
        .nested(
            "reason",
            Message::new("model-error-offset-copy-unsupported").nested("kind", Message::new(KindTag::Slab.label_key())),
        );
    assert_eq!(render(&unsupported), "S-001: Slab elements do not support offset copy.");
    let reversed = Message::new("model-error-element-invalid")
        .text("name", "W-003")
        .nested("reason", Message::new("model-error-joined-wall-reversed"));
    assert_eq!(
        render(&reversed),
        "W-003: It would have to turn around to stay joined to the offset wall."
    );
    // EDT-015: the refusals of union and difference, naming the kind where
    // the slab must be split or deleted instead.
    assert_eq!(
        render(&Message::new("model-error-union-disjoint")),
        "The polygon must overlap or touch the outline."
    );
    let slab = |key| render(&Message::new(key).kind("kind", KindTag::Slab));
    assert_eq!(
        slab("model-error-difference-split"),
        "The polygon would split the slab into several parts. Use Split to divide it."
    );
    assert_eq!(
        slab("model-error-difference-everything"),
        "The polygon covers the whole slab. Delete the slab instead."
    );
    // EDT-018: a self-intersecting outline says where it crosses itself,
    // in the project units.
    let near = Message::new("model-error-polygon-self-intersection-near")
        .length("x", 2.0)
        .length("y", 1.5);
    assert_eq!(
        render(&near),
        format!(
            "The polygon outline intersects itself near ({}, {}).",
            format_length(2.0, &units, &nf, true),
            format_length(1.5, &units, &nf, true)
        )
    );
    // EDT-019: repairs count what they removed.
    let short = |count| {
        render(
            &Message::new("model-repair-short-edges")
                .count("count", count)
                .length("min", 0.0001),
        )
    };
    let min_edge = format_length(0.0001, &units, &nf, true);
    assert_eq!(short(1), format!("Removed 1 edge shorter than {min_edge}."));
    assert_eq!(short(3), format!("Removed 3 edges shorter than {min_edge}."));
    // NFR-REL-005: a refused storey edit names the first element too low
    // and counts the others.
    let min = format_length(0.001, &units, &nf, true);
    let too_low = |others| {
        render(
            &Message::new("model-error-linked-element-too-low")
                .text("name", "W-001")
                .count("count", others)
                .length("min", 0.001),
        )
    };
    assert_eq!(too_low(0), format!("W-001 would be less than {min} high."));
    assert_eq!(
        too_low(1),
        format!("W-001 and 1 other element would be less than {min} high.")
    );
    assert_eq!(
        too_low(2),
        format!("W-001 and 2 other elements would be less than {min} high.")
    );
    // ... and the first element too high.
    let max = format_length(1000.0, &units, &nf, true);
    let too_high = |others| {
        render(
            &Message::new("model-error-linked-element-too-high")
                .text("name", "W-001")
                .count("count", others)
                .length("max", 1000.0),
        )
    };
    assert_eq!(too_high(0), format!("W-001 would be more than {max} high."));
    assert_eq!(
        too_high(1),
        format!("W-001 and 1 other element would be more than {max} high.")
    );
    assert_eq!(
        too_high(2),
        format!("W-001 and 2 other elements would be more than {max} high.")
    );
    // PRF-004: a profile in use names its users, or the tool defaults when
    // no element uses it.
    let in_use = |count| {
        render(
            &Message::new("model-error-profile-in-use")
                .text("name", "IPE 300")
                .count("count", count),
        )
    };
    assert_eq!(
        in_use(0),
        "Profile “IPE 300” is used by tool defaults; choose a replacement."
    );
    assert_eq!(
        in_use(1),
        "Profile “IPE 300” is used by 1 element; choose a replacement."
    );
    assert_eq!(
        in_use(3),
        "Profile “IPE 300” is used by 3 elements; choose a replacement."
    );
    // EDT-007: a refused transformation names the kind, and a command
    // names the element before it.
    let tilted = TransformError::unsupported(KindTag::Wall.descriptor(), TransformClass::TiltedRotation);
    assert_eq!(
        render(tilted.message()),
        "Only rotations about a vertical axis apply to walls."
    );
    let refused = Message::new("model-error-transform-unsupported")
        .text("name", "W-001")
        .nested("reason", tilted.message().clone());
    assert_eq!(
        render(&refused),
        "W-001: Only rotations about a vertical axis apply to walls."
    );
}

/// NFR-L10N-001: unit, IFC class and reference-line names and the parse
/// errors of typed values render as English text.
#[test]
fn unit_names_and_parse_errors_render_in_english() {
    let units = UnitSettings::default();
    let nf = NumberFormat {
        decimal_separator: '.',
        grouping: None,
    };
    let render = |m: &Message| i18n::with(std::rc::Rc::new(Localizer::english()), || i18n::render(m, &units, &nf));
    let label = |key| render(&Message::new(key));
    assert_eq!(label(LengthUnit::Millimeter.label_key()), "Millimetre");
    assert_eq!(label(LengthUnit::FeetInches.label_key()), "Feet and inches");
    assert_eq!(
        label(AngleUnit::DegreesMinutesSeconds.label_key()),
        "Degrees, minutes, seconds"
    );
    assert_eq!(label(SlopeFormat::Percent.label_key()), "Percent");
    assert_eq!(label(AreaUnit::SquareFoot.label_key()), "Square feet");
    assert_eq!(label(VolumeUnit::CubicMeter.label_key()), "Cubic metres");
    assert_eq!(label(IfcClass::Covering.label_key()), "IfcCovering");
    assert_eq!(
        label(IfcClass::BuildingElementProxy.label_key()),
        "IfcBuildingElementProxy"
    );
    assert_eq!(label(ReferenceLine::Custom(0.1).label_key()), "Custom offset");
    assert_eq!(render(&ParseError::Empty.message()), "Enter a number.");
    assert_eq!(
        render(&ParseError::InvalidLength("3 furlongs".into()).message()),
        "“3 furlongs” is not a valid length."
    );
    assert_eq!(
        render(&ParseError::InvalidAngle("north".into()).message()),
        "“north” is not a valid angle."
    );
    assert_eq!(
        render(&ParseError::InvalidSlope("1:0".into()).message()),
        "“1:0” is not a valid slope."
    );
    assert_eq!(
        render(&ScaleError::Invalid("abc".into()).message()),
        "“abc” is not a drawing scale; enter 1:50 or 50."
    );
    assert_eq!(
        render(&ScaleError::OutOfRange.message()),
        "A drawing scale runs from 1:1 to 1:10000."
    );
}
