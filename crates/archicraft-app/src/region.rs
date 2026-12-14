//! The persistent selection region (SEL-005, SEL-004): its shape in plan,
//! the storey it was drawn on and the storeys it covers, which elements lie
//! in it, and how it moves. The Selection region tool draws it
//! (`crate::views::plan`); select all and Delete act on what lies in it.

use std::collections::HashSet;

use archicraft_geometry::{SelectionArea, SelectionShape};
use archicraft_model::glam::DVec2;
use archicraft_model::{ElementId, StoreyId};
use serde::{Deserialize, Serialize};

use crate::document::Document;
use crate::views::plan::plan_contents_in;

/// The storeys a selection region covers (SEL-005), the Selection region
/// tool's option 'Storeys', kept in the preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RegionStoreys {
    /// Only the storey the region was drawn on.
    #[default]
    Current,
    /// Every storey of the project.
    All,
}

impl RegionStoreys {
    /// The options in the order of the tool's control.
    pub const ALL: [RegionStoreys; 2] = [RegionStoreys::Current, RegionStoreys::All];
}

/// A selection region (SEL-005): a shape in plan coordinates, drawn on the
/// plan of `storey`, covering that storey or all of them. It is workspace
/// state: neither saved nor an undo step.
#[derive(Clone, Debug, PartialEq)]
pub struct SelectionRegion {
    pub shape: SelectionShape,
    /// The storey whose plan the region was drawn on.
    pub storey: StoreyId,
    pub storeys: RegionStoreys,
}

impl SelectionRegion {
    /// The existing storeys the region covers, bottom up.
    pub fn covered_storeys(&self, doc: &Document) -> Vec<StoreyId> {
        let storeys = doc.project.storeys.iter().map(|s| s.id);
        match self.storeys {
            RegionStoreys::Current => storeys.filter(|s| *s == self.storey).collect(),
            RegionStoreys::All => storeys.collect(),
        }
    }

    /// The elements in the region (SEL-004, SEL-005): on the plans of its
    /// storeys, those partially inside its shape
    /// ([`archicraft_geometry::Containment::PartiallyInside`]), each once.
    /// What the plans do not draw, such as elements on hidden layers, is
    /// not in it; view filters are the caller's to apply (SEL-007).
    pub fn members(&self, doc: &mut Document) -> Vec<ElementId> {
        let area = SelectionArea::new(&self.shape, false);
        let mut seen = HashSet::new();
        let mut members = Vec::new();
        for storey in self.covered_storeys(doc) {
            for id in plan_contents_in(doc, storey, Some(&area)) {
                if seen.insert(id) {
                    members.push(id);
                }
            }
        }
        members
    }

    /// Whether the plan of `storey` shows the region: its own storey, or
    /// any with [`RegionStoreys::All`].
    pub fn shows_on(&self, storey: StoreyId) -> bool {
        self.storeys == RegionStoreys::All || self.storey == storey
    }

    /// Moves the region by `by` in plan (SEL-005); the model stays.
    pub fn translate(&mut self, by: DVec2) {
        match &mut self.shape {
            SelectionShape::Rect(p, q) => (*p, *q) = (*p + by, *q + by),
            SelectionShape::RotatedRect(corners) => corners.iter_mut().for_each(|c| *c += by),
            SelectionShape::Polygon(corners) => corners.iter_mut().for_each(|c| *c += by),
        }
    }

    /// Whether `p` lies within `tolerance` of the region's outline, where an
    /// Alt-drag takes the region to move it (SEL-005).
    pub fn outline_hit(&self, p: DVec2, tolerance: f64) -> bool {
        let corners = self.shape.corners();
        let mut edges = corners.iter().zip(corners.iter().cycle().skip(1));
        edges.any(|(a, b)| {
            let ab = *b - *a;
            let t = if ab.length_squared() > 0.0 {
                ((p - *a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0)
            } else {
                0.0
            };
            p.distance(*a + ab * t) <= tolerance
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    /// SEL-005: a region moves by a vector whatever its shape, and its
    /// outline, not its inside, is hit within the tolerance.
    #[test]
    fn a_region_moves_and_is_hit_on_its_outline() {
        let storey = StoreyId::new();
        for shape in [
            SelectionShape::Rect(p(0.0, 0.0), p(4.0, 2.0)),
            SelectionShape::rotated_rect(p(0.0, 0.0), p(4.0, 0.0), p(1.0, 2.0)),
            SelectionShape::Polygon(vec![p(0.0, 0.0), p(4.0, 0.0), p(4.0, 2.0), p(0.0, 2.0)]),
        ] {
            let mut region = SelectionRegion {
                shape: shape.clone(),
                storey,
                storeys: RegionStoreys::Current,
            };
            assert!(region.outline_hit(p(2.0, 0.05), 0.1), "{shape:?}");
            assert!(!region.outline_hit(p(2.0, 1.0), 0.1), "{shape:?}");
            region.translate(p(1.0, -1.0));
            let moved: Vec<DVec2> = shape.corners().iter().map(|c| *c + p(1.0, -1.0)).collect();
            assert_eq!(region.shape.corners(), moved);
            assert!(region.outline_hit(p(3.0, -1.0), 0.1));
        }
    }

    /// SEL-005: a region shows on its own storey, and on every storey when
    /// it covers all.
    #[test]
    fn a_region_shows_on_its_storeys() {
        let (own, other) = (StoreyId::new(), StoreyId::new());
        let mut region = SelectionRegion {
            shape: SelectionShape::Rect(p(0.0, 0.0), p(1.0, 1.0)),
            storey: own,
            storeys: RegionStoreys::Current,
        };
        assert!(region.shows_on(own) && !region.shows_on(other));
        region.storeys = RegionStoreys::All;
        assert!(region.shows_on(other));
    }
}
