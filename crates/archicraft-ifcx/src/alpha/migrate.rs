//! Migration of files written by earlier ArchiCraft format versions
//! (IFX-062, IFX-091).
//!
//! The `formatVersion` in `archicraft::project` versions the ArchiCraft
//! schema ([`FORMAT_VERSION`](schema::FORMAT_VERSION)). The reader upgrades a
//! file of an earlier format step by step before it validates and reads it:
//! each [`Migration`] turns format `from` into `from + 1` on the parsed
//! container, so a step needs none of the old Rust types and old shapes never
//! reach the domain model or geometry (NFR-MNT-004). After the last step the
//! file declares the current `archicraft::` schemas, so validation checks the
//! migrated data against the shapes the reader expects.
//!
//! Whenever a reader-visible shape changes, or the format stores a new kind,
//! bump [`FORMAT_VERSION`](schema::FORMAT_VERSION) and add a step to
//! [`MIGRATIONS`]; other optional additions need neither. A step that moves
//! or renames members lists those of its own format itself instead of asking
//! the writer or the schema, which describe the current format only, so that
//! it still converts its format after later formats change the shapes again. Older files hold
//! no elements of a new kind, so its step adds only what every project of
//! the new format has, such as the template's text styles of format 3, or
//! nothing, as for spaces: it exists so that a reader of the older format
//! flags the new files as newer (IFX-062) instead of skipping what it cannot
//! read.
//!
//! A step works on the attribute values as the file holds them
//! ([`MigratedValue`]) and parses only those it changes into trees
//! ([`MigratedValue::tree_mut`]): of a file opened with raw attribute values
//! ([`crate::validate::parse_raw`]), every attribute that no step changes,
//! such as a body mesh, stays the raw text of the file, which validation
//! checks without a tree and the reader parses only if it reads it. So a
//! migrated file needs no more memory than a file of the current format
//! (NFR-SEC-003, archicraft-uvi9j): the migration parses the project, whose
//! format version it sets and which the reader parses anyway, and what its
//! steps change.

use std::borrow::Cow;
use std::collections::HashSet;
use std::rc::Rc;

use archicraft_model::KindTag;
use archicraft_model::template::template_text_styles;
use serde_json::value::RawValue;
use serde_json::{Map, Value};

use super::kinds::annotations;
use super::schema;
use super::{relations, writer};
use crate::container::{AttributeValue, IfcxFile};
use crate::message::Message;
use crate::validate::Problem;

/// An attribute value of a file being migrated (NFR-SEC-003): the value as
/// the file holds it, raw text or a tree, borrowed, until a step changes it,
/// and from then on a tree of its own ([`MigratedValue::tree_mut`]).
#[derive(Clone, Debug)]
pub(crate) enum MigratedValue<'a> {
    /// The raw JSON text of the file.
    Raw(&'a RawValue),
    /// A tree of the file.
    Tree(&'a Value),
    /// A tree of its own, which a step changed. Flattening the file for the
    /// reader ([`crate::validate::flatten`]) shares it instead of copying it.
    Owned(Rc<Value>),
}

/// A file being migrated, with the attribute values of [`MigratedValue`].
pub(crate) type MigratingFile<'a> = IfcxFile<MigratedValue<'a>>;

impl<'a> MigratedValue<'a> {
    /// `value` as the file holds it, borrowed: raw text stays raw text.
    fn of<A: AttributeValue>(value: &'a A) -> Result<Self, serde_json::Error> {
        Ok(match value.raw() {
            Some(raw) => Self::Raw(raw),
            None => match value.value()? {
                Cow::Borrowed(tree) => Self::Tree(tree),
                Cow::Owned(tree) => Self::Owned(Rc::new(tree)),
            },
        })
    }

    /// The value as a tree that a step may change: parsed from raw text, or
    /// copied from the file's tree, on the first call, so that only the
    /// values a step changes become trees. Fails when raw text does not
    /// parse, which [`crate::validate::parse_raw`] has ruled out.
    pub(crate) fn tree_mut(&mut self) -> Result<&mut Value, serde_json::Error> {
        if !matches!(self, Self::Owned(_)) {
            let tree = self.value()?.into_owned();
            *self = Self::Owned(Rc::new(tree));
        }
        match self {
            Self::Owned(tree) => Ok(Rc::make_mut(tree)),
            Self::Raw(_) | Self::Tree(_) => unreachable!("the value became a tree of its own above"),
        }
    }
}

impl AttributeValue for MigratedValue<'_> {
    fn value(&self) -> Result<Cow<'_, Value>, serde_json::Error> {
        match self {
            Self::Raw(raw) => raw.value(),
            Self::Tree(tree) => Ok(Cow::Borrowed(tree)),
            Self::Owned(tree) => Ok(Cow::Borrowed(tree)),
        }
    }

    fn field(&self, key: &str) -> Result<Option<Option<Cow<'_, Value>>>, serde_json::Error> {
        match self {
            Self::Raw(raw) => raw.field(key),
            Self::Tree(tree) => Value::field(tree, key),
            Self::Owned(tree) => Value::field(tree, key),
        }
    }

    fn raw(&self) -> Option<&RawValue> {
        match self {
            Self::Raw(raw) => Some(raw),
            Self::Tree(_) | Self::Owned(_) => None,
        }
    }
}

/// One step of the migration chain: upgrades a file from format `from` to
/// format `from + 1`.
#[derive(Debug)]
pub(crate) struct Migration {
    pub from: u32,
    /// The message key of what the step changes, for the load report; it
    /// belongs in [`crate::message::ALL_KEYS`] (NFR-L10N-001).
    pub description: &'static str,
    /// Rewrites the file in place, taking a tree only of each attribute
    /// value it changes ([`MigratedValue::tree_mut`]); reports what it could
    /// not convert. Fails only when such a value does not parse.
    pub apply: fn(&mut MigratingFile<'_>, &mut Vec<Problem>) -> Result<(), serde_json::Error>,
}

/// The migration chain up to [`FORMAT_VERSION`](schema::FORMAT_VERSION), one
/// step per earlier format, in order.
pub(crate) const MIGRATIONS: &[Migration] = &[
    Migration {
        from: 1,
        description: "ifcx-migration-adds-spaces",
        apply: adds_spaces,
    },
    Migration {
        from: 2,
        description: "ifcx-migration-adds-texts",
        apply: adds_texts,
    },
    Migration {
        from: 3,
        description: "ifcx-migration-nests-tool-parameters",
        apply: nests_tool_parameters,
    },
    Migration {
        from: 4,
        description: "ifcx-migration-adds-profiles",
        apply: adds_profiles,
    },
    Migration {
        from: 5,
        description: "ifcx-migration-adds-columns",
        apply: adds_columns,
    },
];

/// What the reader's migration did (IFX-062): the format the file was
/// written in, the format it reached and the steps that ran, each by the
/// message key of what it changes, in order.
/// The load report has one info problem per step as well.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationReport {
    pub from: u32,
    pub to: u32,
    pub steps: Vec<&'static str>,
}

/// Format 2 stores spaces (SPC-001) and, for a node that shows another name
/// than its element's, the element's own `name` in `archicraft::element`.
/// A format 1 file has neither, so nothing changes.
fn adds_spaces(_: &mut MigratingFile<'_>, _: &mut Vec<Problem>) -> Result<(), serde_json::Error> {
    Ok(())
}

/// Format 3 stores texts as annotation entries and the project's text
/// styles as `textStyles` of `archicraft::project` (ANN-007). A format 2
/// file has no texts, and its project gets the template's text styles, as
/// every project from the template has them; a project that has a
/// `textStyles` member keeps it.
fn adds_texts(file: &mut MigratingFile<'_>, _: &mut Vec<Problem>) -> Result<(), serde_json::Error> {
    let styles: Vec<Value> = template_text_styles().iter().map(writer::text_style_record).collect();
    for node in &mut file.data {
        if let Some(project) = node.attributes.get_mut(schema::PROJECT)
            && let Some(project) = project.tree_mut()?.as_object_mut()
        {
            project
                .entry("textStyles")
                .or_insert_with(|| Value::Array(styles.clone()));
        }
    }
    Ok(())
}

/// The members every tool-defaults slot of format 3 shares, in the order
/// the writer of format 4 writes them; every other member of a format 3
/// slot is a parameter of the tool's kind.
const FORMAT_3_SLOT_COMMON: [&str; 5] = ["layer", "position", "structuralFunction", "ifcClass", "predefinedType"];

/// Format 4 keeps a tool's defaults slot (ELM-001) as its common members
/// and the kind's parameters, the material among them, under `parameters`,
/// so that a kind's parameter never collides with a common member of the
/// same name, such as the plan position of a column. Format 3 kept them
/// side by side: each slot's members other than the common ones move into
/// its `parameters`, in their order. A slot that is not an object is left
/// as it is, for the reader to report.
fn nests_tool_parameters(file: &mut MigratingFile<'_>, _: &mut Vec<Problem>) -> Result<(), serde_json::Error> {
    for node in &mut file.data {
        let Some(project) = node.attributes.get_mut(schema::PROJECT) else {
            continue;
        };
        let slots = project
            .tree_mut()?
            .get_mut("toolDefaults")
            .and_then(Value::as_object_mut);
        for slot in slots.into_iter().flat_map(|slots| slots.values_mut()) {
            let Some(members) = slot.as_object_mut() else {
                continue;
            };
            let (mut common, parameters): (Map<String, Value>, Map<String, Value>) = std::mem::take(members)
                .into_iter()
                .partition(|(key, _)| FORMAT_3_SLOT_COMMON.contains(&key.as_str()));
            for key in FORMAT_3_SLOT_COMMON {
                if let Some(value) = common.remove(key) {
                    members.insert(key.into(), value);
                }
            }
            members.insert("parameters".into(), Value::Object(parameters));
        }
    }
    Ok(())
}

/// Format 5 stores the project's profiles as `profiles` of
/// `archicraft::project` (PRF-004). A format 4 file has none, and the reader
/// reads a project without a `profiles` member as one without profiles, so
/// nothing changes: the step exists so that a reader of format 4 flags the
/// files of format 5 as newer (IFX-062) instead of dropping their profiles.
fn adds_profiles(_: &mut MigratingFile<'_>, _: &mut Vec<Problem>) -> Result<(), serde_json::Error> {
    Ok(())
}

/// Format 6 stores columns (COL-001): `archicraft::column` nodes, the column
/// tool's defaults slot and the column counter. A format 5 file has none of
/// them, and the reader gives a file of an earlier format the template's
/// slot and counts the columns, none, without a report
/// ([`super::kinds::unstored`]), so nothing changes: the step exists so that
/// a reader of format 5 flags the files of format 6 as newer (IFX-062)
/// instead of dropping their columns.
fn adds_columns(_: &mut MigratingFile<'_>, _: &mut Vec<Problem>) -> Result<(), serde_json::Error> {
    Ok(())
}

/// The format version of the file and the path of its project node: the last
/// entry with `archicraft::project` wins, as when the file is composed. Of
/// raw text, only `formatVersion` is parsed, not the materials, layers and
/// views of the project.
fn format_version<A: AttributeValue>(file: &IfcxFile<A>) -> Option<(String, u32)> {
    let (node, version) = file.data.iter().rev().find_map(|n| {
        let version = n.attributes.get(schema::PROJECT)?.field("formatVersion").ok()??;
        Some((n, version))
    })?;
    let version = version?.as_str()?.parse().ok()?;
    Some((node.path.clone(), version))
}

/// A format version as a message count.
fn count(version: u32) -> usize {
    usize::try_from(version).unwrap_or(usize::MAX)
}

/// Upgrades `file` from its format version to `target` with `migrations`,
/// reporting each step as an info problem “migrated from format n to format
/// n+1: …”. Returns the migrated file, whose attribute values are those of
/// `file`, borrowed, except the trees of those the migration changed, and
/// what the migration did
/// ([`ReadOutcome::migrated`](super::reader::ReadOutcome::migrated)), or
/// `None` when no step ran: a file without a readable format version, or at
/// `target` or newer, is read as it is, without a copy; the reader reports
/// those.
pub(crate) fn upgrade<'a, A: AttributeValue>(
    file: &'a IfcxFile<A>,
    migrations: &[Migration],
    target: u32,
    problems: &mut Vec<Problem>,
) -> Option<(MigratingFile<'a>, MigrationReport)> {
    let (path, from) = format_version(file)?;
    let mut report = MigrationReport {
        from,
        to: from,
        steps: Vec::new(),
    };
    let mut reports = Vec::new();
    match run(file, migrations, target, &path, &mut report, &mut reports) {
        Ok(migrated) => {
            problems.append(&mut reports);
            Some((migrated?, report))
        }
        // Unreachable for a file from `parse_raw`, which has checked that
        // every attribute value parses. The file is read as it is, so the
        // reports of the steps that ran are dropped.
        Err(e) => {
            problems.push(Problem::error(
                Some(&path),
                Message::new("ifcx-migration-failed")
                    .count("version", count(report.to))
                    .text("detail", e.to_string()),
            ));
            None
        }
    }
}

/// The steps of [`upgrade`] from format `report.to` towards `target`, each
/// recorded in `report` and `problems`; afterwards the migrated file states
/// the format it reached and declares the current schemas. `None` when no
/// step ran. Fails when a value that the migration changes does not parse,
/// with `report.to` the format of the step that failed.
fn run<'a, A: AttributeValue>(
    file: &'a IfcxFile<A>,
    migrations: &[Migration],
    target: u32,
    path: &str,
    report: &mut MigrationReport,
    problems: &mut Vec<Problem>,
) -> Result<Option<MigratingFile<'a>>, serde_json::Error> {
    let mut migrated: Option<MigratingFile<'a>> = None;
    while report.to < target {
        let version = report.to;
        let Some(step) = migrations.iter().find(|m| m.from == version) else {
            problems.push(Problem::warning(
                Some(path),
                Message::new("ifcx-migration-unknown").count("version", count(version)),
            ));
            break;
        };
        let migrating = match &mut migrated {
            Some(migrating) => migrating,
            None => migrated.insert(file.try_map_values(MigratedValue::of)?),
        };
        (step.apply)(migrating, problems)?;
        report.steps.push(step.description);
        problems.push(Problem::info(
            Some(path),
            Message::new("ifcx-migrated")
                .count("from", count(version))
                .count("to", count(version + 1))
                .nested("change", Message::new(step.description)),
        ));
        report.to += 1;
    }
    let Some(mut file) = migrated else {
        return Ok(None);
    };
    for node in &mut file.data {
        if let Some(project) = node.attributes.get_mut(schema::PROJECT)
            && let Some(project) = project.tree_mut()?.as_object_mut()
        {
            project.insert("formatVersion".into(), report.to.to_string().into());
        }
    }
    file.schemas.retain(|id, _| !id.starts_with("archicraft::"));
    // The declarations follow from the content (IFX-061): the kinds the
    // file stores and, when a node carries relations, `archicraft::relations`.
    let kinds = present(&file)?;
    file.schemas
        .extend(schema::declarations(&kinds, relations::present_in(&file)));
    Ok(Some(file))
}

/// The kinds the migrated file stores, as [`super::kinds::present`] finds
/// them in a project: a defaults slot, a non-zero counter or an element of
/// the kind, a node or an annotation entry, in registry order. The migrated
/// file declares these, like a file the writer writes (IFX-061). Of an
/// element's raw text only its `kind` is parsed.
fn present(file: &MigratingFile<'_>) -> Result<Vec<KindTag>, serde_json::Error> {
    let mut codes: HashSet<String> = HashSet::new();
    for node in &file.data {
        if let Some(project) = node.attributes.get(schema::PROJECT) {
            let project = project.value()?;
            let slots = project["toolDefaults"].as_object().into_iter().flatten();
            codes.extend(slots.map(|(code, _)| code.clone()));
            let counters = project["counters"].as_object().into_iter().flatten();
            codes.extend(
                counters
                    .filter(|(_, n)| n.as_i64().is_some_and(|n| n != 0))
                    .map(|(code, _)| code.clone()),
            );
        }
        if let Some(element) = node.attributes.get(schema::ELEMENT)
            && let Some(Some(kind)) = element.field("kind")?
            && let Some(kind) = kind.as_str()
        {
            codes.insert(kind.to_owned());
        }
        if let Some(entries) = node.attributes.get(annotations::ATTRIBUTE) {
            let entries = entries.value()?;
            let kinds = entries.as_array().into_iter().flatten();
            codes.extend(kinds.filter_map(|entry| entry["kind"].as_str()).map(str::to_owned));
        }
    }
    Ok(KindTag::ALL
        .iter()
        .copied()
        .filter(|kind| codes.contains(kind.code()))
        .collect())
}

#[cfg(test)]
mod tests {
    use serde_json::value::RawValue;

    use archicraft_model::samples;

    use super::*;
    use crate::alpha::reader;
    use crate::alpha::schema::FORMAT_VERSION;
    use crate::message::ALL_KEYS;
    use crate::validate::{self, Severity};

    /// A file written at format 1 (tests/formats/, never regenerated).
    const FORMAT_1: &[u8] = include_bytes!("../../tests/formats/format-1.ifcx");

    /// A file written at format 2, the format that added spaces.
    const FORMAT_2: &[u8] = include_bytes!("../../tests/formats/format-2.ifcx");

    /// A file written at format 3, the format that added texts.
    const FORMAT_3: &[u8] = include_bytes!("../../tests/formats/format-3.ifcx");

    /// A file written at format 4, the format that nested the tools'
    /// parameters.
    const FORMAT_4: &[u8] = include_bytes!("../../tests/formats/format-4.ifcx");

    /// A file written at format 5, the format that added profiles.
    const FORMAT_5: &[u8] = include_bytes!("../../tests/formats/format-5.ifcx");

    const DESCRIPTION: &str = "bsi::ifc::prop::Description";

    /// The format after this release's, which the synthetic steps reach.
    const NEXT: u32 = FORMAT_VERSION + 1;

    fn format_1() -> IfcxFile {
        validate::parse(FORMAT_1).unwrap()
    }

    /// `project` saved as this release writes it.
    fn saved(project: &archicraft_model::Project) -> Vec<u8> {
        let geometry = archicraft_geometry::ModelGeometry::evaluate(project);
        let options = crate::WriteOptions {
            author: "Test".into(),
            timestamp: "2026-11-09T12:00:00Z".into(),
            data_version: 1,
        };
        let (bytes, warnings) = crate::save(project, &geometry, &options, false);
        assert!(warnings.is_empty(), "{warnings:?}");
        bytes
    }

    /// The two-storey shell as this release writes it, at
    /// [`FORMAT_VERSION`], the file the synthetic steps upgrade.
    fn current() -> IfcxFile {
        validate::parse(&saved(&samples::two_storey_shell())).unwrap()
    }

    /// The same file as the open path parses it, with raw attribute values.
    fn current_raw(bytes: &[u8]) -> IfcxFile<&RawValue> {
        validate::parse_raw(bytes).unwrap()
    }

    fn describe(file: &mut MigratingFile<'_>, text: &str) -> Result<(), serde_json::Error> {
        for node in &mut file.data {
            if node.attributes.contains_key(schema::PROJECT) {
                let old = match node.attributes.get(DESCRIPTION) {
                    Some(old) => old.value()?.as_str().unwrap_or_default().to_owned(),
                    None => String::new(),
                };
                let new = if old.is_empty() {
                    text.to_owned()
                } else {
                    format!("{old}; {text}")
                };
                node.attributes
                    .insert(DESCRIPTION.into(), MigratedValue::Owned(Rc::new(new.into())));
            }
        }
        Ok(())
    }

    /// The synthetic steps of the test registry, after the registered
    /// chain: the next format describes the project, the one after it
    /// extends the description.
    fn first(file: &mut MigratingFile<'_>, _: &mut Vec<Problem>) -> Result<(), serde_json::Error> {
        describe(file, "described by the first step")
    }

    fn second(file: &mut MigratingFile<'_>, _: &mut Vec<Problem>) -> Result<(), serde_json::Error> {
        describe(file, "then by the second step")
    }

    /// Runs `step` on `file` as [`upgrade`] runs it, on the file's values
    /// until the step changes them, and puts the result back as trees.
    fn apply(step: &Migration, file: &mut IfcxFile, problems: &mut Vec<Problem>) {
        let mut migrating = file.try_map_values(MigratedValue::of).unwrap();
        (step.apply)(&mut migrating, problems).unwrap();
        let migrated = migrating.to_values().unwrap();
        *file = migrated;
    }

    const TEST_MIGRATIONS: &[Migration] = &[
        // Out of order on purpose: steps are found by their format.
        Migration {
            from: NEXT,
            description: "test-description-extended",
            apply: second,
        },
        Migration {
            from: FORMAT_VERSION,
            description: "test-description-added",
            apply: first,
        },
    ];

    /// The messages of `severity` in their key form.
    fn messages(problems: &[Problem], severity: Severity) -> Vec<String> {
        problems
            .iter()
            .filter(|p| p.severity == severity)
            .map(|p| p.message.to_string())
            .collect()
    }

    /// The info of the step from `from` with `change`, in its key form.
    fn migrated(from: u32, change: &str) -> String {
        format!("ifcx-migrated(from={from}, to={}, change={change})", from + 1)
    }

    /// IFX-091, IFX-062: a file at this release's format is upgraded by a
    /// step to the next format, the migrated file validates, the step's
    /// change is in the loaded project and the migration is reported as
    /// info.
    #[test]
    fn a_synthetic_step_upgrades_a_file_and_its_result_validates() {
        let outcome = reader::read_with(&current(), TEST_MIGRATIONS, NEXT).unwrap();
        assert_eq!(outcome.project.info.description, "described by the first step");
        assert_eq!(
            messages(&outcome.problems, Severity::Info),
            [migrated(FORMAT_VERSION, "test-description-added")]
        );
        assert_eq!(outcome.problems.len(), 1, "{:#?}", outcome.problems);
        assert!(!outcome.newer_format);
        assert_eq!(outcome.source_version, "ifcx_alpha");
        assert_eq!(
            outcome.migrated,
            Some(MigrationReport {
                from: FORMAT_VERSION,
                to: NEXT,
                steps: vec!["test-description-added"],
            })
        );
        assert_eq!(outcome.project.elements.len(), 12);

        let mut problems = Vec::new();
        let current = current();
        let (file, report) = upgrade(&current, TEST_MIGRATIONS, NEXT, &mut problems).unwrap();
        assert_eq!(Some(report), outcome.migrated);
        assert_eq!(format_version(&file).unwrap().1, NEXT);
        assert!(validate::validate(&file).is_empty(), "{:#?}", validate::validate(&file));
    }

    /// NFR-SEC-003, IFX-091: a file opened with raw attribute values, whose
    /// steps parse only the values they change, is migrated and read as the
    /// same file parsed into trees is.
    #[test]
    fn a_raw_file_is_migrated_like_a_tree() {
        let bytes = saved(&samples::two_storey_shell());
        let raw = current_raw(&bytes);
        assert_eq!(raw.to_values().unwrap(), current());
        for target in [NEXT, NEXT + 1] {
            let from_raw = reader::read_with(&raw, TEST_MIGRATIONS, target).unwrap();
            let from_tree = reader::read_with(&current(), TEST_MIGRATIONS, target).unwrap();
            assert_eq!(from_raw.project, from_tree.project);
            assert_eq!(from_raw.problems, from_tree.problems);
            assert_eq!(from_raw.migrated, from_tree.migrated);
            assert_eq!(from_raw.migrated.map(|m| m.from), Some(FORMAT_VERSION));
        }
        let mut problems = Vec::new();
        let (file, report) = upgrade(&raw, TEST_MIGRATIONS, NEXT, &mut problems).unwrap();
        assert_eq!(report.from, FORMAT_VERSION);
        assert!(validate::validate(&file).is_empty(), "{:#?}", validate::validate(&file));
    }

    /// The IDs of the attributes of `migrated` that are not the raw text of
    /// the same attribute of `original` any more, sorted: those the migration
    /// parsed into trees. A kept attribute is the very text of the file, not
    /// a copy.
    fn parsed<A: AttributeValue>(migrated: &IfcxFile<A>, original: &IfcxFile<&RawValue>) -> Vec<String> {
        assert_eq!(migrated.data.len(), original.data.len());
        let mut ids: Vec<String> = Vec::new();
        for (node, before) in migrated.data.iter().zip(&original.data) {
            assert_eq!(node.path, before.path);
            for (id, value) in &node.attributes {
                let kept = value
                    .raw()
                    .zip(before.attributes.get(id))
                    .is_some_and(|(now, then)| std::ptr::eq(now, *then));
                if !kept && !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
        ids.sort();
        ids
    }

    /// NFR-SEC-003: a migration parses only the attributes its steps change
    /// into trees, here the project, whose format version it sets, and the
    /// description the test steps write; every other attribute stays the raw
    /// text of the file (archicraft-uvi9j). Of a file of format 1 the
    /// registered chain changes only the project: its steps add the text
    /// styles and nest the tools' parameters.
    #[test]
    fn a_migration_parses_only_the_attributes_its_steps_change() {
        let bytes = saved(&samples::two_storey_shell());
        let raw = current_raw(&bytes);
        let (file, _) = upgrade(&raw, TEST_MIGRATIONS, NEXT + 1, &mut Vec::new()).unwrap();
        assert_eq!(parsed(&file, &raw), [schema::PROJECT, DESCRIPTION]);

        let format_1 = validate::parse_raw(FORMAT_1).unwrap();
        let (file, report) = upgrade(&format_1, MIGRATIONS, FORMAT_VERSION, &mut Vec::new()).unwrap();
        assert_eq!((report.from, report.to), (1, FORMAT_VERSION));
        assert_eq!(parsed(&file, &format_1), [schema::PROJECT]);
    }

    /// IFX-062, NFR-SEC-003: every frozen file of an earlier format migrates
    /// with the registered chain into the same file, project, problems and
    /// report whether its attribute values are raw text, as opening holds
    /// them, or trees.
    #[test]
    fn the_frozen_files_migrate_alike_raw_and_as_trees() {
        for (bytes, format) in [FORMAT_1, FORMAT_2, FORMAT_3, FORMAT_4, FORMAT_5].into_iter().zip(1..) {
            let raw = validate::parse_raw(bytes).unwrap();
            let tree = validate::parse(bytes).unwrap();
            let (from_raw, raw_report) = upgrade(&raw, MIGRATIONS, FORMAT_VERSION, &mut Vec::new()).unwrap();
            let (from_tree, tree_report) = upgrade(&tree, MIGRATIONS, FORMAT_VERSION, &mut Vec::new()).unwrap();
            assert_eq!(raw_report.from, format);
            assert_eq!(raw_report, tree_report);
            assert_eq!(
                from_raw.to_values().unwrap(),
                from_tree.to_values().unwrap(),
                "format {format}"
            );

            let from_raw = reader::read_with(&raw, MIGRATIONS, FORMAT_VERSION).unwrap();
            let from_tree = reader::read_with(&tree, MIGRATIONS, FORMAT_VERSION).unwrap();
            assert_eq!(from_raw.project, from_tree.project, "format {format}");
            assert_eq!(from_raw.problems, from_tree.problems, "format {format}");
            assert_eq!(from_raw.migrated, from_tree.migrated, "format {format}");
        }
    }

    /// The steps of a chain run in format order, each reported.
    #[test]
    fn a_chain_runs_its_steps_in_format_order() {
        let outcome = reader::read_with(&current(), TEST_MIGRATIONS, NEXT + 1).unwrap();
        assert_eq!(
            outcome.project.info.description,
            "described by the first step; then by the second step"
        );
        assert_eq!(
            messages(&outcome.problems, Severity::Info),
            [
                migrated(FORMAT_VERSION, "test-description-added"),
                migrated(NEXT, "test-description-extended"),
            ]
        );
        assert_eq!(outcome.problems.len(), 2, "{:#?}", outcome.problems);
        assert_eq!(
            outcome.migrated,
            Some(MigrationReport {
                from: FORMAT_VERSION,
                to: NEXT + 1,
                steps: vec!["test-description-added", "test-description-extended"],
            })
        );
    }

    /// After migrating, the file declares the current `archicraft::`
    /// schemas: an old declaration that the migrated data no longer matches
    /// does not fail validation.
    #[test]
    fn a_migrated_file_declares_the_current_schemas() {
        let slab = "archicraft::slab";
        let mut old = current();
        old.schemas.shift_remove(slab);
        old.schemas.insert(
            "archicraft::retired".into(),
            serde_json::json!({"value": {"dataType": "String"}}),
        );
        assert!(!validate::validate(&old).is_empty());
        let (file, _) = upgrade(&old, TEST_MIGRATIONS, NEXT, &mut Vec::new()).unwrap();
        assert!(validate::validate(&file).is_empty(), "{:#?}", validate::validate(&file));
        assert!(!file.schemas.contains_key("archicraft::retired"));
        assert_eq!(
            file.schemas.get(slab),
            schema::declarations(KindTag::ALL, false).get(slab)
        );
        assert!(
            !file.schemas.contains_key(relations::ATTRIBUTE),
            "no relations in the file"
        );
        // The file's kinds and no others, however many codecs this build has:
        // walls, slabs and the space, column and text tools' slots.
        let declared: Vec<&String> = file
            .schemas
            .keys()
            .filter(|id| id.starts_with("archicraft::"))
            .collect();
        assert_eq!(
            declared,
            [
                "archicraft::project",
                "archicraft::storey",
                "archicraft::element",
                "archicraft::wall",
                slab,
                "archicraft::space",
                "archicraft::column",
                annotations::ATTRIBUTE,
            ]
        );
    }

    /// SRS 3.3, IFX-062: a migrated file keeps declaring
    /// `archicraft::relations` when one of its nodes carries relations, so
    /// the relations of a file written at the current format survive the
    /// next migration and validate afterwards.
    #[test]
    fn a_migrated_file_with_relations_keeps_declaring_them() {
        let mut old = current();
        let elements: Vec<String> = old
            .data
            .iter()
            .filter(|n| n.attributes.contains_key(schema::ELEMENT))
            .map(|n| n.path.clone())
            .collect();
        assert!(elements.len() >= 2, "{elements:?}");
        let (first, second) = (&elements[0], &elements[1]);
        let node = old.data.iter_mut().find(|n| &n.path == first).unwrap();
        node.attributes.insert(
            relations::ATTRIBUTE.into(),
            serde_json::json!([{"kind": "host", "target": second}]),
        );
        old.schemas.extend(
            schema::declarations(&[], true)
                .into_iter()
                .filter(|(id, _)| id == relations::ATTRIBUTE),
        );
        assert!(validate::validate(&old).is_empty(), "{:#?}", validate::validate(&old));
        let (file, _) = upgrade(&old, TEST_MIGRATIONS, NEXT, &mut Vec::new()).unwrap();
        assert!(validate::validate(&file).is_empty(), "{:#?}", validate::validate(&file));
        assert_eq!(
            file.schemas.get(relations::ATTRIBUTE),
            schema::declarations(&[], true).get(relations::ATTRIBUTE)
        );
    }

    /// A migrated file declares the kinds it stores, however the kind got
    /// there: a non-zero counter of the test kind, which no sample has,
    /// declares its attribute, its kind option and its optional counter, and
    /// the file validates.
    #[cfg(feature = "test-kinds")]
    #[test]
    fn a_migrated_file_declares_a_kind_its_counters_name() {
        let mut old = current();
        let project = old
            .data
            .iter_mut()
            .find_map(|node| node.attributes.get_mut(schema::PROJECT))
            .unwrap();
        project["counters"]["dummy"] = 2.into();
        let (file, _) = upgrade(&old, TEST_MIGRATIONS, NEXT, &mut Vec::new()).unwrap();
        assert!(validate::validate(&file).is_empty(), "{:#?}", validate::validate(&file));
        let declared = &file.schemas["archicraft::dummy"]["value"]["objectRestrictions"]["values"];
        assert!(declared["origin"].is_object(), "{declared}");
        let project = &file.schemas[schema::PROJECT]["value"]["objectRestrictions"]["values"];
        assert_eq!(
            project["counters"]["objectRestrictions"]["values"]["dummy"],
            serde_json::json!({"dataType": "Integer", "optional": true})
        );
        let element = &file.schemas[schema::ELEMENT]["value"]["objectRestrictions"]["values"];
        assert_eq!(
            element["kind"]["enumRestrictions"]["options"],
            serde_json::json!(["wall", "slab", "space", "column", "dummy"])
        );
    }

    /// ANN-010, IFX-062: a migrated file declares the members of every kind
    /// its annotation entries hold, the entry's kind found from the entry
    /// itself without a counter, so the annotations of a file written at the
    /// current format survive the next migration: the file validates,
    /// declares no attribute of the note's own and the note loads.
    #[cfg(feature = "test-kinds")]
    #[test]
    fn a_migrated_file_with_annotations_keeps_declaring_them() {
        let mut old = current();
        let project = old.data.iter().find_map(|n| n.attributes.get(schema::PROJECT)).unwrap();
        let layer = project["layers"][0]["id"].clone();
        let storey = old
            .data
            .iter_mut()
            .find(|n| n.attributes.contains_key(schema::STOREY))
            .unwrap();
        let id = uuid::Uuid::new_v4();
        let entry = serde_json::json!({
            "id": id.to_string(),
            "name": "NT-001",
            "ifcClass": "IfcAnnotation",
            "kind": "note",
            "layer": layer,
            "locked": false,
            "position": "undefined",
            "note": {"view": {"type": "plan", "storey": storey.path}, "at": [1.0, 2.0], "text": "Hall"},
        });
        storey
            .attributes
            .insert(annotations::ATTRIBUTE.into(), serde_json::json!([entry]));
        let (file, _) = upgrade(&old, TEST_MIGRATIONS, NEXT, &mut Vec::new()).unwrap();
        assert!(validate::validate(&file).is_empty(), "{:#?}", validate::validate(&file));
        let declared = &file.schemas[annotations::ATTRIBUTE]["value"]["arrayRestrictions"]["value"];
        assert!(
            declared["objectRestrictions"]["values"]["note"].is_object(),
            "{declared}"
        );
        assert!(!file.schemas.contains_key("archicraft::note"));

        let outcome = reader::read_with(&old, TEST_MIGRATIONS, NEXT).unwrap();
        let note = outcome
            .project
            .element(archicraft_model::ElementId::from_uuid(id))
            .unwrap();
        assert_eq!(note.name, "NT-001");
        assert_eq!(outcome.project.elements.len(), 13);
    }

    /// A file at the target format is read without copying or reporting,
    /// with the test chain as with the registered one: `upgrade` returns no
    /// migrated copy, so the reader reads the file it was given.
    #[test]
    fn a_file_at_the_target_format_is_left_as_it_is() {
        let mut problems = Vec::new();
        assert!(upgrade(&current(), TEST_MIGRATIONS, FORMAT_VERSION, &mut problems).is_none());
        assert!(problems.is_empty());
        let bytes = saved(&samples::two_storey_shell());
        let file = validate::parse(&bytes).unwrap();
        assert!(upgrade(&file, MIGRATIONS, FORMAT_VERSION, &mut problems).is_none());
        assert!(problems.is_empty());
        let raw = current_raw(&bytes);
        assert!(upgrade(&raw, MIGRATIONS, FORMAT_VERSION, &mut problems).is_none());
        assert!(problems.is_empty());
        assert_eq!(reader::read(&raw).unwrap().migrated, None);
    }

    /// IFX-062, SPC-001: spaces came with one step that changes nothing,
    /// because files of the formats before it hold no spaces; it exists so
    /// that a reader of those formats sees a file with spaces as newer.
    #[test]
    fn the_spaces_step_changes_nothing() {
        let steps: Vec<&Migration> = MIGRATIONS
            .iter()
            .filter(|m| m.description == "ifcx-migration-adds-spaces")
            .collect();
        assert_eq!(steps.len(), 1, "{MIGRATIONS:?}");
        let mut file = format_1();
        let mut problems = Vec::new();
        apply(steps[0], &mut file, &mut problems);
        assert_eq!(file, format_1());
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// IFX-062, ANN-007: texts came with the step from format 2, which gives
    /// the project of an older file the template's text styles, written as
    /// the writer writes them, and changes nothing else; a project that
    /// somehow has text styles keeps them.
    #[test]
    fn the_texts_step_adds_the_template_text_styles() {
        let step = MIGRATIONS.iter().find(|m| m.from == 2).unwrap();
        assert_eq!(step.description, "ifcx-migration-adds-texts");
        let original = validate::parse(FORMAT_2).unwrap();
        let mut file = original.clone();
        let mut problems = Vec::new();
        apply(step, &mut file, &mut problems);
        assert!(problems.is_empty(), "{problems:#?}");
        let project = file
            .data
            .iter_mut()
            .find_map(|n| n.attributes.get_mut(schema::PROJECT))
            .unwrap();
        let expected: Vec<Value> = template_text_styles().iter().map(writer::text_style_record).collect();
        assert_eq!(project["textStyles"], Value::Array(expected));
        project.as_object_mut().unwrap().remove("textStyles");
        assert_eq!(file, original, "nothing else changes");

        let mut kept = validate::parse(FORMAT_2).unwrap();
        let project = kept
            .data
            .iter_mut()
            .find_map(|n| n.attributes.get_mut(schema::PROJECT))
            .unwrap();
        project["textStyles"] = serde_json::json!([]);
        let before = kept.clone();
        apply(step, &mut kept, &mut problems);
        assert_eq!(kept, before);
    }

    /// IFX-062, SPC-001, ANN-007: a reader of an earlier format, the chain
    /// up to that format, flags a file with the kind the next format added
    /// as written by a newer version, so it is not overwritten without
    /// confirmation: a reader of format 1 a file with spaces, a reader of
    /// format 2 one with texts. This release reads both as current.
    #[test]
    fn an_older_reader_flags_a_file_of_a_later_format_as_newer() {
        for (project, format) in [
            (samples::two_storey_shell_with_spaces(), 1),
            (samples::annotation_sample(), 2),
        ] {
            let bytes = saved(&project);
            let file = validate::parse_raw(&bytes).unwrap();
            let older = &MIGRATIONS[..usize::try_from(format - 1).unwrap()];
            let outcome = reader::read_with(&file, older, format).unwrap();
            assert!(outcome.newer_format, "{}", project.info.name);
            let version = usize::try_from(FORMAT_VERSION).unwrap();
            assert!(
                messages(&outcome.problems, Severity::Warning)
                    .contains(&format!("ifcx-newer-format(version={version})")),
                "{:#?}",
                outcome.problems
            );
            let current = reader::read(&file).unwrap();
            assert!(!current.newer_format);
            assert!(current.problems.is_empty(), "{:#?}", current.problems);
        }
    }

    /// A format without a step is reported and read as it is; a file that
    /// no step could upgrade at all counts as not migrated.
    #[test]
    fn a_missing_step_is_reported() {
        let outcome = reader::read_with(&current(), &[], NEXT).unwrap();
        assert_eq!(
            messages(&outcome.problems, Severity::Warning),
            [format!("ifcx-migration-unknown(version={FORMAT_VERSION})")]
        );
        assert_eq!(outcome.migrated, None);

        let mut problems = Vec::new();
        let current = current();
        let (file, report) = upgrade(&current, &TEST_MIGRATIONS[1..], NEXT + 1, &mut problems).unwrap();
        assert_eq!(
            report,
            MigrationReport {
                from: FORMAT_VERSION,
                to: NEXT,
                steps: vec!["test-description-added"],
            }
        );
        assert_eq!(
            messages(&problems, Severity::Warning),
            [format!("ifcx-migration-unknown(version={NEXT})")]
        );
        assert_eq!(format_version(&file).unwrap().1, NEXT);
    }

    /// IFX-062: the registered chain has one step for every format before
    /// [`FORMAT_VERSION`], in format order from format 1, and none beyond
    /// it; each step has a test of its own on a minimal file below.
    #[test]
    fn migrations_are_contiguous() {
        for (i, step) in MIGRATIONS.iter().enumerate() {
            assert_eq!(usize::try_from(step.from).unwrap(), i + 1, "{MIGRATIONS:?}");
        }
        assert_eq!(MIGRATIONS.last().map(|m| m.from), Some(FORMAT_VERSION - 1));
        // NFR-L10N-001: the load report renders each step's description.
        assert!(MIGRATIONS.iter().all(|m| ALL_KEYS.contains(&m.description)));
    }

    /// The registered step from `from`.
    fn step(from: u32) -> &'static Migration {
        MIGRATIONS.iter().find(|m| m.from == from).unwrap()
    }

    /// A minimal file of `format`, the least a step sees: one project node
    /// with `project`, its format version set, and nothing else.
    fn minimal(format: u32, mut project: Value) -> IfcxFile {
        project["formatVersion"] = format.to_string().into();
        let file = serde_json::json!({
            "header": {
                "id": "minimal",
                "ifcxVersion": "ifcx_alpha",
                "dataVersion": "1",
                "author": "Test",
                "timestamp": "2026-11-10T00:00:00Z",
            },
            "imports": [],
            "schemas": {},
            "data": [{"path": "project", "attributes": {schema::PROJECT: project}}],
        });
        validate::parse(&serde_json::to_vec(&file).unwrap()).unwrap()
    }

    /// The project attribute of `file`'s single node.
    fn project_of(file: &IfcxFile) -> &Value {
        &file.data[0].attributes[schema::PROJECT]
    }

    /// IFX-062, SPC-001: the spaces step changes nothing of a minimal file.
    #[test]
    fn the_spaces_step_changes_nothing_of_a_minimal_file() {
        let original = minimal(1, serde_json::json!({"toolDefaults": {}, "counters": {"wall": 0}}));
        let mut file = original.clone();
        let mut problems = Vec::new();
        apply(step(1), &mut file, &mut problems);
        assert_eq!(file, original);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// IFX-062, ANN-007: the texts step gives a minimal project the
    /// template's text styles.
    #[test]
    fn the_texts_step_gives_a_minimal_file_the_template_text_styles() {
        let mut file = minimal(2, serde_json::json!({}));
        let mut problems = Vec::new();
        apply(step(2), &mut file, &mut problems);
        let expected: Vec<Value> = template_text_styles().iter().map(writer::text_style_record).collect();
        assert_eq!(project_of(&file)["textStyles"], Value::Array(expected));
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// IFX-062, ELM-001: the step from format 3 moves every member of a
    /// tool-defaults slot that is not one of the common members (layer,
    /// position, structural function, IFC class, predefined type) into the
    /// slot's `parameters`, in their order, the material among them, and
    /// writes the common members first, in the writer's order. A slot that
    /// is not an object and a project without tool defaults stay as they
    /// are.
    #[test]
    fn the_tool_parameters_step_nests_the_kind_parameters_of_a_minimal_file() {
        let mut file = minimal(
            3,
            serde_json::json!({
                "toolDefaults": {
                    "wall": {
                        "thickness": 0.25,
                        "referenceLine": "outside",
                        "baseOffset": 0,
                        "top": {"link": "relative", "value": 0, "relative": 1},
                        "material": "m",
                        "layer": "l",
                        "position": "exterior",
                        "structuralFunction": "load-bearing",
                        "ifcClass": "IfcWall",
                        "predefinedType": "SOLIDWALL",
                    },
                    "text": {
                        "anchorPos": "bottom_left",
                        "angle": 0,
                        "style": "s",
                        "layer": "l",
                        "position": "undefined",
                        "ifcClass": "IfcAnnotation",
                    },
                    "broken": "not a slot",
                },
                "counters": {"wall": 4},
            }),
        );
        let mut problems = Vec::new();
        apply(step(3), &mut file, &mut problems);
        assert!(problems.is_empty(), "{problems:#?}");
        let expected = serde_json::json!({
            "wall": {
                "layer": "l",
                "position": "exterior",
                "structuralFunction": "load-bearing",
                "ifcClass": "IfcWall",
                "predefinedType": "SOLIDWALL",
                "parameters": {
                    "thickness": 0.25,
                    "referenceLine": "outside",
                    "baseOffset": 0,
                    "top": {"link": "relative", "value": 0, "relative": 1},
                    "material": "m",
                },
            },
            "text": {
                "layer": "l",
                "position": "undefined",
                "ifcClass": "IfcAnnotation",
                "parameters": {"anchorPos": "bottom_left", "angle": 0, "style": "s"},
            },
            "broken": "not a slot",
        });
        // Compared as text, so that the order of the members counts too.
        assert_eq!(project_of(&file)["toolDefaults"].to_string(), expected.to_string());
        assert_eq!(project_of(&file)["counters"], serde_json::json!({"wall": 4}));

        let original = minimal(3, serde_json::json!({"counters": {}}));
        let mut file = original.clone();
        apply(step(3), &mut file, &mut problems);
        assert_eq!(file, original);
    }

    /// IFX-062, PRF-004: the profiles step changes nothing of a minimal
    /// file: a project of format 4 has no profiles, and the reader reads a
    /// missing `profiles` member as none.
    #[test]
    fn the_profiles_step_changes_nothing_of_a_minimal_file() {
        let original = minimal(4, serde_json::json!({"toolDefaults": {}, "counters": {"wall": 0}}));
        let mut file = original.clone();
        let mut problems = Vec::new();
        apply(step(4), &mut file, &mut problems);
        assert_eq!(file, original);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// IFX-062, COL-001: the columns step changes nothing of a minimal file:
    /// a project of format 5 has no columns, no column tool slot and no
    /// column counter, which the reader then takes from the template.
    #[test]
    fn the_columns_step_changes_nothing_of_a_minimal_file() {
        let original = minimal(5, serde_json::json!({"toolDefaults": {}, "counters": {"wall": 0}}));
        let mut file = original.clone();
        let mut problems = Vec::new();
        apply(step(5), &mut file, &mut problems);
        assert_eq!(file, original);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// IFX-062: the tool defaults of a file written at format 3, migrated,
    /// are the members this release writes for the same project, in the
    /// same order: the annotation sample, the project of the frozen format 3
    /// file. The column tool's slot is not among them: format 6 added it,
    /// and the reader gives a file of an earlier format the template's
    /// ([`super::super::kinds::unstored`]).
    #[test]
    fn a_migrated_format_3_file_has_the_tool_defaults_this_release_writes() {
        let tool_defaults = |file: &IfcxFile| {
            let project = file
                .data
                .iter()
                .find_map(|n| n.attributes.get(schema::PROJECT))
                .unwrap();
            let mut slots = project["toolDefaults"].as_object().unwrap().clone();
            slots.shift_remove("column");
            Value::Object(slots).to_string()
        };
        let format_3 = validate::parse(FORMAT_3).unwrap();
        let (migrated, report) = upgrade(&format_3, MIGRATIONS, FORMAT_VERSION, &mut Vec::new()).unwrap();
        assert_eq!(report.from, 3);
        let written = validate::parse(&saved(&samples::annotation_sample())).unwrap();
        assert_eq!(tool_defaults(&migrated.to_values().unwrap()), tool_defaults(&written));
    }
}
