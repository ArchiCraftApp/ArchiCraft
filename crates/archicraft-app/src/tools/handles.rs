//! Part handles and their hit test (EDT-008, EDT-009, ELM-013, SEL-008).
//!
//! A selected element shows a handle on every part it can be edited by: a
//! node and the middle of an edge of every outline ring, the outline's and
//! the holes' alike (SLB-003), and a wall's ends, the middle of its two
//! faces and of its reference line (WAL-033). Handles come from the model,
//! not from the plan drawing, so they are exact and cheap: which parts have
//! one, and of which class, is asked of the kind
//! ([`ElementKind::part_class`](archicraft_model::ElementKind::part_class)),
//! so the app names no kind's own part type and every polygon-based kind
//! gets the same handles (NFR-USE-002).
//!
//! The hit test finds the handle under a point within the snap radius
//! (Appendix D.1) in model coordinates. Where handles overlap, the class
//! decides ([`PartClass`]'s order: node, wall end, edge, wall face, wall
//! body, the node-before-edge rule of INP-009), then the distance. The
//! views draw the handles ([`crate::views::handles`]); the edit palette and
//! dragging use the hit test (archicraft-yaln.2, archicraft-yaln.3).

use archicraft_model::glam::DVec2;
use archicraft_model::{ElementId, PartClass, PartRef, PartTarget, Project};

use crate::views::handles::HandleStyle;

/// Above this many handles a selection shows only its outlines, so that a
/// large selection does not stall the frame.
pub const MAX_HANDLES: usize = 2_000;

/// One handle of a selected element: the part it stands for, its class and
/// its plan position (EDT-008, SEL-008).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Handle {
    pub element: ElementId,
    pub part: PartRef,
    pub class: PartClass,
    /// The part's anchor in plan coordinates, in metres: a node's point,
    /// the middle of an edge, a face or a reference line.
    pub at: DVec2,
    /// The direction of an edge, a face or a reference line from its start
    /// to its end as a unit vector; `None` for a node.
    pub dir: Option<DVec2>,
    pub style: HandleStyle,
}

impl Handle {
    /// The part the handle stands for, as a command addresses it.
    pub fn target(&self) -> PartTarget {
        PartTarget {
            element: self.element,
            part: self.part,
        }
    }
}

/// The handles of the elements `ids`, which are the selected ones the view
/// shows, in their order: one at the anchor of every part with a handle
/// class, in the kind's part order; ghosted for a locked element (ELM-013).
/// Empty when the selection would have more than [`MAX_HANDLES`] handles:
/// then only its outlines are drawn.
pub fn selection_handles(project: &Project, ids: impl IntoIterator<Item = ElementId>) -> Vec<Handle> {
    let mut handles = Vec::new();
    for element in ids.into_iter().filter_map(|id| project.element(id)) {
        let style = if project.lock_cause(element).is_some() {
            HandleStyle::Ghosted
        } else {
            HandleStyle::Active
        };
        for part in element.kind.part_refs() {
            let Some(class) = element.kind.part_class(&part) else {
                continue;
            };
            let Some(at) = element.kind.part_anchor(&part) else {
                continue;
            };
            let dir = match element.kind.part_outline(&part).as_deref() {
                Some([start, .., end]) => (*end - *start).try_normalize(),
                _ => None,
            };
            if handles.len() == MAX_HANDLES {
                return Vec::new();
            }
            handles.push(Handle {
                element: element.id,
                part,
                class,
                at,
                dir: dir.filter(|_| !class.is_node()),
                style,
            });
        }
    }
    handles
}

/// The handle hit at the plan point `p` (EDT-008, EDT-009): of the handles
/// within `radius` metres, the snap radius through the view's model per
/// pixel (Appendix D.1), the one of the first class in hit precedence
/// ([`PartClass`]), and of those the nearest. Ghosted handles are hit too,
/// so that a locked element can tell why it cannot be edited.
pub fn hit(handles: &[Handle], p: DVec2, radius: f64) -> Option<&Handle> {
    handles
        .iter()
        .map(|h| (h, h.at.distance(p)))
        .filter(|(_, d)| *d <= radius)
        .min_by(|(a, da), (b, db)| a.class.cmp(&b.class).then(da.total_cmp(db)))
        .map(|(h, _)| h)
}

#[cfg(test)]
mod tests {
    use archicraft_model::template::default_metric_project;
    use archicraft_model::{Command, Element, History, KindPart, ReferenceLine, WallPart, WallSide};

    use super::*;

    /// A project with `elements` added.
    fn with(mut project: Project, elements: Vec<Element>) -> Project {
        History::default()
            .execute(&mut project, Command::AddElements(elements))
            .unwrap_or_else(|e| panic!("{e:?}"));
        project
    }

    fn square(x0: f64, y0: f64, side: f64) -> Vec<DVec2> {
        vec![
            DVec2::new(x0, y0),
            DVec2::new(x0 + side, y0),
            DVec2::new(x0 + side, y0 + side),
            DVec2::new(x0, y0 + side),
        ]
    }

    fn midpoints(points: &[DVec2]) -> Vec<DVec2> {
        (0..points.len())
            .map(|i| (points[i] + points[(i + 1) % points.len()]) / 2.0)
            .collect()
    }

    fn contains(points: &[DVec2], p: DVec2) -> bool {
        points.iter().any(|q| q.distance(p) < 1e-9)
    }

    /// ELM-013, SEL-008, EDT-008, SLB-003: a slab's handles are the nodes
    /// and the edge midpoints of its outline and of its hole, all active
    /// while it is not locked; a wall that is not selected has none.
    #[test]
    fn a_slabs_handles_are_the_nodes_and_edge_midpoints_of_every_ring() {
        let project = default_metric_project();
        let storey = project.storeys.ground();
        let slab = project.new_slab(storey, square(0.0, 0.0, 6.0), vec![square(2.0, 2.0, 1.0)], 0);
        let wall = project.new_wall(storey, DVec2::new(0.0, 8.0), DVec2::new(4.0, 8.0), 0);
        let slab_id = slab.id;
        let project = with(project, vec![slab, wall]);

        let handles = selection_handles(&project, [slab_id]);
        assert!(handles.iter().all(|h| h.element == slab_id));
        assert!(handles.iter().all(|h| h.style == HandleStyle::Active));
        let of = |class: PartClass, ring: u16| -> Vec<DVec2> {
            handles
                .iter()
                .filter(|h| {
                    h.class == class
                        && matches!(h.part, PartRef::Node { ring: r, .. } | PartRef::Edge { ring: r, .. } if r == ring)
                })
                .map(|h| h.at)
                .collect()
        };
        for (ring, points) in [(0, square(0.0, 0.0, 6.0)), (1, square(2.0, 2.0, 1.0))] {
            let nodes = of(PartClass::Node, ring);
            let edges = of(PartClass::Edge, ring);
            assert_eq!(nodes.len(), 4, "ring {ring}: {nodes:?}");
            assert_eq!(edges.len(), 4, "ring {ring}: {edges:?}");
            for p in &points {
                assert!(contains(&nodes, *p), "{p} in {nodes:?}");
            }
            for p in midpoints(&points) {
                assert!(contains(&edges, p), "{p} in {edges:?}");
            }
        }
        assert_eq!(handles.len(), 16);
        for h in &handles {
            assert_eq!(h.dir.is_some(), h.class == PartClass::Edge, "{h:?}");
            assert!(h.dir.is_none_or(|d| (d.length() - 1.0).abs() < 1e-9));
        }
    }

    /// WAL-033, EDT-009: a wall's handles are its ends, its reference
    /// line's middle and its faces' middles; the skins have none.
    #[test]
    fn a_walls_handles_are_its_ends_its_faces_and_its_reference_line() {
        let project = default_metric_project();
        let storey = project.storeys.ground();
        let mut wall = project.new_wall(storey, DVec2::new(1.0, 2.0), DVec2::new(5.0, 2.0), 0);
        let w = wall.as_wall_mut().unwrap_or_else(|| panic!("a wall"));
        w.thickness = 0.3;
        w.reference_line = ReferenceLine::Center;
        let id = wall.id;
        let project = with(project, vec![wall]);

        let handles = selection_handles(&project, [id]);
        let got: Vec<(PartClass, DVec2)> = handles.iter().map(|h| (h.class, h.at)).collect();
        let face = |side| PartRef::Kind(KindPart::from(WallPart::Face { side }));
        assert_eq!(
            handles.iter().map(|h| h.part).collect::<Vec<_>>(),
            [
                PartRef::Node { ring: 0, index: 0 },
                PartRef::Node { ring: 0, index: 1 },
                PartRef::Edge { ring: 0, index: 0 },
                face(WallSide::Exterior),
                face(WallSide::Interior),
            ],
            "{got:?}"
        );
        let expected = [
            (PartClass::WallEnd, DVec2::new(1.0, 2.0)),
            (PartClass::WallEnd, DVec2::new(5.0, 2.0)),
            (PartClass::WallBody, DVec2::new(3.0, 2.0)),
            (PartClass::WallFace, DVec2::new(3.0, 1.85)),
            (PartClass::WallFace, DVec2::new(3.0, 2.15)),
        ];
        for ((class, at), (want_class, want_at)) in got.iter().zip(expected) {
            assert_eq!(*class, want_class);
            assert!(at.distance(want_at) < 1e-9, "{at} for {want_at}");
        }
        for h in &handles[2..] {
            assert!(h.dir.is_some_and(|d| d.distance(DVec2::X) < 1e-9), "{h:?}");
        }
        assert!(handles[..2].iter().all(|h| h.dir.is_none()));
    }

    /// ELM-013: a deselected element has no handles, a locked one has
    /// ghosted handles, and so has one on a locked layer.
    #[test]
    fn only_selected_elements_have_handles_ghosted_when_locked() {
        let project = default_metric_project();
        let storey = project.storeys.ground();
        let a = project.new_wall(storey, DVec2::ZERO, DVec2::new(4.0, 0.0), 0);
        let mut b = project.new_wall(storey, DVec2::new(0.0, 3.0), DVec2::new(4.0, 3.0), 1);
        b.locked = true;
        let (a_id, b_id, layer) = (a.id, b.id, a.layer);
        let mut project = with(project, vec![a, b]);

        assert!(selection_handles(&project, []).is_empty(), "nothing selected");
        let handles = selection_handles(&project, [a_id]);
        assert_eq!(handles.len(), 5);
        assert!(
            handles
                .iter()
                .all(|h| h.style == HandleStyle::Active && h.element == a_id)
        );
        let ends: Vec<_> = handles.iter().filter(|h| h.class.is_node()).map(|h| h.at).collect();
        assert_eq!(ends, [DVec2::ZERO, DVec2::new(4.0, 0.0)]);
        let handles = selection_handles(&project, [b_id]);
        assert_eq!(handles.len(), 5);
        assert!(
            handles
                .iter()
                .all(|h| h.style == HandleStyle::Ghosted && h.element == b_id)
        );

        let at = project
            .layers
            .iter()
            .position(|l| l.id == layer)
            .unwrap_or_else(|| panic!("layer"));
        project.layers[at].locked = true;
        let handles = selection_handles(&project, [a_id]);
        assert!(
            handles.iter().all(|h| h.style == HandleStyle::Ghosted),
            "on a locked layer"
        );
    }

    /// A selection of more than 2,000 handles shows only its outlines: no
    /// handle is laid out at all, so a large selection does not stall the
    /// frame; 2,000 handles are still drawn.
    #[test]
    fn above_the_cap_only_outlines_are_drawn() {
        let project = default_metric_project();
        let storey = project.storeys.ground();
        // Five handles a wall: 400 walls make exactly the cap.
        let walls: Vec<Element> = (0..=MAX_HANDLES / 5)
            .map(|i| {
                let y = i as f64;
                project.new_wall(storey, DVec2::new(0.0, y), DVec2::new(1.0, y), i as u32)
            })
            .collect();
        let ids: Vec<ElementId> = walls.iter().map(|w| w.id).collect();
        let project = with(project, walls);

        let (last, at_cap) = ids.split_last().unwrap_or_else(|| panic!("walls"));
        assert_eq!(selection_handles(&project, [*last]).len(), 5);
        assert_eq!(selection_handles(&project, at_cap.iter().copied()).len(), MAX_HANDLES);
        assert!(selection_handles(&project, ids.iter().copied()).is_empty());
    }

    /// EDT-008, EDT-009, INP-009: the hit test finds handles within the
    /// radius only; where handles overlap, a node wins over a wall end, a
    /// wall end over an edge, an edge over a face and a face over a wall's
    /// body, whatever their distance; within a class the nearest wins.
    #[test]
    fn the_hit_test_follows_the_class_precedence_within_the_radius() {
        let id = ElementId::new();
        let handle = |class, x: f64| Handle {
            element: id,
            part: PartRef::Node { ring: 0, index: 0 },
            class,
            at: DVec2::new(x, 0.0),
            dir: None,
            style: HandleStyle::Active,
        };
        let classes = [
            PartClass::WallBody,
            PartClass::WallFace,
            PartClass::Edge,
            PartClass::WallEnd,
            PartClass::Node,
        ];
        // Each class a little farther away than the one it beats.
        let mut handles: Vec<Handle> = (0..)
            .zip(classes)
            .map(|(i, c)| handle(c, 0.01 * f64::from(i)))
            .collect();
        let radius = 0.1;
        for expected in classes.iter().rev() {
            let got = hit(&handles, DVec2::ZERO, radius).map(|h| h.class);
            assert_eq!(got, Some(*expected));
            handles.retain(|h| h.class != *expected);
        }
        assert!(hit(&handles, DVec2::ZERO, radius).is_none());

        let handles = [handle(PartClass::Edge, 0.05), handle(PartClass::Edge, -0.02)];
        assert_eq!(hit(&handles, DVec2::ZERO, radius).map(|h| h.at.x), Some(-0.02));
        assert!(hit(&handles, DVec2::new(0.2, 0.0), radius).is_none(), "outside");
        assert_eq!(
            hit(&handles, DVec2::new(0.15, 0.0), radius).map(|h| h.at.x),
            Some(0.05),
            "on the radius"
        );
    }

    /// The hit test reaches the parts of a real selection: a slab's node at
    /// its corner, an edge at its middle and a hole's node at its corner;
    /// nothing of an unselected element.
    #[test]
    fn the_hit_test_reaches_the_parts_of_selected_elements_only() {
        let project = default_metric_project();
        let storey = project.storeys.ground();
        let slab = project.new_slab(storey, square(0.0, 0.0, 6.0), vec![square(2.0, 2.0, 1.0)], 0);
        let wall = project.new_wall(storey, DVec2::new(0.0, 8.0), DVec2::new(4.0, 8.0), 0);
        let slab_id = slab.id;
        let project = with(project, vec![slab, wall]);
        let handles = selection_handles(&project, [slab_id]);
        let radius = 8.0 / 64.0;

        let corner = hit(&handles, DVec2::new(6.05, 0.02), radius).unwrap_or_else(|| panic!("a node"));
        assert_eq!(corner.class, PartClass::Node);
        assert_eq!(corner.at, DVec2::new(6.0, 0.0));
        let edge = hit(&handles, DVec2::new(3.0, 0.05), radius).unwrap_or_else(|| panic!("an edge"));
        assert_eq!(edge.class, PartClass::Edge);
        assert_eq!(edge.target().element, slab_id);
        let hole = hit(&handles, DVec2::new(3.0, 3.0), radius).unwrap_or_else(|| panic!("a hole node"));
        assert!(matches!(hole.part, PartRef::Node { ring: 1, .. }), "{hole:?}");
        assert!(
            hit(&handles, DVec2::new(2.0, 8.0), radius).is_none(),
            "the unselected wall"
        );
    }
}
