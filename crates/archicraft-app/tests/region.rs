//! The persistent selection region (SEL-005, SEL-004): the Selection region
//! tool in the toolbox, the region it draws in the plan, the elements it
//! marks, and how select all, Delete, Move region and Remove selection
//! region treat it.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashSet;

use archicraft_app::ArchiCraftApp;
use archicraft_app::commands::{CommandId, Origin, Target};
use archicraft_app::region::RegionStoreys;
use archicraft_app::tools::ToolKind;
use archicraft_geometry::ModelGeometry;
use archicraft_geometry::SelectionShape;
use archicraft_ifcx::WriteOptions;
use archicraft_model::glam::DVec2;
use archicraft_model::{Command, ElementId, StoreyId, samples};
use common::{data_dir, harness};
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{By, Queryable};

type App = Harness<'static, ArchiCraftApp>;

/// Three walls on the ground storey: one inside the region from (1, 2) to
/// (7, 6.5), one crossing its east edge and one above it.
struct Walls {
    inside: ElementId,
    crossing: ElementId,
    outside: ElementId,
}

fn add_walls(h: &mut App, locked_inside: bool) -> Walls {
    let ws = h.state_mut().workspace();
    let storey = ws.doc.project.storeys.ground();
    let mut walls: Vec<_> = [
        ((2.0, 3.0), (5.0, 3.0)),
        ((4.0, 5.5), (9.0, 5.5)),
        ((2.0, 8.0), (6.0, 8.0)),
    ]
    .into_iter()
    .zip(0u32..)
    .map(|((a, b), n)| {
        ws.doc
            .project
            .new_wall(storey, DVec2::new(a.0, a.1), DVec2::new(b.0, b.1), n)
    })
    .collect();
    walls[0].locked = locked_inside;
    let [inside, crossing, outside] = walls.iter().map(|w| w.id).collect::<Vec<_>>()[..] else {
        unreachable!()
    };
    assert!(ws.execute(Command::AddElements(walls)));
    h.run_steps(2);
    Walls {
        inside,
        crossing,
        outside,
    }
}

/// The screen position of the plan point (`x`, `y`) in the active plan.
fn at(h: &mut App, x: f64, y: f64) -> Pos2 {
    let ws = h.state_mut().workspace();
    let state = &ws.plan_views[&ws.active_storey];
    state.camera.to_screen(state.last_rect, DVec2::new(x, y))
}

/// The plan point under the screen position `pos` in the active plan.
fn world(h: &mut App, pos: Pos2) -> DVec2 {
    let ws = h.state_mut().workspace();
    let state = &ws.plan_views[&ws.active_storey];
    state.camera.to_world(state.last_rect, pos)
}

fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    }
}

/// Drags with the primary button from `from` to `to` in six steps, holding
/// `modifiers`.
fn drag(h: &mut App, from: Pos2, to: Pos2, modifiers: Modifiers) {
    h.event(Event::ModifiersChanged(modifiers));
    h.hover_at(from);
    h.run_steps(1);
    h.event(button(from, true, modifiers));
    h.run_steps(1);
    for step in 1..=6 {
        h.hover_at(from + (to - from) * step as f32 / 6.0);
        h.run_steps(1);
    }
    h.event(button(to, false, modifiers));
    h.run_steps(1);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(1);
}

fn click(h: &mut App, pos: Pos2) {
    h.hover_at(pos);
    h.run_steps(1);
    h.event(button(pos, true, Modifiers::NONE));
    h.event(button(pos, false, Modifiers::NONE));
    h.run_steps(2);
}

fn key(h: &mut App, key: Key, modifiers: Modifiers) {
    h.event(Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    });
    h.event(Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers,
    });
    h.run_steps(2);
}

fn invoke(h: &mut App, id: &'static str) {
    let ctx = h.ctx.clone();
    let app = h.state_mut();
    let target = Target::active(app.workspace());
    app.invoke(&ctx, CommandId::new(id), target, Origin::Test);
    h.run_steps(2);
}

/// The toolbox's button named `label`.
fn toolbox_button<'h>(h: &'h App, label: &'h str) -> egui_kittest::Node<'h> {
    h.query_all(By::new().role(Role::Button).label(label))
        .find(|node| node.rect().left() < 80.0)
        .unwrap_or_else(|| panic!("no toolbox button “{label}”"))
}

/// Chooses the Selection region tool in the toolbox and draws a rectangle
/// region from (`x0`, `y0`) to (`x1`, `y1`).
fn draw_region(h: &mut App, (x0, y0): (f64, f64), (x1, y1): (f64, f64)) {
    toolbox_button(h, "Selection region").click();
    h.run_steps(2);
    let (from, to) = (at(h, x0, y0), at(h, x1, y1));
    drag(h, from, to, Modifiers::NONE);
}

fn region_shape(h: &mut App) -> Option<SelectionShape> {
    h.state_mut()
        .workspace()
        .selection_region
        .as_ref()
        .map(|r| r.shape.clone())
}

fn marked(h: &mut App) -> HashSet<ElementId> {
    let ws = h.state_mut().workspace();
    ws.plan_views[&ws.active_storey].region_marked.iter().copied().collect()
}

fn selection(h: &mut App) -> HashSet<ElementId> {
    h.state_mut().workspace().selection.elements().into_iter().collect()
}

fn set(ids: &[ElementId]) -> HashSet<ElementId> {
    ids.iter().copied().collect()
}

fn status(h: &mut App) -> String {
    let ws = h.state_mut().workspace();
    ws.status.as_ref().map(|s| s.text.clone()).unwrap_or_default()
}

fn revision(h: &mut App) -> u64 {
    h.state_mut().workspace().doc.project.revision
}

fn exists(h: &mut App, id: ElementId) -> bool {
    h.state_mut().workspace().doc.project.element(id).is_some()
}

/// Whether the corners of `a` are those of `b` moved by `by`.
fn moved_by(a: &SelectionShape, b: &SelectionShape, by: DVec2) -> bool {
    let (a, b) = (a.corners(), b.corners());
    a.len() == b.len() && a.iter().zip(&b).all(|(p, q)| p.distance(*q + by) < 1e-6)
}

/// SEL-005: the toolbox shows the Selection region tool directly after
/// Select, and its button selects the tool; a rectangle region drawn over
/// two of three walls stays after the drag, and after switching to the Wall
/// tool and back.
#[test]
fn the_region_tool_follows_select_and_its_region_stays() {
    let mut h = harness("region-tool");
    add_walls(&mut h, false);
    let select = toolbox_button(&h, "Select").rect();
    let region = toolbox_button(&h, "Selection region").rect();
    let wall = toolbox_button(&h, "Wall").rect();
    assert!(
        region.top() > select.bottom() - 1.0 && region.bottom() < wall.top() + 1.0,
        "Select {select:?}, Selection region {region:?}, Wall {wall:?}"
    );
    let between = h
        .query_all(By::new().role(Role::Button))
        .filter(|n| {
            n.rect().left() < 80.0 && n.rect().center().y > select.bottom() && n.rect().center().y < region.top()
        })
        .count();
    assert_eq!(between, 0, "no tool between Select and Selection region");

    draw_region(&mut h, (1.0, 2.0), (7.0, 6.5));
    assert_eq!(h.state_mut().workspace().tool.kind, ToolKind::Region);
    let drawn = region_shape(&mut h).expect("the region stays after the drag");
    assert!(moved_by(
        &drawn,
        &SelectionShape::Rect(DVec2::new(1.0, 2.0), DVec2::new(7.0, 6.5)),
        DVec2::ZERO
    ));

    toolbox_button(&h, "Wall").click();
    h.run_steps(2);
    assert_eq!(h.state_mut().workspace().tool.kind, ToolKind::Wall);
    assert_eq!(region_shape(&mut h), Some(drawn.clone()), "with the Wall tool");
    toolbox_button(&h, "Selection region").click();
    h.run_steps(2);
    assert_eq!(h.state_mut().workspace().tool.kind, ToolKind::Region);
    assert_eq!(region_shape(&mut h), Some(drawn), "back with the region tool");
}

/// SEL-005: the two walls inside the region are marked, the third is not,
/// and drawing the region leaves the selection as it was.
#[test]
fn the_region_marks_the_walls_inside_and_keeps_the_selection() {
    let mut h = harness("region-marks");
    let walls = add_walls(&mut h, false);
    h.state_mut().workspace().select_ids(&[walls.outside]);
    draw_region(&mut h, (1.0, 2.0), (7.0, 6.5));
    assert_eq!(marked(&mut h), set(&[walls.inside, walls.crossing]));
    assert_eq!(selection(&mut h), set(&[walls.outside]), "the selection stays");
}

/// SEL-004, SEL-005: select all takes only the two walls in the region;
/// Delete with nothing selected deletes only them, in one undo step that
/// Edit > Undo takes back.
#[test]
fn select_all_and_delete_act_on_the_region() {
    let mut h = harness("region-delete");
    let walls = add_walls(&mut h, false);
    draw_region(&mut h, (1.0, 2.0), (7.0, 6.5));
    key(&mut h, Key::A, Modifiers::COMMAND);
    assert_eq!(selection(&mut h), set(&[walls.inside, walls.crossing]));

    h.state_mut().workspace().clear_selection();
    h.run_steps(1);
    key(&mut h, Key::Delete, Modifiers::NONE);
    assert!(!exists(&mut h, walls.inside) && !exists(&mut h, walls.crossing));
    assert!(exists(&mut h, walls.outside));
    invoke(&mut h, "edit.undo");
    for id in [walls.inside, walls.crossing, walls.outside] {
        assert!(exists(&mut h, id), "one undo step restores both");
    }
}

/// SEL-005: on the two-storey shell, a region over the interior walls takes
/// the elements of both storeys with 'Storeys: All' and only those of the
/// storey it was drawn on with 'Current', chosen in the properties strip.
#[test]
fn the_region_covers_the_current_storey_or_all() {
    let mut h = harness("region-storeys");
    let project = samples::two_storey_shell();
    let geometry = ModelGeometry::evaluate(&project);
    let options = WriteOptions {
        author: "region test".into(),
        timestamp: "2026-12-14T00:00:00Z".into(),
        data_version: 1,
    };
    let (bytes, _) = archicraft_ifcx::save(&project, &geometry, &options, false);
    let dir = data_dir("region-storeys-file");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("two-storey-shell.ifcx");
    std::fs::write(&path, bytes).unwrap();
    h.state_mut().open_path(&path);
    h.run_steps(3);
    let storeys: Vec<StoreyId> = {
        let ws = h.state_mut().workspace();
        ws.doc.project.storeys.iter().map(|s| s.id).collect()
    };
    let storey_of = |h: &mut App, id: ElementId| h.state_mut().workspace().doc.project.element(id).unwrap().storey;

    draw_region(&mut h, (4.0, 2.0), (6.0, 4.0));
    assert_eq!(
        h.state_mut().workspace().selection_region.as_ref().unwrap().storeys,
        RegionStoreys::Current
    );
    key(&mut h, Key::A, Modifiers::COMMAND);
    let current = selection(&mut h);
    assert!(!current.is_empty());
    assert!(
        current.iter().all(|id| storey_of(&mut h, *id) == storeys[0]),
        "{current:?}"
    );

    h.state_mut().workspace().clear_selection();
    h.get(By::new().role(Role::ComboBox).value("Current")).click();
    h.run_steps(2);
    h.get_by_label("All").click();
    h.run_steps(2);
    assert_eq!(
        h.state_mut().workspace().selection_region.as_ref().unwrap().storeys,
        RegionStoreys::All
    );
    key(&mut h, Key::A, Modifiers::COMMAND);
    let all = selection(&mut h);
    let upper: HashSet<ElementId> = all
        .iter()
        .copied()
        .filter(|id| storey_of(&mut h, *id) == storeys[1])
        .collect();
    assert_eq!(all.len(), current.len() + upper.len());
    assert!(current.is_subset(&all));
    assert_eq!(upper.len(), current.len(), "the same elements on the upper storey");
}

/// SEL-005: Move region with a typed distance and an Alt-drag of the
/// region's outline move the region and its marking without touching the
/// model; Remove selection region, and Esc with the region tool active and
/// nothing pending, remove it, after which select all takes the whole view.
#[test]
fn the_region_moves_and_goes() {
    let mut h = harness("region-move");
    let walls = add_walls(&mut h, false);
    draw_region(&mut h, (1.0, 2.0), (7.0, 6.5));
    let drawn = region_shape(&mut h).unwrap();
    let before = revision(&mut h);

    // Five metres east, leaving the inside wall outside: the base point,
    // then 5 typed towards the east.
    invoke(&mut h, "edit.move-region");
    let base = at(&mut h, 0.0, 0.0);
    click(&mut h, base);
    let east = at(&mut h, 2.0, 0.0);
    h.hover_at(east);
    h.run_steps(2);
    h.event(Event::Text("5".into()));
    h.run_steps(1);
    key(&mut h, Key::Enter, Modifiers::NONE);
    let moved = region_shape(&mut h).unwrap();
    assert!(moved_by(&moved, &drawn, DVec2::new(5.0, 0.0)), "{moved:?}");
    assert_eq!(
        marked(&mut h),
        set(&[walls.crossing]),
        "only the crossing wall is left inside"
    );
    assert_eq!(revision(&mut h), before, "moving the region changes no model");

    // Alt-drag of its west edge back by about five metres.
    let from = at(&mut h, 6.0, 4.0);
    let to = at(&mut h, 1.0, 4.0);
    let by = world(&mut h, to) - world(&mut h, from);
    drag(&mut h, from, to, Modifiers::ALT);
    let dragged = region_shape(&mut h).unwrap();
    assert!(moved_by(&dragged, &moved, by), "{dragged:?} after {by:?}");
    assert_eq!(marked(&mut h), set(&[walls.inside, walls.crossing]));
    assert_eq!(revision(&mut h), before);

    invoke(&mut h, "edit.remove-region");
    assert_eq!(region_shape(&mut h), None);
    assert!(marked(&mut h).is_empty());
    key(&mut h, Key::A, Modifiers::COMMAND);
    assert_eq!(selection(&mut h), set(&[walls.inside, walls.crossing, walls.outside]));

    h.state_mut().workspace().clear_selection();
    draw_region(&mut h, (1.0, 2.0), (7.0, 6.5));
    assert!(region_shape(&mut h).is_some());
    key(&mut h, Key::Escape, Modifiers::NONE);
    assert_eq!(region_shape(&mut h), None, "Esc removes the region");
    assert_eq!(
        h.state_mut().workspace().tool.kind,
        ToolKind::Region,
        "and keeps the tool"
    );
}

/// SEL-005, ELM-013: Delete with nothing in the region says so and changes
/// nothing; a locked wall in the region is kept and named.
#[test]
fn delete_in_the_region_skips_nothing_and_keeps_the_locked() {
    let mut h = harness("region-empty");
    let walls = add_walls(&mut h, true);
    draw_region(&mut h, (0.2, 0.2), (1.5, 1.5));
    let before = revision(&mut h);
    key(&mut h, Key::Delete, Modifiers::NONE);
    assert_eq!(status(&mut h), "Nothing inside the selection region");
    assert_eq!(revision(&mut h), before);

    draw_region(&mut h, (1.0, 2.0), (7.0, 6.5));
    key(&mut h, Key::Delete, Modifiers::NONE);
    assert!(exists(&mut h, walls.inside), "the locked wall stays");
    assert!(!exists(&mut h, walls.crossing));
    let name = h
        .state_mut()
        .workspace()
        .doc
        .project
        .element(walls.inside)
        .unwrap()
        .name
        .clone();
    let status = status(&mut h);
    assert!(status.contains(&format!("{name} is locked.")), "{status}");
}
