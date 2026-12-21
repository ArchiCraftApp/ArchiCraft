//! Drawing selection handles (ELM-013, SEL-008, EDT-009): a square at the
//! anchor of every handle of a selected element
//! ([`crate::tools::handles`]), drawn by the plan views over the selection
//! outline, with the hovered one highlighted, and by the 3D views, which
//! show the node handles, over their image.
//!
//! A handle of an element that can be edited is a filled square in the
//! selection colour ([`HandleStyle::Active`]); one of a locked element, or
//! of an element on a locked layer ([`Project::lock_cause`](archicraft_model::Project::lock_cause)), is a hollow
//! square with a dashed outline at 40 % alpha ([`HandleStyle::Ghosted`]), so
//! that the two differ by shape and not only by colour (NFR-A11Y-003).
//! Handles are only drawn here; which parts have one and the hit test are in
//! [`crate::tools::handles`].

use egui::{Color32, Pos2, Rect, Shape, Stroke, Vec2};

/// The side of a handle's square in screen points, shared with the node
/// palette of the plan's edit mode (archicraft-yaln).
pub const HANDLE_SIZE: f32 = 7.0;

/// The alpha of a ghosted handle's outline, as a factor of the selection
/// colour.
const GHOST_ALPHA: f32 = 0.4;
/// The width of a ghosted handle's dashed outline in screen points.
const GHOST_WIDTH: f32 = 1.0;
/// The dashes and gaps of a ghosted handle's outline in screen points.
const GHOST_DASH: f32 = 2.0;
const GHOST_GAP: f32 = 1.5;
/// How far the hover highlight of a handle stands off its square, in screen
/// points.
const HOVER_MARGIN: f32 = 3.0;
/// The width of a handle's hover highlight in screen points.
const HOVER_WIDTH: f32 = 1.5;

/// How a handle is drawn (ELM-013).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleStyle {
    /// The element can be edited: a filled square.
    Active,
    /// The element or its layer is locked: a hollow, dashed square.
    Ghosted,
}

/// The shapes of a handle of `style` centred on the screen point `center`,
/// in the selection colour `color`.
pub fn handle_shapes(center: Pos2, style: HandleStyle, color: Color32) -> Vec<Shape> {
    let square = Rect::from_center_size(center, Vec2::splat(HANDLE_SIZE));
    match style {
        HandleStyle::Active => vec![Shape::rect_filled(square, 0.0, color)],
        HandleStyle::Ghosted => {
            let corners = [
                square.left_top(),
                square.right_top(),
                square.right_bottom(),
                square.left_bottom(),
                square.left_top(),
            ];
            Shape::dashed_line(
                &corners,
                Stroke::new(GHOST_WIDTH, color.gamma_multiply(GHOST_ALPHA)),
                GHOST_DASH,
                GHOST_GAP,
            )
        }
    }
}

/// The highlight of the hovered handle centred on `center` (EDT-008): a
/// square outline in the hover colour `color` around the handle, so that
/// the part a click would edit stands out from its neighbours.
pub fn hover_shapes(center: Pos2, color: Color32) -> Vec<Shape> {
    let square = Rect::from_center_size(center, Vec2::splat(HANDLE_SIZE + 2.0 * HOVER_MARGIN));
    vec![Shape::rect_stroke(
        square,
        0.0,
        Stroke::new(HOVER_WIDTH, color),
        egui::StrokeKind::Middle,
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NFR-A11Y-003: an active handle is a filled square of the handle size
    /// in the selection colour; a ghosted one is no fill, only dashes of
    /// the colour at 40 % alpha.
    #[test]
    fn active_handles_are_filled_and_ghosted_ones_dashed() {
        let color = Color32::from_rgb(38, 115, 242);
        let center = Pos2::new(100.0, 50.0);
        let active = handle_shapes(center, HandleStyle::Active, color);
        let [Shape::Rect(rect)] = active.as_slice() else {
            panic!("{active:?}");
        };
        assert_eq!(rect.fill, color);
        assert_eq!(rect.rect.size(), Vec2::splat(HANDLE_SIZE));
        assert_eq!(rect.rect.center(), center);

        let ghosted = handle_shapes(center, HandleStyle::Ghosted, color);
        assert!(ghosted.len() > 4, "dashes, not a closed outline: {ghosted:?}");
        let ghost = color.gamma_multiply(0.4);
        for shape in &ghosted {
            let Shape::LineSegment { stroke, .. } = shape else {
                panic!("{shape:?}");
            };
            assert_eq!(stroke.color, ghost);
        }
        assert!(ghost.a() < color.a());
    }

    /// EDT-008: the hovered handle is ringed by a square outline in the
    /// hover colour, larger than the handle and centred on it.
    #[test]
    fn the_hovered_handle_is_ringed() {
        let color = Color32::from_rgb(120, 170, 240);
        let center = Pos2::new(40.0, 30.0);
        let shapes = hover_shapes(center, color);
        let [Shape::Rect(rect)] = shapes.as_slice() else {
            panic!("{shapes:?}");
        };
        assert_eq!(rect.fill, Color32::TRANSPARENT);
        assert_eq!(rect.stroke.color, color);
        assert_eq!(rect.rect.center(), center);
        assert!(rect.rect.width() > HANDLE_SIZE);
    }
}
