//! Selection handles (ELM-013, SEL-008): a square at every node anchor of a
//! selected element, drawn by the plan views over the selection outline and
//! by the 3D views over their image.
//!
//! A handle of an element that can be edited is a filled square in the
//! selection colour ([`HandleStyle::Active`]); one of a locked element, or
//! of an element on a locked layer ([`Project::lock_cause`]), is a hollow
//! square with a dashed outline at 40 % alpha ([`HandleStyle::Ghosted`]), so
//! that the two differ by shape and not only by colour (NFR-A11Y-003).
//! Handles are only drawn here; dragging them (EDT-009) reuses
//! [`HandleStyle`] and [`HANDLE_SIZE`].

use archicraft_model::glam::DVec2;
use archicraft_model::{ElementId, PartRef, Project};
use egui::{Color32, Pos2, Rect, Shape, Stroke, Vec2};

/// The side of a handle's square in screen points, shared with the node
/// palette of the plan's edit mode (archicraft-yaln).
pub const HANDLE_SIZE: f32 = 7.0;

/// Above this many handles a selection shows only its outlines, so that a
/// large selection does not stall the frame.
pub const MAX_HANDLES: usize = 2_000;

/// The alpha of a ghosted handle's outline, as a factor of the selection
/// colour.
const GHOST_ALPHA: f32 = 0.4;
/// The width of a ghosted handle's dashed outline in screen points.
const GHOST_WIDTH: f32 = 1.0;
/// The dashes and gaps of a ghosted handle's outline in screen points.
const GHOST_DASH: f32 = 2.0;
const GHOST_GAP: f32 = 1.5;

/// How a handle is drawn (ELM-013).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleStyle {
    /// The element can be edited: a filled square.
    Active,
    /// The element or its layer is locked: a hollow, dashed square.
    Ghosted,
}

/// One handle of a selected element: the node part it stands for and its
/// plan position (SEL-008).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Handle {
    pub element: ElementId,
    pub part: PartRef,
    /// The part's anchor in plan coordinates, in metres.
    pub at: DVec2,
    pub style: HandleStyle,
}

/// The handles of the elements `ids`, which are the selected ones the view
/// shows, in their order: one at the anchor of every node part
/// ([`ElementKind::part_refs`](archicraft_model::ElementKind::part_refs)),
/// so a wall's ends and a slab's outline and hole vertices; ghosted for a
/// locked element (ELM-013). Empty when the selection would have more than
/// [`MAX_HANDLES`] handles: then only its outlines are drawn.
pub fn selection_handles(project: &Project, ids: impl IntoIterator<Item = ElementId>) -> Vec<Handle> {
    let mut handles = Vec::new();
    for element in ids.into_iter().filter_map(|id| project.element(id)) {
        let style = if project.lock_cause(element).is_some() {
            HandleStyle::Ghosted
        } else {
            HandleStyle::Active
        };
        for part in element.kind.part_refs() {
            if !matches!(part, PartRef::Node { .. }) {
                continue;
            }
            let Some(at) = element.kind.part_anchor(&part) else {
                continue;
            };
            if handles.len() == MAX_HANDLES {
                return Vec::new();
            }
            handles.push(Handle {
                element: element.id,
                part,
                at,
                style,
            });
        }
    }
    handles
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

#[cfg(test)]
mod tests {
    use archicraft_model::template::default_metric_project;
    use archicraft_model::{Command, Element, History};

    use super::*;

    /// A project with `elements` added.
    fn with(mut project: Project, elements: Vec<Element>) -> Project {
        History::default()
            .execute(&mut project, Command::AddElements(elements))
            .unwrap_or_else(|e| panic!("{e:?}"));
        project
    }

    fn square(x0: f64, y0: f64, side: f64) -> Vec<DVec2> {
        vec![
            DVec2::new(x0, y0),
            DVec2::new(x0 + side, y0),
            DVec2::new(x0 + side, y0 + side),
            DVec2::new(x0, y0 + side),
        ]
    }

    /// ELM-013, SEL-008: a slab's handles are its outline's vertices, then
    /// its hole's, all active while it is not locked; a wall that is not
    /// selected has none.
    #[test]
    fn a_slabs_handles_are_its_outline_and_hole_vertices() {
        let project = default_metric_project();
        let storey = project.storeys.ground();
        let slab = project.new_slab(storey, square(0.0, 0.0, 6.0), vec![square(2.0, 2.0, 1.0)], 0);
        let wall = project.new_wall(storey, DVec2::new(0.0, 8.0), DVec2::new(4.0, 8.0), 0);
        let slab_id = slab.id;
        let project = with(project, vec![slab, wall]);

        let handles = selection_handles(&project, [slab_id]);
        let points: Vec<DVec2> = handles.iter().map(|h| h.at).collect();
        let mut expected = square(0.0, 0.0, 6.0);
        expected.extend(square(2.0, 2.0, 1.0));
        assert_eq!(points.len(), expected.len(), "{points:?}");
        for p in &expected {
            assert!(points.iter().any(|q| q.distance(*p) < 1e-9), "{p} in {points:?}");
        }
        assert!(handles.iter().all(|h| h.element == slab_id));
        assert!(handles.iter().all(|h| h.style == HandleStyle::Active));
        assert!(handles.iter().all(|h| matches!(h.part, PartRef::Node { .. })));
        assert_eq!(
            handles
                .iter()
                .filter(|h| matches!(h.part, PartRef::Node { ring: 1, .. }))
                .count(),
            4,
            "the hole's vertices are nodes of ring 1"
        );
    }

    /// ELM-013: a deselected element has no handles, a locked one has
    /// ghosted handles, and so has one on a locked layer.
    #[test]
    fn only_selected_elements_have_handles_ghosted_when_locked() {
        let project = default_metric_project();
        let storey = project.storeys.ground();
        let a = project.new_wall(storey, DVec2::ZERO, DVec2::new(4.0, 0.0), 0);
        let mut b = project.new_wall(storey, DVec2::new(0.0, 3.0), DVec2::new(4.0, 3.0), 1);
        b.locked = true;
        let (a_id, b_id, layer) = (a.id, b.id, a.layer);
        let mut project = with(project, vec![a, b]);

        assert!(selection_handles(&project, []).is_empty(), "nothing selected");
        let handles = selection_handles(&project, [a_id]);
        assert_eq!(
            handles.iter().map(|h| (h.at, h.style)).collect::<Vec<_>>(),
            [
                (DVec2::ZERO, HandleStyle::Active),
                (DVec2::new(4.0, 0.0), HandleStyle::Active)
            ]
        );
        let handles = selection_handles(&project, [b_id]);
        assert_eq!(handles.len(), 2);
        assert!(
            handles
                .iter()
                .all(|h| h.style == HandleStyle::Ghosted && h.element == b_id)
        );

        let at = project
            .layers
            .iter()
            .position(|l| l.id == layer)
            .unwrap_or_else(|| panic!("layer"));
        project.layers[at].locked = true;
        let handles = selection_handles(&project, [a_id]);
        assert!(
            handles.iter().all(|h| h.style == HandleStyle::Ghosted),
            "on a locked layer"
        );
    }

    /// A selection of more than 2,000 handles shows only its outlines: no
    /// handle is laid out at all, so a large selection does not stall the
    /// frame; 2,000 handles are still drawn.
    #[test]
    fn above_the_cap_only_outlines_are_drawn() {
        let project = default_metric_project();
        let storey = project.storeys.ground();
        let walls: Vec<Element> = (0..=MAX_HANDLES / 2)
            .map(|i| {
                let y = i as f64;
                project.new_wall(storey, DVec2::new(0.0, y), DVec2::new(1.0, y), i as u32)
            })
            .collect();
        let ids: Vec<ElementId> = walls.iter().map(|w| w.id).collect();
        let project = with(project, walls);

        let (last, at_cap) = ids.split_last().unwrap_or_else(|| panic!("walls"));
        assert_eq!(selection_handles(&project, at_cap.iter().copied()).len(), MAX_HANDLES);
        assert!(selection_handles(&project, ids.iter().copied()).is_empty());
        assert_eq!(selection_handles(&project, [*last]).len(), 2);
    }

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
}
