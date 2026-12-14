//! The persistent selection region (SEL-005) as far as Select all needs it
//! (SEL-004): its shape in plan, the storey it was drawn on and the storeys
//! it covers, and which elements lie in it. Drawing, moving and removing it
//! come with the selection region tool.

use std::collections::HashSet;

use archicraft_geometry::{SelectionArea, SelectionShape};
use archicraft_model::{ElementId, StoreyId};

use crate::document::Document;
use crate::views::plan::plan_contents_in;

/// The storeys a selection region covers (SEL-005).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionStoreys {
    /// Only the storey the region was drawn on.
    Current,
    /// Every storey of the project.
    All,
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
    pub fn storeys(&self, doc: &Document) -> Vec<StoreyId> {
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
        for storey in self.storeys(doc) {
            for id in plan_contents_in(doc, storey, Some(&area)) {
                if seen.insert(id) {
                    members.push(id);
                }
            }
        }
        members
    }
}
