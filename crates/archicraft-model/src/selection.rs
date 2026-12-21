//! The selection and its part addressing (SEL-008).
//!
//! A selection item is an element or one selectable part of it. Parts are
//! addressed by [`PartRef`]: the outline nodes and edges that every
//! polygon-based kind shares, or a kind-specific [`KindPart`] that each kind
//! registers through its [`Kind::Part`](crate::kinds::Kind::Part) type, so
//! that a new compound kind adds its parts in its own module without
//! touching this one.
//!
//! [`Selection`] keeps its items in insertion order and has an edit mode
//! ([`EditMode`]): while one element is edited, only parts of that element
//! can be selected, and leaving edit mode selects the element again.
//!
//! The addresses refer to the parametric definition of an element (outline
//! node order, skin order from the exterior face), never to its
//! tessellation: no part carries mesh or triangle indices. A command that
//! renumbers the definition, such as a mirror reversing an outline's rings,
//! is followed by [`Selection::retain_valid`], which drops the parts that no
//! longer fit.

use indexmap::IndexSet;
use serde::{Deserialize, Serialize};

use crate::ids::ElementId;
use crate::kinds::KindPart;
use crate::outline::{NodeIndex, RingIndex};
use crate::project::Project;

/// A selectable part of an element (SEL-008).
///
/// Addresses the element's parametric definition, never its tessellation:
/// no variant carries a mesh, vertex-buffer or triangle index, so a part
/// keeps its meaning when the element's body is rebuilt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PartRef {
    /// Node `index` of outline ring `ring`: ring 0 is the exterior ring and
    /// 1, 2, … are the holes. A wall's start and end are nodes 0 and 1 of
    /// ring 0, so that node edits treat wall ends and outline vertices alike.
    Node { ring: RingIndex, index: NodeIndex },
    /// Edge `index` of outline ring `ring`, from node `index` to node
    /// `index + 1` (the last edge closes the ring). A wall's reference line
    /// is edge 0 of ring 0, from its start to its end.
    Edge { ring: RingIndex, index: NodeIndex },
    /// The whole outline ring `ring`, for operations on all of its edges at
    /// once, such as offsetting every edge of a hole (EDT-010, SLB-003).
    /// Kinds accept it as a part ([`Kind::validate_part`]) without listing
    /// it among the parts picked in a view ([`Kind::part_refs`]), whose
    /// nodes and edges cover the ring.
    ///
    /// [`Kind::validate_part`]: crate::kinds::Kind::validate_part
    /// [`Kind::part_refs`]: crate::kinds::Kind::part_refs
    Ring { ring: RingIndex },
    /// A part only one kind has, registered by that kind.
    Kind(KindPart),
}

impl From<KindPart> for PartRef {
    fn from(part: KindPart) -> Self {
        PartRef::Kind(part)
    }
}

/// How a part is handled in a view (EDT-008, EDT-009): the class of its
/// handle, which decides the commands of its edit palette and the order in
/// which overlapping handles are hit. A UI classification over the
/// [`PartRef`] addressing, given by each kind
/// ([`Kind::part_class`](crate::kinds::Kind::part_class)), so that views
/// handle parts without naming a kind's own part type.
///
/// The variants are ordered by hit precedence, following the node-before-edge
/// rule of INP-009: a node before a wall end before an edge before a wall
/// face before a wall's body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PartClass {
    /// A node of an outline ring, the outline's or a hole's.
    Node,
    /// An end of a wall's reference line, moved like an outline node.
    WallEnd,
    /// An edge of an outline ring, the outline's or a hole's.
    Edge,
    /// A face of a wall, which sets its thickness.
    WallFace,
    /// A wall's reference line, which offsets the whole wall.
    WallBody,
}

impl PartClass {
    /// Whether the part is a point, a node or a wall end, whose handle
    /// stands where the part is (ELM-013).
    pub fn is_node(self) -> bool {
        matches!(self, PartClass::Node | PartClass::WallEnd)
    }
}

/// One item of a selection: a whole element (`part` is `None`) or one part
/// of it (SEL-008).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SelItem {
    pub element: ElementId,
    pub part: Option<PartRef>,
}

impl SelItem {
    /// The whole element.
    pub fn element(element: ElementId) -> Self {
        Self { element, part: None }
    }

    /// One part of the element.
    pub fn part(element: ElementId, part: impl Into<PartRef>) -> Self {
        Self {
            element,
            part: Some(part.into()),
        }
    }
}

impl From<ElementId> for SelItem {
    /// The whole element.
    fn from(element: ElementId) -> Self {
        SelItem::element(element)
    }
}

/// A part a command edits: one part of one element (EDT-008), such as the
/// node a reshape moves. [`Selection::part_targets`] lists the selected
/// ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PartTarget {
    pub element: ElementId,
    pub part: PartRef,
}

/// The edit mode of a compound element (SEL-008): while it is active, the
/// parts of `element` are selectable instead of whole elements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EditMode {
    pub element: ElementId,
}

/// The selected elements and parts, in the order they were selected, and
/// the edit mode (SEL-008).
///
/// Two selections are equal when they hold the same items in the same
/// order and the same edit mode. Outside edit mode any item is accepted; in
/// edit mode only parts of the edited element are.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(from = "SelectionData")]
pub struct Selection {
    items: IndexSet<SelItem>,
    edit: Option<EditMode>,
}

/// The serialised form of a [`Selection`]; deserialising goes through
/// [`Selection::from`], which drops the items the edit mode does not accept.
#[derive(Deserialize)]
struct SelectionData {
    items: IndexSet<SelItem>,
    edit: Option<EditMode>,
}

impl From<SelectionData> for Selection {
    fn from(data: SelectionData) -> Self {
        let mut selection = Selection {
            items: data.items,
            edit: data.edit,
        };
        selection.items.retain(|item| accepts(selection.edit, item));
        selection
    }
}

/// Whether a selection in edit mode `edit` takes `item`.
fn accepts(edit: Option<EditMode>, item: &SelItem) -> bool {
    match edit {
        None => true,
        Some(edit) => item.element == edit.element && item.part.is_some(),
    }
}

impl PartialEq for Selection {
    /// Order-sensitive, unlike the equality of the underlying set.
    fn eq(&self, other: &Self) -> bool {
        self.edit == other.edit && self.items.iter().eq(other.items.iter())
    }
}

impl Eq for Selection {}

impl std::hash::Hash for Selection {
    /// Consistent with the order-sensitive equality.
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.edit.hash(state);
        state.write_usize(self.items.len());
        for item in &self.items {
            item.hash(state);
        }
    }
}

impl Selection {
    /// An empty selection outside edit mode.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the current edit mode takes `item`: always outside edit
    /// mode, only parts of the edited element in it.
    pub fn accepts(&self, item: &SelItem) -> bool {
        accepts(self.edit, item)
    }

    /// Adds `item` at the end. Returns `false`, changing nothing, if it is
    /// already selected or the edit mode rejects it.
    pub fn insert(&mut self, item: impl Into<SelItem>) -> bool {
        let item = item.into();
        self.accepts(&item) && self.items.insert(item)
    }

    /// Removes `item`, keeping the order of the others. Returns whether it
    /// was selected.
    pub fn remove(&mut self, item: &SelItem) -> bool {
        self.items.shift_remove(item)
    }

    /// Removes `item` if it is selected, adds it otherwise (SEL-002's
    /// Shift-click). Returns whether it is selected afterwards; an item the
    /// edit mode rejects stays unselected.
    pub fn toggle(&mut self, item: impl Into<SelItem>) -> bool {
        let item = item.into();
        if self.remove(&item) { false } else { self.insert(item) }
    }

    /// Replaces the selection by `item`. Returns `false`, changing nothing,
    /// if the edit mode rejects it.
    pub fn select_only(&mut self, item: impl Into<SelItem>) -> bool {
        let item = item.into();
        if !self.accepts(&item) {
            return false;
        }
        self.items.clear();
        self.items.insert(item)
    }

    /// Keeps the items of the elements `keep` accepts, in order, and drops
    /// the others with all their parts (SEL-007: the workspace drops what a
    /// hidden layer hides). The edit mode stays.
    pub fn retain_elements(&mut self, mut keep: impl FnMut(ElementId) -> bool) {
        self.items.retain(|item| keep(item.element));
    }

    /// Deselects everything; the edit mode stays.
    pub fn clear(&mut self) {
        self.items.clear();
    }

    pub fn contains(&self, item: &SelItem) -> bool {
        self.items.contains(item)
    }

    /// Whether the element or any part of it is selected.
    pub fn contains_element(&self, element: ElementId) -> bool {
        self.items.iter().any(|item| item.element == element)
    }

    /// The items in selection order.
    pub fn items(&self) -> impl ExactSizeIterator<Item = &SelItem> + '_ {
        self.items.iter()
    }

    /// The elements with a selected item, each once, in the order of their
    /// first item.
    pub fn elements(&self) -> Vec<ElementId> {
        let mut elements = IndexSet::new();
        elements.extend(self.items.iter().map(|item| item.element));
        elements.into_iter().collect()
    }

    /// The selected parts of `element`, in selection order.
    pub fn parts_of(&self, element: ElementId) -> impl Iterator<Item = &PartRef> + '_ {
        self.items
            .iter()
            .filter(move |item| item.element == element)
            .filter_map(|item| item.part.as_ref())
    }

    /// The selected parts as command targets (EDT-008): element by element
    /// in the order of [`Selection::elements`], each element's parts in
    /// selection order ([`Selection::parts_of`]). Whole elements are no
    /// targets.
    pub fn part_targets(&self) -> Vec<PartTarget> {
        self.elements()
            .into_iter()
            .flat_map(|element| self.parts_of(element).map(move |&part| PartTarget { element, part }))
            .collect()
    }

    /// The number of items.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The edit mode, `None` outside it.
    pub fn edit_mode(&self) -> Option<EditMode> {
        self.edit
    }

    /// Enters the edit mode of `element` (SEL-008), leaving any other one.
    /// The selected parts of `element` stay selected; every other item,
    /// the whole element included, is deselected.
    pub fn enter_edit(&mut self, element: ElementId) {
        let edit = Some(EditMode { element });
        self.edit = edit;
        self.items.retain(|item| accepts(edit, item));
    }

    /// Drops the items whose element is no longer in `project` and the parts
    /// the element no longer has ([`Kind::validate_part`]), keeping the rest
    /// in order (SEL-008). Runs after every change to the project, since an
    /// edit can remove or renumber parts. The edit mode of an element that
    /// is gone ends.
    ///
    /// [`Kind::validate_part`]: crate::kinds::Kind::validate_part
    pub fn retain_valid(&mut self, project: &Project) {
        self.items.retain(|item| {
            project.element(item.element).is_some_and(|element| match &item.part {
                None => true,
                Some(part) => element.kind.validate_part(part),
            })
        });
        if let Some(EditMode { element }) = self.edit
            && project.element(element).is_none()
        {
            self.edit = None;
        }
    }

    /// Leaves the edit mode: the edited element alone is selected again, as
    /// a whole. Returns the element, or `None`, changing nothing, outside
    /// edit mode.
    pub fn leave_edit(&mut self) -> Option<ElementId> {
        let EditMode { element } = self.edit.take()?;
        self.items.clear();
        self.items.insert(SelItem::element(element));
        Some(element)
    }
}

impl<T: Into<SelItem>> FromIterator<T> for Selection {
    /// A selection outside edit mode of the items in iteration order, each
    /// once.
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut selection = Selection::new();
        selection.extend(iter);
        selection
    }
}

impl<T: Into<SelItem>> Extend<T> for Selection {
    /// Inserts each item in iteration order, as [`Selection::insert`] does.
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for item in iter {
            self.insert(item);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(ring: RingIndex, index: NodeIndex) -> PartRef {
        PartRef::Node { ring, index }
    }

    fn edge(ring: RingIndex, index: NodeIndex) -> PartRef {
        PartRef::Edge { ring, index }
    }

    fn items(selection: &Selection) -> Vec<SelItem> {
        selection.items().copied().collect()
    }

    /// SEL-008: insert adds once at the end and reports a repeat.
    #[test]
    fn insert_adds_each_item_once() {
        let (a, b) = (ElementId::new(), ElementId::new());
        let mut selection = Selection::new();
        assert!(selection.is_empty());
        assert!(selection.insert(SelItem::element(a)));
        assert!(selection.insert(SelItem::part(b, node(0, 2))));
        assert!(!selection.insert(SelItem::element(a)));
        assert_eq!(selection.len(), 2);
        assert!(selection.contains(&SelItem::element(a)));
        assert!(!selection.contains(&SelItem::element(b)));
    }

    /// SEL-008: remove drops one item and keeps the order of the rest.
    #[test]
    fn remove_keeps_the_order_of_the_rest() {
        let (a, b, c) = (ElementId::new(), ElementId::new(), ElementId::new());
        let mut selection = Selection::new();
        for id in [a, b, c] {
            selection.insert(SelItem::element(id));
        }
        assert!(selection.remove(&SelItem::element(b)));
        assert!(!selection.remove(&SelItem::element(b)));
        assert_eq!(items(&selection), [SelItem::element(a), SelItem::element(c)]);
    }

    /// SEL-002, SEL-008: toggle adds an absent item and removes a present
    /// one, reporting whether it is selected afterwards.
    #[test]
    fn toggle_flips_one_item() {
        let a = ElementId::new();
        let mut selection = Selection::new();
        assert!(selection.toggle(SelItem::part(a, edge(1, 0))));
        assert!(selection.contains(&SelItem::part(a, edge(1, 0))));
        assert!(!selection.toggle(SelItem::part(a, edge(1, 0))));
        assert!(selection.is_empty());
    }

    /// SEL-008: select_only replaces everything by one item; clear empties
    /// the selection.
    #[test]
    fn select_only_replaces_the_selection() {
        let (a, b) = (ElementId::new(), ElementId::new());
        let mut selection = Selection::new();
        selection.insert(SelItem::element(a));
        selection.insert(SelItem::part(a, node(0, 1)));
        assert!(selection.select_only(SelItem::element(b)));
        assert_eq!(items(&selection), [SelItem::element(b)]);
        selection.clear();
        assert!(selection.is_empty());
    }

    /// SEL-008: an element counts as selected when it or any part of it is.
    #[test]
    fn contains_element_counts_parts() {
        let (a, b) = (ElementId::new(), ElementId::new());
        let mut selection = Selection::new();
        selection.insert(SelItem::part(a, node(0, 3)));
        assert!(selection.contains_element(a));
        assert!(!selection.contains_element(b));
        selection.insert(SelItem::element(b));
        assert!(selection.contains_element(b));
    }

    /// SEL-008: items, elements and parts come in insertion order.
    #[test]
    fn iteration_follows_insertion_order() {
        let (a, b) = (ElementId::new(), ElementId::new());
        let mut selection = Selection::new();
        let inserted = [
            SelItem::part(b, edge(0, 4)),
            SelItem::element(a),
            SelItem::part(b, node(1, 0)),
            SelItem::part(b, node(0, 2)),
        ];
        for item in inserted {
            selection.insert(item);
        }
        assert_eq!(items(&selection), inserted);
        assert_eq!(selection.elements(), [b, a]);
        assert_eq!(
            selection.parts_of(b).copied().collect::<Vec<_>>(),
            [edge(0, 4), node(1, 0), node(0, 2)]
        );
        assert_eq!(selection.parts_of(a).count(), 0);
    }

    /// SEL-008: in edit mode only parts of the edited element are accepted;
    /// a whole element or a part of another element is rejected.
    #[test]
    fn edit_mode_accepts_only_parts_of_its_element() {
        let (a, b) = (ElementId::new(), ElementId::new());
        let mut selection = Selection::new();
        selection.insert(SelItem::element(a));
        selection.insert(SelItem::element(b));
        selection.enter_edit(a);
        assert_eq!(selection.edit_mode(), Some(EditMode { element: a }));
        assert!(selection.is_empty(), "entering edit mode deselects whole elements");

        assert!(!selection.insert(SelItem::element(a)));
        assert!(!selection.insert(SelItem::part(b, node(0, 0))));
        assert!(!selection.toggle(SelItem::part(b, node(0, 0))));
        assert!(!selection.select_only(SelItem::element(b)));
        assert!(selection.is_empty());

        assert!(selection.insert(SelItem::part(a, node(0, 0))));
        assert!(!selection.select_only(SelItem::part(b, edge(0, 1))));
        assert_eq!(items(&selection), [SelItem::part(a, node(0, 0))]);
        assert!(selection.select_only(SelItem::part(a, edge(0, 1))));
        assert_eq!(items(&selection), [SelItem::part(a, edge(0, 1))]);
    }

    /// SEL-008: entering edit mode keeps the parts of the edited element
    /// already selected, and switching to another element drops them.
    #[test]
    fn enter_edit_keeps_the_parts_of_its_element() {
        let (a, b) = (ElementId::new(), ElementId::new());
        let mut selection = Selection::new();
        selection.insert(SelItem::part(b, node(0, 1)));
        selection.insert(SelItem::part(a, node(0, 0)));
        selection.insert(SelItem::part(a, edge(0, 2)));
        selection.enter_edit(a);
        assert_eq!(
            items(&selection),
            [SelItem::part(a, node(0, 0)), SelItem::part(a, edge(0, 2))]
        );
        selection.enter_edit(b);
        assert!(selection.is_empty());
    }

    /// SEL-008: leaving edit mode selects exactly the edited element.
    #[test]
    fn leave_edit_selects_the_element() {
        let a = ElementId::new();
        let mut selection = Selection::new();
        assert_eq!(selection.leave_edit(), None);
        selection.enter_edit(a);
        selection.insert(SelItem::part(a, node(0, 0)));
        selection.insert(SelItem::part(a, edge(1, 3)));
        assert_eq!(selection.leave_edit(), Some(a));
        assert_eq!(selection.edit_mode(), None);
        assert_eq!(items(&selection), [SelItem::element(a)]);

        selection.enter_edit(a);
        assert_eq!(selection.leave_edit(), Some(a));
        assert_eq!(items(&selection), [SelItem::element(a)], "also with no part selected");
    }

    /// SEL-008: equality and hashing see the order and the edit mode.
    #[test]
    fn equality_is_order_sensitive() {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let hash = |s: &Selection| {
            let mut hasher = DefaultHasher::new();
            s.hash(&mut hasher);
            hasher.finish()
        };
        let (a, b) = (ElementId::new(), ElementId::new());
        let mut ab = Selection::new();
        ab.insert(SelItem::element(a));
        ab.insert(SelItem::element(b));
        let mut ba = Selection::new();
        ba.insert(SelItem::element(b));
        ba.insert(SelItem::element(a));
        assert_ne!(ab, ba);
        assert_eq!(ab, ab.clone());
        assert_eq!(hash(&ab), hash(&ab.clone()));

        let mut edited = Selection::new();
        edited.enter_edit(a);
        assert_ne!(edited, Selection::new());
    }

    /// SEL-008: a selection survives a JSON round trip with its order and
    /// edit mode, ready for the journal and the clipboard.
    #[test]
    fn serde_round_trip() {
        let (a, b) = (ElementId::new(), ElementId::new());
        let mut selection = Selection::new();
        selection.insert(SelItem::part(b, edge(2, 7)));
        selection.insert(SelItem::element(a));
        let json = serde_json::to_string(&selection).unwrap();
        assert_eq!(serde_json::from_str::<Selection>(&json).unwrap(), selection);

        selection.enter_edit(b);
        selection.insert(SelItem::part(b, node(0, 1)));
        let json = serde_json::to_string(&selection).unwrap();
        assert_eq!(serde_json::from_str::<Selection>(&json).unwrap(), selection);

        for part in [node(1, 2), edge(0, 9)] {
            let json = serde_json::to_string(&part).unwrap();
            assert_eq!(serde_json::from_str::<PartRef>(&json).unwrap(), part);
        }
    }

    /// SEL-008: a stored selection whose items the edit mode would reject
    /// loads without them.
    #[test]
    fn deserialising_applies_the_edit_mode() {
        let (a, b) = (ElementId::new(), ElementId::new());
        let mut free = Selection::new();
        free.insert(SelItem::element(a));
        free.insert(SelItem::part(a, node(0, 0)));
        free.insert(SelItem::part(b, node(0, 0)));
        let mut json: serde_json::Value = serde_json::to_value(&free).unwrap();
        json["edit"] = serde_json::to_value(EditMode { element: a }).unwrap();
        let loaded: Selection = serde_json::from_value(json).unwrap();
        assert_eq!(items(&loaded), [SelItem::part(a, node(0, 0))]);
        assert_eq!(loaded.edit_mode(), Some(EditMode { element: a }));
    }

    /// SEL-008: an element id stands for the whole element, so selections
    /// of whole elements collect, extend and insert from ids.
    #[test]
    fn element_ids_are_whole_element_items() {
        let (a, b, c) = (ElementId::new(), ElementId::new(), ElementId::new());
        let mut selection: Selection = [b, a, b].into_iter().collect();
        assert_eq!(items(&selection), [SelItem::element(b), SelItem::element(a)]);
        selection.extend([c, a]);
        assert_eq!(selection.elements(), [b, a, c]);
        assert!(!selection.insert(a));
        assert!(!selection.toggle(c));
        assert!(selection.select_only(c));
        assert_eq!(items(&selection), [SelItem::element(c)]);
    }

    /// SEL-007, SEL-008: retain_elements drops every item of a rejected
    /// element, parts included, and keeps the order and edit mode.
    #[test]
    fn retain_elements_drops_rejected_elements_with_their_parts() {
        let (a, b, c) = (ElementId::new(), ElementId::new(), ElementId::new());
        let mut selection = Selection::new();
        selection.insert(SelItem::element(a));
        selection.insert(SelItem::part(b, node(0, 1)));
        selection.insert(SelItem::element(b));
        selection.insert(SelItem::element(c));
        selection.retain_elements(|id| id != b);
        assert_eq!(items(&selection), [SelItem::element(a), SelItem::element(c)]);

        selection.enter_edit(a);
        selection.insert(SelItem::part(a, edge(0, 0)));
        selection.retain_elements(|_| false);
        assert!(selection.is_empty());
        assert_eq!(selection.edit_mode(), Some(EditMode { element: a }));
    }
}
