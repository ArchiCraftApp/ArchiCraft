//! Vertical moves and position-only scaling of walls, slabs and the test
//! kind (EDT-001, EDT-006): every kind transforms its own parameters, keeps
//! what a scale cannot change, such as a thickness, and says so in a note.

#![allow(clippy::unwrap_used)]

mod common;

use std::f64::consts::FRAC_PI_2;

use archicraft_model::glam::{DVec2, DVec3};
use archicraft_model::template::default_metric_project;
use archicraft_model::transform::{Transform, TransformContext, TransformError, TransformNote};
use archicraft_model::validate::validate_slab;
use archicraft_model::{Element, MODEL_TOLERANCE, Project, TopLink};
use common::{ground, wall};

fn close(a: DVec2, b: DVec2) -> bool {
    a.distance(b) < MODEL_TOLERANCE
}

/// `element` transformed by `t` on its home storey, with the notes.
fn transformed(p: &Project, element: &Element, t: Transform) -> (Element, Vec<TransformNote>) {
    let ctx = TransformContext::new(element.storey, &p.storeys);
    let result = element
        .kind
        .transform(&t, &ctx)
        .unwrap_or_else(|e| panic!("{t:?}: {e}"));
    let mut moved = element.clone();
    moved.kind = result.value;
    (moved, result.notes)
}

/// EDT-001: a wall from (0, 0) to (5, 0) rotated by 90° about the origin
/// runs from (0, 0) to (0, 5) with its thickness and reference line.
#[test]
fn rotating_a_wall_about_the_origin() {
    let p = default_metric_project();
    let w = wall(&p, (0.0, 0.0), (5.0, 0.0));
    let rotate = Transform::Rotate {
        center: DVec2::ZERO,
        angle: FRAC_PI_2,
    };
    let (rotated, notes) = transformed(&p, &w, rotate);
    let (before, after) = (w.as_wall().unwrap(), rotated.as_wall().unwrap());
    assert!(close(after.start, DVec2::ZERO), "{}", after.start);
    assert!(close(after.end, DVec2::new(0.0, 5.0)), "{}", after.end);
    assert_eq!(
        (after.thickness, after.reference_line),
        (before.thickness, before.reference_line)
    );
    assert!(notes.is_empty());
}

/// EDT-001: a vertical move by 0.5 m adds 0.5 m to the wall's base offset;
/// its plan position and its top link stay (the top keeps its storey).
#[test]
fn a_vertical_move_raises_a_walls_base_offset() {
    let p = default_metric_project();
    let w = wall(&p, (0.0, 0.0), (5.0, 0.0));
    let before = w.as_wall().unwrap().clone();
    assert!(matches!(before.top, TopLink::Relative { .. }), "{:?}", before.top);
    let (moved, notes) = transformed(&p, &w, Transform::vertical(0.5));
    let after = moved.as_wall().unwrap();
    assert_eq!(after.base_offset, before.base_offset + 0.5);
    assert_eq!(
        (after.start, after.end, after.top),
        (before.start, before.end, before.top)
    );
    assert!(notes.is_empty());

    // A move with a plan and a vertical part does both.
    let delta = DVec3::new(1.0, 2.0, -0.25);
    let (moved, _) = transformed(&p, &w, Transform::Move { delta });
    let after = moved.as_wall().unwrap();
    assert_eq!(after.base_offset, before.base_offset - 0.25);
    assert_eq!((after.start, after.end), (DVec2::new(1.0, 2.0), DVec2::new(6.0, 2.0)));
}

/// EDT-001, ELM-006: a vertical move that would put a storey-linked top
/// below the wall's base is refused with a message, through the storeys of
/// the context.
#[test]
fn a_vertical_move_above_a_linked_top_is_refused() {
    let p = default_metric_project();
    let w = wall(&p, (0.0, 0.0), (5.0, 0.0));
    let ctx = TransformContext::new(w.storey, &p.storeys);
    let (bottom, top) = w.kind.vertical_extent(w.storey, &p.storeys).unwrap();
    let too_far = Transform::vertical(top - bottom + 0.1);
    assert!(matches!(
        w.kind.transform(&too_far, &ctx),
        Err(TransformError::Invalid(m)) if m.key() == "model-error-top-below-base"
    ));
    // A fixed top moves with the base, so any vertical move keeps it.
    let mut fixed = w.clone();
    fixed.as_wall_mut().unwrap().top = TopLink::Fixed { height: 3.0 };
    let (moved, _) = transformed(&p, &fixed, too_far);
    assert_eq!(moved.as_wall().unwrap().top, TopLink::Fixed { height: 3.0 });
}

/// EDT-006: scaling a wall by 2 doubles its length about the reference
/// point, keeps its 0.25 m thickness and notes that the thickness was not
/// scaled.
#[test]
fn scaling_a_wall_keeps_its_thickness_with_a_note() {
    let p = default_metric_project();
    let w = wall(&p, (1.0, 0.0), (5.0, 0.0));
    assert_eq!(w.as_wall().unwrap().thickness, 0.25);
    let scale = Transform::Scale {
        reference: DVec2::ZERO,
        factor: DVec2::splat(2.0),
    };
    let (scaled, notes) = transformed(&p, &w, scale);
    let after = scaled.as_wall().unwrap();
    assert_eq!((after.start, after.end), (DVec2::new(2.0, 0.0), DVec2::new(10.0, 0.0)));
    assert_eq!(after.length(), 2.0 * w.as_wall().unwrap().length());
    assert_eq!(after.thickness, 0.25);
    assert_eq!(notes, [TransformNote::NotScaled { parameter: "thickness" }]);

    // Scaled by different factors, a wall still keeps its thickness.
    let uneven = Transform::Scale {
        reference: DVec2::ZERO,
        factor: DVec2::new(0.5, 3.0),
    };
    let (scaled, notes) = transformed(&p, &w, uneven);
    let after = scaled.as_wall().unwrap();
    assert_eq!((after.start, after.end), (DVec2::new(0.5, 0.0), DVec2::new(2.5, 0.0)));
    assert_eq!(after.thickness, 0.25);
    assert_eq!(notes, [TransformNote::NotScaled { parameter: "thickness" }]);
}

/// EDT-007: a rotation of a wall about the X axis is refused with a message
/// that names walls.
#[test]
fn a_tilted_rotation_of_a_wall_names_walls() {
    let p = default_metric_project();
    let w = wall(&p, (0.0, 0.0), (5.0, 0.0));
    let ctx = TransformContext::new(w.storey, &p.storeys);
    let tilted = Transform::RotateAxis {
        point: DVec3::ZERO,
        axis: DVec3::X,
        angle: FRAC_PI_2,
    };
    let Err(TransformError::Unsupported { kind_noun, reason }) = w.kind.transform(&tilted, &ctx) else {
        panic!("a wall refuses a tilted rotation");
    };
    assert_eq!(kind_noun, "model-kind-wall-noun");
    assert!(reason.to_string().contains("model-kind-wall-noun"), "{reason}");
}

/// A slab over a 4 × 3 rectangle with a 1 × 1 hole, on the ground storey.
fn slab(p: &Project) -> Element {
    let outline = vec![
        DVec2::new(0.0, 0.0),
        DVec2::new(4.0, 0.0),
        DVec2::new(4.0, 3.0),
        DVec2::new(0.0, 3.0),
    ];
    let hole = vec![
        DVec2::new(1.0, 1.0),
        DVec2::new(1.0, 2.0),
        DVec2::new(2.0, 2.0),
        DVec2::new(2.0, 1.0),
    ];
    let s = p.new_slab(ground(p), outline, vec![hole], 0);
    let mut s = s.clone();
    s.kind = archicraft_model::ElementKind::Slab(validate_slab(s.as_slab().unwrap()).unwrap());
    s
}

/// EDT-001, SLB-001, SEL-008: a mirrored slab is still valid as it is
/// (validation leaves it unchanged: outline counter-clockwise, holes
/// clockwise), and its nodes and edges follow the documented index mapping
/// of `Slab`'s transform: node `j` of a ring of `n` becomes node `n - j`
/// (mod `n`), edge `j` becomes edge `n - 1 - j` (mod `n`).
#[test]
fn a_mirrored_slab_stays_valid_and_maps_its_node_indices() {
    use archicraft_model::selection::PartRef;

    let p = default_metric_project();
    let s = slab(&p);
    let mirror = Transform::Mirror {
        a: DVec2::new(5.0, 0.0),
        b: DVec2::new(6.0, 1.0),
    };
    let (mirrored, notes) = transformed(&p, &s, mirror);
    assert!(notes.is_empty());
    let after = mirrored.as_slab().unwrap();
    assert_eq!(&validate_slab(after).unwrap(), after, "validation leaves it unchanged");

    let affine = mirror.affine();
    let map = |q: DVec2| affine.transform_point3(q.extend(0.0)).truncate();
    let before = s.as_slab().unwrap();
    for (ring, (old, new)) in before.outline.rings.iter().zip(&after.outline.rings).enumerate() {
        let ring = u16::try_from(ring).unwrap();
        let n = u32::try_from(old.len()).unwrap();
        assert_eq!(new.len(), old.len());
        for j in 0..n {
            let node = |index| PartRef::Node { ring, index };
            let edge = |index| PartRef::Edge { ring, index };
            let old_node = s.kind.part_anchor(&node(j)).unwrap();
            let new_node = mirrored.kind.part_anchor(&node((n - j) % n)).unwrap();
            assert!(close(new_node, map(old_node)), "ring {ring} node {j}");
            let old_edge = s.kind.part_outline(&edge(j)).unwrap();
            let new_edge = mirrored.kind.part_outline(&edge((2 * n - 1 - j) % n)).unwrap();
            let mapped: Vec<DVec2> = old_edge.iter().rev().map(|q| map(*q)).collect();
            assert_eq!(new_edge.len(), mapped.len());
            assert!(
                new_edge.iter().zip(&mapped).all(|(a, b)| close(*a, *b)),
                "ring {ring} edge {j}: {new_edge:?} vs {mapped:?}"
            );
        }
    }
}

/// EDT-006: a scaled slab has its outline and holes scaled about the
/// reference point and keeps its thickness, with a note.
#[test]
fn scaling_a_slab_keeps_its_thickness_with_a_note() {
    let p = default_metric_project();
    let s = slab(&p);
    let before = s.as_slab().unwrap();
    let scale = Transform::Scale {
        reference: DVec2::new(4.0, 0.0),
        factor: DVec2::new(2.0, 0.5),
    };
    let (scaled, notes) = transformed(&p, &s, scale);
    let after = scaled.as_slab().unwrap();
    assert_eq!(after.thickness, before.thickness);
    assert_eq!((after.offset, after.reference), (before.offset, before.reference));
    assert_eq!(notes, [TransformNote::NotScaled { parameter: "thickness" }]);
    let expected = |q: DVec2| DVec2::new(4.0 + (q.x - 4.0) * 2.0, q.y * 0.5);
    for (old, new) in before.outline.rings.iter().zip(&after.outline.rings) {
        let old: Vec<DVec2> = old.points().map(expected).collect();
        assert_eq!(new.points().collect::<Vec<_>>(), old);
    }
    assert_eq!(&validate_slab(after).unwrap(), after);
    assert!((after.outline.area() - before.outline.area()).abs() < MODEL_TOLERANCE);
}

/// EDT-001: a vertical move changes a slab's elevation offset and nothing
/// else.
#[test]
fn a_vertical_move_changes_a_slabs_offset() {
    let p = default_metric_project();
    let s = slab(&p);
    let before = s.as_slab().unwrap();
    let (moved, notes) = transformed(&p, &s, Transform::vertical(-0.4));
    let after = moved.as_slab().unwrap();
    assert_eq!(after.offset, before.offset - 0.4);
    assert_eq!(
        (&after.outline, after.thickness, after.reference),
        (&before.outline, before.thickness, before.reference)
    );
    assert!(notes.is_empty());
    let (moved, _) = transformed(
        &p,
        &s,
        Transform::Move {
            delta: DVec3::new(1.0, 0.0, 0.3),
        },
    );
    let after = moved.as_slab().unwrap();
    assert_eq!(after.offset, before.offset + 0.3);
    assert_eq!(after.outline.outer().points().next(), Some(DVec2::new(1.0, 0.0)));
}

/// A test element over the rectangle (1, 1)–(3, 2), 2 m high.
#[cfg(feature = "test-kinds")]
fn dummy(p: &Project) -> Element {
    let mut d = archicraft_model::kinds::Dummy::new(DVec2::new(1.0, 1.0), DVec2::new(2.0, 1.0), p.materials[0].id)
        .into_element(p, ground(p), 0);
    d.as_dummy_mut().unwrap().link.top = TopLink::Fixed { height: 2.0 };
    d
}

/// The corners of a test element's plan rectangle as its plan bounds see
/// them, sorted, for comparing rectangles whatever their first corner.
#[cfg(feature = "test-kinds")]
fn corners(element: &Element) -> Vec<DVec2> {
    let d = element.as_dummy().unwrap();
    let (sin, cos) = d.rotation.sin_cos();
    let (u, v) = (DVec2::new(cos, sin), DVec2::new(-sin, cos));
    let mut corners = vec![
        d.origin,
        d.origin + u * d.size.x,
        d.origin + u * d.size.x + v * d.size.y,
        d.origin + v * d.size.y,
    ];
    corners.sort_by(|a, b| (a.x, a.y).partial_cmp(&(b.x, b.y)).unwrap());
    corners
}

/// EDT-001, EDT-006, EDT-007: the test kind rotates, moves up and down and
/// scales, rotated rectangles included, and its plan rectangle lands where
/// the transformation puts the original's corners.
#[cfg(feature = "test-kinds")]
#[test]
fn the_test_kind_rotates_moves_vertically_and_scales() {
    let p = default_metric_project();
    let d = dummy(&p);
    let check = |element: &Element, t: Transform| {
        let (moved, notes) = transformed(&p, element, t);
        assert!(notes.is_empty(), "{t:?}");
        let affine = t.affine();
        let mut expected: Vec<DVec2> = corners(element)
            .into_iter()
            .map(|q| affine.transform_point3(q.extend(0.0)).truncate())
            .collect();
        expected.sort_by(|a, b| (a.x, a.y).partial_cmp(&(b.x, b.y)).unwrap());
        let actual = corners(&moved);
        assert!(
            actual.iter().zip(&expected).all(|(a, b)| close(*a, *b)),
            "{t:?}: {actual:?} vs {expected:?}"
        );
        moved
    };
    let quarter = Transform::Rotate {
        center: DVec2::ZERO,
        angle: FRAC_PI_2,
    };
    let turned = check(&d, quarter);
    assert_eq!(turned.as_dummy().unwrap().rotation, FRAC_PI_2);
    let tilted = check(
        &d,
        Transform::Rotate {
            center: DVec2::new(2.0, 0.0),
            angle: 0.3,
        },
    );
    let even = Transform::Scale {
        reference: DVec2::ONE,
        factor: DVec2::splat(1.5),
    };
    check(&tilted, even);
    let uneven = Transform::Scale {
        reference: DVec2::ONE,
        factor: DVec2::new(2.0, 0.5),
    };
    check(&d, uneven);
    // Turned a quarter, the rectangle's own x runs along y.
    let scaled = check(&turned, uneven);
    assert_eq!(scaled.as_dummy().unwrap().size, DVec2::new(1.0, 2.0));

    let (raised, _) = transformed(&p, &d, Transform::vertical(0.5));
    assert_eq!(raised.as_dummy().unwrap().link.base_offset, 0.5);
    assert_eq!(raised.as_dummy().unwrap().origin, d.as_dummy().unwrap().origin);
}

/// EDT-007: a rectangle turned by other than a quarter turn has no image
/// under a scale by different factors along x and y (it would be a
/// parallelogram), so the test element refuses it, naming its kind.
#[cfg(feature = "test-kinds")]
#[test]
fn the_test_kind_refuses_an_uneven_scale_when_turned() {
    use archicraft_model::KindTag;
    use archicraft_model::transform::TransformClass;

    let p = default_metric_project();
    let mut d = dummy(&p);
    d.as_dummy_mut().unwrap().rotation = 0.3;
    let ctx = TransformContext::new(d.storey, &p.storeys);
    let uneven = Transform::Scale {
        reference: DVec2::ONE,
        factor: DVec2::new(2.0, 0.5),
    };
    assert_eq!(
        d.kind.transform(&uneven, &ctx),
        Err(TransformError::unsupported(
            KindTag::Dummy.descriptor(),
            TransformClass::NonUniformPlanScale
        ))
    );
}
