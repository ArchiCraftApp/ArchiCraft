//! Picking in plan by bodies, edges and nodes (SEL-001, SEL-002): the
//! candidates under a point, how each is hit and their order, from the
//! data the plan drawing caches.

#![allow(clippy::unwrap_used)]

use std::time::{Duration, Instant};

use archicraft_geometry::plan::{Candidate, Hit, PickMode, PickTolerance};
use archicraft_geometry::{ModelGeometry, PlanDrawing, ViewRange, plan_drawing};
use archicraft_model::glam::DVec2;
use archicraft_model::template::default_metric_project;
use archicraft_model::{Command, Element, ElementId, ElementKind, History, PartRef, Project, samples};

/// The view's tolerances at 100 pixels per metre: 4 px for lines and the
/// 8 px snap radius for nodes (Appendix D.1).
const TOLERANCE: PickTolerance = PickTolerance { line: 0.04, node: 0.08 };

fn add(project: &mut Project, elements: Vec<Element>) -> Vec<ElementId> {
    let ids = elements.iter().map(|e| e.id).collect();
    History::default()
        .execute(project, Command::AddElements(elements))
        .unwrap();
    ids
}

fn rectangle(lo: DVec2, hi: DVec2) -> Vec<DVec2> {
    vec![lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)]
}

/// The plan of the ground storey with its default view range (cut at
/// 1.10 m), built in here so that the geometry is gone when the caller
/// queries it; the queries take no project either.
fn ground_plan(project: &Project) -> PlanDrawing {
    let geometry = ModelGeometry::evaluate(project);
    assert!(geometry.problems.is_empty(), "{:?}", geometry.problems);
    let ground = project.storeys.ground();
    plan_drawing(
        project,
        &geometry,
        ground,
        ViewRange::for_storey(project, ground),
        |_| true,
    )
}

fn ids(candidates: &[Candidate]) -> Vec<ElementId> {
    candidates.iter().map(|c| c.id).collect()
}

/// SEL-002: a slab below the cut plane, drawn only projected, is hit by
/// its body at its centre when bodies count, and not at all when picking is
/// limited to edges and nodes; its edges and nodes are hit in both modes.
#[test]
fn a_projected_slab_is_hit_by_its_body_unless_picking_is_limited_to_edges_and_nodes() {
    let mut project = default_metric_project();
    let ground = project.storeys.ground();
    let outline = rectangle(DVec2::ZERO, DVec2::new(8.0, 6.0));
    let slab = project.new_slab(ground, outline, Vec::new(), 0);
    let node = PartRef::Node { ring: 0, index: 0 };
    let corner = slab.kind.part_anchor(&node).unwrap();
    let [slab] = add(&mut project, vec![slab])[..] else {
        unreachable!()
    };
    let plan = ground_plan(&project);
    assert!(plan.elements[0].cut.is_empty(), "the slab is below the cut plane");

    let centre = DVec2::new(4.0, 3.0);
    assert_eq!(
        plan.candidates(centre, TOLERANCE, PickMode::BodiesEdgesNodes),
        [Candidate {
            id: slab,
            hit: Hit::Body,
            distance: 0.0
        }]
    );
    assert_eq!(plan.candidates(centre, TOLERANCE, PickMode::EdgesNodesOnly), []);

    // On an edge, away from the nodes.
    let near_edge = DVec2::new(4.0, 0.03);
    for mode in [PickMode::BodiesEdgesNodes, PickMode::EdgesNodesOnly] {
        let found = plan.candidates(near_edge, TOLERANCE, mode);
        assert_eq!(ids(&found), [slab], "{mode:?}");
        assert_eq!(found[0].hit, Hit::Edge, "{mode:?}");
        assert!((found[0].distance - 0.03).abs() < 1e-9, "{found:?}");
    }
    // Near a corner: the node, in both modes.
    let near_corner = corner + DVec2::new(0.05, 0.05);
    for mode in [PickMode::BodiesEdgesNodes, PickMode::EdgesNodesOnly] {
        let found = plan.candidates(near_corner, TOLERANCE, mode);
        assert_eq!(ids(&found), [slab], "{mode:?}");
        assert_eq!(found[0].hit, Hit::Node(node), "{mode:?}");
    }
    // Outside every tolerance, nothing.
    assert_eq!(
        plan.candidates(DVec2::new(9.0, 3.0), TOLERANCE, PickMode::BodiesEdgesNodes),
        []
    );
    // pick() keeps returning ids, bodies included.
    assert_eq!(plan.pick(centre, TOLERANCE.line), [slab]);
}

/// SEL-002: a point within the node tolerance of a wall's start is a hit on
/// node 0 of ring 0 (the wall's start, SEL-008), not on the edge it is also
/// near, and a node hit comes before an edge hit of another element even
/// when that element is on top and nearer.
#[test]
fn a_wall_end_is_hit_as_its_node_before_any_edge() {
    let mut project = default_metric_project();
    let ground = project.storeys.ground();
    let wall = project.new_wall(ground, DVec2::ZERO, DVec2::new(5.0, 0.0), 0);
    let [wall] = add(&mut project, vec![wall])[..] else {
        unreachable!()
    };
    // Outside the wall's end face, 3 cm from its start and from the face.
    let p = DVec2::new(-0.03, 0.0);
    let plan = ground_plan(&project);
    assert!(!plan.elements[0].cut.is_empty(), "the wall is cut");
    let start = PartRef::Node { ring: 0, index: 0 };
    for mode in [PickMode::BodiesEdgesNodes, PickMode::EdgesNodesOnly] {
        let found = plan.candidates(p, TOLERANCE, mode);
        assert_eq!(ids(&found), [wall], "one candidate per element: {found:?}");
        assert_eq!(found[0].hit, Hit::Node(start), "{mode:?}");
        assert!((found[0].distance - 0.03).abs() < 1e-9, "{found:?}");
    }

    // A slab drawn on top whose edge passes 5 mm from the point.
    let slab = project.new_slab(
        ground,
        rectangle(DVec2::new(-2.0, -1.0), DVec2::new(-0.035, 1.0)),
        Vec::new(),
        0,
    );
    let [slab] = add(&mut project, vec![slab])[..] else {
        unreachable!()
    };
    let plan = ground_plan(&project);
    let found = plan.candidates(p, TOLERANCE, PickMode::BodiesEdgesNodes);
    assert_eq!(ids(&found), [wall, slab], "{found:?}");
    assert_eq!(found[0].hit, Hit::Node(start));
    assert_eq!(found[1].hit, Hit::Edge);
}

/// SEL-001: two elements whose bodies overlap at a point give two
/// candidates, topmost (the later in model order) first; within a hit
/// class an element drawn cut comes before one drawn projected, which
/// comes before one drawn overhead, whatever lies on top.
#[test]
fn overlapping_elements_are_candidates_topmost_first_cut_before_projected_before_overhead() {
    let mut project = default_metric_project();
    let ground = project.storeys.ground();
    let lower = project.new_slab(ground, rectangle(DVec2::ZERO, DVec2::new(4.0, 4.0)), Vec::new(), 0);
    let upper = project.new_slab(
        ground,
        rectangle(DVec2::new(2.0, 2.0), DVec2::new(6.0, 6.0)),
        Vec::new(),
        1,
    );
    let [lower, upper] = add(&mut project, vec![lower, upper])[..] else {
        unreachable!()
    };
    let plan = ground_plan(&project);
    let overlap = DVec2::new(3.0, 3.0);
    let found = plan.candidates(overlap, TOLERANCE, PickMode::BodiesEdgesNodes);
    assert_eq!(ids(&found), [upper, lower], "topmost first");
    assert!(found.iter().all(|c| c.hit == Hit::Body), "{found:?}");
    assert_eq!(plan.pick(overlap, TOLERANCE.line), [upper, lower]);

    // A wall through the overlap, first and so lowest in model order, is
    // cut and comes first; a slab raised above the cut plane, on top of
    // all, is drawn overhead and comes last.
    let mut project = default_metric_project();
    let ground = project.storeys.ground();
    let wall = project.new_wall(ground, DVec2::new(0.0, 3.0), DVec2::new(6.0, 3.0), 0);
    let lower = project.new_slab(ground, rectangle(DVec2::ZERO, DVec2::new(4.0, 4.0)), Vec::new(), 0);
    let upper = project.new_slab(
        ground,
        rectangle(DVec2::new(2.0, 2.0), DVec2::new(6.0, 6.0)),
        Vec::new(),
        1,
    );
    let mut raised = project.new_slab(
        ground,
        rectangle(DVec2::new(1.0, 1.0), DVec2::new(5.0, 5.0)),
        Vec::new(),
        2,
    );
    let ElementKind::Slab(slab) = &mut raised.kind else {
        unreachable!()
    };
    slab.offset = 2.5;
    let [wall, lower, upper, raised] = add(&mut project, vec![wall, lower, upper, raised])[..] else {
        unreachable!()
    };
    let plan = ground_plan(&project);
    let raised_plan = plan.element(raised).unwrap();
    assert!(raised_plan.cut.is_empty() && raised_plan.projected.is_empty());
    assert!(!raised_plan.overhead.is_empty(), "the raised slab is drawn overhead");
    // Halfway between the wall's faces, at x = 3.
    let section = &plan.element(wall).unwrap().cut[0];
    let ys = section.exterior().0.iter().map(|c| c.y);
    let (y0, y1) = ys.fold((f64::MAX, f64::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
    let inside_wall = DVec2::new(3.0, (y0 + y1) / 2.0);
    let found = plan.candidates(inside_wall, TOLERANCE, PickMode::BodiesEdgesNodes);
    assert!(found.iter().all(|c| c.hit == Hit::Body), "{found:?}");
    assert_eq!(ids(&found), [wall, upper, lower, raised]);
}

/// Every candidate from the plan's own data, without an index: the hit
/// classes and order [`PlanDrawing::candidates`] documents, for comparing
/// the indexed query with.
fn brute_force(plan: &PlanDrawing, p: DVec2, tolerance: PickTolerance, mode: PickMode) -> Vec<ElementId> {
    let segment_distance = |[a, b]: [DVec2; 2]| {
        let ab = b - a;
        let t = if ab.length_squared() > 0.0 {
            ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        p.distance(a + ab * t)
    };
    let mut keyed: Vec<((u8, u8, usize), ElementId)> = Vec::new();
    for (order, element) in plan.elements.iter().enumerate() {
        // A hit inside the footprint but outside every cut region is on
        // what the plan draws projected, else overhead.
        let level = |cut: bool| {
            if cut {
                0
            } else if !element.projected.is_empty() {
                1
            } else if !element.overhead.is_empty() {
                2
            } else {
                0
            }
        };
        let rank = usize::MAX - order;
        // A node is ranked by how its element is drawn at its most
        // prominent.
        if element.nodes.iter().any(|(q, _)| q.distance(p) <= tolerance.node) {
            keyed.push(((0, level(!element.cut.is_empty()), rank), element.id));
            continue;
        }
        let cut_lines = element.segments().len() - element.projected.len() - element.overhead.len();
        let edge = element
            .segments()
            .into_iter()
            .enumerate()
            .filter(|(_, s)| segment_distance(*s) <= tolerance.line)
            .map(|(i, _)| {
                if i < cut_lines {
                    0
                } else if i < cut_lines + element.projected.len() {
                    1
                } else {
                    2
                }
            })
            .min();
        if let Some(edge) = edge {
            keyed.push(((1, edge, rank), element.id));
            continue;
        }
        if mode == PickMode::EdgesNodesOnly {
            continue;
        }
        let inside = |polygon: &geo::Polygon<f64>| {
            use geo::Contains;
            polygon.contains(&geo::Point::new(p.x, p.y))
        };
        if element.cut.iter().any(inside) {
            keyed.push(((2, level(true), rank), element.id));
        } else if element.footprint.iter().any(inside) {
            keyed.push(((2, level(false), rank), element.id));
        }
    }
    keyed.sort_by_key(|(key, _)| *key);
    let mut found: Vec<ElementId> = keyed.into_iter().map(|(_, id)| id).collect();
    found.extend(
        plan.stamps
            .iter()
            .rev()
            .filter(|s| s.on_boundary(p, tolerance.line))
            .map(|s| s.element),
    );
    found
}

/// A small deterministic generator, so that the points are the same on
/// every run.
struct Random(u64);

impl Random {
    fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn between(&mut self, lo: DVec2, hi: DVec2) -> DVec2 {
        DVec2::new(lo.x + (hi.x - lo.x) * self.unit(), lo.y + (hi.y - lo.y) * self.unit())
    }
}

/// SEL-001, SEL-002: the candidates come from the data the plan drawing
/// cached when it was built (its index of lines, nodes and footprints), not
/// from the project or its geometry, which are gone when the plan is
/// queried here; and the indexed query finds what a scan of every element
/// of the plan finds, in the same order, on a storey of rooms with joined
/// walls and a slab.
#[test]
fn candidates_come_from_the_cached_plan_and_match_a_scan_of_its_elements() {
    let plan = ground_plan(&samples::stand_in(200));
    assert!(plan.elements.len() > 30, "{}", plan.elements.len());
    assert!(plan.elements.iter().any(|e| !e.nodes.is_empty()));
    assert!(plan.elements.iter().all(|e| !e.footprint.0.is_empty()));
    let (lo, hi) = plan.bounds().unwrap();
    let mut random = Random(7);
    let mut hits = 0;
    for _ in 0..2_000 {
        let p = random.between(lo - DVec2::ONE, hi + DVec2::ONE);
        for mode in [PickMode::BodiesEdgesNodes, PickMode::EdgesNodesOnly] {
            let found = plan.candidates(p, TOLERANCE, mode);
            assert_eq!(ids(&found), brute_force(&plan, p, TOLERANCE, mode), "{p} {mode:?}");
            hits += usize::from(found.iter().any(|c| c.hit != Hit::Body));
        }
    }
    // Lines and nodes are hit often enough to test their part of the index.
    assert!(hits > 100, "{hits} edge or node hits");
}

/// NFR-PERF-005: hovering a storey of the RM-M-sized stand-in (about 1,000
/// elements, one slab under all rooms) finds its candidates well within the
/// 50 ms of pointer feedback. The slowest of 500 points counts, each the
/// fastest of three runs so that a busy machine does not fail the test;
/// the release build takes microseconds
/// (`cargo test --release -p archicraft-geometry --test pick`), the gate's
/// test build holds it to the same 50 ms.
#[test]
fn hovering_a_storey_of_the_5000_stand_in_stays_within_50_ms() {
    let budget = Duration::from_millis(50);
    let plan = ground_plan(&samples::stand_in(5_000));
    assert!(plan.elements.len() > 900, "{}", plan.elements.len());
    let (lo, hi) = plan.bounds().unwrap();
    let mut random = Random(11);
    let mut slowest = Duration::ZERO;
    let mut found = 0;
    for _ in 0..500 {
        let p = random.between(lo, hi);
        let mut fastest = Duration::MAX;
        for _ in 0..3 {
            let start = Instant::now();
            let candidates = plan.candidates(p, TOLERANCE, PickMode::BodiesEdgesNodes);
            fastest = fastest.min(start.elapsed());
            found += candidates.len();
        }
        slowest = slowest.max(fastest);
    }
    assert!(found > 0, "the points hit the storey");
    assert!(
        slowest < budget,
        "the slowest pick took {slowest:?}, more than {budget:?}"
    );
}

/// SEL-002: an element's footprint is its bodies projected to plan: a
/// wall's is its junction-resolved footprint, the same as its section, a
/// slab's its outline minus its holes, and a column's and a compound
/// element's (the default) the union of the faces of their bodies that look
/// down: the column's section, the box under the compound's parts.
#[test]
fn footprints_are_the_bodies_projected_to_plan() {
    use archicraft_geometry::kinds::column::section_area;
    use archicraft_model::kinds::Dummy;
    use geo::Area;

    let mut project = default_metric_project();
    let ground = project.storeys.ground();
    let wall = project.new_wall(ground, DVec2::ZERO, DVec2::new(5.0, 0.0), 0);
    let mut hole = rectangle(DVec2::new(2.0, 2.0), DVec2::new(3.0, 3.0));
    hole.reverse();
    let slab = project.new_slab(
        ground,
        rectangle(DVec2::new(0.0, 1.0), DVec2::new(8.0, 7.0)),
        vec![hole],
        0,
    );
    let column = project.new_column(ground, DVec2::new(10.0, 3.0), 0.3, 0);
    // A 2 × 1 m box from (12, 1) with two 1 × 1 m parts on top.
    let mut dummy = Dummy::new(DVec2::new(12.0, 1.0), DVec2::new(2.0, 1.0), project.materials[0].id);
    dummy.parts = true;
    let dummy = dummy.into_element(&project, ground, 0);
    let [wall, slab, column, dummy] = add(&mut project, vec![wall, slab, column, dummy])[..] else {
        unreachable!()
    };
    let column_area = section_area(&project, project.element(column).unwrap()).unwrap();
    let plan = ground_plan(&project);
    let area = |id| plan.element(id).unwrap().footprint.unsigned_area();

    let section = &plan.element(wall).unwrap().cut;
    assert_eq!(plan.element(wall).unwrap().footprint.0.len(), 1);
    assert!((area(wall) - section.iter().map(Area::unsigned_area).sum::<f64>()).abs() < 1e-9);
    assert!((area(wall) - 5.0 * 0.25).abs() < 1e-9, "{}", area(wall));
    assert!((area(slab) - (48.0 - 1.0)).abs() < 1e-9, "{}", area(slab));
    assert!(
        (area(column) - column_area).abs() < 1e-9,
        "{} vs {column_area}",
        area(column)
    );
    assert!((area(dummy) - 2.0).abs() < 1e-9, "{}", area(dummy));

    // The slab's hole is no body: a point inside it hits nothing.
    let in_hole = DVec2::new(2.5, 2.5);
    assert_eq!(plan.candidates(in_hole, TOLERANCE, PickMode::BodiesEdgesNodes), []);
    let found = plan.candidates(DVec2::new(1.0, 2.0), TOLERANCE, PickMode::BodiesEdgesNodes);
    assert_eq!(ids(&found), [slab]);
}

/// SEL-002: a hollow section's hollow is no body: a column of a
/// rectangular hollow profile is hit inside its tube wall, not in its
/// empty centre.
#[test]
fn a_hollow_columns_footprint_leaves_out_its_hollow() {
    use archicraft_model::kinds::CrossSection;
    use archicraft_model::{ParametricShape, Profile};
    use geo::{Area, BoundingRect};

    let mut project = default_metric_project();
    let ground = project.storeys.ground();
    let shape = ParametricShape::RectangularHollow {
        width: 0.3,
        height: 0.3,
        thickness: 0.02,
        outer_radius: 0.0,
    };
    let profile = Profile::parametric("RHS 300", shape, project.materials[0].id);
    History::default()
        .execute(&mut project, Command::AddProfile(profile.clone()))
        .unwrap();
    let mut column = project.new_column(ground, DVec2::new(3.0, 3.0), 0.0, 0);
    let ElementKind::Column(payload) = &mut column.kind else {
        unreachable!()
    };
    payload.section = CrossSection::Profile(profile.id);
    let [column] = add(&mut project, vec![column])[..] else {
        unreachable!()
    };
    let plan = ground_plan(&project);
    let footprint = &plan.element(column).unwrap().footprint;
    let expected = 0.3 * 0.3 - 0.26 * 0.26;
    assert!(
        (footprint.unsigned_area() - expected).abs() < 1e-9,
        "{}",
        footprint.unsigned_area()
    );

    let bounds = footprint.bounding_rect().unwrap().center();
    let centre = DVec2::new(bounds.x, bounds.y);
    assert_eq!(plan.candidates(centre, TOLERANCE, PickMode::BodiesEdgesNodes), []);
    let fine = PickTolerance {
        line: 0.001,
        node: 0.001,
    };
    let in_the_wall = centre + DVec2::new(0.14, 0.0);
    assert_eq!(
        plan.candidates(in_the_wall, fine, PickMode::BodiesEdgesNodes),
        [Candidate {
            id: column,
            hit: Hit::Body,
            distance: 0.0
        }]
    );
}
