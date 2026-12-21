//! An offset copy of a chain of walls stays a joined chain (EDT-023): the
//! junctions of the copies resolve from reference-line contact as the
//! source ring's do (WAL-020).

#![allow(clippy::unwrap_used)]

use archicraft_geometry::evaluate::wall_inputs;
use archicraft_geometry::wall::footprints;
use archicraft_model::glam::DVec2;
use archicraft_model::{Command, ElementId, History, JOIN_TOLERANCE, samples};

/// EDT-023: offset-copying the exterior ring of `storey_with_walls_and_slab`
/// by 0.3 m towards the interior gives four walls whose footprints resolve an
/// L junction at every corner: no end is square, and the corners of each
/// copy's end are bitwise those of the next copy's start, so the copied ring
/// is closed.
#[test]
fn the_offset_copy_of_a_ring_resolves_an_l_junction_at_every_corner() {
    let mut project = samples::storey_with_walls_and_slab();
    let ring: Vec<ElementId> = project
        .elements
        .values()
        .filter(|e| e.as_wall().is_some())
        .map(|e| e.id)
        .collect();
    assert_eq!(ring.len(), 4);
    let new_ids: Vec<ElementId> = ring.iter().map(|_| ElementId::new()).collect();
    History::default()
        .execute(
            &mut project,
            Command::OffsetCopy {
                sources: ring,
                distance: 0.3,
                new_ids: new_ids.clone(),
            },
        )
        .unwrap();

    let walls = wall_inputs(&project);
    let joined = footprints(&walls);
    let copies: Vec<_> = new_ids
        .iter()
        .map(|id| walls.iter().find(|w| w.id == *id).unwrap())
        .collect();
    for (k, copy) in copies.iter().enumerate() {
        // A wall on its own has square ends.
        let square = footprints(std::slice::from_ref(*copy))[&copy.id];
        let footprint = joined[&copy.id];
        // Footprint corners: start exterior, end exterior, end interior,
        // start interior.
        for (at_end, corners) in [(false, [0, 3]), (true, [1, 2])] {
            assert!(
                corners
                    .iter()
                    .any(|&c| footprint[c].distance(square[c]) > JOIN_TOLERANCE),
                "copy {k}: the {} is square",
                if at_end { "end" } else { "start" }
            );
        }
        let next = joined[&copies[(k + 1) % copies.len()].id];
        let bits = |p: DVec2| p.to_array();
        assert_eq!(bits(footprint[1]), bits(next[0]), "copy {k}: exterior corner");
        assert_eq!(bits(footprint[2]), bits(next[3]), "copy {k}: interior corner");
    }
}
