//! Memory of saving and opening (NFR-SEC-003, archicraft-4rrc): the writer
//! holds the output and one node at a time, the reader the file's bytes and
//! one attribute that it reads at a time as a JSON tree of the members it
//! reads (archicraft-rvz9c), never a tree of the whole file, validation
//! checks attribute values without trees (archicraft-k9w2) and a migration
//! parses only the attributes it changes (archicraft-uvi9j), so a valid
//! project that saves to tens of megabytes does not need gigabytes.
//! docs/testing.md (Fuzzing) records the measurements of the full-size input
//! (`examples/memory.rs`).

mod memory_probe;

use std::sync::Mutex;

use archicraft_geometry::ModelGeometry;
use archicraft_ifcx::alpha::schema::FORMAT_VERSION;
use archicraft_ifcx::{Severity, WriteOptions, validate};
use memory_probe::CountingAllocator;

#[global_allocator]
static HEAP: CountingAllocator = CountingAllocator;

/// The allocator counts every thread: tests in this file measure one at a
/// time.
static MEASURING: Mutex<()> = Mutex::new(());

/// Slabs in the input: enough for a file of several megabytes, so that the
/// fixed costs of a save do not hide how it grows.
const SLABS: usize = 30;

/// The largest peak heap of a save, as a multiple of the bytes it writes.
/// The output buffer alone takes up to three times its length while it grows
/// (a doubling reallocation holds the old and the new block); a JSON tree of
/// the whole file took more than thirty times.
const SAVE_FACTOR: usize = 4;

/// The largest peak heap of a load, beyond the file's bytes that the caller
/// holds, as a multiple of the file's size. The container and the flattened
/// nodes take a few percent of the file; the attribute values are checked
/// while they are read, without a JSON tree of any (archicraft-k9w2), and
/// the reader parses only the attributes it reads, one element at a time.
/// Trees of the whole file took more than fifty times the file, a tree of
/// the one attribute being checked about once the file.
const LOAD_FACTOR: usize = 1;

/// Points of the body mesh in the file of one large attribute: more than
/// 20 MB of text.
const MESH_POINTS: usize = 450_000;

/// The size of the file of one large attribute ([`memory_probe::large_mesh`]),
/// at least: nearly all of it is the attribute's text, since the golden file
/// around it has less than 27 KB.
const LARGE_ATTRIBUTE: usize = 20_000_000;

fn options() -> WriteOptions {
    WriteOptions {
        author: "Test".into(),
        timestamp: "2026-10-21T12:00:00Z".into(),
        data_version: 1,
    }
}

/// NFR-SEC-003: saving the archicraft-4rrc input, compact and indented, needs
/// a peak heap of at most a small multiple of the file it writes, beyond the
/// project and its geometry that the application holds anyway.
#[test]
fn saving_needs_a_small_multiple_of_the_file_size() {
    let _serial = MEASURING.lock().unwrap_or_else(|e| e.into_inner());
    let input = memory_probe::many_slabs(SLABS);
    let outcome = archicraft_ifcx::load(&input).expect("the input loads");
    assert_eq!(outcome.project.elements.len(), 5 + SLABS);
    let geometry = ModelGeometry::evaluate(&outcome.project);
    assert!(geometry.problems.is_empty(), "{:?}", geometry.problems);
    for pretty in [false, true] {
        let before = memory_probe::start();
        let (bytes, warnings) = archicraft_ifcx::save(&outcome.project, &geometry, &options(), pretty);
        let peak = memory_probe::peak() - before;
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(bytes.len() > 3_000_000, "the input saves to only {} bytes", bytes.len());
        assert!(
            peak <= SAVE_FACTOR * bytes.len(),
            "saving {} bytes (indented: {pretty}) needed a peak of {peak} bytes, {:.1} times the file",
            bytes.len(),
            peak as f64 / bytes.len() as f64
        );
    }
}

/// The compact file of the archicraft-4rrc input, saved with its meshes.
fn saved_input() -> Vec<u8> {
    let input = memory_probe::many_slabs(SLABS);
    let outcome = archicraft_ifcx::load(&input).expect("the input loads");
    let geometry = ModelGeometry::evaluate(&outcome.project);
    let (bytes, warnings) = archicraft_ifcx::save(&outcome.project, &geometry, &options(), false);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(bytes.len() > 3_000_000, "the input saves to only {} bytes", bytes.len());
    bytes
}

/// NFR-SEC-003: opening the saved archicraft-4rrc input needs a peak heap of
/// at most a small multiple of the file, beyond the bytes read from disk:
/// the attribute values stay raw text until they are read, one at a time.
#[test]
fn loading_needs_a_small_multiple_of_the_file_size() {
    let _serial = MEASURING.lock().unwrap_or_else(|e| e.into_inner());
    let bytes = saved_input();
    let before = memory_probe::start();
    let outcome = archicraft_ifcx::load(&bytes).expect("the saved input loads");
    let peak = memory_probe::peak() - before;
    assert_eq!(outcome.project.elements.len(), 5 + SLABS);
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert!(
        peak <= LOAD_FACTOR * bytes.len(),
        "loading {} bytes needed a peak of {peak} bytes, {:.2} times the file",
        bytes.len(),
        peak as f64 / bytes.len() as f64
    );
}

/// NFR-SEC-003: rejecting a damaged file needs no more memory than opening
/// it, wherever the damage is: the message is found without holding the
/// file's attributes as trees.
#[test]
fn rejecting_a_damaged_file_needs_a_small_multiple_of_the_file_size() {
    let _serial = MEASURING.lock().unwrap_or_else(|e| e.into_inner());
    let bytes = saved_input();
    let last_number = bytes.iter().rposition(u8::is_ascii_digit).expect("a number");
    let mut out_of_range = bytes.clone();
    out_of_range.splice(last_number..=last_number, *b"1e400");
    let mut trailing = bytes.clone();
    trailing.push(b'x');
    let damaged = [(out_of_range, "number out of range"), (trailing, "trailing characters")];
    for (damaged, message) in damaged {
        let before = memory_probe::start();
        let problem = archicraft_ifcx::load(&damaged).expect_err("the damaged file is rejected");
        let peak = memory_probe::peak() - before;
        assert!(problem.message.to_string().contains(message), "{problem}");
        assert!(
            peak <= LOAD_FACTOR * damaged.len(),
            "rejecting {} bytes ({message}) needed a peak of {peak} bytes, {:.2} times the file",
            damaged.len(),
            peak as f64 / damaged.len() as f64
        );
    }
}

/// NFR-SEC-003: validation checks a raw attribute value while it reads it,
/// without a JSON tree of it: a body mesh of more than 20 MB of text is
/// validated in a peak heap of at most a hundredth of its text above what
/// validating the same file without the mesh needs, where its tree took
/// about eighteen times its text. The baseline, the file's declarations and
/// nodes, grows with the declared `archicraft::` schema, not with the
/// attribute, so it is measured rather than budgeted.
#[test]
fn validating_a_large_attribute_builds_no_tree_of_it() {
    let _serial = MEASURING.lock().unwrap_or_else(|e| e.into_inner());
    let bytes = memory_probe::large_mesh(MESH_POINTS);
    assert!(bytes.len() > LARGE_ATTRIBUTE, "the file has only {} bytes", bytes.len());
    let file = validate::parse_raw(&bytes).expect("the file parses");
    // The bundled schemas are parsed once, on first use.
    let golden = golden_compact();
    let small = validate::parse_raw(&golden).expect("parses");
    assert!(validate::validate(&small).is_empty());
    let before = memory_probe::start();
    assert!(validate::validate(&small).is_empty());
    let baseline = memory_probe::peak() - before;
    let before = memory_probe::start();
    let problems = validate::validate(&file);
    let peak = memory_probe::peak() - before;
    assert!(problems.is_empty(), "{problems:?}");
    let above = peak.saturating_sub(baseline);
    assert!(
        above <= bytes.len() / 100,
        "validating {} bytes needed a peak of {peak} bytes, {above} above the {baseline} of the file without the \
         mesh, {:.3} times the file",
        bytes.len(),
        above as f64 / bytes.len() as f64
    );
}

/// The golden file `walls-and-slab.ifcx`, compact.
fn golden_compact() -> Vec<u8> {
    memory_probe::many_slabs(0)
}

/// NFR-SEC-003: opening a file whose one attribute, a body mesh, has more
/// than 20 MB of text needs a peak heap of at most [`LOAD_FACTOR`] times the
/// file beyond its bytes: validation reads it without a tree, and the reader
/// never reads it.
#[test]
fn loading_a_file_with_one_large_attribute_builds_no_tree_of_it() {
    let _serial = MEASURING.lock().unwrap_or_else(|e| e.into_inner());
    let bytes = memory_probe::large_mesh(MESH_POINTS);
    assert!(bytes.len() > LARGE_ATTRIBUTE, "the file has only {} bytes", bytes.len());
    let before = memory_probe::start();
    let outcome = archicraft_ifcx::load(&bytes).expect("the file loads");
    let peak = memory_probe::peak() - before;
    assert_eq!(outcome.project.elements.len(), 5);
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    assert!(
        peak <= LOAD_FACTOR * bytes.len(),
        "loading {} bytes needed a peak of {peak} bytes, {:.3} times the file",
        bytes.len(),
        peak as f64 / bytes.len() as f64
    );
}

/// NFR-SEC-003: opening a file whose attribute that the reader reads, a
/// wall's parameters, the project or a material record in it, has a member
/// that no schema declares, a body mesh of more than 20 MB of text, needs a
/// peak heap of at most [`LOAD_FACTOR`] times the file beyond its bytes, and
/// the project read is the one without that member: the reader skips the
/// members it does not read without a tree of them (archicraft-rvz9c), where
/// it parsed the whole attribute before.
#[test]
fn loading_a_file_with_a_large_unread_member_builds_no_tree_of_it() {
    let _serial = MEASURING.lock().unwrap_or_else(|e| e.into_inner());
    let plain = archicraft_ifcx::load(&golden_compact()).expect("the golden file loads");
    let places = [
        ("archicraft::wall", ""),
        ("archicraft::project", ""),
        ("archicraft::project", "/materials/0"),
    ];
    for (id, pointer) in places {
        let bytes = memory_probe::unread_member(id, pointer, MESH_POINTS);
        assert!(bytes.len() > LARGE_ATTRIBUTE, "the file has only {} bytes", bytes.len());
        let before = memory_probe::start();
        let outcome = archicraft_ifcx::load(&bytes).expect("the file loads");
        let peak = memory_probe::peak() - before;
        assert!(outcome.problems.is_empty(), "{id}{pointer}: {:?}", outcome.problems);
        assert_eq!(outcome.project, plain.project, "{id}{pointer}");
        assert!(
            peak <= LOAD_FACTOR * bytes.len(),
            "loading {} bytes with a large member in {id}{pointer} needed a peak of {peak} bytes, {:.3} times the \
             file",
            bytes.len(),
            peak as f64 / bytes.len() as f64
        );
    }
}

/// NFR-SEC-003, IFX-062: opening a file of format 1 whose one attribute, a
/// body mesh, has more than 20 MB of text runs every migration step and
/// needs a peak heap of at most [`LOAD_FACTOR`] times the file beyond its
/// bytes: the migration parses only the attributes its steps change, the
/// project among them, and no step changes a mesh, so the mesh stays raw text
/// (archicraft-uvi9j).
#[test]
fn migrating_a_file_with_one_large_attribute_builds_no_tree_of_it() {
    let _serial = MEASURING.lock().unwrap_or_else(|e| e.into_inner());
    let bytes = memory_probe::large_mesh_of_format_1(MESH_POINTS);
    assert!(bytes.len() > LARGE_ATTRIBUTE, "the file has only {} bytes", bytes.len());
    let before = memory_probe::start();
    let outcome = archicraft_ifcx::load(&bytes).expect("the file loads");
    let peak = memory_probe::peak() - before;
    let migrated = outcome.migrated.as_ref().expect("the file is migrated");
    assert_eq!((migrated.from, migrated.to), (1, FORMAT_VERSION), "{migrated:?}");
    assert_eq!(outcome.project.elements.len(), 12);
    assert!(
        outcome.problems.iter().all(|p| p.severity == Severity::Info),
        "{:?}",
        outcome.problems
    );
    assert!(
        peak <= LOAD_FACTOR * bytes.len(),
        "migrating and loading {} bytes needed a peak of {peak} bytes, {:.3} times the file",
        bytes.len(),
        peak as f64 / bytes.len() as f64
    );
}
