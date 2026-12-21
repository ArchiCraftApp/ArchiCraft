//! Module layout of the element kinds (SRS 3.2, ELM-011, ELM-006): each kind
//! is one module under `src/kinds/` holding its parameter payload, while
//! `element.rs` keeps only the kind-independent element envelope.

use std::fs;
use std::path::Path;

use archicraft_model::{ReferenceLine, Slab, SlabReference, Wall};

fn source(relative: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(relative);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// True if `source` defines the item, for example `pub struct Wall`.
fn defines(source: &str, item: &str) -> bool {
    source.lines().any(|line| {
        line.trim_start()
            .strip_prefix(item)
            .is_some_and(|rest| rest.starts_with([' ', '{', '(', '<', ':']))
    })
}

/// The wall and slab payloads live in their kind modules, and `element.rs`
/// keeps the envelope (Element, IfcClass, Position, TopLink).
#[test]
fn kind_payloads_live_in_their_kind_modules() {
    let element = source("element.rs");
    let wall = source("kinds/wall.rs");
    let slab = source("kinds/slab.rs");
    for item in ["pub struct Wall", "pub enum ReferenceLine"] {
        assert!(defines(&wall, item), "kinds/wall.rs must define `{item}`");
        assert!(!defines(&element, item), "element.rs must not define `{item}`");
        assert!(!defines(&slab, item), "kinds/slab.rs must not define `{item}`");
    }
    for item in ["pub struct Slab", "pub enum SlabReference"] {
        assert!(defines(&slab, item), "kinds/slab.rs must define `{item}`");
        assert!(!defines(&element, item), "element.rs must not define `{item}`");
        assert!(!defines(&wall, item), "kinds/wall.rs must not define `{item}`");
    }
    for item in [
        "pub struct Element",
        "pub enum IfcClass",
        "pub enum Position",
        "pub enum TopLink",
    ] {
        assert!(defines(&element, item), "element.rs must keep `{item}`");
    }
}

/// `ElementKind`, `KindTag` and the registry are generated in `kinds/mod.rs`
/// from one `kinds!` invocation that lists every kind once (SRS 3.2,
/// ELM-011), so adding a kind is one module plus one line.
#[test]
fn element_kinds_are_generated_from_one_list() {
    let element = source("element.rs");
    let kinds = source("kinds/mod.rs");
    for item in ["pub enum ElementKind", "pub enum KindTag", "pub static KINDS"] {
        assert!(defines(&kinds, item), "kinds/mod.rs must generate `{item}`");
        assert!(!defines(&element, item), "element.rs must not define `{item}`");
    }
    let invocation = kinds
        .split_once("\nkinds! {")
        .and_then(|(_, rest)| rest.split_once("\n}"))
        .map(|(list, _)| list)
        .expect("kinds/mod.rs must invoke `kinds! { … }`");
    for (module, payload) in [("wall", "Wall"), ("slab", "Slab"), ("dummy", "Dummy"), ("note", "Note")] {
        let entry = format!("{module} => {payload}");
        assert_eq!(invocation.matches(&entry).count(), 1, "`{entry}` must be listed once");
    }
}

/// The project, validation and command code ask the registry instead of
/// matching on kinds: no `KindTag::<kind> =>` arm and no per-kind counter
/// field (ELM-011, ELM-019).
#[test]
fn core_model_code_does_not_match_on_kind_tags() {
    for file in ["project.rs", "validate.rs", "command.rs"] {
        let text = source(file);
        for (n, line) in text.lines().enumerate() {
            for pattern in ["KindTag::Wall =>", "KindTag::Slab =>", "counters.wall", "counters.slab"] {
                assert!(!line.contains(pattern), "{file}:{}: `{pattern}` in {line:?}", n + 1);
            }
        }
    }
}

/// The payload types are defined in the kind modules; the crate-root
/// re-exports they are named through here (`archicraft_model::Wall`, …)
/// still compile, so dependants do not change.
#[test]
fn payload_types_are_defined_in_the_kinds_module() {
    let names = [
        std::any::type_name::<Wall>(),
        std::any::type_name::<ReferenceLine>(),
        std::any::type_name::<Slab>(),
        std::any::type_name::<SlabReference>(),
    ];
    for name in names {
        assert!(name.starts_with("archicraft_model::kinds::"), "{name}");
    }
}

/// Blanks every item annotated with `#[cfg(test)]`, up to its `;` or to the
/// end of its block. Line breaks are kept, so line numbers stay valid.
fn without_test_items(source: &str) -> String {
    without_items(source, "#[cfg(test)]")
}

/// Blanks every item that starts with `marker`, up to its `;` or to the end
/// of its block. Line breaks are kept, so line numbers stay valid.
fn without_items(source: &str, marker: &str) -> String {
    let mut chars: Vec<char> = source.chars().collect();
    let marker: Vec<char> = marker.chars().collect();
    let mut i = 0;
    while i + marker.len() <= chars.len() {
        if chars[i..i + marker.len()] != marker[..] {
            i += 1;
            continue;
        }
        let mut k = i + marker.len();
        let mut depth = 0;
        while k < chars.len() {
            match chars[k] {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' => depth -= 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                ';' if depth == 0 => break,
                _ => {}
            }
            k += 1;
        }
        let end = (k + 1).min(chars.len());
        for c in chars[i..end].iter_mut().filter(|c| **c != '\n') {
            *c = ' ';
        }
        i = end;
    }
    chars.into_iter().collect()
}

/// The `.rs` files under `dir`, relative to `root`, sorted.
fn rust_files(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.expect("a directory entry").path())
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            rust_files(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let relative = path.strip_prefix(root).expect("below the root");
            out.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// Behaviour that differs by kind, such as storey links, plan transforms and
/// construction, sits behind the kind hooks (ELM-006, STR-006): outside
/// `src/kinds/` and `#[cfg(test)]` code, no model source names a kind's
/// payload variant.
#[test]
fn only_kind_modules_match_on_kind_variants() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&root, &root, &mut files);
    assert!(files.iter().any(|f| f == "project.rs"), "{files:?}");
    for file in files.iter().filter(|f| !f.starts_with("kinds/")) {
        let code = without_test_items(&source(file));
        for (n, line) in code.lines().enumerate() {
            for pattern in ["ElementKind::Wall(", "ElementKind::Slab("] {
                assert!(!line.contains(pattern), "{file}:{}: `{pattern}` in {line:?}", n + 1);
            }
        }
    }
}

/// A test kind: the file name of its modules and whether a line of source
/// names it.
type TestKind = (&'static str, fn(&str) -> bool);

/// The test kinds the scan looks for. The box's identifiers `Dummy` and
/// `dummy` are found anywhere in a line. "note" is an English word, so the
/// body-less kind's identifiers `Note` and `note` (also in `as_note`) count
/// only as whole words, split at underscores, in code outside comments.
const TEST_KINDS: &[TestKind] = &[
    ("dummy.rs", |line| line.contains("Dummy") || line.contains("dummy")),
    ("note.rs", |line| {
        let code = line.split("//").next().unwrap_or_default();
        code.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == "Note" || word == "note")
    }),
];

/// The crates whose sources [`the_test_kinds_are_named_only_in_their_modules`]
/// scans, with the folder of each that holds a module per test kind and the
/// registry `mod.rs` naming each on one line: the model's kind modules, the
/// geometry crate's generators (IFX-016) and the IFCX crate's codecs
/// (IFX-060). `None` for a crate that names no test kind at all.
const TEST_KIND_SCOPE: &[(&str, Option<&str>)] = &[
    ("archicraft-model", Some("kinds/")),
    ("archicraft-geometry", Some("kinds/")),
    ("archicraft-ifcx", Some("alpha/kinds/")),
    ("archicraft-app", None),
];

/// SRS 3.2, ELM-011: a kind is one module plus one line in the `kinds!`
/// list, its geometry one module plus one line in the geometry crate's
/// registry, and its IFCX attribute one codec module plus one line in the
/// IFCX crate's codec list. Outside `#[cfg(test)]` items, which exercise the
/// test kinds on purpose, each test kind is named in the model, geometry and
/// IFCX sources only in its own module and on one line of the registry, and
/// in no other scanned crate, so everything else reaches it through the
/// registries, the descriptor flags and the hooks.
#[test]
fn the_test_kinds_are_named_only_in_their_modules() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crates folder");
    for (krate, folder) in TEST_KIND_SCOPE {
        let root = crates.join(krate).join("src");
        let mut files = Vec::new();
        rust_files(&root, &root, &mut files);
        assert!(!files.is_empty(), "{}", root.display());
        for (module, names) in TEST_KINDS {
            // The files that may name the kind, and on how many lines
            // (`None`: any number).
            let allowed: Vec<(String, Option<usize>)> = folder
                .map(|folder| {
                    vec![
                        (format!("{folder}{module}"), None),
                        (format!("{folder}mod.rs"), Some(1)),
                    ]
                })
                .unwrap_or_default();
            for (name, _) in &allowed {
                assert!(files.iter().any(|f| f == name), "{krate}: {name} is missing");
            }
            for file in &files {
                let text = fs::read_to_string(root.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
                let text = without_test_items(&text);
                let lines: Vec<(usize, &str)> = text
                    .lines()
                    .enumerate()
                    .filter(|(_, line)| names(line))
                    .map(|(n, line)| (n + 1, line))
                    .collect();
                match allowed.iter().find(|(name, _)| name == file) {
                    Some((_, None)) => {}
                    Some((_, Some(limit))) => assert_eq!(lines.len(), *limit, "{krate}/src/{file}: {lines:?}"),
                    None => assert!(lines.is_empty(), "{module}: {krate}/src/{file}: {lines:?}"),
                }
            }
        }
    }
}

/// The scan for the body-less test kind finds its identifiers in code, also
/// as part of an accessor, but not the English word in a comment or inside
/// longer words.
#[test]
fn the_scan_for_the_body_less_test_kind_skips_comments_and_longer_words() {
    let (_, names) = TEST_KINDS[1];
    for line in [
        "use archicraft_model::kinds::Note;",
        "e.as_note()",
        "note => Note,",
        "KindTag::Note",
    ] {
        assert!(names(line), "{line}");
    }
    for line in ["/// the privacy note", "let notes = 3;", "denote(x)", "x // see Note"] {
        assert!(!names(line), "{line}");
    }
}

/// The column kind's identifiers in a line: its payload `Column` as a whole
/// word and its accessors `as_column` and `as_column_mut`, in code outside
/// comments. `IfcClass::Column`, the IFC class of ELM-011, is not the kind,
/// and neither is the word in longer names such as `ColumnCut` or
/// `frame_for_column`.
fn names_the_column_kind(line: &str) -> bool {
    let code = line
        .split("//")
        .next()
        .unwrap_or_default()
        .replace("IfcClass::Column", "");
    code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| matches!(word, "Column" | "as_column" | "as_column_mut"))
}

/// SRS 3.2, COL-001: the column kind is one module plus one registry line in
/// each of the model, geometry and IFCX crates. Outside `#[cfg(test)]`
/// items, their sources name the kind only in its `column.rs` modules and on
/// one line of each registry `mod.rs`, so the shared member types
/// (`kinds/member.rs`, for beams too), the project, validation and command
/// code, the geometry and the file format reach columns through the
/// registries, the descriptor flags and the hooks. The IFC class enum in
/// `element.rs` declares `IfcClass::Column` (ELM-011), which is not the kind.
#[test]
fn the_column_kind_is_named_only_in_its_modules() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crates folder");
    for (krate, folder) in [
        ("archicraft-model", "kinds/"),
        ("archicraft-geometry", "kinds/"),
        ("archicraft-ifcx", "alpha/kinds/"),
    ] {
        let root = crates.join(krate).join("src");
        let mut files = Vec::new();
        rust_files(&root, &root, &mut files);
        let module = format!("{folder}column.rs");
        let registry = format!("{folder}mod.rs");
        assert!(files.contains(&module), "{krate}: {module} is missing");
        for file in &files {
            let text = fs::read_to_string(root.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
            let mut text = without_test_items(&text);
            if krate == "archicraft-model" && file == "element.rs" {
                text = without_items(&text, "pub enum IfcClass");
            }
            let lines: Vec<(usize, &str)> = text
                .lines()
                .enumerate()
                .filter(|(_, line)| names_the_column_kind(line))
                .map(|(n, line)| (n + 1, line))
                .collect();
            if *file == module {
                assert!(!lines.is_empty(), "{krate}/src/{file} defines the kind's code");
            } else if *file == registry {
                assert_eq!(lines.len(), 1, "{krate}/src/{file}: {lines:?}");
            } else {
                assert!(lines.is_empty(), "{krate}/src/{file}: {lines:?}");
            }
        }
    }
}

/// The scan for the column kind finds its payload and accessors in code,
/// but not the IFC class, longer names or comments.
#[test]
fn the_scan_for_the_column_kind_skips_the_ifc_class_and_longer_names() {
    for line in [
        "use archicraft_model::kinds::Column;",
        "e.as_column_mut()",
        "column => Column (as_column, as_column_mut),",
        "KindTag::Column",
        "impl GeometryKind for Column {",
    ] {
        assert!(names_the_column_kind(line), "{line}");
    }
    for line in [
        "ifc_classes: &[IfcClass::Column, IfcClass::Member],",
        "pub use self::column::{ColumnCut, MAX_CUT_ANGLE_DEG};",
        "pub fn frame_for_column(position: DVec3, rotation: f64) -> MemberFrame {",
        "/// A Column of the kind",
        "x // see Column",
    ] {
        assert!(!names_the_column_kind(line), "{line}");
    }
}

/// The code of `line` before a `//` comment, doc comments included.
fn code_of(line: &str) -> &str {
    line.split("//").next().unwrap_or_default()
}

/// Whether `line` names a kind in code: `Wall`, `Slab` or `Dummy`, or their
/// lower-case module names, as whole words split at underscores, outside
/// comments.
fn names_a_kind(line: &str) -> bool {
    code_of(line)
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| ["Wall", "Slab", "Dummy", "wall", "slab", "dummy"].contains(&word))
}

/// SEL-008: selectable parts are registered per kind. Each kind declares
/// its parts as its `Kind::Part` type in its own module, and the `kinds!`
/// macro wraps them in `KindPart`. So outside `#[cfg(test)]` items the test
/// kind's part type `DummyPart` and its part role strings (`"Part_…"`)
/// occur only in `kinds/dummy.rs` (its line in `kinds/mod.rs` stays the one
/// that names the kind, `the_test_kinds_are_named_only_in_their_modules`),
/// and `selection.rs` names no kind at all outside comments: a later
/// compound kind adds its parts without touching the selection code.
#[test]
fn parts_are_registered_per_kind() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&root, &root, &mut files);
    let names_the_parts = |line: &str| {
        let code = code_of(line);
        code.contains("DummyPart") || code.contains("\"Part_")
    };
    for file in &files {
        let code = without_test_items(&source(file));
        let lines: Vec<(usize, &str)> = code
            .lines()
            .enumerate()
            .filter(|(_, line)| names_the_parts(line))
            .map(|(n, line)| (n + 1, line))
            .collect();
        if file == "kinds/dummy.rs" {
            assert!(
                lines.iter().any(|(_, l)| l.contains("DummyPart")) && lines.iter().any(|(_, l)| l.contains("\"Part_")),
                "{file} registers the test kind's parts and roles: {lines:?}"
            );
        } else {
            assert!(lines.is_empty(), "{file}: {lines:?}");
        }
    }

    let selection = source("selection.rs");
    let kinds: Vec<(usize, &str)> = selection
        .lines()
        .enumerate()
        .filter(|(_, line)| names_a_kind(line))
        .map(|(n, line)| (n + 1, line))
        .collect();
    assert!(kinds.is_empty(), "selection.rs names a kind: {kinds:?}");
}

/// The scan for kind names in the selection code finds them in code, also
/// inside accessors, but not in comments or longer words.
#[test]
fn the_scan_for_kind_names_skips_comments_and_longer_words() {
    for line in [
        "KindPart::Wall(p)",
        "e.as_slab()",
        "use crate::kinds::Dummy;",
        "x.dummy",
    ] {
        assert!(names_a_kind(line), "{line}");
    }
    for line in [
        "/// A wall's start and end",
        "let n = 0; // see Slab",
        "Walls",
        "slabs",
        "DummyPart",
    ] {
        assert!(!names_a_kind(line), "{line}");
    }
}

/// Whether `line` names a kind's own part type in code: `WallPart`,
/// `SlabPart` or `DummyPart` as a whole word, outside comments.
fn names_a_kind_part_type(line: &str) -> bool {
    code_of(line)
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| ["WallPart", "SlabPart", "DummyPart"].contains(&word))
}

/// EDT-008, EDT-009, NFR-USE-002: the app draws, hit-tests and classifies
/// part handles through the kind hooks (`Kind::part_class`,
/// `Kind::part_anchor`): outside `#[cfg(test)]` items no source of
/// `crates/archicraft-app/src` names a kind's own part type, so every
/// polygon-based kind gets the same handles and a new kind adds its parts
/// without touching the app.
#[test]
fn the_app_names_no_kind_part_type() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crates folder")
        .join("archicraft-app")
        .join("src");
    let mut files = Vec::new();
    rust_files(&root, &root, &mut files);
    assert!(files.iter().any(|f| f == "views/plan.rs"), "{files:?}");
    for file in &files {
        let path = root.join(file);
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let code = without_test_items(&text);
        for (n, line) in code.lines().enumerate() {
            assert!(!names_a_kind_part_type(line), "{file}:{}: {line:?}", n + 1);
        }
    }
}

/// The scan for kind part types finds them in code, not in comments or
/// inside longer names.
#[test]
fn the_scan_for_kind_part_types_skips_comments_and_longer_names() {
    for line in [
        "use archicraft_model::WallPart;",
        "PartRef::Kind(SlabPart::X.into())",
        "x: DummyPart",
    ] {
        assert!(names_a_kind_part_type(line), "{line}");
    }
    for line in [
        "/// WallPart::Face",
        "let a = 1; // DummyPart",
        "WallParts",
        "MyWallPart",
        "PartClass::WallEnd",
    ] {
        assert!(!names_a_kind_part_type(line), "{line}");
    }
}
