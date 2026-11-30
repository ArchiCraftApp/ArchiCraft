//! View filters: what a view shows and lets the user select (SEL-007).
//!
//! A layer hides an element in every view ([`Project::is_visible`]); a view
//! filter hides it in one view only, such as a 3D view restricted to some
//! kinds or storeys (VIEW-040, VIEW-041, VIEW-044) or a plan's display range.
//! The filters themselves come with those views; the workspace keeps one per
//! pane and asks it, through [`Workspace::is_selectable`], before picking,
//! area selection, Select all and hover take an element.
//!
//! [`Workspace::is_selectable`]: crate::workspace::Workspace::is_selectable

use std::fmt::Debug;

use archicraft_model::{Element, Project};

/// Decides which elements a view shows and lets the user select (SEL-007).
pub trait ViewFilter: Debug + Send + Sync {
    /// Whether the view shows `element` of `project`. An element the view
    /// shows cut, such as one a region filter cuts (VIEW-044), is accepted:
    /// it stays selectable.
    fn accepts(&self, element: &Element, project: &Project) -> bool;

    /// A number that changes whenever [`ViewFilter::accepts`] may answer
    /// differently for the same project revision, so that per-frame caches
    /// of a view invalidate cheaply.
    fn generation(&self) -> u64;
}

/// The filter of a view without restrictions: it accepts every element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AcceptAll;

impl ViewFilter for AcceptAll {
    fn accepts(&self, _: &Element, _: &Project) -> bool {
        true
    }

    fn generation(&self) -> u64 {
        0
    }
}
