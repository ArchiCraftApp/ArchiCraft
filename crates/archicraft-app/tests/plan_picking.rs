//! Picking in plan views (SEL-001, SEL-002, ELM-013): the hover label names
//! the element under the cursor, what locks it and the overlapping
//! candidates Tab cycles through; clicks select through the candidates, by
//! bodies, edges and nodes or, with the Select tool's option, by edges and
//! nodes only.

#![allow(clippy::unwrap_used)]

mod common;

use archicraft_app::ArchiCraftApp;
use archicraft_geometry::ModelGeometry;
use archicraft_ifcx::WriteOptions;
use archicraft_model::glam::DVec2;
use archicraft_model::samples::FixtureBuilder;
use archicraft_model::{ElementId, Project, ReferenceLine};
use common::{data_dir, harness};
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

type App = Harness<'static, ArchiCraftApp>;

/// The elements of [`fixture`].
struct Ids {
    /// Unlocked, on the exterior walls layer, from (0, 0) to (4, 0).
    free: ElementId,
    /// Locked itself, on the interior walls layer, at y = 3.
    locked: ElementId,
    /// On the locked layer "Structure", at y = 6.
    on_locked_layer: ElementId,
    /// Locked and on the locked layer "Structure", at y = 9.
    both: ElementId,
    /// A slab over (6, 0) to (12, 6).
    slab: ElementId,
    /// A wall across the slab at y = 3, from x = 6 to 12: over (9, 3) it
    /// and the slab are stacked.
    across: ElementId,
}

/// One storey with four walls of 30 cm referenced at their centre, locked
/// in each way and not at all, a slab and a wall across it.
fn fixture() -> (Project, Ids) {
    let mut b = FixtureBuilder::new("plan-picking").titled("Plan picking");
    let ground = b.storey(0);
    let exterior = b.layer("Exterior walls");
    let interior = b.layer("Interior walls");
    let structure = b.layer("Structure");
    let wall = |b: &mut FixtureBuilder, start: (f64, f64), end: (f64, f64), layer, locked| {
        let id = b.wall(ground, DVec2::new(start.0, start.1), DVec2::new(end.0, end.1));
        b.edit(id, |e| {
            e.layer = layer;
            e.locked = locked;
            let wall = e.as_wall_mut().unwrap();
            wall.thickness = 0.3;
            wall.reference_line = ReferenceLine::Center;
        });
        id
    };
    let free = wall(&mut b, (0.0, 0.0), (4.0, 0.0), exterior, false);
    let locked = wall(&mut b, (0.0, 3.0), (4.0, 3.0), interior, true);
    let on_locked_layer = wall(&mut b, (0.0, 6.0), (4.0, 6.0), structure, false);
    let both = wall(&mut b, (0.0, 9.0), (4.0, 9.0), structure, true);
    let across = wall(&mut b, (6.0, 3.0), (12.0, 3.0), exterior, false);
    let outline = vec![
        DVec2::new(6.0, 0.0),
        DVec2::new(12.0, 0.0),
        DVec2::new(12.0, 6.0),
        DVec2::new(6.0, 6.0),
    ];
    let slab = b.slab(ground, outline, Vec::new());
    b.commit();
    b.edit_layer(structure, |l| l.locked = true);
    let ids = Ids {
        free,
        locked,
        on_locked_layer,
        both,
        slab,
        across,
    };
    (b.finish(), ids)
}

/// Opens [`fixture`], written to an IFCX file under `name`, in its plan.
fn open(name: &str) -> (App, Ids) {
    let (project, ids) = fixture();
    let geometry = ModelGeometry::evaluate(&project);
    let options = WriteOptions {
        author: "picking test".into(),
        timestamp: "2026-12-14T00:00:00Z".into(),
        data_version: 1,
    };
    let (bytes, _) = archicraft_ifcx::save(&project, &geometry, &options, false);
    let dir = data_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("plan-picking.ifcx");
    std::fs::write(&path, bytes).unwrap();
    let mut h = harness(&format!("{name}-app"));
    h.state_mut().open_path(&path);
    h.run_steps(3);
    (h, ids)
}

/// The screen point of the plan point `p` in the active plan.
fn screen(h: &mut App, p: DVec2) -> Pos2 {
    let ws = h.state_mut().workspace();
    let state = &ws.plan_views[&ws.active_storey];
    state.camera.to_screen(state.last_rect, p)
}

/// Moves the pointer to the plan point `p` and returns the hover label.
fn hover(h: &mut App, p: DVec2) -> String {
    let pos = screen(h, p);
    h.hover_at(pos);
    h.run_steps(2);
    hover_label(h)
}

fn hover_label(h: &mut App) -> String {
    let ws = h.state_mut().workspace();
    let state = &ws.plan_views[&ws.active_storey];
    state.hover_label.clone().unwrap_or_default()
}

/// Clicks the primary button at the plan point `p` with `modifiers`.
fn click_with(h: &mut App, p: DVec2, modifiers: Modifiers) {
    let pos = screen(h, p);
    h.event(Event::ModifiersChanged(modifiers));
    h.hover_at(pos);
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        });
    }
    h.run_steps(2);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(1);
}

fn click(h: &mut App, p: DVec2) {
    click_with(h, p, Modifiers::NONE);
}

fn selection(h: &mut App) -> Vec<ElementId> {
    let mut ids = h.state_mut().workspace().selection.elements();
    ids.sort();
    ids
}

fn sorted(mut ids: Vec<ElementId>) -> Vec<ElementId> {
    ids.sort();
    ids
}

fn name(h: &mut App, id: ElementId) -> String {
    h.state_mut().workspace().doc.project.element(id).unwrap().name.clone()
}

/// ELM-013, SEL-001: hovering a wall shows its name and kind, and for a
/// locked wall what locks it: the wall itself, its layer by name, or both.
#[test]
fn the_hover_label_tells_what_locks_the_element() {
    let (mut h, ids) = open("hover-lock");
    let cases = [
        (ids.free, 0.0, None),
        (ids.locked, 3.0, Some("Locked".to_owned())),
        (ids.on_locked_layer, 6.0, Some("Locked by layer “Structure”".to_owned())),
        (
            ids.both,
            9.0,
            Some("Locked, and layer “Structure” is locked too".to_owned()),
        ),
    ];
    for (id, y, lock) in cases {
        let label = hover(&mut h, DVec2::new(2.0, y));
        assert_eq!(h.state_mut().workspace().hover, Some(id), "y = {y}");
        let mut expected = vec![format!("{} · Wall", name(&mut h, id))];
        expected.extend(lock);
        assert_eq!(label.lines().collect::<Vec<_>>(), expected, "y = {y}");
    }
}

/// SEL-001: over a wall stacked on a slab the label counts the candidates;
/// Tab moves the highlight to the slab and a click selects it, also right
/// after a click somewhere else.
#[test]
fn tab_moves_the_highlight_and_a_click_selects_it() {
    let (mut h, ids) = open("hover-tab");
    let p = DVec2::new(9.0, 3.0);
    click(&mut h, DVec2::new(2.0, 0.0));
    assert_eq!(selection(&mut h), [ids.free]);
    let label = hover(&mut h, p);
    assert_eq!(h.state_mut().workspace().hover, Some(ids.across));
    assert!(label.ends_with("\n1/2 · Tab for next"), "{label}");
    h.key_press(Key::Tab);
    h.run_steps(2);
    assert_eq!(
        h.state_mut().workspace().hover,
        Some(ids.slab),
        "Tab after a click elsewhere"
    );
    let label = hover_label(&mut h);
    assert!(label.ends_with("\n2/2 · Tab for next"), "{label}");
    click(&mut h, p);
    assert_eq!(selection(&mut h), [ids.slab]);

    // The click kept the highlighted candidate; Tab wraps to the first.
    let label = hover(&mut h, p);
    assert_eq!(h.state_mut().workspace().hover, Some(ids.slab));
    assert!(
        label.starts_with(&format!("{} · Slab\n", name(&mut h, ids.slab))),
        "{label}"
    );
    h.key_press(Key::Tab);
    h.run_steps(2);
    assert_eq!(h.state_mut().workspace().hover, Some(ids.across));
    assert!(hover_label(&mut h).ends_with("\n1/2 · Tab for next"));
    click(&mut h, p);
    assert_eq!(selection(&mut h), [ids.across]);

    // A single candidate has no count.
    let label = hover(&mut h, DVec2::new(2.0, 0.0));
    assert!(!label.contains("Tab"), "{label}");
}

/// SEL-002: with 'Pick edges and nodes only', kept in the preferences, a
/// click inside the slab selects nothing while a click on its edge selects
/// it; without the option the click inside selects it.
#[test]
fn edges_and_nodes_only_ignores_bodies() {
    let (mut h, ids) = open("pick-edges-only");
    let inside = DVec2::new(7.5, 1.5);
    let edge = DVec2::new(12.0, 1.5);
    click(&mut h, inside);
    assert_eq!(selection(&mut h), [ids.slab], "the body hits by default");
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(selection(&mut h).is_empty());

    h.get_by_label("Pick edges and nodes only").click();
    h.run_steps(2);
    assert!(h.state_mut().workspace().prefs.pick_edges_and_nodes_only);
    click(&mut h, inside);
    assert!(selection(&mut h).is_empty(), "the body does not hit");
    assert_eq!(hover(&mut h, inside), "");
    click(&mut h, edge);
    assert_eq!(selection(&mut h), [ids.slab], "the edge hits");
}

/// SEL-002: a node hits within the snap radius (8 px), farther than the
/// pick tolerance of lines (4 px) reaches.
#[test]
fn a_node_hits_within_the_snap_radius() {
    let (mut h, ids) = open("pick-node");
    let end = screen(&mut h, DVec2::new(4.0, 0.0));
    for (dx, expected) in [(6.0, Some(ids.free)), (11.0, None)] {
        h.hover_at(end + egui::vec2(dx, 0.0));
        h.run_steps(2);
        assert_eq!(h.state_mut().workspace().hover, expected, "{dx} px right of the end");
    }
}

/// SEL-002: Shift-click toggles an element in the selection, Cmd-click
/// (Ctrl elsewhere) with the wall tool active selects instead of placing a
/// point, and Esc or a click on empty space clears the selection.
#[test]
fn clicks_toggle_select_while_drawing_and_clear() {
    let (mut h, ids) = open("pick-clicks");
    click(&mut h, DVec2::new(2.0, 0.0));
    assert_eq!(selection(&mut h), [ids.free]);
    click_with(&mut h, DVec2::new(2.0, 3.0), Modifiers::SHIFT);
    assert_eq!(selection(&mut h), sorted(vec![ids.free, ids.locked]));
    click_with(&mut h, DVec2::new(2.0, 0.0), Modifiers::SHIFT);
    assert_eq!(selection(&mut h), [ids.locked]);

    click(&mut h, DVec2::new(5.0, 7.5));
    assert!(selection(&mut h).is_empty(), "a click on empty space clears");

    h.get_by_label("Wall").click();
    h.run_steps(2);
    // While Cmd selects with the wall tool, Tab does not cycle: the label
    // counts the candidates without naming the key.
    h.event(Event::ModifiersChanged(Modifiers::COMMAND));
    let label = hover(&mut h, DVec2::new(9.0, 3.0));
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    assert!(label.ends_with("\n1/2"), "{label}");
    click_with(&mut h, DVec2::new(2.0, 6.0), Modifiers::COMMAND);
    assert_eq!(selection(&mut h), [ids.on_locked_layer]);
    assert!(h.state_mut().workspace().tool.points.is_empty(), "no point placed");

    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(selection(&mut h).is_empty(), "Esc clears");
}
