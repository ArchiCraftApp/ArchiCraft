//! The contextual edit palette of part handles in plan views (EDT-008,
//! SLB-008, WAL-033): a click on a handle of a selected element opens a
//! palette beside it with the commands of that part's class plus the
//! whole-element transforms, before element picking. Entries whose tool
//! arrives later are listed but disabled with a tooltip naming it; Delete
//! node runs at once as one undo step; Curve edge and Fillet corner report
//! that curved geometry arrives later. Arrows, Enter and Esc work, and the
//! last-used command of each kind and part class is kept in the
//! preferences and preselected. A locked element's handle tells why it
//! cannot be edited instead.
//!
//! Move node and Move endpoint start the reshape tool (EDT-009, WAL-033),
//! and so does a press-drag on a node or a wall end: the node follows the
//! pointer, and a typed distance with Enter places it in the pointer's
//! direction, as one undo step.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};

use archicraft_app::ArchiCraftApp;
use archicraft_app::commands::{CommandId, Origin, Target};
use archicraft_app::input::InputMode;
use archicraft_app::persistence::DataDirs;
use archicraft_app::persistence::prefs::Preferences;
use archicraft_app::tools::palette::{PaletteCommand, PaletteContent};
use archicraft_app::workspace::Consumer;
use archicraft_geometry::ModelGeometry;
use archicraft_ifcx::WriteOptions;
use archicraft_model::glam::DVec2;
use archicraft_model::samples::{self, FixtureBuilder};
use archicraft_model::units::format_length;
use archicraft_model::{ElementId, MODEL_TOLERANCE, PartClass, PartRef, Project, ReferenceLine};
use common::{data_dir, harness_in};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{By, NodeT, Queryable};

type App = Harness<'static, ArchiCraftApp>;

/// The elements of [`fixture`].
struct Ids {
    /// A free wall from (0, 0) to (4, 0), 30 cm, referenced at its centre.
    free: ElementId,
    /// A locked wall from (0, 3) to (4, 3).
    locked: ElementId,
    /// A five-node slab: (6, 0), (12, 0), (12, 9), (9, 11), (6, 9).
    slab: ElementId,
}

/// One storey with a free wall, a locked wall and a five-node slab.
fn fixture() -> (Project, Ids) {
    let mut b = FixtureBuilder::new("reshape-ui").titled("Reshape palette");
    let ground = b.storey(0);
    let wall = |b: &mut FixtureBuilder, y: f64, locked: bool| {
        let id = b.wall(ground, DVec2::new(0.0, y), DVec2::new(4.0, y));
        b.edit(id, |e| {
            e.locked = locked;
            let wall = e.as_wall_mut().unwrap();
            wall.thickness = 0.3;
            wall.reference_line = ReferenceLine::Center;
        });
        id
    };
    let free = wall(&mut b, 0.0, false);
    let locked = wall(&mut b, 3.0, true);
    let slab = b.slab(
        ground,
        vec![
            DVec2::new(6.0, 0.0),
            DVec2::new(12.0, 0.0),
            DVec2::new(12.0, 9.0),
            DVec2::new(9.0, 11.0),
            DVec2::new(6.0, 9.0),
        ],
        Vec::new(),
    );
    b.commit();
    (b.finish(), Ids { free, locked, slab })
}

/// Writes `project` to an IFCX file under `name` and returns its path.
fn write(project: &Project, name: &str) -> PathBuf {
    let geometry = ModelGeometry::evaluate(project);
    let options = WriteOptions {
        author: "palette test".into(),
        timestamp: "2026-12-21T00:00:00Z".into(),
        data_version: 1,
    };
    let (bytes, _) = archicraft_ifcx::save(project, &geometry, &options, false);
    let dir = data_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("reshape-ui.ifcx");
    std::fs::write(&path, bytes).unwrap();
    path
}

/// Opens `path` in an application with its data in `dir` and `prefs`.
fn open_in(path: &Path, dir: &Path, prefs: Preferences) -> App {
    let mut h = harness_in(dir, prefs, 1.0);
    h.state_mut().open_path(path);
    h.run_steps(3);
    h
}

/// Opens [`fixture`] under `name`; returns the app, the ids, the file and
/// the app's data folder.
fn open(name: &str) -> (App, Ids, PathBuf, PathBuf) {
    open_with(name, Preferences::default())
}

/// [`open`] with `prefs`.
fn open_with(name: &str, prefs: Preferences) -> (App, Ids, PathBuf, PathBuf) {
    let (project, ids) = fixture();
    let path = write(&project, name);
    let dir = data_dir(&format!("{name}-app"));
    let h = open_in(&path, &dir, prefs);
    (h, ids, path, dir)
}

/// The screen point of the plan point `p` in the active plan.
fn screen(h: &mut App, p: DVec2) -> Pos2 {
    let ws = h.state_mut().workspace();
    let state = &ws.plan_views[&ws.active_storey];
    state.camera.to_screen(state.last_rect, p)
}

/// Clicks the primary button at the plan point `p`.
fn click(h: &mut App, p: DVec2) {
    let pos = screen(h, p);
    h.hover_at(pos);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    h.run_steps(3);
}

fn selection(h: &mut App) -> Vec<ElementId> {
    let mut ids = h.state_mut().workspace().selection.elements();
    ids.sort();
    ids
}

fn invoke(h: &mut App, id: &'static str) {
    let ctx = h.ctx.clone();
    let app = h.state_mut();
    let target = Target::active(app.workspace());
    app.invoke(&ctx, CommandId::new(id), target, Origin::Test);
    h.run_steps(2);
}

fn key(h: &mut App, key: Key) {
    h.key_press(key);
    h.run_steps(2);
}

/// The open palette's part class and entries: each command with whether
/// it is enabled; `None` while no palette or a lock reason is shown.
fn palette(h: &mut App) -> Option<(PartClass, Vec<(PaletteCommand, bool)>)> {
    let ws = h.state_mut().workspace();
    let palette = ws.reshape.palette.as_ref()?;
    match &palette.content {
        PaletteContent::Commands { entries, .. } => Some((
            palette.handle.class,
            entries.iter().map(|e| (e.command, e.enabled)).collect(),
        )),
        PaletteContent::Locked { .. } => None,
    }
}

/// The command the open palette highlights.
fn highlighted(h: &mut App) -> Option<PaletteCommand> {
    let ws = h.state_mut().workspace();
    ws.reshape.palette.as_ref().and_then(|p| p.highlighted())
}

/// The palette's name for screen readers.
const PALETTE: &str = "Edit palette";

/// The open palette's button labelled `label`, found in the palette only,
/// so that a button of the same label elsewhere, such as a later toolbar's
/// Move, is not taken for it.
fn entry<'h>(h: &'h App, label: &'h str) -> egui_kittest::Node<'h> {
    h.get_by_label(PALETTE).get(By::new().role(Role::Button).label(label))
}

/// Whether the open palette's button labelled `label` is enabled.
fn button(h: &App, label: &str) -> bool {
    !entry(h, label).accesskit_node().is_disabled()
}

/// The tooltip hint of the open palette's entry for `command`.
fn hint(h: &mut App, command: PaletteCommand) -> Option<String> {
    let ws = h.state_mut().workspace();
    match &ws.reshape.palette.as_ref()?.content {
        PaletteContent::Commands { entries, .. } => entries
            .iter()
            .find(|e| e.command == command)
            .and_then(|e| e.hint.clone()),
        PaletteContent::Locked { .. } => None,
    }
}

/// Clicks the palette's button labelled `label` with the pointer, at its
/// centre, as a user does.
fn click_entry(h: &mut App, label: &str) {
    let pos = entry(h, label).rect().center();
    h.hover_at(pos);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    h.run_steps(3);
}

const RESHAPE_COMMANDS: &str = "Arrives with the reshape commands (archicraft-6os3).";

fn status(h: &mut App) -> String {
    let ws = h.state_mut().workspace();
    ws.status.as_ref().map(|s| s.text.clone()).unwrap_or_default()
}

fn nodes(h: &mut App, id: ElementId) -> usize {
    let ws = h.state_mut().workspace();
    let element = ws.doc.project.element(id).unwrap();
    element
        .kind
        .part_refs()
        .iter()
        .filter(|part| element.kind.part_class(part) == Some(PartClass::Node))
        .count()
}

const TRANSFORMS: [(&str, PaletteCommand); 4] = [
    ("Move", PaletteCommand::Move),
    ("Rotate", PaletteCommand::Rotate),
    ("Mirror", PaletteCommand::Mirror),
    ("Elevate", PaletteCommand::Elevate),
];

/// EDT-008, SLB-008: with the slab selected, a click on a node opens the
/// node palette: Move node, Insert node, Delete node, Chamfer corner and
/// Fillet corner, then Move, Rotate, Mirror and Elevate; a click on an
/// edge's middle the edge palette: Move edge, Insert node, Offset edge,
/// Offset all edges, Curve edge and Straighten edge, then the same
/// transforms. Insert node, Chamfer corner, Move edge, Offset edge and
/// Offset all edges are listed but disabled until their tool arrives; Move
/// node is enabled (EDT-009). The
/// click opens the palette instead of picking: the slab stays selected.
#[test]
fn a_click_on_a_node_or_an_edge_opens_its_palette() {
    let (mut h, ids, ..) = open("palette-lists");
    click(&mut h, DVec2::new(9.0, 5.0));
    assert_eq!(selection(&mut h), [ids.slab]);
    assert!(palette(&mut h).is_none(), "a click on the body selects");

    click(&mut h, DVec2::new(12.0, 9.0));
    assert_eq!(selection(&mut h), [ids.slab], "the click did not pick");
    let (class, entries) = palette(&mut h).unwrap();
    assert_eq!(class, PartClass::Node);
    let commands: Vec<PaletteCommand> = entries.iter().map(|(c, _)| *c).collect();
    use PaletteCommand as C;
    assert_eq!(
        commands,
        [
            C::MoveNode,
            C::InsertNode,
            C::DeleteNode,
            C::ChamferCorner,
            C::FilletCorner,
            C::Move,
            C::Rotate,
            C::Mirror,
            C::Elevate
        ]
    );
    for (label, enabled) in [
        ("Move node", true),
        ("Insert node", false),
        ("Delete node", true),
        ("Chamfer corner", false),
        ("Fillet corner", true),
    ] {
        assert_eq!(button(&h, label), enabled, "{label}");
    }
    for (label, _) in TRANSFORMS {
        assert!(!button(&h, label), "{label} waits for the transform tool");
    }
    use PaletteCommand as P;
    assert_eq!(hint(&mut h, P::MoveNode), None);
    for command in [P::InsertNode, P::ChamferCorner] {
        assert_eq!(hint(&mut h, command).as_deref(), Some(RESHAPE_COMMANDS), "{command:?}");
    }
    assert_eq!(hint(&mut h, P::DeleteNode), None);

    click(&mut h, DVec2::new(9.0, 0.0));
    assert_eq!(selection(&mut h), [ids.slab]);
    let (class, entries) = palette(&mut h).unwrap();
    assert_eq!(class, PartClass::Edge);
    let commands: Vec<PaletteCommand> = entries.iter().map(|(c, _)| *c).collect();
    assert_eq!(
        commands,
        [
            C::MoveEdge,
            C::InsertNode,
            C::OffsetEdge,
            C::OffsetAll,
            C::CurveEdge,
            C::StraightenEdge,
            C::Move,
            C::Rotate,
            C::Mirror,
            C::Elevate
        ]
    );
    for (label, enabled) in [
        ("Move edge", false),
        ("Insert node", false),
        ("Offset edge", false),
        ("Offset all edges", false),
        ("Curve edge", true),
        ("Straighten edge", false),
    ] {
        assert_eq!(button(&h, label), enabled, "{label}");
    }
    for (label, _) in TRANSFORMS {
        assert!(!button(&h, label), "{label}");
    }
    for command in [P::MoveEdge, P::InsertNode, P::OffsetEdge, P::OffsetAll] {
        assert_eq!(hint(&mut h, command).as_deref(), Some(RESHAPE_COMMANDS), "{command:?}");
    }
    assert_eq!(
        hint(&mut h, P::StraightenEdge).as_deref(),
        Some("The edge is straight already.")
    );
}

/// SLB-003, SLB-008: a node of the stair hole of the upper slab of
/// two_storey_shell opens the same node palette as a node of its outline.
#[test]
fn a_hole_node_opens_the_same_palette_as_an_outline_node() {
    let path = write(&samples::two_storey_shell(), "palette-hole");
    let dir = data_dir("palette-hole-app");
    let mut h = open_in(&path, &dir, Preferences::default());
    let (upper, name) = {
        let ws = h.state_mut().workspace();
        let ground = ws.doc.project.storeys.ground();
        let upper = ws.doc.project.storeys.iter().find(|s| s.id != ground).unwrap();
        (upper.id, upper.name.clone())
    };
    let row = h
        .query_all_by_label_contains(&name)
        .filter_map(|n| n.accesskit_node().label())
        .find(|label| !label.starts_with("Plan: "))
        .unwrap();
    h.get_by_label(&row).click();
    h.run_steps(4);
    assert_eq!(h.state_mut().workspace().active_storey, upper);

    click(&mut h, DVec2::new(3.0, 4.0));
    let selected = selection(&mut h);
    assert_eq!(selected.len(), 1);
    let floor = selected[0];
    assert!(
        h.state_mut()
            .workspace()
            .doc
            .project
            .element(floor)
            .unwrap()
            .as_slab()
            .is_some(),
        "the upper floor slab"
    );

    click(&mut h, DVec2::new(9.0, 2.2));
    let hole = palette(&mut h).unwrap();
    let part = h.state_mut().workspace().reshape.palette.as_ref().unwrap().handle.part;
    assert!(
        matches!(part, archicraft_model::PartRef::Node { ring: 1, .. }),
        "{part:?}"
    );
    key(&mut h, Key::Escape);
    assert!(palette(&mut h).is_none());
    click(&mut h, DVec2::new(12.0, 9.0));
    let outline = palette(&mut h).unwrap();
    assert_eq!(hole, outline);
    assert_eq!(hole.0, PartClass::Node);
}

/// EDT-008, SLB-008: the node palette preselects the command used last on
/// a slab's nodes, here Fillet corner from the preferences the application
/// starts with. Delete node, clicked, leaves four of the slab's five nodes
/// as one undo step, and Edit > Undo restores five. Reopening the node
/// palette then preselects Delete node, also in an application started
/// anew with the preferences it saved; an edge keeps its own.
#[test]
fn delete_node_runs_at_once_and_is_remembered() {
    let mut prefs = Preferences::default();
    prefs.palette_last.insert("slab.node".into(), "fillet-corner".into());
    prefs.palette_last.insert("slab.edge".into(), "move-edge".into());
    let (mut h, ids, path, dir) = open_with("palette-delete", prefs);
    click(&mut h, DVec2::new(9.0, 5.0));
    click(&mut h, DVec2::new(9.0, 11.0));
    assert_eq!(nodes(&mut h, ids.slab), 5);
    assert_eq!(
        highlighted(&mut h),
        Some(PaletteCommand::FilletCorner),
        "used last, by the preferences"
    );
    click_entry(&mut h, "Delete node");
    assert_eq!(nodes(&mut h, ids.slab), 4);
    assert!(palette(&mut h).is_none(), "running a command closes the palette");
    assert_eq!(selection(&mut h), [ids.slab]);

    invoke(&mut h, "edit.undo");
    assert_eq!(nodes(&mut h, ids.slab), 5, "one undo step");

    click(&mut h, DVec2::new(12.0, 9.0));
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::DeleteNode));
    key(&mut h, Key::Escape);

    let saved = Preferences::load(&DataDirs::at(&dir).preferences_file());
    assert_eq!(saved.palette_last["slab.node"], "delete-node");
    let mut h = open_in(&path, &data_dir("palette-delete-again"), saved);
    click(&mut h, DVec2::new(9.0, 5.0));
    click(&mut h, DVec2::new(12.0, 0.0));
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::DeleteNode));
    // An edge has its own last-used command: Move edge is disabled, so the
    // first enabled entry is highlighted.
    click(&mut h, DVec2::new(9.0, 0.0));
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::CurveEdge));
}

/// EDT-008: Curve edge and Fillet corner put the curved-geometry message
/// in the status line and change nothing; Straighten edge is disabled on a
/// straight edge; Move, Rotate, Mirror and Elevate are disabled with a
/// tooltip naming the transform tool (archicraft-aw2o).
#[test]
fn curve_and_fillet_are_stubs_and_transforms_wait_for_their_tool() {
    let (mut h, ids, ..) = open("palette-stubs");
    click(&mut h, DVec2::new(9.0, 5.0));
    let before = h.state_mut().workspace().doc.project.element(ids.slab).cloned();

    click(&mut h, DVec2::new(9.0, 0.0));
    assert!(!button(&h, "Straighten edge"), "the edge is straight");
    entry(&h, "Curve edge").click();
    h.run_steps(3);
    assert_eq!(status(&mut h), "Curved edges and fillets arrive with curved geometry.");
    assert!(palette(&mut h).is_none());

    click(&mut h, DVec2::new(12.0, 0.0));
    entry(&h, "Fillet corner").click();
    h.run_steps(3);
    assert_eq!(status(&mut h), "Curved edges and fillets arrive with curved geometry.");
    let after = h.state_mut().workspace().doc.project.element(ids.slab).cloned();
    assert_eq!(before, after, "nothing changed");
    assert!(!h.state_mut().workspace().doc.history.can_undo(), "no undo step");

    click(&mut h, DVec2::new(12.0, 0.0));
    assert_eq!(
        highlighted(&mut h),
        Some(PaletteCommand::FilletCorner),
        "Fillet corner was used last on a node"
    );
    let hints: Vec<String> = {
        let ws = h.state_mut().workspace();
        let palette = ws.reshape.palette.as_ref().unwrap();
        let PaletteContent::Commands { entries, .. } = &palette.content else {
            panic!("a command palette")
        };
        TRANSFORMS
            .iter()
            .map(|(_, command)| {
                let entry = entries.iter().find(|e| e.command == *command).unwrap();
                assert!(!entry.enabled);
                entry.hint.clone().unwrap()
            })
            .collect()
    };
    for hint in &hints {
        assert_eq!(hint, "Arrives with the transform tool (archicraft-aw2o).");
    }
    entry(&h, "Rotate").hover();
    h.run_steps(60);
    assert!(
        h.query_by_label("Arrives with the transform tool (archicraft-aw2o).")
            .is_some(),
        "the tooltip of the disabled entry"
    );
}

/// EDT-008, ELM-013, WAL-033: a handle of a locked wall tells why it cannot
/// be edited instead of opening a palette; a free wall's end offers Move
/// endpoint, enabled (EDT-009).
#[test]
fn a_locked_handle_shows_its_lock_and_a_wall_end_offers_move_endpoint() {
    let (mut h, ids, ..) = open("palette-walls");
    click(&mut h, DVec2::new(2.0, 3.0));
    assert_eq!(selection(&mut h), [ids.locked]);
    click(&mut h, DVec2::new(4.0, 3.0));
    assert_eq!(selection(&mut h), [ids.locked]);
    let reason = {
        let ws = h.state_mut().workspace();
        match ws.reshape.palette.as_ref().map(|p| &p.content) {
            Some(PaletteContent::Locked { reason }) => reason.clone(),
            other => panic!("a lock reason, not {other:?}"),
        }
    };
    let name = h
        .state_mut()
        .workspace()
        .doc
        .project
        .element(ids.locked)
        .unwrap()
        .name
        .clone();
    assert_eq!(reason, format!("{name} is locked."));
    // Beside the handle, apart from where else the lock is named.
    let handle = screen(&mut h, DVec2::new(4.0, 3.0));
    assert!(
        h.query_all_by_label(&reason)
            .any(|n| n.rect().left_top().distance(handle) < 40.0),
        "shown beside the handle"
    );
    assert!(
        h.get_by_label(PALETTE)
            .query_all(By::new().role(Role::Button))
            .next()
            .is_none(),
        "no commands"
    );
    key(&mut h, Key::Escape);
    assert!(h.state_mut().workspace().reshape.palette.is_none());

    click(&mut h, DVec2::new(2.0, 0.0));
    assert_eq!(selection(&mut h), [ids.free]);
    click(&mut h, DVec2::new(4.0, 0.0));
    let (class, entries) = palette(&mut h).unwrap();
    assert_eq!(class, PartClass::WallEnd);
    assert_eq!(entries[0], (PaletteCommand::MoveEndpoint, true));
    assert!(button(&h, "Move endpoint"));
    assert_eq!(hint(&mut h, PaletteCommand::MoveEndpoint), None);
}

/// EDT-008: an undo or a redo with the palette open closes it. Either may
/// renumber the ring, so the part the palette was opened on may be another
/// node now: Enter then runs nothing rather than deleting a node the
/// palette was not shown beside.
#[test]
fn undo_or_redo_closes_the_open_palette() {
    let mut prefs = Preferences::default();
    prefs.palette_last.insert("slab.node".into(), "delete-node".into());
    let (mut h, ids, ..) = open_with("palette-undo", prefs);
    click(&mut h, DVec2::new(9.0, 5.0));
    click(&mut h, DVec2::new(9.0, 11.0));
    key(&mut h, Key::Enter);
    assert_eq!(nodes(&mut h, ids.slab), 4, "Delete node ran");

    // (6, 9) is a node of the four-node ring; the undo puts (9, 11) back
    // before it, so its number now names (9, 11).
    click(&mut h, DVec2::new(6.0, 9.0));
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::DeleteNode));
    invoke(&mut h, "edit.undo");
    assert_eq!(nodes(&mut h, ids.slab), 5, "the undo restored the node");
    assert!(palette(&mut h).is_none(), "the undo closed the palette");
    key(&mut h, Key::Enter);
    assert_eq!(nodes(&mut h, ids.slab), 5, "Enter deleted nothing");

    // The redo takes (9, 11) out again; (12, 9) keeps its number, which
    // still names a node.
    click(&mut h, DVec2::new(12.0, 9.0));
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::DeleteNode));
    invoke(&mut h, "edit.redo");
    assert_eq!(nodes(&mut h, ids.slab), 4, "the redo deleted the node again");
    assert!(palette(&mut h).is_none(), "the redo closed the palette");
    key(&mut h, Key::Enter);
    assert_eq!(nodes(&mut h, ids.slab), 4, "Enter deleted nothing");
}

/// EDT-008: arrows move the highlight over the enabled entries, wrapping;
/// Enter runs the highlighted command; Esc closes the palette and keeps the
/// selection; a click elsewhere closes it too.
#[test]
fn arrows_enter_and_esc_drive_the_palette() {
    let (mut h, ids, ..) = open("palette-keys");
    click(&mut h, DVec2::new(9.0, 5.0));
    click(&mut h, DVec2::new(12.0, 9.0));
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::MoveNode), "the first enabled");
    key(&mut h, Key::ArrowDown);
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::DeleteNode));
    key(&mut h, Key::ArrowDown);
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::FilletCorner));
    key(&mut h, Key::ArrowDown);
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::MoveNode), "wraps");
    key(&mut h, Key::ArrowUp);
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::FilletCorner));

    key(&mut h, Key::Escape);
    assert!(palette(&mut h).is_none());
    assert_eq!(selection(&mut h), [ids.slab], "Esc only closed the palette");

    click(&mut h, DVec2::new(12.0, 9.0));
    assert!(palette(&mut h).is_some());
    click(&mut h, DVec2::new(9.0, 5.0));
    assert!(palette(&mut h).is_none(), "a click elsewhere closes it");

    click(&mut h, DVec2::new(9.0, 11.0));
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Enter);
    assert_eq!(nodes(&mut h, ids.slab), 4, "Enter ran Delete node");
    assert!(palette(&mut h).is_none());
    assert_eq!(selection(&mut h), [ids.slab]);
}

/// The position of node `index` of `id`'s outline, a wall's start (0) or
/// end (1) included.
fn node(h: &mut App, id: ElementId, index: u32) -> DVec2 {
    let ws = h.state_mut().workspace();
    let element = ws.doc.project.element(id).unwrap();
    element.kind.part_anchor(&PartRef::Node { ring: 0, index }).unwrap()
}

fn button_event(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// Presses the primary button at the plan point `from` and drags the
/// pointer to `to` in six steps, keeping the button down.
fn press_and_drag(h: &mut App, from: DVec2, to: DVec2) {
    let (from, to) = (screen(h, from), screen(h, to));
    h.hover_at(from);
    h.run_steps(1);
    h.event(button_event(from, true));
    h.run_steps(1);
    for step in 1..=6 {
        h.hover_at(from + (to - from) * step as f32 / 6.0);
        h.run_steps(1);
    }
}

/// Releases the primary button at the plan point `at`.
fn release(h: &mut App, at: DVec2) {
    let pos = screen(h, at);
    h.event(button_event(pos, false));
    h.run_steps(3);
}

/// Types the length `metres` as the app writes it, under the project's
/// units and the number format, and presses Enter.
fn type_and_enter(h: &mut App, metres: f64) {
    let typed = {
        let ws = h.state_mut().workspace();
        format_length(metres, &ws.doc.project.settings.units, &ws.prefs.number_format(), false)
    };
    h.event(Event::Text(typed));
    h.run_steps(1);
    key(h, Key::Enter);
}

fn reshaping(h: &mut App) -> bool {
    matches!(h.state_mut().workspace().active_consumer, Consumer::Reshape(_))
}

fn undo_steps(h: &mut App) -> usize {
    let ws = h.state_mut().workspace();
    let mut steps = 0;
    while ws.doc.history.can_undo() {
        ws.doc.undo();
        steps += 1;
    }
    steps
}

/// Whether `a` and `b` are one point within the model tolerance
/// (NFR-ACC-003): a typed distance keeps the pointer's direction, which
/// screen pixels round.
fn near(a: DVec2, b: DVec2) -> bool {
    a.distance(b) <= MODEL_TOLERANCE
}

/// EDT-009: dragging the slab's node at (12, 9) towards +x and typing 0.5
/// with Enter while the button is down puts it at (12.5, 9), as one undo
/// step; releasing the button afterwards changes nothing more. The drag
/// opens no palette and starts no area selection, and the slab stays
/// selected.
#[test]
fn dragging_a_node_and_typing_a_distance_moves_it() {
    let (mut h, ids, ..) = open("reshape-drag-node");
    click(&mut h, DVec2::new(9.0, 5.0));
    assert_eq!(node(&mut h, ids.slab, 2), DVec2::new(12.0, 9.0));

    press_and_drag(&mut h, DVec2::new(12.0, 9.0), DVec2::new(13.0, 9.0));
    assert!(reshaping(&mut h), "the drag started the reshape tool");
    assert!(palette(&mut h).is_none());
    let step = h.state_mut().workspace().consumer().step().unwrap();
    assert!(step.prompt.starts_with("Move node"), "{}", step.prompt);
    type_and_enter(&mut h, 0.5);
    assert!(
        near(node(&mut h, ids.slab, 2), DVec2::new(12.5, 9.0)),
        "{:?}",
        node(&mut h, ids.slab, 2)
    );
    assert!(!reshaping(&mut h), "the tool ended with its command");
    release(&mut h, DVec2::new(13.0, 9.0));
    assert!(
        near(node(&mut h, ids.slab, 2), DVec2::new(12.5, 9.0)),
        "the release placed nothing"
    );
    assert_eq!(selection(&mut h), [ids.slab]);
    assert_eq!(undo_steps(&mut h), 1, "one undo step");
    assert_eq!(node(&mut h, ids.slab, 2), DVec2::new(12.0, 9.0));
}

/// EDT-009, WAL-033: on the free-standing wall from (0, 0) to (4, 0),
/// dragging its end towards +x and typing 0.5 with Enter puts the end at
/// (4.5, 0), as one undo step.
#[test]
fn dragging_a_wall_end_and_typing_a_distance_moves_it() {
    let (mut h, ids, ..) = open("reshape-drag-end");
    click(&mut h, DVec2::new(2.0, 0.0));
    assert_eq!(selection(&mut h), [ids.free]);
    press_and_drag(&mut h, DVec2::new(4.0, 0.0), DVec2::new(5.0, 0.0));
    assert!(reshaping(&mut h));
    let step = h.state_mut().workspace().consumer().step().unwrap();
    assert!(step.prompt.starts_with("Move endpoint"), "{}", step.prompt);
    type_and_enter(&mut h, 0.5);
    release(&mut h, DVec2::new(5.0, 0.0));
    assert!(
        near(node(&mut h, ids.free, 1), DVec2::new(4.5, 0.0)),
        "{:?}",
        node(&mut h, ids.free, 1)
    );
    assert!(near(node(&mut h, ids.free, 0), DVec2::ZERO), "the start stays");
    assert_eq!(undo_steps(&mut h), 1);
}

/// EDT-009, INP-020: a press-drag-release of a node, without typing, puts
/// the node where the button is released, as one undo step, in either
/// input mode: the drag of a handle is a drag whatever the mode, and the
/// press-drag-release mode takes no second point from it.
#[test]
fn releasing_a_dragged_node_places_it() {
    for mode in [InputMode::ClickClick, InputMode::DragRelease] {
        let prefs = Preferences {
            input_mode: mode,
            ..Preferences::default()
        };
        let (mut h, ids, ..) = open_with(&format!("reshape-drag-release-{mode:?}"), prefs);
        click(&mut h, DVec2::new(9.0, 5.0));
        let to = DVec2::new(13.3, 9.7);
        press_and_drag(&mut h, DVec2::new(12.0, 9.0), to);
        release(&mut h, to);
        assert!(!reshaping(&mut h), "{mode:?}");
        let moved = node(&mut h, ids.slab, 2);
        assert!(moved.distance(to) < 0.2, "{mode:?}: {moved:?}");
        assert_eq!(undo_steps(&mut h), 1, "{mode:?}");
    }
}

/// EDT-008, EDT-009: the palette's Move node starts the reshape tool on its
/// node: typing 0.5 with Enter, the pointer to the right of the node,
/// moves it there. Esc ends the tool without a change, and the command is
/// remembered as the node's last used.
#[test]
fn move_node_from_the_palette_starts_the_reshape_tool() {
    let (mut h, ids, ..) = open("reshape-palette");
    click(&mut h, DVec2::new(9.0, 5.0));
    click(&mut h, DVec2::new(12.0, 9.0));
    click_entry(&mut h, "Move node");
    assert!(palette(&mut h).is_none(), "the command closed the palette");
    assert!(reshaping(&mut h));
    key(&mut h, Key::Escape);
    assert!(!reshaping(&mut h), "Esc ends the tool");
    assert_eq!(selection(&mut h), [ids.slab], "and keeps the selection");
    assert!(!h.state_mut().workspace().doc.history.can_undo());

    click(&mut h, DVec2::new(12.0, 9.0));
    assert_eq!(highlighted(&mut h), Some(PaletteCommand::MoveNode));
    key(&mut h, Key::Enter);
    assert!(reshaping(&mut h), "Enter starts it too");
    let right = screen(&mut h, DVec2::new(14.0, 9.0));
    h.hover_at(right);
    h.run_steps(2);
    type_and_enter(&mut h, 0.5);
    assert!(
        near(node(&mut h, ids.slab, 2), DVec2::new(12.5, 9.0)),
        "{:?}",
        node(&mut h, ids.slab, 2)
    );
    assert!(!reshaping(&mut h));
    assert_eq!(undo_steps(&mut h), 1);
}

/// EDT-009, ELM-013: a press-drag on a handle of a locked wall moves
/// nothing and shows the lock reason beside it, as a click does.
#[test]
fn dragging_a_locked_handle_moves_nothing() {
    let (mut h, ids, ..) = open("reshape-locked");
    click(&mut h, DVec2::new(2.0, 3.0));
    assert_eq!(selection(&mut h), [ids.locked]);
    press_and_drag(&mut h, DVec2::new(4.0, 3.0), DVec2::new(5.0, 3.0));
    assert!(!reshaping(&mut h));
    release(&mut h, DVec2::new(5.0, 3.0));
    assert_eq!(node(&mut h, ids.locked, 1), DVec2::new(4.0, 3.0));
    assert!(matches!(
        h.state_mut().workspace().reshape.palette.as_ref().map(|p| &p.content),
        Some(PaletteContent::Locked { .. })
    ));
    assert_eq!(selection(&mut h), [ids.locked], "no area selection");
}

/// EDT-009: a press-drag runs the command used last on the part only if it
/// takes a drag: with Delete node used last on a slab's nodes, a drag on a
/// node still starts the reshape tool and deletes nothing. A part without a
/// drag command yet, an edge (archicraft-6os3), starts no tool and no area
/// selection: the selection stays.
#[test]
fn a_drag_runs_only_a_command_that_takes_it() {
    let mut prefs = Preferences::default();
    prefs.palette_last.insert("slab.node".into(), "delete-node".into());
    let (mut h, ids, ..) = open_with("reshape-drag-command", prefs);
    click(&mut h, DVec2::new(9.0, 5.0));
    press_and_drag(&mut h, DVec2::new(12.0, 9.0), DVec2::new(13.0, 9.0));
    assert!(reshaping(&mut h), "Delete node takes no drag: Move node runs");
    assert_eq!(nodes(&mut h, ids.slab), 5);
    key(&mut h, Key::Escape);
    release(&mut h, DVec2::new(13.0, 9.0));
    assert!(!reshaping(&mut h));
    assert_eq!(nodes(&mut h, ids.slab), 5);
    assert_eq!(node(&mut h, ids.slab, 2), DVec2::new(12.0, 9.0), "Esc moved nothing");

    // Across the free wall, which an area selection would take.
    let across = DVec2::new(1.0, -1.0);
    press_and_drag(&mut h, DVec2::new(9.0, 0.0), across);
    assert!(!reshaping(&mut h), "an edge has no drag command yet");
    release(&mut h, across);
    assert_eq!(selection(&mut h), [ids.slab], "no area selection");
    assert!(!h.state_mut().workspace().doc.history.can_undo());
}
