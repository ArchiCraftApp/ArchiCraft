//! The selection across views (VIEW-045, SEL-002, SEL-007): it is the
//! workspace's, so switching views keeps it, and every view clears it with
//! Esc or a click on empty space.

#![allow(clippy::unwrap_used)]

mod common;

use archicraft_app::ArchiCraftApp;
use archicraft_app::ui::properties;
use archicraft_app::ui::strip::RowLayout;
use archicraft_app::views::view3d::pick_in;
use archicraft_app::workspace::{Pane, Request};
use archicraft_model::glam::DVec2;
use archicraft_model::{Command, ElementId, ViewId};
use common::harness;
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;

type App = Harness<'static, ArchiCraftApp>;

/// Moves the pointer to `pos`, then clicks there with the primary button.
fn click_at(h: &mut App, pos: Pos2) {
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
    h.run_steps(2);
}

fn selection(h: &mut App) -> Vec<ElementId> {
    h.state_mut().workspace().selection.elements()
}

/// The units of the properties strip, such as "summary:Wall" while a wall
/// is selected (UI-002).
fn strip_units(h: &App) -> Vec<String> {
    RowLayout::load(&h.ctx, properties::strip_id()).map_or_else(Vec::new, |row| row.names)
}

/// A point of the 3D view `view` that shows `element`, or with `None` one
/// that shows nothing.
fn point_on(h: &mut App, view: ViewId, element: Option<ElementId>) -> Pos2 {
    let ws = h.state_mut().workspace();
    let geometry = ws.doc.geometry();
    let state = &ws.views_3d[&view];
    let rect = state.last_rect();
    for iy in 2..40 {
        for ix in 2..40 {
            let p = rect.min + egui::vec2(rect.width() * ix as f32 / 41.0, rect.height() * iy as f32 / 41.0);
            let (origin, dir) = state.camera.ray(rect, p);
            if pick_in(ws, view, &geometry, origin, dir).map(|(id, _)| id) == element {
                return p;
            }
        }
    }
    panic!("no point of the 3D view shows {element:?}");
}

/// VIEW-045, SEL-002: a wall selected in the plan stays selected when F3
/// switches to the 3D view and when another view opens, and the properties
/// strip keeps showing it; Esc in the 3D view, with nothing else to cancel,
/// clears the selection, and so does a click on empty space there.
#[test]
fn the_selection_survives_switching_views_and_clears_in_3d() {
    let mut h = harness("selection-views");
    let storey = h.state_mut().workspace().doc.project.storeys.ground();
    let wall = {
        let ws = h.state_mut().workspace();
        let wall = ws.doc.project.new_wall(storey, DVec2::ZERO, DVec2::new(4.0, 0.0), 0);
        let id = wall.id;
        assert!(ws.execute(Command::AddElements(vec![wall])));
        id
    };
    h.run_steps(3);

    // Select the wall by a click in the plan.
    let pos = {
        let state = &h.state_mut().workspace().plan_views[&storey];
        state.camera.to_screen(state.last_rect, DVec2::new(2.0, 0.0))
    };
    click_at(&mut h, pos);
    assert_eq!(selection(&mut h), [wall]);
    assert!(
        strip_units(&h).contains(&"summary:Wall".to_owned()),
        "{:?}",
        strip_units(&h)
    );

    // F3 switches to the 3D view; the wall stays selected.
    h.key_press(Key::F3);
    h.run_steps(3);
    let view = match h.state_mut().workspace().active_pane {
        Some(Pane::View3d(view)) => view,
        other => panic!("F3 opened {other:?}"),
    };
    assert_eq!(selection(&mut h), [wall]);
    assert!(
        strip_units(&h).contains(&"summary:Wall".to_owned()),
        "{:?}",
        strip_units(&h)
    );

    // Opening another view keeps it too, and so does returning.
    let other = {
        let views = &h.state_mut().workspace().doc.project.views;
        views
            .iter()
            .map(|v| v.id)
            .find(|v| *v != view)
            .expect("a second 3D view")
    };
    for pane in [Pane::View3d(other), Pane::Plan(storey), Pane::View3d(view)] {
        h.state_mut().workspace().requests.push(Request::OpenPane(pane));
        h.run_steps(3);
        assert_eq!(h.state_mut().workspace().active_pane, Some(pane));
        assert_eq!(selection(&mut h), [wall], "after opening {pane:?}");
    }

    // Esc in the 3D view clears it.
    h.key_press(Key::Escape);
    h.run_steps(2);
    assert!(selection(&mut h).is_empty());
    assert!(
        !strip_units(&h).contains(&"summary:Wall".to_owned()),
        "{:?}",
        strip_units(&h)
    );

    // A click on the wall in 3D selects it again; one on empty space clears.
    let on_wall = point_on(&mut h, view, Some(wall));
    click_at(&mut h, on_wall);
    assert_eq!(selection(&mut h), [wall]);
    let empty = point_on(&mut h, view, None);
    click_at(&mut h, empty);
    assert!(selection(&mut h).is_empty());
}
