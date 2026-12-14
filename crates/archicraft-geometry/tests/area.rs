//! Area selection in plan (SEL-003): rectangle, rotated rectangle and
//! polygon shapes in the three containment modes, against what the plan
//! draws of each element, its footprint and the boundaries of spaces.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use archicraft_geometry::geo::{Contains, LineString, Polygon};
use archicraft_geometry::plan::{Containment, SelectionArea, SelectionShape};
use archicraft_geometry::{ModelGeometry, PlanDrawing, ViewRange, plan_drawing};
use archicraft_model::glam::DVec2;
use archicraft_model::template::default_metric_project;
use archicraft_model::{Command, Element, ElementId, History, Project, StoreyId, samples};

fn add(project: &mut Project, elements: Vec<Element>) -> Vec<ElementId> {
    let ids = elements.iter().map(|e| e.id).collect();
    History::default()
        .execute(project, Command::AddElements(elements))
        .unwrap();
    ids
}

fn plan_of(project: &Project, storey: StoreyId) -> PlanDrawing {
    let geometry = ModelGeometry::evaluate(project);
    assert!(geometry.problems.is_empty(), "{:?}", geometry.problems);
    plan_drawing(
        project,
        &geometry,
        storey,
        ViewRange::for_storey(project, storey),
        |_| true,
    )
}

fn rectangle(lo: DVec2, hi: DVec2) -> Vec<DVec2> {
    vec![lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)]
}

fn set(ids: &[ElementId]) -> BTreeSet<ElementId> {
    ids.iter().copied().collect()
}

fn caught(plan: &PlanDrawing, shape: &SelectionShape, fully: bool) -> BTreeSet<ElementId> {
    set(&plan.in_shape(&SelectionArea::new(shape, fully)))
}

/// Three walls and a slab on the ground storey: one wall inside the square
/// from (4, 4) to (11, 11), one crossing its east edge, one far outside it,
/// and a slab below the cut plane whose footprint encloses all of them.
struct Scene {
    plan: PlanDrawing,
    inside: ElementId,
    crossing: ElementId,
    outside: ElementId,
    slab: ElementId,
}

fn scene() -> Scene {
    let mut project = default_metric_project();
    let ground = project.storeys.ground();
    let walls = [
        ((5.0, 6.0), (9.0, 6.0)),
        ((8.0, 9.0), (14.0, 9.0)),
        ((13.0, 14.0), (18.0, 14.0)),
    ];
    let elements: Vec<Element> = (0u32..)
        .zip(walls)
        .map(|(nth, (a, b))| project.new_wall(ground, DVec2::new(a.0, a.1), DVec2::new(b.0, b.1), nth))
        .collect();
    let [inside, crossing, outside] = add(&mut project, elements)[..] else {
        unreachable!()
    };
    let slab = project.new_slab(ground, rectangle(DVec2::ZERO, DVec2::new(20.0, 16.0)), Vec::new(), 3);
    let [slab] = add(&mut project, vec![slab])[..] else {
        unreachable!()
    };
    let plan = plan_of(&project, ground);
    let drawn = |id| plan.element(id).unwrap();
    assert!(drawn(slab).cut.is_empty(), "the slab is drawn projected");
    assert!(!drawn(inside).cut.is_empty(), "the walls are cut");
    Scene {
        plan,
        inside,
        crossing,
        outside,
        slab,
    }
}

/// The square from (4, 4) to (11, 11) as each of the three shapes: the
/// rotated rectangle on its south edge reaching up to y 11, the polygon by
/// its corners counter-clockwise.
fn square_shapes() -> [SelectionShape; 3] {
    let (lo, hi) = (DVec2::splat(4.0), DVec2::splat(11.0));
    [
        SelectionShape::Rect(hi, lo),
        SelectionShape::rotated_rect(lo, DVec2::new(hi.x, lo.y), DVec2::new(7.0, hi.y)),
        SelectionShape::Polygon(rectangle(lo, hi)),
    ]
}

/// SEL-003: every shape in every containment mode, by both drag directions:
/// the wall fully inside is caught in every mode; the wall crossing the
/// boundary only when the mode takes what lies partially inside, as
/// PartiallyInside does and ByDirection with a right-to-left drag; the slab
/// whose footprint encloses the whole shape likewise; the wall outside
/// never. The rotated rectangle and the polygon, given the square, catch
/// what the rectangle catches.
#[test]
fn each_shape_catches_by_each_containment_mode() {
    let s = scene();
    let fully_inside = set(&[s.inside]);
    let partially_inside = set(&[s.inside, s.crossing, s.slab]);
    for shape in square_shapes() {
        for mode in [
            Containment::FullyInside,
            Containment::PartiallyInside,
            Containment::ByDirection,
        ] {
            for left_to_right in [true, false] {
                let fully = mode.fully(left_to_right);
                let found = caught(&s.plan, &shape, fully);
                let expected = if fully { &fully_inside } else { &partially_inside };
                assert_eq!(&found, expected, "{shape:?}, {mode:?}, left to right {left_to_right}");
                assert!(!found.contains(&s.outside));
            }
        }
    }
    assert!(Containment::FullyInside.fully(false));
    assert!(!Containment::PartiallyInside.fully(true));
    assert!(Containment::ByDirection.fully(true));
    assert!(!Containment::ByDirection.fully(false));
    assert_eq!(Containment::default(), Containment::ByDirection);
}

/// SEL-003: the rotated rectangle stands on the base edge from its first
/// to its second point and reaches to the side of the third point, as far
/// as that point lies from the base edge's line.
#[test]
fn a_rotated_rectangle_stands_on_its_base_edge_and_reaches_to_the_third_point() {
    let shape = SelectionShape::rotated_rect(DVec2::new(1.0, 1.0), DVec2::new(3.0, 3.0), DVec2::new(0.0, 4.0));
    let SelectionShape::RotatedRect(corners) = shape else {
        panic!("{shape:?}")
    };
    let expected = [(1.0, 1.0), (3.0, 3.0), (1.0, 5.0), (-1.0, 3.0)];
    for (corner, (x, y)) in corners.iter().zip(expected) {
        assert!(corner.distance(DVec2::new(x, y)) < 1e-12, "{corners:?}");
    }
    // The third point on the other side reaches the other way.
    let SelectionShape::RotatedRect(other) =
        SelectionShape::rotated_rect(DVec2::new(1.0, 1.0), DVec2::new(3.0, 3.0), DVec2::new(4.0, 0.0))
    else {
        unreachable!()
    };
    assert!(other[2].distance(DVec2::new(5.0, 1.0)) < 1e-12, "{other:?}");
}

/// SEL-003: a rotated rectangle along a diagonal wall takes it fully inside,
/// which no axis-aligned rectangle does without also taking the wall beside
/// it; a concave polygon takes fully inside only what avoids its notch,
/// although the ends of a wall across the notch lie inside.
#[test]
fn rotated_rectangles_and_concave_polygons_follow_their_outline() {
    let mut project = default_metric_project();
    let ground = project.storeys.ground();
    let diagonal = project.new_wall(ground, DVec2::new(2.0, 2.0), DVec2::new(6.0, 6.0), 0);
    let beside = project.new_wall(ground, DVec2::new(5.0, 2.0), DVec2::new(6.0, 2.0), 1);
    let across = project.new_wall(ground, DVec2::new(11.0, 9.0), DVec2::new(15.0, 9.0), 2);
    let [diagonal, beside, across] = add(&mut project, vec![diagonal, beside, across])[..] else {
        unreachable!()
    };
    let plan = plan_of(&project, ground);

    // A strip 1.6 m wide along the diagonal wall.
    let strip = SelectionShape::rotated_rect(DVec2::new(1.5, 1.5), DVec2::new(6.5, 6.5), DVec2::new(1.0, 3.0));
    assert_eq!(caught(&plan, &strip, true), set(&[diagonal]));
    let around = SelectionShape::Rect(DVec2::new(1.5, 1.5), DVec2::new(6.5, 6.5));
    assert_eq!(caught(&plan, &around, true), set(&[diagonal, beside]));

    // A U opening north whose notch from x 12 to 14 reaches down to y 8.
    let u = SelectionShape::Polygon(
        [
            (10.0, 6.0),
            (16.0, 6.0),
            (16.0, 12.0),
            (14.0, 12.0),
            (14.0, 8.0),
            (12.0, 8.0),
            (12.0, 12.0),
            (10.0, 12.0),
        ]
        .map(|(x, y)| DVec2::new(x, y))
        .to_vec(),
    );
    assert!(caught(&plan, &u, true).is_empty(), "the wall crosses the notch");
    assert_eq!(caught(&plan, &u, false), set(&[across]));
    let notch = SelectionShape::Polygon(rectangle(DVec2::new(12.5, 8.5), DVec2::new(13.5, 11.0)));
    assert_eq!(caught(&plan, &notch, false), set(&[across]), "a shape across the wall");
}

/// SEL-003: a space is caught by its boundary, as a click picks it (SEL-001):
/// a shape inside the room, away from the boundary, catches nothing; the
/// polygon path agrees with the rectangle.
#[test]
fn a_space_is_caught_by_its_boundary_in_every_shape() {
    let project = samples::two_storey_shell_with_spaces();
    let ground = project.storeys.ground();
    let plan = plan_of(&project, ground);
    let space = plan.stamps[0].element;
    let shapes = |lo: DVec2, hi: DVec2| [SelectionShape::Rect(lo, hi), SelectionShape::Polygon(rectangle(lo, hi))];
    for shape in shapes(DVec2::new(-1.0, -1.0), DVec2::new(13.0, 10.0)) {
        assert!(caught(&plan, &shape, true).contains(&space), "{shape:?}");
    }
    for shape in shapes(DVec2::new(1.0, 1.0), DVec2::new(2.0, 2.0)) {
        assert!(!caught(&plan, &shape, false).contains(&space), "{shape:?}");
    }
    for shape in shapes(DVec2::new(11.6, 4.0), DVec2::new(13.0, 5.0)) {
        assert!(caught(&plan, &shape, false).contains(&space), "{shape:?}");
        assert!(!caught(&plan, &shape, true).contains(&space), "{shape:?}");
    }
}

/// The area selection by an axis-aligned rectangle before SEL-003's shapes
/// (`PlanDrawing::in_rect` of archicraft-d9wz.2), kept here as the
/// reference: an element by its lines, all inside or one inside or crossing
/// the rectangle's edges, or, partially, by the rectangle's centre inside
/// one of its cut regions; a space by its boundary.
fn todays_in_rect(plan: &PlanDrawing, min: DVec2, max: DVec2, fully: bool) -> BTreeSet<ElementId> {
    let inside = |p: DVec2| p.x >= min.x && p.x <= max.x && p.y >= min.y && p.y <= max.y;
    let crosses = |a: DVec2, b: DVec2, c: DVec2, d: DVec2| {
        let o = |p: DVec2, q: DVec2, r: DVec2| (q - p).perp_dot(r - p);
        let (d1, d2, d3, d4) = (o(c, d, a), o(c, d, b), o(a, b, c), o(a, b, d));
        (d1 > 0.0) != (d2 > 0.0) && (d3 > 0.0) != (d4 > 0.0)
    };
    let corners = rectangle(min, max);
    let by_lines = |segments: &[[DVec2; 2]]| {
        if segments.is_empty() {
            return false;
        }
        if fully {
            return segments.iter().flatten().all(|p| inside(*p));
        }
        segments.iter().flatten().any(|p| inside(*p))
            || segments
                .iter()
                .any(|[a, b]| (0..4).any(|i| crosses(*a, *b, corners[i], corners[(i + 1) % 4])))
    };
    let centre = (min + max) / 2.0;
    let centre = archicraft_geometry::geo::Coord {
        x: centre.x,
        y: centre.y,
    };
    let elements = plan
        .elements
        .iter()
        .filter(|e| by_lines(&e.segments()) || (!fully && e.cut.iter().any(|poly| poly.contains(&centre))))
        .map(|e| e.id);
    let spaces = plan
        .stamps
        .iter()
        .filter(|s| by_lines(&s.segments()))
        .map(|s| s.element);
    elements.chain(spaces).collect()
}

/// SEL-003, regression: with the defaults, the rectangle and the mode by
/// direction, an area selection on the samples catches what the rectangle
/// selection before SEL-003 caught, by a grid of drags in both directions
/// over each plan. The one difference is the slab: a rectangle that lies
/// within an element's footprint, touching none of its lines, now catches
/// it partially, as a click inside it picks it (SEL-002).
#[test]
fn the_default_rectangle_catches_what_the_rectangle_caught_before_on_the_samples() {
    let walls_and_slab = samples::storey_with_walls_and_slab();
    let shell = samples::two_storey_shell_with_spaces();
    let plans = [
        plan_of(&walls_and_slab, walls_and_slab.storeys.ground()),
        plan_of(&shell, shell.storeys.ground()),
        plan_of(&shell, shell.storeys.relative(shell.storeys.ground(), 1).unwrap().id),
    ];
    let (mut compared, mut caught_some, mut within_footprint) = (0, [false; 2], 0);
    for plan in &plans {
        let (lo, hi) = plan.bounds().unwrap();
        let (lo, hi) = (lo - DVec2::splat(1.0), hi + DVec2::splat(1.0));
        // Steps and sizes off the samples' grid of whole and quarter metres,
        // so that no rectangle edge runs along a line.
        let step = (hi - lo) / 7.0 + DVec2::splat(0.0137);
        for i in 0..8 {
            for j in 0..8 {
                let start = lo + DVec2::new(f64::from(i) * step.x, f64::from(j) * step.y);
                for size in [
                    DVec2::new(0.731, 0.517),
                    DVec2::new(3.173, 2.291),
                    DVec2::new(9.317, 7.123),
                ] {
                    let end = start + size;
                    for left_to_right in [true, false] {
                        // The drag's corners in its direction: a drag from
                        // right to left starts at the larger x.
                        let (from, to) = if left_to_right { (start, end) } else { (end, start) };
                        let fully = Containment::ByDirection.fully(left_to_right);
                        let found = caught(plan, &SelectionShape::Rect(from, to), fully);
                        let before = todays_in_rect(plan, start, end, fully);
                        let added: Vec<_> = found.difference(&before).collect();
                        let rect = Polygon::new(
                            LineString::from(rectangle(start, end).iter().map(|p| (p.x, p.y)).collect::<Vec<_>>()),
                            Vec::new(),
                        );
                        for id in &added {
                            let element = plan.element(**id).unwrap();
                            assert!(!fully, "{id:?} added in {start} {end}");
                            assert!(element.footprint.contains(&rect), "{id:?} added in {start} {end}");
                            within_footprint += 1;
                        }
                        assert!(
                            before.is_subset(&found),
                            "{before:?} {found:?} in {start} {end}, fully {fully}"
                        );
                        caught_some[usize::from(fully)] |= !found.is_empty();
                        compared += 1;
                    }
                }
            }
        }
    }
    assert_eq!(compared, 3 * 8 * 8 * 3 * 2);
    assert_eq!(caught_some, [true; 2], "both modes caught something");
    assert!(within_footprint > 0, "some rectangles lay within the slab");
}

/// NFR-PERF-005, SEL-003: an area selection takes effect on the frame its
/// drag or polygon ends. Over a whole storey of the RM-M-sized stand-in
/// (about 1,000 elements), a polygon, which takes the general path, finds
/// what it catches well within the 50 ms of pointer feedback, fully and
/// partially inside, each the fastest of three runs so that a busy machine
/// does not fail the test.
#[test]
fn a_polygon_over_a_storey_of_the_5000_stand_in_selects_within_50_ms() {
    let budget = std::time::Duration::from_millis(50);
    let project = samples::stand_in(5_000);
    let plan = plan_of(&project, project.storeys.ground());
    assert!(plan.elements.len() > 900, "{}", plan.elements.len());
    let (lo, hi) = plan.bounds().unwrap();
    let (lo, hi) = (lo - DVec2::ONE, hi + DVec2::ONE);
    // An octagon around the storey: each corner of its bounds cut off
    // within the 1 m margin.
    let cut = DVec2::splat(0.5);
    let octagon = SelectionShape::Polygon(vec![
        DVec2::new(lo.x + cut.x, lo.y),
        DVec2::new(hi.x - cut.x, lo.y),
        DVec2::new(hi.x, lo.y + cut.y),
        DVec2::new(hi.x, hi.y - cut.y),
        DVec2::new(hi.x - cut.x, hi.y),
        DVec2::new(lo.x + cut.x, hi.y),
        DVec2::new(lo.x, hi.y - cut.y),
        DVec2::new(lo.x, lo.y + cut.y),
    ]);
    for fully in [true, false] {
        let area = SelectionArea::new(&octagon, fully);
        let mut fastest = std::time::Duration::MAX;
        let mut found = 0;
        for _ in 0..3 {
            let start = std::time::Instant::now();
            found = plan.in_shape(&area).len();
            fastest = fastest.min(start.elapsed());
        }
        assert_eq!(found, plan.elements.len(), "fully {fully}");
        assert!(fastest < budget, "fully {fully}: {fastest:?}, more than {budget:?}");
    }
}
