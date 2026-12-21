//! Picking in plan views (SEL-001, SEL-002, ELM-013): the hover label names
//! the element under the cursor, what locks it and the overlapping
//! candidates Tab cycles through; clicks select through the candidates, by
//! bodies, edges and nodes or, with the Select tool's option, by edges and
//! nodes only. Selected elements show handles at their nodes, in the plan
//! and in 3D, ghosted while they are locked (ELM-013); in the plan also at
//! the middles of their edges, a wall's faces and reference line, and the
//! hovered one is highlighted (EDT-008, EDT-009).

#![allow(clippy::unwrap_used)]

mod common;

use archicraft_app::ArchiCraftApp;
use archicraft_app::views::handles::HandleStyle;
use archicraft_app::workspace::{Pane, Request};
use archicraft_geometry::ModelGeometry;
use archicraft_ifcx::WriteOptions;
use archicraft_model::glam::DVec2;
use archicraft_model::samples::FixtureBuilder;
use archicraft_model::{ElementId, PartClass, Project, ReferenceLine};
use common::{close_strip_overflow, data_dir, harness, open_strip_overflow};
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

/// The handles the active plan drew last frame: plan point and style.
fn plan_handles(h: &mut App) -> Vec<(DVec2, HandleStyle)> {
    let ws = h.state_mut().workspace();
    let state = &ws.plan_views[&ws.active_storey];
    state
        .last_handles
        .iter()
        .map(|handle| (handle.at, handle.style))
        .collect()
}

/// ELM-013, EDT-009: a selected wall has a handle at each end, at the
/// middle of its reference line and at the middle of each face, active
/// while it can be edited; the strip's Locked toggle locks it and its
/// handles turn ghosted, unlocking makes them active again. A wall on a
/// locked layer is ghosted too, and the strip names the cause: the locked
/// wall by its name, the layer by its name.
#[test]
fn locked_element_shows_ghost_handles() {
    let (mut h, ids) = open("handles-lock");
    // The walls are 30 cm thick, referenced at their centre.
    let ends = |y: f64| {
        [
            DVec2::new(0.0, y),
            DVec2::new(4.0, y),
            DVec2::new(2.0, y),
            DVec2::new(2.0, y - 0.15),
            DVec2::new(2.0, y + 0.15),
        ]
    };
    let with = |points: [DVec2; 5], style| points.map(|p| (p, style)).to_vec();
    assert!(plan_handles(&mut h).is_empty(), "nothing selected");

    click(&mut h, DVec2::new(2.0, 0.0));
    assert_eq!(selection(&mut h), [ids.free]);
    assert_eq!(plan_handles(&mut h), with(ends(0.0), HandleStyle::Active));
    open_strip_overflow(&mut h);
    assert!(h.query_by_label_contains("is locked.").is_none());

    h.get_by_label("Locked").click();
    h.run_steps(2);
    assert!(h.state_mut().workspace().doc.project.element(ids.free).unwrap().locked);
    assert_eq!(plan_handles(&mut h), with(ends(0.0), HandleStyle::Ghosted));
    let free = name(&mut h, ids.free);
    open_strip_overflow(&mut h);
    h.get_by_label(&format!("{free} is locked."));

    h.get_by_label("Locked").click();
    h.run_steps(2);
    close_strip_overflow(&mut h);
    assert!(!h.state_mut().workspace().doc.project.element(ids.free).unwrap().locked);
    assert_eq!(plan_handles(&mut h), with(ends(0.0), HandleStyle::Active));

    click(&mut h, DVec2::new(2.0, 6.0));
    assert_eq!(selection(&mut h), [ids.on_locked_layer]);
    assert_eq!(plan_handles(&mut h), with(ends(6.0), HandleStyle::Ghosted));
    open_strip_overflow(&mut h);
    h.get_by_label("On locked layer “Structure”.");
    close_strip_overflow(&mut h);

    // A wall locked itself and on the locked layer names both.
    click(&mut h, DVec2::new(2.0, 9.0));
    assert_eq!(selection(&mut h), [ids.both]);
    assert_eq!(plan_handles(&mut h), with(ends(9.0), HandleStyle::Ghosted));
    let both = name(&mut h, ids.both);
    open_strip_overflow(&mut h);
    h.get_by_label(&format!("{both} is locked, on locked layer “Structure”."));
    close_strip_overflow(&mut h);

    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(plan_handles(&mut h).is_empty(), "deselected");
}

/// ELM-013, EDT-009: a slab's handles are its outline's vertices, then its
/// edges' midpoints; with the locked wall selected as well, its handles are
/// ghosted while the slab's stay active.
#[test]
fn handles_of_a_mixed_selection_follow_each_elements_lock() {
    let (mut h, ids) = open("handles-mixed");
    click(&mut h, DVec2::new(12.0, 1.5));
    assert_eq!(selection(&mut h), [ids.slab]);
    let corners = [
        (6.0, 0.0),
        (12.0, 0.0),
        (12.0, 6.0),
        (6.0, 6.0),
        (9.0, 0.0),
        (12.0, 3.0),
        (9.0, 6.0),
        (6.0, 3.0),
    ]
    .map(|(x, y)| (DVec2::new(x, y), HandleStyle::Active));
    assert_eq!(plan_handles(&mut h), corners.to_vec());

    click_with(&mut h, DVec2::new(2.0, 3.0), Modifiers::SHIFT);
    let handles = plan_handles(&mut h);
    assert_eq!(handles.len(), 13, "{handles:?}");
    for (p, style) in handles {
        let expected = if p.x < 5.0 {
            HandleStyle::Ghosted
        } else {
            HandleStyle::Active
        };
        assert_eq!(style, expected, "{p}");
    }
}

/// The handle the active plan highlights under the cursor: its element,
/// class and plan point.
fn hovered_handle(h: &mut App) -> Option<(ElementId, PartClass, DVec2)> {
    let ws = h.state_mut().workspace();
    let state = &ws.plan_views[&ws.active_storey];
    state
        .hovered_handle
        .map(|handle| (handle.element, handle.class, handle.at))
}

/// Moves the pointer to `offset` screen points from the plan point `p`.
fn hover_off(h: &mut App, p: DVec2, offset: egui::Vec2) {
    let pos = screen(h, p) + offset;
    h.hover_at(pos);
    h.run_steps(2);
}

/// EDT-008, EDT-009, Appendix D.1: hovering a handle of a selected element
/// highlights it within the 8 pixel snap radius: the slab's corner as a
/// node, the middle of its edge as an edge, also where the end of the
/// unselected wall across it lies; 12 pixels off, nothing. With the free
/// wall selected too, its end is a wall end and its face's middle a wall
/// face; the unselected locked wall shows no handle to hover.
#[test]
fn hovering_a_handle_highlights_it() {
    let (mut h, ids) = open("handles-hover");
    assert!(hovered_handle(&mut h).is_none());
    click(&mut h, DVec2::new(12.0, 1.5));
    assert_eq!(selection(&mut h), [ids.slab]);

    hover_off(&mut h, DVec2::new(12.0, 0.0), egui::vec2(3.0, -4.0));
    assert_eq!(
        hovered_handle(&mut h),
        Some((ids.slab, PartClass::Node, DVec2::new(12.0, 0.0)))
    );
    hover_off(&mut h, DVec2::new(9.0, 0.0), egui::vec2(5.0, 0.0));
    assert_eq!(
        hovered_handle(&mut h),
        Some((ids.slab, PartClass::Edge, DVec2::new(9.0, 0.0)))
    );
    hover_off(&mut h, DVec2::new(9.0, 0.0), egui::vec2(12.0, 0.0));
    assert!(hovered_handle(&mut h).is_none(), "beyond the snap radius");
    hover_off(&mut h, DVec2::new(12.0, 3.0), egui::Vec2::ZERO);
    assert_eq!(
        hovered_handle(&mut h),
        Some((ids.slab, PartClass::Edge, DVec2::new(12.0, 3.0))),
        "the slab's edge, not the unselected wall's end"
    );

    click_with(&mut h, DVec2::new(1.0, 0.0), Modifiers::SHIFT);
    assert_eq!(selection(&mut h), sorted(vec![ids.free, ids.slab]));
    hover_off(&mut h, DVec2::new(4.0, 0.0), egui::vec2(-2.0, 2.0));
    assert_eq!(
        hovered_handle(&mut h),
        Some((ids.free, PartClass::WallEnd, DVec2::new(4.0, 0.0)))
    );
    hover_off(&mut h, DVec2::new(2.0, 0.15), egui::Vec2::ZERO);
    assert_eq!(
        hovered_handle(&mut h).map(|(id, class, _)| (id, class)),
        Some((ids.free, PartClass::WallFace))
    );
    hover_off(&mut h, DVec2::new(4.0, 3.0), egui::Vec2::ZERO);
    assert!(hovered_handle(&mut h).is_none(), "the unselected wall's end");
}

/// ELM-013: a 3D view draws the handles of the selected wall at its ends on
/// its base, projected through the camera; ghosted for the locked wall.
#[test]
fn a_3d_view_draws_the_handles_at_the_base() {
    let (mut h, ids) = open("handles-3d");
    click(&mut h, DVec2::new(2.0, 3.0));
    assert_eq!(selection(&mut h), [ids.locked]);
    let ws = h.state_mut().workspace();
    let view = ws.doc.project.views.first().unwrap().id;
    ws.requests.push(Request::OpenPane(Pane::View3d(view)));
    h.run_steps(3);

    let ws = h.state_mut().workspace();
    assert_eq!(ws.active_pane, Some(Pane::View3d(view)));
    let base = ws
        .doc
        .project
        .storeys
        .get(ws.doc.project.element(ids.locked).unwrap().storey)
        .unwrap()
        .elevation;
    let state = &ws.views_3d[&view];
    let rect = state.last_rect();
    let handles = state.last_handles.clone();
    assert_eq!(handles.len(), 2, "{handles:?}");
    for (handle, at) in handles {
        assert_eq!(handle.element, ids.locked);
        assert_eq!(handle.style, HandleStyle::Ghosted);
        assert!(rect.contains(at), "{at:?} in {rect:?}");
        // The ray through the handle passes through the end on the base.
        let (origin, dir) = state.camera.ray(rect, at);
        let end = handle.at.extend(base);
        let off_ray = (end - origin).cross(dir).length();
        assert!(off_ray < 0.05, "{off_ray} m off the ray through {at:?}");
    }

    // Deselected, the view draws none.
    h.key_press(Key::Escape);
    h.run_steps(2);
    let ws = h.state_mut().workspace();
    assert!(ws.selection.is_empty());
    assert!(ws.views_3d[&view].last_handles.is_empty());
}
