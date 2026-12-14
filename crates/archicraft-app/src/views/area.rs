//! Area selection in plan views (SEL-003): the shape the Select tool draws,
//! a preference beside the containment mode, and the input of one area
//! selection while it is drawn.

use archicraft_geometry::plan::{Containment, SelectionShape};
use archicraft_model::glam::DVec2;
use serde::{Deserialize, Serialize};

/// The shape area selections draw in plan views (SEL-003), an option of the
/// Select tool kept in the preferences; the rectangle is the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AreaShape {
    /// A rectangle along the axes, dragged from corner to corner.
    #[default]
    Rectangle,
    /// A rectangle at any angle: its base edge dragged, then its width
    /// clicked.
    RotatedRectangle,
    /// A polygon clicked corner by corner, closed with Enter or a
    /// double-click. It starts with a click on empty space, so that clicks
    /// on elements still select them, or with a drag of its first edge from
    /// anywhere, as inside a building, where clicks hit the slab.
    Polygon,
}

impl AreaShape {
    /// The shapes in the order of the Select tool's control.
    pub const ALL: [AreaShape; 3] = [AreaShape::Rectangle, AreaShape::RotatedRectangle, AreaShape::Polygon];
}

/// The containment modes in the order of the Select tool's control.
pub const CONTAINMENTS: [Containment; 3] = [
    Containment::FullyInside,
    Containment::PartiallyInside,
    Containment::ByDirection,
];

/// An area selection being drawn in a plan view (SEL-003), in plan
/// coordinates.
#[derive(Clone, Debug, PartialEq)]
pub enum AreaInput {
    /// A rectangle dragged from `start`.
    Rect { start: DVec2 },
    /// The base edge of a rotated rectangle dragged from `start`.
    Base { start: DVec2 },
    /// A rotated rectangle on the base edge from `a` to `b`, waiting for the
    /// click that sets its width.
    Width { a: DVec2, b: DVec2 },
    /// The corners of a polygon clicked so far.
    Polygon { corners: Vec<DVec2> },
}

/// What an event makes of an area input.
#[derive(Clone, Debug, PartialEq)]
pub enum AreaStep {
    /// The input goes on.
    Open(AreaInput),
    /// The input is complete: select by `shape`, whose first drag edge ran
    /// from left to right on screen with `left_to_right`.
    Select { shape: SelectionShape, left_to_right: bool },
    /// The input ends without a selection.
    Cancelled,
}

impl AreaInput {
    /// The input a primary drag from `start` begins with the shape `shape`:
    /// a rectangle, a rotated rectangle's base edge, or a polygon's first
    /// edge, whose end the release adds.
    pub fn drag(shape: AreaShape, start: DVec2) -> Self {
        match shape {
            AreaShape::Rectangle => Self::Rect { start },
            AreaShape::RotatedRectangle => Self::Base { start },
            AreaShape::Polygon => Self::Polygon { corners: vec![start] },
        }
    }

    /// The shape the input draws.
    pub fn kind(&self) -> AreaShape {
        match self {
            Self::Rect { .. } => AreaShape::Rectangle,
            Self::Base { .. } | Self::Width { .. } => AreaShape::RotatedRectangle,
            Self::Polygon { .. } => AreaShape::Polygon,
        }
    }

    /// Whether a drag draws the input, which ends with the drag: a rectangle
    /// or a base edge. The others wait for clicks and keys.
    pub fn dragging(&self) -> bool {
        matches!(self, Self::Rect { .. } | Self::Base { .. })
    }

    /// Whether the first drag edge runs from left to right, with the moving
    /// point at `pointer`: the drag of a rectangle or of a base edge, the
    /// base edge, or the polygon's first edge, to the pointer while it has
    /// one corner. Plan views do not turn, so the plan's x is the screen's.
    pub fn left_to_right(&self, pointer: DVec2) -> bool {
        let (first, second) = match self {
            Self::Rect { start } | Self::Base { start } => (*start, pointer),
            Self::Width { a, b } => (*a, *b),
            Self::Polygon { corners } => (corners[0], corners.get(1).copied().unwrap_or(pointer)),
        };
        second.x >= first.x
    }

    /// The shape the input covers with the moving point at `pointer`, as a
    /// release, a click or Enter there would select it; `None` while it
    /// covers no area yet: a base edge, a polygon with fewer than three
    /// corners, the pointer included.
    pub fn shape(&self, pointer: DVec2) -> Option<SelectionShape> {
        match self {
            Self::Rect { start } => Some(SelectionShape::Rect(*start, pointer)),
            Self::Base { .. } => None,
            Self::Width { a, b } => Some(SelectionShape::rotated_rect(*a, *b, pointer)),
            Self::Polygon { corners } => {
                let corners: Vec<DVec2> = corners.iter().copied().chain([pointer]).collect();
                (corners.len() >= 3).then_some(SelectionShape::Polygon(corners))
            }
        }
    }

    /// The outline to draw with the moving point at `pointer`, and whether
    /// it is closed: the shape's corners, or the base edge or the polygon's
    /// first corner with the pointer.
    pub fn outline(&self, pointer: DVec2) -> (Vec<DVec2>, bool) {
        match (self.shape(pointer), self) {
            (Some(shape), _) => (shape.corners(), true),
            (None, Self::Base { start }) => (vec![*start, pointer], false),
            (None, Self::Polygon { corners }) => (corners.iter().copied().chain([pointer]).collect(), false),
            (None, _) => (Vec::new(), false),
        }
    }

    /// The drag that draws the input, or a drag while it waits for clicks,
    /// ended at `end`: a rectangle selects; a base edge waits for its width,
    /// unless it is no longer than `min_length`; a rotated rectangle takes
    /// its width and a polygon its next corner there, as from a click.
    pub fn released(self, end: DVec2, min_length: f64) -> AreaStep {
        match self {
            Self::Rect { .. } => self.select(end),
            Self::Base { start } if start.distance(end) > min_length => {
                AreaStep::Open(Self::Width { a: start, b: end })
            }
            Self::Base { .. } => AreaStep::Cancelled,
            Self::Width { .. } | Self::Polygon { .. } => self.clicked(end),
        }
    }

    /// A click at `p`: sets a rotated rectangle's width and selects; adds a
    /// corner to a polygon. A drag that draws the input takes no clicks.
    pub fn clicked(self, p: DVec2) -> AreaStep {
        match self {
            Self::Width { .. } => self.select(p),
            Self::Polygon { mut corners } => {
                corners.push(p);
                AreaStep::Open(Self::Polygon { corners })
            }
            Self::Rect { .. } | Self::Base { .. } => AreaStep::Open(self),
        }
    }

    /// Enter or a double-click: closes a polygon of three corners or more and
    /// selects by it; anything else goes on.
    pub fn close(self) -> AreaStep {
        match self {
            Self::Polygon { ref corners } if corners.len() >= 3 => AreaStep::Select {
                left_to_right: self.left_to_right(corners[0]),
                shape: SelectionShape::Polygon(corners.clone()),
            },
            _ => AreaStep::Open(self),
        }
    }

    /// Selects by the shape the input covers with the moving point at `p`.
    fn select(self, p: DVec2) -> AreaStep {
        match self.shape(p) {
            Some(shape) => AreaStep::Select {
                left_to_right: self.left_to_right(p),
                shape,
            },
            None => AreaStep::Cancelled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    /// SEL-003: a rectangle selects when its drag ends, by the direction of
    /// that drag.
    #[test]
    fn a_rectangle_selects_on_release_by_the_drag_direction() {
        let rect = AreaInput::drag(AreaShape::Rectangle, p(4.0, 1.0));
        assert!(rect.dragging());
        assert_eq!(
            rect.clone().released(p(1.0, 3.0), 0.1),
            AreaStep::Select {
                shape: SelectionShape::Rect(p(4.0, 1.0), p(1.0, 3.0)),
                left_to_right: false
            }
        );
        assert!(rect.left_to_right(p(5.0, 0.0)));
    }

    /// SEL-003: a rotated rectangle's base edge is dragged, then a click
    /// sets its width and selects, by the base edge's direction; a base edge
    /// no longer than the minimum cancels.
    #[test]
    fn a_rotated_rectangle_takes_its_base_edge_by_a_drag_and_its_width_by_a_click() {
        let base = AreaInput::drag(AreaShape::RotatedRectangle, p(3.0, 0.0));
        assert_eq!(base.outline(p(0.0, 0.0)), (vec![p(3.0, 0.0), p(0.0, 0.0)], false));
        assert_eq!(base.clone().released(p(3.05, 0.0), 0.1), AreaStep::Cancelled);
        let AreaStep::Open(width) = base.released(p(0.0, 0.0), 0.1) else {
            panic!("the width follows")
        };
        assert!(!width.dragging());
        assert_eq!(width.kind(), AreaShape::RotatedRectangle);
        assert_eq!(
            width.clone().close(),
            AreaStep::Open(width.clone()),
            "Enter waits for the width"
        );
        assert_eq!(
            width.clicked(p(1.0, 2.0)),
            AreaStep::Select {
                shape: SelectionShape::rotated_rect(p(3.0, 0.0), p(0.0, 0.0), p(1.0, 2.0)),
                left_to_right: false
            }
        );
    }

    /// SEL-003: a polygon takes a corner per click, its first edge giving the
    /// direction, and closes with three corners or more; a drag starts it
    /// with its first corner.
    #[test]
    fn a_polygon_takes_corners_by_clicks_and_closes_with_three_or_more() {
        let polygon = AreaInput::drag(AreaShape::Polygon, p(0.0, 0.0));
        assert_eq!(
            polygon,
            AreaInput::Polygon {
                corners: vec![p(0.0, 0.0)]
            }
        );
        assert!(!polygon.dragging(), "it goes on after the drag");
        assert!(polygon.left_to_right(p(1.0, 1.0)));
        assert!(!polygon.left_to_right(p(-1.0, 1.0)));
        assert_eq!(polygon.shape(p(1.0, 1.0)), None);
        let AreaStep::Open(polygon) = polygon.clicked(p(2.0, 0.0)) else {
            unreachable!()
        };
        assert!(polygon.left_to_right(p(-5.0, 0.0)), "the first edge decides");
        assert_eq!(
            polygon.clone().close(),
            AreaStep::Open(polygon.clone()),
            "two corners stay open"
        );
        assert_eq!(
            polygon.outline(p(1.0, 2.0)),
            (vec![p(0.0, 0.0), p(2.0, 0.0), p(1.0, 2.0)], true)
        );
        // A drag while it is open ends at its next corner.
        let AreaStep::Open(polygon) = polygon.released(p(1.0, 2.0), 0.1) else {
            unreachable!()
        };
        assert_eq!(
            polygon.close(),
            AreaStep::Select {
                shape: SelectionShape::Polygon(vec![p(0.0, 0.0), p(2.0, 0.0), p(1.0, 2.0)]),
                left_to_right: true
            }
        );
    }
}
