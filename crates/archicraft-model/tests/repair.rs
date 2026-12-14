//! The repair pipeline of outlines (EDT-018, EDT-019): vertices within the
//! model tolerance merge, edges shorter than the project's threshold and
//! sliver spikes sharper than its angle are removed and reported, and what
//! cannot be repaired is rejected with a message.

#![allow(clippy::unwrap_used)]

use archicraft_model::glam::DVec2;
use archicraft_model::outline::{EdgeData, Outline, Ring, Vertex};
use archicraft_model::project::RepairThresholds;
use archicraft_model::validate::{Repair, RepairKind, repair_outline};
use archicraft_model::{Arg, MODEL_TOLERANCE, Message};
use serde::{Deserialize, Serialize};

fn p(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

fn outline(rings: &[&[DVec2]]) -> Outline {
    Outline::from_point_rings(rings.iter().map(|r| r.to_vec()))
}

fn square(size: f64, at: DVec2) -> Vec<DVec2> {
    vec![at, at + p(size, 0.0), at + p(size, size), at + p(0.0, size)]
}

fn repaired(rings: &[&[DVec2]]) -> (Outline, Vec<Repair>) {
    repair_outline(&outline(rings), &RepairThresholds::default()).unwrap_or_else(|e| panic!("{e}"))
}

fn rejected(rings: &[&[DVec2]]) -> Message {
    repair_outline(&outline(rings), &RepairThresholds::default()).unwrap_err()
}

fn points(outline: &Outline, ring: usize) -> Vec<DVec2> {
    outline.rings[ring].points().collect()
}

/// The D.1 defaults: edges shorter than 0.1 mm, slivers below 0.1°.
#[test]
fn the_default_thresholds_are_those_of_appendix_d1() {
    let t = RepairThresholds::default();
    assert_eq!(t.min_edge_length, 0.000_1);
    assert_eq!(t.min_corner_angle_deg, 0.1);
}

/// EDT-018: a vertex repeated right after itself is merged into it, and the
/// repair is reported once, naming the ring.
#[test]
fn duplicate_consecutive_vertices_are_merged() {
    let mut ring = square(4.0, DVec2::ZERO);
    ring.insert(2, ring[1]);
    let (out, repairs) = repaired(&[&ring]);
    assert_eq!(points(&out, 0), square(4.0, DVec2::ZERO));
    assert_eq!(repairs.len(), 1, "{repairs:?}");
    assert_eq!(repairs[0].kind, RepairKind::MergedVertices(1));
    assert_eq!(repairs[0].ring, 0);
    assert_eq!(repairs[0].element, None);
    assert_eq!(repairs[0].removed, vec![2]);
    assert_eq!(repairs[0].message.key(), "model-repair-merged-vertices");
}

/// EDT-019, NFR-ACC-003: a vertex 5 µm from its neighbour lies within the
/// model tolerance and is merged into it: one repair.
#[test]
fn a_vertex_within_the_model_tolerance_is_merged() {
    let mut ring = square(4.0, DVec2::ZERO);
    ring.insert(2, ring[1] + p(0.0, 0.000_005));
    let (out, repairs) = repaired(&[&ring]);
    assert_eq!(points(&out, 0), square(4.0, DVec2::ZERO));
    assert_eq!(repairs.len(), 1, "{repairs:?}");
    assert_eq!(repairs[0].kind, RepairKind::MergedVertices(1));
}

/// EDT-019: an edge of 0.05 mm is shorter than the 0.1 mm threshold, so it
/// collapses onto its first vertex and is reported.
#[test]
fn a_short_edge_is_removed_and_reported() {
    let mut ring = square(4.0, DVec2::ZERO);
    ring.insert(2, ring[1] + p(0.0, 0.000_05));
    let (out, repairs) = repaired(&[&ring]);
    assert_eq!(points(&out, 0), square(4.0, DVec2::ZERO));
    assert_eq!(repairs.len(), 1, "{repairs:?}");
    assert_eq!(repairs[0].kind, RepairKind::ShortEdges(1));
    assert_eq!(repairs[0].removed, vec![2]);
    assert_eq!(repairs[0].message.key(), "model-repair-short-edges");
    assert_eq!(repairs[0].message.arg("min"), Some(&Arg::Length(0.000_1)));
}

/// EDT-019: the threshold is a project setting; with 0.01 mm the 0.05 mm
/// edge is kept and nothing is repaired.
#[test]
fn a_lower_threshold_keeps_the_short_edge() {
    let mut ring = square(4.0, DVec2::ZERO);
    ring.insert(2, ring[1] + p(0.0, 0.000_05));
    let thresholds = RepairThresholds {
        min_edge_length: MODEL_TOLERANCE,
        ..RepairThresholds::default()
    };
    let (out, repairs) = repair_outline(&outline(&[&ring]), &thresholds).unwrap();
    assert_eq!(points(&out, 0), ring);
    assert!(repairs.is_empty(), "{repairs:?}");
}

/// A square with a spike from (2, 4) up to (2, 9) and back down at 0.05°
/// beside it.
fn spiked_square() -> Vec<DVec2> {
    let tip = p(2.0, 9.0);
    let back = tip + (p(2.0, 4.0) - tip).rotate(DVec2::from_angle(0.05_f64.to_radians()));
    vec![
        p(0.0, 0.0),
        p(4.0, 0.0),
        p(4.0, 4.0),
        back,
        tip,
        p(2.0, 4.0),
        p(0.0, 4.0),
    ]
}

/// EDT-019: a sliver spike of 0.05° is removed while the ring stays valid,
/// and reported with the threshold angle.
#[test]
fn a_sliver_spike_is_removed_and_reported() {
    let ring = spiked_square();
    let (out, repairs) = repaired(&[&ring]);
    let kept = points(&out, 0);
    assert!(!kept.contains(&p(2.0, 9.0)), "{kept:?}");
    assert!(kept.len() < ring.len());
    let slivers: Vec<&Repair> = repairs
        .iter()
        .filter(|r| matches!(r.kind, RepairKind::Slivers(_)))
        .collect();
    assert_eq!(slivers.len(), 1, "{repairs:?}");
    assert_eq!(slivers[0].kind, RepairKind::Slivers(1));
    assert_eq!(slivers[0].removed, vec![4]);
    assert_eq!(slivers[0].message.key(), "model-repair-slivers");
    assert_eq!(slivers[0].message.arg("min"), Some(&Arg::Angle(0.1_f64.to_radians())));
    // The repaired outline is valid as it is: repairing it again changes nothing.
    let (again, none) = repair_outline(&out, &RepairThresholds::default()).unwrap();
    assert_eq!(again, out);
    assert!(none.is_empty(), "{none:?}");
}

/// EDT-018: a sliver that cannot be removed, because the ring would
/// collapse without it, is still rejected with the sliver message.
#[test]
fn a_sliver_triangle_is_rejected() {
    let tip = p(10.0, 0.0);
    let back = tip + (p(0.0, 0.0) - tip).rotate(DVec2::from_angle(0.05_f64.to_radians()));
    let error = rejected(&[&[p(0.0, 0.0), tip, back]]);
    assert_eq!(error.key(), "model-error-polygon-sliver");
}

/// EDT-018: a bow tie is never repaired; it is rejected with a message
/// that says where the outline crosses itself.
#[test]
fn a_bow_tie_is_rejected_near_its_crossing() {
    let bow_tie = [p(0.0, 0.0), p(4.0, 3.0), p(4.0, 0.0), p(0.0, 4.0)];
    let error = rejected(&[&bow_tie]);
    // y = 0.75 x meets y = 4 - x at x = 4 / 1.75.
    let crossing = p(4.0 / 1.75, 3.0 / 1.75);
    assert_eq!(error.key(), "model-error-polygon-self-intersection-near");
    let (Some(Arg::Length(x)), Some(Arg::Length(y))) = (error.arg("x"), error.arg("y")) else {
        panic!("{error:?}");
    };
    assert!(p(*x, *y).distance(crossing) < 1e-9, "{error:?}");
}

/// EDT-018: a hole that crosses itself is rejected with its number and the
/// place.
#[test]
fn a_self_intersecting_hole_is_named() {
    let bow_tie = [p(1.0, 1.0), p(3.0, 2.5), p(3.0, 1.0), p(1.0, 3.0)];
    // y = 1 + 0.75 (x - 1) meets y = 4 - x at x = 3.75 / 1.75.
    let crossing = p(3.75 / 1.75, 4.0 - 3.75 / 1.75);
    let error = rejected(&[&square(10.0, DVec2::ZERO), &square(1.0, p(5.0, 5.0)), &bow_tie]);
    assert_eq!(error.key(), "model-error-hole-self-intersection");
    assert_eq!(error.arg("number"), Some(&Arg::Count(2)));
    let (Some(Arg::Length(x)), Some(Arg::Length(y))) = (error.arg("x"), error.arg("y")) else {
        panic!("{error:?}");
    };
    assert!(p(*x, *y).distance(crossing) < 1e-9, "{error:?}");
}

/// EDT-018: fewer than three distinct points, zero area and holes outside,
/// touching or overlapping keep the messages of `validate_slab_polygon`.
#[test]
fn other_violations_keep_their_messages() {
    let key = |rings: &[&[DVec2]]| rejected(rings).key();
    assert_eq!(
        key(&[&[p(0.0, 0.0), p(1.0, 0.0), p(1.0, 0.0)]]),
        "model-error-polygon-points"
    );
    assert_eq!(
        key(&[&[p(0.0, 0.0), p(1.0, 0.0), p(2.0, 0.0)]]),
        "model-error-polygon-area"
    );
    let outer = square(4.0, DVec2::ZERO);
    assert_eq!(key(&[&outer, &square(1.0, p(5.0, 5.0))]), "model-error-hole-outside");
    assert_eq!(key(&[&outer, &square(1.0, DVec2::ZERO)]), "model-error-hole-outside");
    assert_eq!(
        key(&[&outer, &square(2.0, p(1.0, 1.0)), &square(0.5, p(1.5, 1.5))]),
        "model-error-holes-overlap"
    );
    let flat_hole = rejected(&[&outer, &[p(1.0, 1.0), p(2.0, 1.0), p(3.0, 1.0)]]);
    assert_eq!(
        flat_hole,
        Message::new("model-error-hole").nested("reason", Message::new("model-error-polygon-area"))
    );
}

/// The outer ring comes out counter-clockwise and the holes clockwise, as
/// `validate_slab_polygon` returns them (SLB-003).
#[test]
fn rings_are_oriented() {
    let mut outer = square(4.0, DVec2::ZERO);
    outer.reverse();
    let hole = square(1.0, p(1.0, 1.0));
    let (out, repairs) = repaired(&[&outer, &hole]);
    assert!(out.rings[0].signed_area() > 0.0);
    assert!(out.rings[1].signed_area() < 0.0);
    assert!(repairs.is_empty(), "{repairs:?}");
}

/// Edge data with a tag, merged by adding the tags, so a test sees which
/// edges a repair merged.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Tagged(u32);

impl EdgeData for Tagged {
    fn merge(first: &Self, second: &Self) -> Self {
        Tagged(first.0 + second.0)
    }
}

/// A removed short edge merges its data into the edge before it through
/// `EdgeData::merge`; the other edges keep theirs.
#[test]
fn a_removed_edge_merges_its_data_into_the_one_before() {
    let mut ring = square(4.0, DVec2::ZERO);
    ring.insert(2, ring[1] + p(0.0, 0.000_05));
    let vertices = ring
        .iter()
        .enumerate()
        .map(|(i, &point)| {
            let mut v = Vertex::<Tagged>::new(point);
            v.next.data = Tagged(1 << i);
            v
        })
        .collect();
    let outline = Outline {
        rings: vec![Ring { vertices }],
    };
    let (out, repairs) = repair_outline(&outline, &RepairThresholds::default()).unwrap();
    assert_eq!(repairs.len(), 1);
    let tags: Vec<u32> = out.rings[0].vertices.iter().map(|v| v.next.data.0).collect();
    assert_eq!(tags, vec![1, 2 | 4, 8, 16]);
}
