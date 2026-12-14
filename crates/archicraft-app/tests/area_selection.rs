//! Area selection in the plan (SEL-003): the Select tool's shape and mode
//! in the properties strip, drags, clicks and keys in the plan view, and
//! what the selection then holds.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashSet;

use archicraft_app::ArchiCraftApp;
use archicraft_app::views::area::{AreaInput, AreaShape};
use archicraft_geometry::plan::Containment;
use archicraft_model::glam::DVec2;
use archicraft_model::{Command, ElementId};
use common::harness;
use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{By, Queryable};

type App = Harness<'static, ArchiCraftApp>;

/// Three walls on the ground storey: one inside the area from (1, 2) to
/// (7, 6.5), one crossing its east edge and one above it.
struct Walls {
    inside: ElementId,
    crossing: ElementId,
    outside: ElementId,
}

fn add_walls(h: &mut App) -> Walls {
    let ws = h.state_mut().workspace();
    let storey = ws.doc.project.storeys.ground();
    let walls: Vec<_> = [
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

/// Clicks the primary button at `pos`, holding `modifiers`.
fn click(h: &mut App, pos: Pos2, modifiers: Modifiers) {
    h.event(Event::ModifiersChanged(modifiers));
    h.hover_at(pos);
    h.run_steps(1);
    h.event(button(pos, true, modifiers));
    h.event(button(pos, false, modifiers));
    h.run_steps(2);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(1);
}

/// Picks `option` in the properties strip's combo box that shows `current`.
fn choose(h: &mut App, current: &str, option: &str) {
    h.get(By::new().role(Role::ComboBox).value(current)).click();
    h.run_steps(2);
    h.get_by_label(option).click();
    h.run_steps(2);
}

fn selection(h: &mut App) -> HashSet<ElementId> {
    h.state_mut().workspace().selection.elements().into_iter().collect()
}

fn set(ids: &[ElementId]) -> HashSet<ElementId> {
    ids.iter().copied().collect()
}

fn area_input(h: &mut App) -> Option<AreaInput> {
    let ws = h.state_mut().workspace();
    ws.plan_views[&ws.active_storey].area_input().cloned()
}

fn status_line(h: &App, prompt: &str) -> bool {
    h.query_all_by_label(prompt).next().is_some()
}

/// SEL-003: the rectangle in the three containment modes, chosen in the
/// properties strip while nothing is selected (UI-002) and kept in the
/// preferences: by direction, a drag from
/// left to right selects only the wall inside and one from right to left
/// also the wall crossing the edge; 'Fully inside' takes only the wall
/// inside from right to left too, 'Partially inside' the crossing wall from
/// left to right too. The wall outside is never selected.
#[test]
fn the_rectangle_selects_by_each_containment_mode() {
    let mut h = harness("area-modes");
    let walls = add_walls(&mut h);
    let (west_south, east_north) = (at(&mut h, 1.0, 2.0), at(&mut h, 7.0, 6.5));
    assert_eq!(h.state_mut().workspace().prefs.area_mode, Containment::ByDirection);

    drag(&mut h, west_south, east_north, Modifiers::NONE);
    assert_eq!(selection(&mut h), set(&[walls.inside]), "left to right: fully inside");
    assert!(
        h.query(By::new().role(Role::ComboBox).value("By direction")).is_none(),
        "the strip shows the selection's values"
    );
    drag(&mut h, east_north, west_south, Modifiers::NONE);
    assert_eq!(
        selection(&mut h),
        set(&[walls.inside, walls.crossing]),
        "right to left: partially inside"
    );

    // The Select tool's options show while nothing is selected (UI-002).
    h.key_press(Key::Escape);
    h.run_steps(2);
    choose(&mut h, "By direction", "Fully inside");
    assert_eq!(h.state_mut().workspace().prefs.area_mode, Containment::FullyInside);
    drag(&mut h, east_north, west_south, Modifiers::NONE);
    assert_eq!(
        selection(&mut h),
        set(&[walls.inside]),
        "fully inside from right to left"
    );

    h.key_press(Key::Escape);
    h.run_steps(2);
    choose(&mut h, "Fully inside", "Partially inside");
    drag(&mut h, west_south, east_north, Modifiers::NONE);
    assert_eq!(
        selection(&mut h),
        set(&[walls.inside, walls.crossing]),
        "partially inside from left to right"
    );
    assert!(!selection(&mut h).contains(&walls.outside));
}

/// SEL-003: with the polygon shape, a click on empty space starts a
/// polygon, as the status line says, while a click on a wall still selects
/// it; each further click adds a corner, and Enter closes the polygon and
/// selects the elements it encloses, here by its first edge
/// from left to right those fully inside. A drag starts a polygon with its
/// first edge from anywhere, a double-click closes it too, Shift adds to the
/// selection, and Esc cancels a polygon and keeps the selection.
#[test]
fn a_polygon_closed_with_enter_selects_the_enclosed_elements() {
    let mut h = harness("area-polygon");
    let walls = add_walls(&mut h);
    choose(&mut h, "Rectangle", "Polygon");
    assert_eq!(h.state_mut().workspace().prefs.area_shape, AreaShape::Polygon);
    assert!(status_line(
        &h,
        "Click an element to select it, Shift-click to add or remove, click on empty space or drag a first edge to start a polygon that selects several · Tab cycles overlapping elements"
    ));

    let on_outside_wall = at(&mut h, 4.0, 8.0);
    click(&mut h, on_outside_wall, Modifiers::NONE);
    assert_eq!(selection(&mut h), set(&[walls.outside]), "a click on a wall selects it");
    assert_eq!(area_input(&mut h), None);

    // A pentagon around the inside and the crossing wall, below the wall
    // outside.
    for (x, y) in [(0.5, 1.5), (10.0, 1.5), (9.5, 6.5), (5.0, 7.2), (0.5, 6.5)] {
        let corner = at(&mut h, x, y);
        click(&mut h, corner, Modifiers::NONE);
    }
    assert!(matches!(area_input(&mut h), Some(AreaInput::Polygon { corners }) if corners.len() == 5));
    assert!(status_line(
        &h,
        "Polygon: click the next corner, Enter or double-click closes it and selects · Shift adds to the selection · Esc cancels"
    ));
    assert_eq!(selection(&mut h), set(&[walls.outside]), "the clicks selected nothing");
    h.key_press(Key::Enter);
    h.run_steps(2);
    assert_eq!(selection(&mut h), set(&[walls.inside, walls.crossing]));
    assert_eq!(area_input(&mut h), None);

    // A drag from a wall starts a polygon with its first edge; a
    // double-click at its third corner closes it; Shift adds what it
    // encloses, here the wall outside, fully inside the triangle.
    let (on_inside_wall, second) = (at(&mut h, 3.0, 3.0), at(&mut h, 7.0, 9.0));
    drag(&mut h, on_inside_wall, second, Modifiers::NONE);
    assert!(matches!(area_input(&mut h), Some(AreaInput::Polygon { corners }) if corners.len() == 2));
    let last = at(&mut h, 1.0, 9.0);
    h.event(Event::ModifiersChanged(Modifiers::SHIFT));
    h.hover_at(last);
    h.run_steps(1);
    // Each click in one frame, so that the second follows the first within
    // egui's double-click delay.
    for _ in 0..2 {
        let click = [true, false].map(|pressed| button(last, pressed, Modifiers::SHIFT));
        h.input_mut().events.extend(click);
        h.run_steps(1);
    }
    assert!(h.ctx.input(|i| i.pointer.button_double_clicked(PointerButton::Primary)));
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(1);
    assert_eq!(area_input(&mut h), None, "the double-click closed it");
    assert_eq!(
        selection(&mut h),
        set(&[walls.inside, walls.crossing, walls.outside]),
        "Shift added the wall outside"
    );

    // Esc cancels a polygon in progress; the selection stays.
    for (x, y) in [(0.5, 1.5), (10.0, 1.5)] {
        let corner = at(&mut h, x, y);
        click(&mut h, corner, Modifiers::NONE);
    }
    assert!(area_input(&mut h).is_some());
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert_eq!(area_input(&mut h), None);
    assert_eq!(selection(&mut h).len(), 3, "Esc cancelled only the polygon");
}

/// SEL-003: with the rotated rectangle, a drag sets its base edge and a
/// click its width, as the status line asks: a strip along the crossing
/// wall, its base edge drawn from right to left, selects what it touches,
/// the crossing wall only.
#[test]
fn a_rotated_rectangle_takes_its_base_edge_by_a_drag_and_its_width_by_a_click() {
    let mut h = harness("area-rotated");
    let walls = add_walls(&mut h);
    choose(&mut h, "Rectangle", "Rotated rectangle");
    let (east, west) = (at(&mut h, 9.5, 5.0), at(&mut h, 6.0, 5.0));
    drag(&mut h, east, west, Modifiers::NONE);
    assert!(matches!(area_input(&mut h), Some(AreaInput::Width { .. })));
    assert!(status_line(
        &h,
        "Rotated rectangle: click to set its width and select · Shift adds to the selection · Esc cancels"
    ));
    assert!(selection(&mut h).is_empty());
    let width = at(&mut h, 7.0, 6.0);
    click(&mut h, width, Modifiers::NONE);
    assert_eq!(area_input(&mut h), None);
    assert_eq!(selection(&mut h), set(&[walls.crossing]));
}
