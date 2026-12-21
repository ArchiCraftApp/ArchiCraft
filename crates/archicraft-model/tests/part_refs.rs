//! Part addressing (SEL-008): every kind registers its selectable parts as
//! its `Kind::Part` type, which `KindPart` wraps and `PartRef` reaches.

#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeMap;

use archicraft_model::glam::DVec2;
use archicraft_model::kinds::{Dummy, Kind, KindPart, KindTag, NoPart, SkinBand};
use archicraft_model::message::ALL_KEYS;
use archicraft_model::template::default_metric_project;
use archicraft_model::{
    Arg, Command, Element, ElementId, ElementKind, History, MODEL_TOLERANCE, Message, PartClass, PartRef, Project,
    ReferenceLine, SelItem, Selection, Space, WallPart, WallSide, samples,
};
use common::{ground, wall};

/// The test kind's parts, reached through the registry rather than by name.
type DummyPart = <Dummy as Kind>::Part;

/// The SEL-008 part category of a test-kind part. The match is exhaustive,
/// so a new variant has to be placed in a category, and [`dummy_parts`]
/// covers every category.
fn category(part: &DummyPart) -> &'static str {
    match part {
        DummyPart::Segment { .. } => "segment",
        DummyPart::Face(_) => "face",
        DummyPart::Edge(_) => "edge",
        DummyPart::Vertex(_) => "vertex",
        DummyPart::Frame { .. } => "frame",
        DummyPart::Panel { .. } => "panel",
        DummyPart::Step { .. } => "step",
        DummyPart::Skin { .. } => "skin",
    }
}

/// Every category of [`category`].
const CATEGORIES: [&str; 8] = ["segment", "face", "edge", "vertex", "frame", "panel", "step", "skin"];

/// One part per category SEL-008 names for compound elements (segments,
/// faces, edges, vertices, frames, panels, steps), plus two skins.
fn dummy_parts() -> Vec<DummyPart> {
    let parts = vec![
        DummyPart::Segment { index: 2, role: 1 },
        DummyPart::Face(7),
        DummyPart::Edge(11),
        DummyPart::Vertex(3),
        DummyPart::Frame { u: 1, v: 0 },
        DummyPart::Panel { u: 0, v: 2 },
        DummyPart::Step { flight: 1, index: 4 },
        DummyPart::Skin { index: 0 },
        DummyPart::Skin { index: 1 },
    ];
    let mut covered: Vec<&str> = parts.iter().map(category).collect();
    covered.dedup();
    assert_eq!(covered, CATEGORIES, "one part per category");
    parts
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

fn node(ring: u16, index: u32) -> PartRef {
    PartRef::Node { ring, index }
}

fn edge(ring: u16, index: u32) -> PartRef {
    PartRef::Edge { ring, index }
}

fn skin(index: u16) -> PartRef {
    PartRef::Kind(KindPart::from(WallPart::Skin { index }))
}

fn face(side: WallSide) -> PartRef {
    PartRef::Kind(KindPart::from(WallPart::Face { side }))
}

fn close(a: DVec2, b: DVec2) -> bool {
    a.distance(b) < MODEL_TOLERANCE
}

fn all_close(a: &[DVec2], b: &[DVec2]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&a, &b)| close(a, b))
}

/// A message's argument `name` as a number.
fn number(message: &Message, name: &str) -> Option<u64> {
    match message.arg(name)? {
        Arg::Count(n) => Some(*n),
        _ => None,
    }
}

/// The expected parts of an outline with rings of `lens` nodes, in the
/// documented order: ring by ring, its nodes and then its edges.
fn outline_parts(lens: &[u32]) -> Vec<PartRef> {
    let mut parts = Vec::new();
    for (ring, &len) in (0..).zip(lens) {
        parts.extend((0..len).map(|i| node(ring, i)));
        parts.extend((0..len).map(|i| edge(ring, i)));
    }
    parts
}

const OUTER: [DVec2; 4] = [
    DVec2::new(0.0, 0.0),
    DVec2::new(4.0, 0.0),
    DVec2::new(4.0, 3.0),
    DVec2::new(0.0, 3.0),
];

/// Clockwise, as validation orients holes.
const HOLE: [DVec2; 4] = [
    DVec2::new(1.0, 1.0),
    DVec2::new(1.0, 2.0),
    DVec2::new(2.0, 2.0),
    DVec2::new(2.0, 1.0),
];

/// A 4 × 3 m slab on the ground storey with one 1 × 1 m hole.
fn slab_with_hole(p: &Project) -> Element {
    p.new_slab(ground(p), OUTER.to_vec(), vec![HOLE.to_vec()], 0)
}

/// SEL-008: a slab with a 4-node outline and a 4-node hole has 8 nodes and
/// 8 edges, ring by ring, each ring's nodes before its edges; an edge's
/// outline is its segment, a node's is its point, and every part has a
/// label and an anchor.
#[test]
fn a_slab_reports_the_nodes_and_edges_of_every_ring() {
    let p = default_metric_project();
    let slab = slab_with_hole(&p).kind;
    let parts = slab.part_refs();
    assert_eq!(parts, outline_parts(&[4, 4]));
    assert_eq!(parts.iter().filter(|p| matches!(p, PartRef::Node { .. })).count(), 8);
    assert_eq!(parts.iter().filter(|p| matches!(p, PartRef::Edge { .. })).count(), 8);

    assert_eq!(slab.part_outline(&edge(1, 2)), Some(vec![HOLE[2], HOLE[3]]));
    assert_eq!(
        slab.part_outline(&edge(0, 3)),
        Some(vec![OUTER[3], OUTER[0]]),
        "the closing edge"
    );
    assert_eq!(slab.part_outline(&node(1, 1)), Some(vec![HOLE[1]]));
    assert_eq!(slab.part_anchor(&node(0, 2)), Some(OUTER[2]));
    assert_eq!(slab.part_anchor(&edge(1, 0)), Some((HOLE[0] + HOLE[1]) / 2.0));
    for part in &parts {
        assert!(slab.validate_part(part), "{part:?}");
        assert!(slab.part_label(part).is_some(), "{part:?}");
        assert!(slab.part_anchor(part).is_some(), "{part:?}");
        assert!(slab.part_outline(part).is_some_and(|o| !o.is_empty()), "{part:?}");
    }
}

/// SEL-008, NFR-L10N-001: part labels are messages with one-based numbers:
/// node 3 of the outline, edge 2 of hole 1, skin 1.
#[test]
fn part_labels_number_from_one() {
    let p = default_metric_project();
    let slab = slab_with_hole(&p).kind;
    let label = slab.part_label(&node(0, 2)).unwrap();
    assert_eq!((label.key(), number(&label, "index")), ("model-part-node", Some(3)));
    let label = slab.part_label(&edge(1, 1)).unwrap();
    assert_eq!(
        (label.key(), number(&label, "index"), number(&label, "hole")),
        ("model-part-hole-edge", Some(2), Some(1))
    );
    let label = slab.part_label(&node(1, 0)).unwrap();
    assert_eq!(
        (label.key(), number(&label, "index"), number(&label, "hole")),
        ("model-part-hole-node", Some(1), Some(1))
    );
    let label = slab.part_label(&edge(0, 3)).unwrap();
    assert_eq!((label.key(), number(&label, "index")), ("model-part-edge", Some(4)));
    let w = wall(&p, (0.0, 0.0), (4.0, 0.0)).kind;
    let label = w.part_label(&skin(0)).unwrap();
    assert_eq!((label.key(), number(&label, "index")), ("model-part-skin", Some(1)));
}

/// SEL-008, WAL-033: a wall's parts are its start and end, nodes 0 and 1
/// of ring 0, its reference line between them, edge 0 of ring 0, its
/// exterior and interior faces along the wall, and its one skin, whose
/// outline is the free-standing wall's footprint: exterior face from start
/// to end, then the interior face back.
#[test]
fn a_wall_reports_its_ends_and_its_skin() {
    let p = default_metric_project();
    let mut element = wall(&p, (1.0, 2.0), (5.0, 2.0));
    let w = element.as_wall_mut().unwrap();
    w.thickness = 0.3;
    w.reference_line = ReferenceLine::Center;
    let material = w.material;
    assert_eq!(
        w.skin_bands(),
        [SkinBand {
            offset: 0.0,
            thickness: 0.3,
            material
        }]
    );
    let kind = element.kind;
    let (exterior, interior) = (face(WallSide::Exterior), face(WallSide::Interior));
    assert_eq!(
        kind.part_refs(),
        [node(0, 0), node(0, 1), edge(0, 0), exterior, interior, skin(0)]
    );
    assert_eq!(kind.part_anchor(&node(0, 0)), Some(DVec2::new(1.0, 2.0)));
    assert_eq!(kind.part_anchor(&node(0, 1)), Some(DVec2::new(5.0, 2.0)));
    assert_eq!(kind.part_outline(&node(0, 1)), Some(vec![DVec2::new(5.0, 2.0)]));
    assert_eq!(
        kind.part_outline(&edge(0, 0)),
        Some(vec![DVec2::new(1.0, 2.0), DVec2::new(5.0, 2.0)])
    );
    assert_eq!(kind.part_anchor(&edge(0, 0)), Some(DVec2::new(3.0, 2.0)));
    // The faces run along the wall like the reference line, the exterior
    // one on its right.
    let exterior_line = kind.part_outline(&exterior).unwrap();
    assert!(
        all_close(&exterior_line, &[DVec2::new(1.0, 1.85), DVec2::new(5.0, 1.85)]),
        "{exterior_line:?}"
    );
    let interior_line = kind.part_outline(&interior).unwrap();
    assert!(
        all_close(&interior_line, &[DVec2::new(1.0, 2.15), DVec2::new(5.0, 2.15)]),
        "{interior_line:?}"
    );
    assert!(close(kind.part_anchor(&interior).unwrap(), DVec2::new(3.0, 2.15)));
    let labels: Vec<&str> = [edge(0, 0), exterior, interior]
        .iter()
        .map(|part| kind.part_label(part).unwrap().key())
        .collect();
    assert_eq!(
        labels,
        [
            "model-part-reference-line",
            "model-part-exterior-face",
            "model-part-interior-face"
        ]
    );
    // The exterior face is on the right of the reference line, here below it.
    let footprint = [
        DVec2::new(1.0, 1.85),
        DVec2::new(5.0, 1.85),
        DVec2::new(5.0, 2.15),
        DVec2::new(1.0, 2.15),
    ];
    let outline = kind.part_outline(&skin(0)).unwrap();
    assert!(all_close(&outline, &footprint), "{outline:?}");
    assert!(close(kind.part_anchor(&skin(0)).unwrap(), DVec2::new(3.0, 2.0)));
    for part in kind.part_refs() {
        assert!(kind.validate_part(&part), "{part:?}");
        assert!(kind.part_label(&part).is_some(), "{part:?}");
    }
}

/// SEL-008: parts out of range and parts of another kind are not parts of
/// the element, and have no label, anchor or outline.
#[test]
fn validate_part_rejects_out_of_range_and_foreign_parts() {
    let p = default_metric_project();
    let slab = slab_with_hole(&p).kind;
    let w = wall(&p, (0.0, 0.0), (4.0, 0.0)).kind;
    let dummy = ElementKind::from(Dummy {
        parts: true,
        ..Dummy::without_material(DVec2::ZERO, DVec2::ONE)
    });
    let dummy_skin = PartRef::Kind(KindPart::from(DummyPart::Skin { index: 0 }));
    let rejected: [(&ElementKind, Vec<PartRef>); 3] = [
        (
            &slab,
            vec![
                node(0, 4),
                edge(0, 4),
                node(1, 4),
                edge(1, 7),
                node(2, 0),
                edge(2, 0),
                skin(0),
                dummy_skin,
            ],
        ),
        (
            &w,
            vec![node(0, 2), node(1, 0), edge(0, 1), edge(1, 0), skin(1), dummy_skin],
        ),
        (&dummy, vec![node(0, 0), edge(0, 0), skin(0)]),
    ];
    for (kind, parts) in rejected {
        for part in parts {
            assert!(!kind.validate_part(&part), "{:?} {part:?}", kind.tag());
            assert_eq!(kind.part_label(&part), None, "{part:?}");
            assert_eq!(kind.part_anchor(&part), None, "{part:?}");
            assert_eq!(kind.part_outline(&part), None, "{part:?}");
        }
    }
    let plain = ElementKind::from(
        p.new_slab(ground(&p), OUTER.to_vec(), Vec::new(), 0)
            .as_slab()
            .unwrap()
            .clone(),
    );
    assert!(plain.validate_part(&node(0, 3)));
    assert!(!plain.validate_part(&node(1, 0)), "no hole");
}

/// SEL-008 (moved from archicraft-ysf8): the upper floor slab of
/// two_storey_shell lists the nodes and edges of its outline and of the
/// stair hole in the documented order, and node 0 of ring 1 is a corner of
/// the stair hole.
#[test]
fn the_upper_slab_of_two_storey_shell_reports_its_stair_hole() {
    let project = samples::two_storey_shell();
    let upper = project
        .storeys
        .iter()
        .max_by(|a, b| a.elevation.total_cmp(&b.elevation))
        .unwrap()
        .id;
    let slab = project
        .elements
        .values()
        .find(|e| e.storey == upper && e.as_slab().is_some())
        .unwrap();
    assert_eq!(slab.kind.part_refs(), outline_parts(&[4, 4]));
    let corner = slab.kind.part_anchor(&node(1, 0)).unwrap();
    let stair_hole = [
        DVec2::new(6.0, 1.0),
        DVec2::new(9.0, 1.0),
        DVec2::new(9.0, 2.2),
        DVec2::new(6.0, 2.2),
    ];
    assert!(stair_hole.iter().any(|&c| close(c, corner)), "{corner:?}");
}

/// SEL-008: a test element with parts reports one part per category SEL-008
/// names (segment, face, edge, vertex, frame, panel, step) plus two skins,
/// each with a label, an anchor and a sub-rectangle of its footprint as
/// outline, and each surviving a JSON round trip; without parts it reports
/// none.
#[test]
fn the_test_kind_reports_one_part_per_category() {
    let (origin, size) = (DVec2::new(2.0, 1.0), DVec2::new(3.0, 2.0));
    let plain = ElementKind::from(Dummy::without_material(origin, size));
    assert!(plain.part_refs().is_empty());
    assert_eq!(plain.part_ref_for_role("Part_1"), None);

    let dummy = ElementKind::from(Dummy {
        parts: true,
        ..Dummy::without_material(origin, size)
    });
    let parts = dummy.part_refs();
    let mut per_category: BTreeMap<&str, usize> = BTreeMap::new();
    for part in &parts {
        let PartRef::Kind(KindPart::Dummy(p)) = part else {
            panic!("{part:?} is not a part of the test kind");
        };
        *per_category.entry(category(p)).or_default() += 1;

        let json = serde_json::to_string(part).unwrap();
        assert_eq!(&serde_json::from_str::<PartRef>(&json).unwrap(), part, "{json}");
        assert!(dummy.validate_part(part), "{part:?}");
        let label = dummy.part_label(part).unwrap();
        assert!(ALL_KEYS.contains(&label.key()), "{label}");
        let outline = dummy.part_outline(part).unwrap();
        assert_eq!(outline.len(), 4, "{part:?}: a rectangle");
        for corner in &outline {
            let inside =
                corner.cmpge(origin - MODEL_TOLERANCE).all() && corner.cmple(origin + size + MODEL_TOLERANCE).all();
            assert!(inside, "{part:?}: {corner:?} lies in the footprint");
        }
        assert!(dummy.part_anchor(part).is_some(), "{part:?}");
    }
    let expected: BTreeMap<&str, usize> = CATEGORIES
        .iter()
        .map(|&c| (c, if c == "skin" { 2 } else { 1 }))
        .collect();
    assert_eq!(per_category, expected);
    let mut outlines: Vec<_> = parts.iter().map(|p| format!("{:?}", dummy.part_outline(p))).collect();
    outlines.dedup();
    assert_eq!(outlines.len(), parts.len(), "each part has its own rectangle");
}

/// SEL-008, IFX-016: the test kind's compound part roles map to its
/// selectable parts, so a hit on a part body selects that part.
#[test]
fn the_test_kind_maps_part_roles_to_parts() {
    let dummy = ElementKind::from(Dummy {
        parts: true,
        ..Dummy::without_material(DVec2::ZERO, DVec2::ONE)
    });
    let roles = KindTag::Dummy.descriptor().part_roles;
    assert_eq!(
        dummy.parts().iter().map(|p| p.role.as_str()).collect::<Vec<_>>(),
        roles,
        "the descriptor lists the roles parts() declares"
    );
    let part_1 = dummy.part_ref_for_role("Part_1").unwrap();
    assert!(dummy.part_refs().contains(&part_1));
    let part_2 = dummy.part_ref_for_role("Part_2").unwrap();
    assert!(dummy.part_refs().contains(&part_2));
    assert_ne!(part_1, part_2);
    assert_eq!(dummy.part_ref_for_role("Part_3"), None);
    for &kind in KindTag::ALL {
        if kind != KindTag::Dummy {
            assert!(kind.descriptor().part_roles.is_empty(), "{kind:?}");
        }
    }
}

/// SEL-008: retain_valid drops the items of deleted elements and the parts
/// an edit removed, keeps the rest in order, and leaves the edit mode of a
/// deleted element.
#[test]
fn retain_valid_drops_deleted_elements_and_stale_parts() {
    let mut p = default_metric_project();
    let mut h = History::default();
    let mut slab = slab_with_hole(&p);
    let w = wall(&p, (0.0, 5.0), (4.0, 5.0));
    let other = wall(&p, (0.0, 6.0), (4.0, 6.0));
    let (s, wid, oid) = (slab.id, w.id, other.id);
    h.execute(&mut p, Command::AddElements(vec![slab.clone(), w, other]))
        .unwrap();

    let mut selection = Selection::new();
    let items = [
        SelItem::part(s, node(0, 3)),
        SelItem::element(wid),
        SelItem::part(s, node(1, 3)),
        SelItem::part(oid, skin(0)),
        SelItem::part(s, edge(1, 2)),
        SelItem::part(s, node(0, 1)),
        SelItem::part(wid, node(0, 1)),
    ];
    for item in items {
        assert!(selection.insert(item));
    }
    selection.retain_valid(&p);
    assert_eq!(selection.items().copied().collect::<Vec<_>>(), items, "all valid");

    // Remove the hole's last node (a triangle remains) and delete a wall.
    let hole = slab.as_slab_mut().unwrap().outline.ring_mut(1).unwrap();
    hole.vertices.pop();
    h.execute(&mut p, Command::UpdateElements(vec![slab])).unwrap();
    h.execute(&mut p, Command::DeleteElements(vec![wid])).unwrap();
    selection.retain_valid(&p);
    assert_eq!(
        selection.items().copied().collect::<Vec<_>>(),
        [
            SelItem::part(s, node(0, 3)),
            SelItem::part(oid, skin(0)),
            SelItem::part(s, edge(1, 2)),
            SelItem::part(s, node(0, 1)),
        ]
    );

    selection.enter_edit(oid);
    selection.insert(SelItem::part(oid, node(0, 0)));
    h.execute(&mut p, Command::DeleteElements(vec![oid])).unwrap();
    selection.retain_valid(&p);
    assert!(selection.is_empty());
    assert_eq!(selection.edit_mode(), None, "the edited element is gone");
}

/// EDT-008, EDT-009: the handle class of a part comes from its kind
/// (`Kind::part_class`), so the app draws and hit-tests handles without
/// naming a kind's parts: every node and edge of a slab's outline and holes
/// is a node or an edge, a whole ring has no handle; a wall's ends are wall
/// ends, its faces wall faces and its reference line its body, while its
/// skins have no handle; the test kind's own parts have none, and a part an
/// element does not have has no class.
#[test]
fn the_handle_class_of_a_part_comes_from_its_kind() {
    let p = default_metric_project();
    let slab = slab_with_hole(&p).kind;
    for part in slab.part_refs() {
        let expected = match part {
            PartRef::Node { .. } => PartClass::Node,
            PartRef::Edge { .. } => PartClass::Edge,
            _ => panic!("{part:?}"),
        };
        assert_eq!(slab.part_class(&part), Some(expected), "{part:?}");
    }
    assert_eq!(slab.part_class(&node(1, 3)), Some(PartClass::Node), "a hole's node");
    assert_eq!(slab.part_class(&edge(1, 2)), Some(PartClass::Edge), "a hole's edge");
    assert_eq!(slab.part_class(&PartRef::Ring { ring: 1 }), None);
    assert_eq!(slab.part_class(&node(2, 0)), None, "no second hole");
    assert_eq!(slab.part_class(&face(WallSide::Exterior)), None, "a wall's part");

    let w = wall(&p, (0.0, 0.0), (4.0, 0.0)).kind;
    let classes: Vec<Option<PartClass>> = w.part_refs().iter().map(|part| w.part_class(part)).collect();
    assert_eq!(
        classes,
        [
            Some(PartClass::WallEnd),
            Some(PartClass::WallEnd),
            Some(PartClass::WallBody),
            Some(PartClass::WallFace),
            Some(PartClass::WallFace),
            None,
        ]
    );
    assert_eq!(w.part_class(&node(0, 2)), None);

    let dummy = ElementKind::from(Dummy {
        parts: true,
        ..Dummy::without_material(DVec2::ZERO, DVec2::ONE)
    });
    assert!(!dummy.part_refs().is_empty());
    assert!(dummy.part_refs().iter().all(|part| dummy.part_class(part).is_none()));
}

/// EDT-009: a part's handle precedence follows INP-009's node-before-edge
/// rule: node, wall end, edge, wall face, wall body.
#[test]
fn part_classes_are_ordered_by_hit_precedence() {
    let mut classes = vec![
        PartClass::WallBody,
        PartClass::Edge,
        PartClass::WallFace,
        PartClass::WallEnd,
        PartClass::Node,
    ];
    classes.sort();
    assert_eq!(
        classes,
        [
            PartClass::Node,
            PartClass::WallEnd,
            PartClass::Edge,
            PartClass::WallFace,
            PartClass::WallBody
        ]
    );
    assert!(PartClass::Node.is_node() && PartClass::WallEnd.is_node());
    assert!(!PartClass::Edge.is_node() && !PartClass::WallFace.is_node() && !PartClass::WallBody.is_node());
}
