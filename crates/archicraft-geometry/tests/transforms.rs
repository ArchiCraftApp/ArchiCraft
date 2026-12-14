//! Transformed bodies against transformed meshes (EDT-001, EDT-007): every
//! kind transforms its own parameters ([`ElementKind::transform`]), so a
//! mirror mirrors parameters, not meshes. For every plan transformation a
//! kind declares, the body evaluated from the transformed parameters must
//! be the original body transformed, and stay closed and outward-oriented.
//! Uses the test kind, which the crate's `test-kinds` feature provides to
//! its tests.

#![allow(clippy::unwrap_used)]

use archicraft_geometry::{ElementGeometry, ModelGeometry};
use archicraft_model::glam::{DVec2, DVec3};
use archicraft_model::kinds::{Anchor, ColumnCut, CrossSection, Dummy, KINDS, Note};
use archicraft_model::template::default_metric_project;
use archicraft_model::transform::{Transform, TransformClass, TransformContext, TransformError};
use archicraft_model::{
    Command, Element, ElementKind, History, KindTag, MODEL_TOLERANCE, Project, ReferenceLine, TopLink,
};

/// Elements of `kind` on the ground storey, with fixed tops so that a
/// vertical move moves the whole body (a storey-linked top keeps its storey,
/// ELM-006). Each sample has the asymmetries a parameter mirror must get
/// right: a wall drawn on its outside face, a non-convex slab with a hole and
/// an offset, a column turned, anchored off-centre and cut at an angle, a
/// compound test element. A new kind gets samples here, so that the test
/// covers it.
fn samples(p: &Project, kind: KindTag) -> Vec<Element> {
    let g = p.storeys.ground();
    let material = p.materials[0].id;
    let ell = vec![
        DVec2::new(0.0, 0.0),
        DVec2::new(5.0, 0.0),
        DVec2::new(5.0, 2.0),
        DVec2::new(2.0, 2.0),
        DVec2::new(2.0, 4.0),
        DVec2::new(0.0, 4.0),
    ];
    let hole = vec![
        DVec2::new(0.5, 0.5),
        DVec2::new(0.5, 1.5),
        DVec2::new(1.5, 1.5),
        DVec2::new(1.5, 0.5),
    ];
    match kind {
        KindTag::Wall => {
            let mut e = p.new_wall(g, DVec2::new(1.0, 0.5), DVec2::new(5.0, 2.5), 0);
            let wall = e.as_wall_mut().unwrap();
            wall.reference_line = ReferenceLine::Outside;
            wall.base_offset = 0.25;
            wall.top = TopLink::Fixed { height: 2.5 };
            let mut custom = p.new_wall(g, DVec2::new(0.0, 6.0), DVec2::new(-3.0, 6.0), 1);
            let wall = custom.as_wall_mut().unwrap();
            wall.reference_line = ReferenceLine::Custom(0.05);
            wall.top = TopLink::Fixed { height: 2.0 };
            vec![e, custom]
        }
        KindTag::Slab => {
            let mut e = p.new_slab(g, ell, vec![hole], 0);
            e.as_slab_mut().unwrap().offset = -0.1;
            vec![e]
        }
        KindTag::Space => {
            let mut e = p.new_space(g, ell, vec![hole], 0);
            e.as_space_mut().unwrap().link.top = TopLink::Fixed { height: 2.4 };
            vec![e]
        }
        KindTag::Column => {
            let mut e = p.new_column(g, DVec2::new(2.0, 1.0), 0.3, 0);
            let column = e.as_column_mut().unwrap();
            column.section = CrossSection::Rectangular {
                width: 0.4,
                height: 0.25,
            };
            column.anchor = Anchor::TopLeft;
            column.top_cut = ColumnCut::Angle(0.2);
            column.link.top = TopLink::Fixed { height: 3.0 };
            vec![e]
        }
        KindTag::Text => vec![p.new_text(g, DVec2::new(1.0, 2.0), "Hall", 0)],
        KindTag::Dummy => {
            let mut simple = Dummy::new(DVec2::new(6.0, 0.0), DVec2::new(1.5, 1.0), material);
            simple.rotation = 0.4;
            let mut compound = Dummy::new(DVec2::new(8.0, 0.0), DVec2::new(2.0, 1.0), material);
            compound.parts = true;
            vec![simple.into_element(p, g, 0), compound.into_element(p, g, 1)]
        }
        KindTag::Note => vec![Note::new(g, DVec2::new(1.0, 1.0), "Hall").into_element(p, g, 0)],
        other => panic!("no transform sample for the kind {other:?}: add one to samples"),
    }
}

/// One transformation of each plan class the test covers (EDT-001): a plan
/// move, rotations by an odd angle and a quarter turn, a mirror about a
/// slanted axis and vertical moves up and down, one with a plan part.
fn plan_transforms() -> Vec<Transform> {
    vec![
        Transform::plan_move(DVec2::new(1.25, -0.5)),
        Transform::Rotate {
            center: DVec2::new(1.0, 2.0),
            angle: 0.7,
        },
        Transform::Rotate {
            center: DVec2::new(-1.0, 0.5),
            angle: std::f64::consts::FRAC_PI_2,
        },
        Transform::Mirror {
            a: DVec2::new(1.0, -1.0),
            b: DVec2::new(3.0, 2.0),
        },
        Transform::vertical(0.4),
        Transform::Move {
            delta: DVec3::new(-0.5, 1.0, -0.2),
        },
    ]
}

/// The plan classes this test is about (EDT-001): move, rotate, mirror and
/// vertical move. Scaling changes shapes by design (EDT-006) and tilted
/// rotations no kind accepts yet (EDT-007).
const PLAN_CLASSES: [TransformClass; 4] = [
    TransformClass::PlanTranslation,
    TransformClass::PlanIsometry,
    TransformClass::PlanReflection,
    TransformClass::Vertical,
];

/// The geometry of `element` alone in a copy of `p`.
fn evaluate(p: &Project, element: &Element) -> ElementGeometry {
    let mut project = p.clone();
    History::default()
        .execute(&mut project, Command::AddElements(vec![element.clone()]))
        .unwrap_or_else(|e| panic!("{:?} is invalid: {e:?}", element.kind));
    let geometry = ModelGeometry::evaluate(&project);
    geometry
        .get(element.id)
        .unwrap_or_else(|| panic!("no geometry for {:?}", element.kind))
        .clone()
}

/// Whether every point of `a` lies within the model tolerance of a point of
/// `b` (NFR-ACC-003).
fn covered(a: &[DVec3], b: &[DVec3]) -> bool {
    a.iter().all(|p| b.iter().any(|q| p.distance(*q) <= MODEL_TOLERANCE))
}

/// The bodies of `geometry` with their names: the element's own parts, then
/// its children's under their roles.
fn named_bodies(geometry: &ElementGeometry) -> Vec<(String, &archicraft_geometry::BodyPart)> {
    let own = geometry.parts.iter().map(|b| (b.name.clone(), b));
    let children = geometry
        .children
        .iter()
        .flat_map(|c| c.parts.iter().map(move |b| (format!("{}/{}", c.role, b.name), b)));
    own.chain(children).collect()
}

/// EDT-001, EDT-007: for every kind of the registry and every plan
/// transformation its `KindDescriptor::transforms` declares, the body
/// evaluated from the transformed parameters equals the original body
/// transformed, as vertex sets within the model tolerance, part by part, and
/// every mesh is closed and outward-oriented; so parameters are mirrored,
/// not meshes. A class the kind does not declare is refused with
/// `TransformError::Unsupported`, never ignored.
#[test]
fn transformed_bodies_equal_transformed_meshes_for_every_kind() {
    let p = default_metric_project();
    let transforms = plan_transforms();
    for class in PLAN_CLASSES {
        assert!(
            transforms.iter().any(|t| t.class() == class),
            "a sample transformation of {class:?}"
        );
    }
    assert_eq!(KINDS.len(), KindTag::ALL.len());
    let mut compared = 0;
    for (&descriptor, &kind) in KINDS.iter().zip(KindTag::ALL) {
        // By the stable code, not by address: each reference to an
        // associated const may be a constant of its own.
        assert_eq!(descriptor.code, kind.descriptor().code, "the registry is in tag order");
        for element in samples(&p, kind) {
            assert_eq!(element.kind.tag(), kind);
            let before = evaluate(&p, &element);
            let ctx = TransformContext::new(element.storey, &p.storeys);
            for t in &transforms {
                let result = element.kind.transform(t, &ctx);
                if !descriptor.transforms.accepts(t.class()) {
                    assert_eq!(
                        result,
                        Err(TransformError::unsupported(descriptor, t.class())),
                        "{kind:?} refuses {t:?}"
                    );
                    continue;
                }
                let transformed = result.unwrap_or_else(|e| panic!("{kind:?} refuses {t:?}: {e}"));
                assert!(transformed.notes.is_empty(), "{kind:?}, {t:?}: {:?}", transformed.notes);
                let mut moved = element.clone();
                moved.kind = transformed.value;
                let after = evaluate(&p, &moved);
                let (expected, actual) = (named_bodies(&before), named_bodies(&after));
                assert_eq!(
                    expected.iter().map(|(n, _)| n).collect::<Vec<_>>(),
                    actual.iter().map(|(n, _)| n).collect::<Vec<_>>(),
                    "{kind:?}, {t:?}: the same parts"
                );
                assert_eq!(
                    descriptor.has_body,
                    !actual.is_empty(),
                    "{kind:?}, {t:?}: a body exactly if the kind has one"
                );
                for ((name, original), (_, body)) in expected.iter().zip(&actual) {
                    let context = format!("{kind:?} part {name}, {t:?}");
                    assert_eq!(original.material, body.material, "{context}");
                    body.mesh
                        .check_closed()
                        .unwrap_or_else(|issue| panic!("{context}: {issue}"));
                    let mapped: Vec<DVec3> = original.mesh.points.iter().map(|&q| t.apply_point(q)).collect();
                    assert!(
                        covered(&mapped, &body.mesh.points) && covered(&body.mesh.points, &mapped),
                        "{context}: the transformed body differs from the transformed mesh\n\
                         expected {mapped:?}\nactual {:?}",
                        body.mesh.points
                    );
                    compared += 1;
                }
            }
        }
    }
    // Walls, slabs, spaces, columns and the test kind's simple and compound
    // elements have bodies to compare.
    assert!(compared > 0);
}

/// EDT-007: the original samples are themselves valid bodies, so a
/// comparison above never matches two broken meshes.
#[test]
fn the_samples_have_closed_bodies() {
    let p = default_metric_project();
    for (&descriptor, &kind) in KINDS.iter().zip(KindTag::ALL) {
        for element in samples(&p, kind) {
            let geometry = evaluate(&p, &element);
            assert_eq!(geometry.bodies().next().is_some(), descriptor.has_body, "{kind:?}");
            for body in geometry.bodies() {
                body.mesh
                    .check_closed()
                    .unwrap_or_else(|issue| panic!("{kind:?} part {}: {issue}", body.name));
            }
        }
    }
}

/// EDT-001: a wall's mirror swaps its ends, so the body stays on the
/// mirrored side of its reference line (WAL-003); keeping the ends would put
/// the outside-drawn body on the wrong side, which the vertex comparison
/// above must see.
#[test]
fn a_mirror_that_kept_a_walls_ends_would_fail_the_comparison() {
    let p = default_metric_project();
    let element = samples(&p, KindTag::Wall).remove(0);
    let mirror = Transform::Mirror {
        a: DVec2::ZERO,
        b: DVec2::X,
    };
    let ElementKind::Wall(wall) = &element.kind else {
        unreachable!()
    };
    let mut naive = element.clone();
    let reflect = |q: DVec2| mirror.apply_point(q.extend(0.0)).truncate();
    let naive_wall = naive.as_wall_mut().unwrap();
    (naive_wall.start, naive_wall.end) = (reflect(wall.start), reflect(wall.end));
    let mapped: Vec<DVec3> = evaluate(&p, &element).parts[0]
        .mesh
        .points
        .iter()
        .map(|&q| mirror.apply_point(q))
        .collect();
    let naive_points = &evaluate(&p, &naive).parts[0].mesh.points;
    assert!(
        !covered(naive_points, &mapped),
        "the check tells a mesh mirror from a parameter mirror"
    );
}
