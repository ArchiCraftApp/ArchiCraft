//! Part addressing (SEL-008): every kind registers its selectable parts as
//! its `Kind::Part` type, which `KindPart` wraps and `PartRef` reaches.

#![allow(clippy::unwrap_used)]

use archicraft_model::kinds::{Dummy, Kind, KindPart, KindTag, NoPart};
use archicraft_model::{ElementId, PartRef, SelItem, Selection, Space, WallPart};

/// The test kind's parts, reached through the registry rather than by name.
type DummyPart = <Dummy as Kind>::Part;

/// One part per category SEL-008 names for compound elements (segments,
/// faces, edges, vertices, frames, panels, steps), plus two skins.
fn dummy_parts() -> Vec<DummyPart> {
    vec![
        DummyPart::Segment { index: 2, role: 1 },
        DummyPart::Face(7),
        DummyPart::Edge(11),
        DummyPart::Vertex(3),
        DummyPart::Frame { u: 1, v: 0 },
        DummyPart::Panel { u: 0, v: 2 },
        DummyPart::Step { flight: 1, index: 4 },
        DummyPart::Skin { index: 0 },
        DummyPart::Skin { index: 1 },
    ]
}

/// SEL-008: every part category of the test kind, wrapped in
/// `PartRef::Kind`, survives a JSON round trip on its own and in a
/// selection (journal and clipboard), and its `KindPart` knows its kind.
#[test]
fn every_part_category_round_trips_through_json() {
    let element = ElementId::new();
    let mut selection = Selection::new();
    selection.enter_edit(element);
    for part in dummy_parts() {
        let part = PartRef::Kind(part.into());
        let json = serde_json::to_string(&part).unwrap();
        assert_eq!(serde_json::from_str::<PartRef>(&json).unwrap(), part, "{json}");
        assert!(selection.insert(SelItem::part(element, part)));
    }
    let json = serde_json::to_string(&selection).unwrap();
    assert_eq!(serde_json::from_str::<Selection>(&json).unwrap(), selection);
    assert_eq!(selection.len(), dummy_parts().len());
}

/// SEL-008: a `KindPart` names the kind that registered it.
#[test]
fn kind_parts_know_their_kind() {
    assert_eq!(KindPart::from(WallPart::Skin { index: 0 }).kind(), KindTag::Wall);
    assert_eq!(KindPart::from(DummyPart::Face(0)).kind(), KindTag::Dummy);
    let wall_skin = PartRef::from(KindPart::from(WallPart::Skin { index: 1 }));
    assert_eq!(wall_skin, PartRef::Kind(KindPart::Wall(WallPart::Skin { index: 1 })));
}

/// SEL-008: a kind without kind-specific parts registers `NoPart`, which
/// has no values; its elements' parts are outline nodes and edges only.
#[test]
fn kinds_without_parts_register_no_part() {
    fn no_part<K: Kind<Part = NoPart>>() {}
    no_part::<Space>();
    assert!(serde_json::from_str::<NoPart>("\"Anything\"").is_err());
}
