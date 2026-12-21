//! Message keys for user-visible text produced by the model (NFR-L10N-001).
//!
//! The model has no message catalogue and no user-interface dependencies
//! (NFR-MNT-002). Where it produces text for the user, such as command
//! labels, it returns a [`Message`]: a key and typed arguments. The
//! application looks the key up in its catalogue (`locales/en/model.ftl` in
//! archicraft-app) and formats the arguments: lengths and angles in the
//! project units, element kinds as localized nouns, counts with the user's
//! number format and the language's plural rules.
//!
//! Every key the crate emits is listed in [`ALL_KEYS`], so the application
//! can check that its catalogue covers them. [`Message`]'s `Display` is the
//! key form, for example `model-label-delete-elements(count=3)`, for logs and
//! the command journal; the user interface never shows it.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::element::KindTag;

/// Every message key archicraft-model emits, including the label and noun
/// keys of the element kinds ([`crate::kinds::KindDescriptor`]).
pub const ALL_KEYS: &[&str] = &[
    // Command labels (Command::label).
    "model-label-create-kind",
    "model-label-create-elements",
    "model-label-delete-elements",
    "model-label-edit-elements",
    "model-label-inject-settings",
    "model-label-pick-up-settings",
    "model-label-save-camera",
    "model-label-update-camera",
    "model-label-rename-view",
    "model-label-delete-view",
    "model-label-move-elements",
    "model-label-insert-storey",
    "model-label-delete-storey",
    "model-label-rename-storey",
    "model-label-storey-elevation",
    "model-label-storey-height",
    "model-label-cut-plane",
    "model-label-new-layer",
    "model-label-change-layer",
    "model-label-delete-layer",
    "model-label-new-material",
    "model-label-change-material",
    "model-label-delete-material",
    "model-label-new-profile",
    "model-label-change-profile",
    "model-label-delete-profile",
    "model-label-tool-settings",
    "model-label-project-settings",
    "model-label-project-info",
    "model-label-spatial-names",
    "model-label-location",
    "model-label-group",
    "model-label-ungroup",
    "model-label-rename-group",
    "model-label-insert-relation",
    "model-label-remove-relation",
    // Reshape labels (ReshapeOp::label_key; EDT-008, EDT-010, EDT-015).
    "model-label-move-node",
    "model-label-insert-node",
    "model-label-delete-node",
    "model-label-move-edge",
    "model-label-offset-edge",
    "model-label-offset-all",
    "model-label-chamfer",
    "model-label-curve-edge",
    "model-label-straighten-edge",
    "model-label-move-face",
    "model-label-offset-wall",
    "model-label-union",
    "model-label-difference",
    "model-label-add-hole",
    "model-label-delete-hole",
    "model-label-offset-copy",
    // Element kinds (KindDescriptor::label_key and noun_key).
    "model-kind-wall",
    "model-kind-wall-noun",
    "model-kind-slab",
    "model-kind-slab-noun",
    "model-kind-space",
    "model-kind-space-noun",
    "model-kind-text",
    "model-kind-text-noun",
    "model-kind-column",
    "model-kind-column-noun",
    // The test kinds (feature `test-kinds`), listed in every build so that
    // the application's catalogue is the same in test and release builds.
    "model-kind-test",
    "model-kind-test-noun",
    "model-kind-test-annotation",
    "model-kind-test-annotation-noun",
    // Selectable parts (Kind::part_label, Outline::part_label; SEL-008).
    "model-part-node",
    "model-part-hole-node",
    "model-part-edge",
    "model-part-hole-edge",
    "model-part-outline",
    "model-part-hole",
    "model-part-skin",
    "model-part-reference-line",
    "model-part-exterior-face",
    "model-part-interior-face",
    "model-part-segment",
    "model-part-face",
    "model-part-solid-edge",
    "model-part-vertex",
    "model-part-frame",
    "model-part-panel",
    "model-part-step",
    // Command errors (CommandError::message).
    "model-error-no-change",
    "model-error-invalid-distance",
    "model-error-element-not-found",
    "model-error-duplicate-element-id",
    "model-error-element-invalid",
    "model-error-offset-copy-ids",
    "model-error-offset-copy-unsupported",
    "model-error-kind-change",
    "model-error-element-not-movable",
    "model-error-transform-unsupported",
    // Transformations (Transform::validate, TransformError; EDT-007).
    "model-transform-not-finite",
    "model-transform-scale-not-positive",
    "model-transform-mirror-points-coincide",
    "model-transform-axis-zero",
    "model-transform-refused-move",
    "model-transform-refused-rotation",
    "model-transform-refused-mirror",
    "model-transform-refused-vertical",
    "model-transform-refused-scale",
    "model-transform-refused-uneven-scale",
    "model-transform-refused-tilted",
    "model-transform-refused-profile-mirror",
    "model-error-transfer-unsupported",
    "model-error-duplicate-storey-id",
    "model-error-move-target-same",
    "model-error-target-storey-not-found",
    "model-error-linked-element-too-low",
    "model-error-linked-element-too-high",
    "model-error-duplicate-layer-id",
    "model-error-layer-not-found",
    "model-error-layer-name",
    "model-error-reassign-layer",
    "model-error-duplicate-material-id",
    "model-error-material-not-found",
    "model-error-replacement-material",
    "model-error-duplicate-profile-id",
    "model-error-profile-not-found",
    "model-error-replacement-profile",
    "model-error-profile-in-use",
    "model-error-default-missing",
    "model-error-default-invalid",
    "model-error-cut-plane-range",
    "model-error-tessellation-range",
    "model-error-display-precision",
    "model-error-project-name",
    "model-error-spatial-names",
    "model-error-location-invalid",
    "model-error-duplicate-group-id",
    "model-error-group-not-found",
    "model-error-group-name",
    "model-error-view-not-found",
    "model-error-view-name",
    "model-error-view-camera",
    "model-error-duplicate-view-id",
    "model-error-group-change",
    // Relation commands (check_relation; SRS 3.3).
    "model-error-relation-derived",
    "model-error-relation-not-found",
    "model-error-relation-end-missing",
    "model-error-relation-self",
    "model-error-relation-duplicate",
    "model-error-host-twice",
    "model-error-host-cycle",
    // Element validation (validate.rs, Kind::validate).
    "model-error-coordinates-range",
    "model-error-polygon-points",
    "model-error-polygon-area",
    "model-error-polygon-sliver",
    "model-error-polygon-self-intersection",
    "model-error-polygon-self-intersection-near",
    "model-error-hole-self-intersection",
    "model-error-hole",
    // Repairs of outlines (validate::repair_outline; EDT-018, EDT-019).
    "model-repair-merged-vertices",
    "model-repair-short-edges",
    "model-repair-slivers",
    "model-error-hole-outside",
    "model-error-holes-overlap",
    "model-error-slab-points",
    "model-error-space-points",
    "model-error-thickness-range",
    "model-error-base-offset-range",
    "model-error-top-offset-range",
    "model-error-slab-offset-range",
    "model-error-wall-length",
    "model-error-reference-line-range",
    "model-error-wall-height-range",
    "model-error-space-height-range",
    "model-error-linked-storey-range",
    "model-error-wall-top-storey-missing",
    "model-error-column-section-range",
    "model-error-column-rotation",
    "model-error-column-cut-angle",
    "model-error-column-height-range",
    "model-error-column-top-storey-missing",
    "model-error-element-name",
    "model-error-home-storey-missing",
    "model-error-element-layer-missing",
    "model-error-element-material-missing",
    "model-error-element-profile-missing",
    "model-error-profile-usage",
    "model-error-ifc-class-not-allowed",
    "model-error-predefined-type-not-allowed",
    "model-error-vertical-extent",
    "model-error-top-below-base",
    // Drafting views (drafting_view.rs).
    "model-error-view-storey-missing",
    "model-error-view-not-home-storey",
    // Texts and text styles (kinds/text.rs, text.rs; ANN-007).
    "model-error-text-content-empty",
    "model-error-text-angle",
    "model-error-text-size",
    "model-error-text-style-missing",
    "model-error-text-style-name",
    "model-error-text-style-size",
    "model-error-text-style-line-spacing",
    "model-error-text-style-duplicate-name",
    "model-error-duplicate-text-style-id",
    // Storeys (storey.rs).
    "model-error-no-storeys",
    "model-error-ground-not-in-list",
    "model-error-storeys-too-close",
    "model-error-storey-invalid-values",
    "model-error-storey-name",
    "model-error-storey-cut-plane",
    "model-error-storey-height-min",
    "model-error-storey-unknown",
    "model-error-last-storey",
    "model-error-no-ground-left",
    "model-error-invalid-elevation",
    "model-error-storey-below",
    "model-error-storey-above",
    "model-error-storey-collision",
    // Materials (material.rs).
    "model-error-material-name",
    "model-error-opacity-range",
    "model-error-priority-range",
    "model-error-colour-range",
    // Project (project.rs): plan grid, locks and integrity problems.
    "model-error-snap-grid-range",
    "model-error-construction-grid-range",
    "model-error-auxiliary-spacing",
    "model-error-grid-rotation",
    "model-error-grid-origin",
    "model-error-repair-threshold-range",
    "model-error-element-locked",
    "model-error-layer-locked",
    "model-problem-home-storey-missing",
    "model-problem-layer-missing",
    "model-problem-material-missing",
    "model-problem-text-style-missing",
    "model-problem-relation-end-missing",
    "model-problem-relation-ends-missing",
    "model-problem-profile-material-missing",
    // Outline edits (outline/edit.rs, ReshapeError).
    "model-error-ring-missing",
    "model-error-node-missing",
    "model-error-edge-missing",
    "model-error-offset-collapse",
    "model-error-chamfer-length",
    "model-error-curve-edge",
    "model-error-reshape-part",
    "model-error-union-disjoint",
    "model-error-difference-split",
    "model-error-difference-everything",
    "model-error-boolean-no-change",
    "model-error-reshape-unsupported",
    // Wall edits (kinds/wall.rs, wall_join.rs; WAL-033, WAL-004).
    "model-error-face-on-reference-line",
    "model-error-joined-wall-reversed",
    // Profiles (validate.rs, validate_profile and check_parametric_shape).
    "model-error-profile-name",
    "model-error-profile-origin",
    "model-error-profile-material-missing",
    "model-error-profile-dimension-range",
    "model-error-profile-dimension-limit",
    "model-error-profile-radius-limit",
    "model-error-profile-no-regions",
    "model-error-profile-points",
    "model-error-profile-regions",
    "model-error-profile-size",
    "model-error-profile-position",
    "model-error-profile-crossings",
    "model-error-profile-region",
    "model-error-profile-regions-overlap",
    // Profile shapes and dimensions (profile.rs, label_key).
    "model-profile-shape-rectangle",
    "model-profile-shape-circle",
    "model-profile-shape-rectangular-hollow",
    "model-profile-shape-circular-hollow",
    "model-profile-shape-i",
    "model-profile-shape-t",
    "model-profile-shape-l",
    "model-profile-shape-u",
    "model-profile-shape-z",
    "model-profile-dimension-width",
    "model-profile-dimension-height",
    "model-profile-dimension-diameter",
    "model-profile-dimension-thickness",
    "model-profile-dimension-outer-radius",
    "model-profile-dimension-web",
    "model-profile-dimension-flange",
    "model-profile-dimension-root-radius",
    "model-profile-dimension-toe-radius",
    // Relations (relations.rs, Relation::label_key).
    "model-relation-storey-link",
    "model-relation-host",
    "model-relation-junction",
    "model-relation-trim",
    "model-relation-solid-operation",
    "model-relation-annotation-binding",
    // Typed lengths, angles and slopes (units.rs, ParseError::message).
    "model-error-parse-empty",
    "model-error-parse-length",
    "model-error-parse-angle",
    "model-error-parse-slope",
    // Drawing scales (drawing.rs, ScaleError::message).
    "model-error-parse-scale",
    "model-error-scale-range",
    // Unit names (units.rs, label_key).
    "model-unit-length-m",
    "model-unit-length-cm",
    "model-unit-length-mm",
    "model-unit-length-ft-in",
    "model-unit-length-ft",
    "model-unit-length-in",
    "model-unit-angle-deg",
    "model-unit-angle-dms",
    "model-unit-angle-grad",
    "model-unit-angle-rad",
    "model-unit-slope-deg",
    "model-unit-slope-percent",
    "model-unit-slope-ratio",
    "model-unit-area-m2",
    "model-unit-area-ft2",
    "model-unit-volume-m3",
    "model-unit-volume-ft3",
    // IFC classes (IfcClass::label_key) and wall reference lines
    // (ReferenceLine::label_key).
    "model-ifc-class-proxy",
    "model-ifc-class-wall",
    "model-ifc-class-slab",
    "model-ifc-class-roof",
    "model-ifc-class-column",
    "model-ifc-class-beam",
    "model-ifc-class-member",
    "model-ifc-class-plate",
    "model-ifc-class-covering",
    "model-ifc-class-footing",
    "model-ifc-class-pile",
    "model-ifc-class-railing",
    "model-ifc-class-stair",
    "model-ifc-class-ramp",
    "model-ifc-class-chimney",
    "model-ifc-class-shading-device",
    "model-ifc-class-curtain-wall",
    "model-ifc-class-furniture",
    "model-ifc-class-space",
    "model-ifc-class-geographic-element",
    "model-ifc-class-stair-flight",
    "model-ifc-class-opening-element",
    "model-ifc-class-door",
    "model-ifc-class-window",
    "model-ifc-class-grid",
    "model-ifc-class-annotation",
    "model-reference-line-outside",
    "model-reference-line-center",
    "model-reference-line-inside",
    "model-reference-line-custom",
    // Predefined types (PredefinedType::label_key).
    "model-predefined-type-floor",
    "model-predefined-type-roof",
    "model-predefined-type-landing",
    "model-predefined-type-base-slab",
    "model-predefined-type-pad-footing",
    "model-predefined-type-strip-footing",
    // Structural functions (StructuralFunction::label_key, ELM-020).
    "model-structural-function-undefined",
    "model-structural-function-load-bearing",
    "model-structural-function-non-load-bearing",
    // Field labels and option labels (fields.rs, KindDescriptor::fields).
    "model-field-material",
    "model-field-layer",
    "model-field-ifc-class",
    "model-field-predefined-type",
    "model-field-position",
    "model-field-structural-function",
    "model-field-thickness",
    "model-field-reference-line",
    "model-field-reference-offset",
    "model-field-base-offset",
    "model-field-top-mode",
    "model-field-height",
    "model-field-top-storey",
    "model-field-linked-storey",
    "model-field-top-offset",
    "model-field-slab-reference",
    "model-field-elevation-offset",
    "model-field-room-name",
    "model-field-default-name",
    "model-field-number",
    "model-field-content",
    "model-field-text-style",
    "model-field-text-size",
    "model-field-anchor-position",
    "model-field-angle",
    "model-field-x",
    "model-field-y",
    "model-field-section",
    "model-field-width",
    "model-field-depth",
    "model-field-diameter",
    "model-field-profile",
    "model-field-anchor",
    "model-field-rotation",
    "model-field-top-cut",
    "model-field-top-cut-angle",
    "model-field-bottom-cut",
    "model-field-bottom-cut-angle",
    "model-field-material-from-profile",
    "model-section-rectangular",
    "model-section-circular",
    "model-section-profile",
    "model-column-cut-horizontal",
    "model-column-cut-angle",
    "model-predefined-type-none",
    "model-position-undefined",
    "model-position-exterior",
    "model-position-interior",
    "model-top-mode-fixed",
    "model-top-mode-storey",
    "model-top-mode-relative",
    "model-top-linked-storey",
    "model-slab-reference-top",
    "model-slab-reference-bottom",
    // Text anchor positions (AnchorPos::label_key, ANN-007).
    "model-anchor-top-left",
    "model-anchor-top-center",
    "model-anchor-top-right",
    "model-anchor-middle-left",
    "model-anchor-center",
    "model-anchor-middle-right",
    "model-anchor-bottom-left",
    "model-anchor-bottom-center",
    "model-anchor-bottom-right",
    // Member anchors (Anchor::label_key, COL-001): the nine above and the
    // profile origin.
    "model-anchor-profile-origin",
];

/// Every argument name a [`Message`] of this crate uses. Names are
/// `&'static str`, so reading a message back (from a journal, for example)
/// maps the name onto this list.
pub const ARG_NAMES: &[&str] = &[
    "count", "kind", "min", "max", "name", "reason", "class", "lower", "upper", "layer", "text", "type", "relation",
    "storeys", "index", "hole", "role", "column", "row", "flight", "kinds",
];

/// A typed argument of a [`Message`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Arg {
    /// A number of things; selects the plural form.
    Count(u64),
    /// Text shown as is, such as an element or storey name.
    Text(String),
    /// A length in metres, shown in the project length unit.
    Length(f64),
    /// An angle in radians, shown in the project angle unit.
    Angle(f64),
    /// An element kind, shown as its localized noun.
    Kind(KindTag),
    /// Another message, rendered in place.
    Nested(Box<Message>),
}

/// User-visible text as a message key with named arguments (NFR-L10N-001).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(into = "StoredMessage")]
pub struct Message {
    key: &'static str,
    args: Vec<(&'static str, Arg)>,
}

impl Message {
    /// A message without arguments; add them with the builder methods.
    pub fn new(key: &'static str) -> Self {
        Self { key, args: Vec::new() }
    }

    pub fn key(&self) -> &'static str {
        self.key
    }

    /// The arguments, in the order they were added.
    pub fn args(&self) -> &[(&'static str, Arg)] {
        &self.args
    }

    /// The argument called `name`.
    pub fn arg(&self, name: &str) -> Option<&Arg> {
        self.args.iter().find(|(n, _)| *n == name).map(|(_, a)| a)
    }

    pub fn with(mut self, name: &'static str, arg: Arg) -> Self {
        self.args.push((name, arg));
        self
    }

    pub fn count(self, name: &'static str, n: usize) -> Self {
        self.with(name, Arg::Count(u64::try_from(n).unwrap_or(u64::MAX)))
    }

    pub fn text(self, name: &'static str, text: impl Into<String>) -> Self {
        self.with(name, Arg::Text(text.into()))
    }

    pub fn length(self, name: &'static str, meters: f64) -> Self {
        self.with(name, Arg::Length(meters))
    }

    pub fn angle(self, name: &'static str, radians: f64) -> Self {
        self.with(name, Arg::Angle(radians))
    }

    pub fn kind(self, name: &'static str, kind: KindTag) -> Self {
        self.with(name, Arg::Kind(kind))
    }

    pub fn nested(self, name: &'static str, message: Message) -> Self {
        self.with(name, Arg::Nested(Box::new(message)))
    }
}

impl fmt::Display for Arg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Arg::Count(n) => write!(f, "{n}"),
            Arg::Text(text) => write!(f, "{text:?}"),
            Arg::Length(meters) => write!(f, "{meters}m"),
            Arg::Angle(radians) => write!(f, "{radians}rad"),
            Arg::Kind(kind) => f.write_str(kind.code()),
            Arg::Nested(message) => write!(f, "{message}"),
        }
    }
}

/// The key form, for example `model-label-create-kind(kind=wall)`, for logs
/// and the journal.
impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key)?;
        if !self.args.is_empty() {
            f.write_str("(")?;
            for (i, (name, arg)) in self.args.iter().enumerate() {
                if i > 0 {
                    f.write_str(", ")?;
                }
                write!(f, "{name}={arg}")?;
            }
            f.write_str(")")?;
        }
        Ok(())
    }
}

/// The serialised form of a [`Message`], with owned key and names.
#[derive(Serialize, Deserialize)]
struct StoredMessage {
    key: String,
    args: Vec<(String, Arg)>,
}

impl From<Message> for StoredMessage {
    fn from(message: Message) -> Self {
        Self {
            key: message.key.to_owned(),
            args: message.args.into_iter().map(|(n, a)| (n.to_owned(), a)).collect(),
        }
    }
}

/// Looks `name` up in `list`, returning the static string.
fn known(list: &[&'static str], name: &str) -> Option<&'static str> {
    list.iter().copied().find(|k| *k == name)
}

// Written by hand: a derived impl would borrow the `&'static str` fields
// from the input.
impl<'de> Deserialize<'de> for Message {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let stored = StoredMessage::deserialize(deserializer)?;
        Message::try_from(stored).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<StoredMessage> for Message {
    type Error = String;

    fn try_from(stored: StoredMessage) -> Result<Self, String> {
        let key = known(ALL_KEYS, &stored.key).ok_or_else(|| format!("unknown message key {:?}", stored.key))?;
        let args = stored
            .args
            .into_iter()
            .map(|(name, arg)| {
                known(ARG_NAMES, &name)
                    .map(|n| (n, arg))
                    .ok_or_else(|| format!("unknown message argument {name:?}"))
            })
            .collect::<Result<_, String>>()?;
        Ok(Self { key, args })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_is_the_key_form() {
        assert_eq!(
            Message::new("model-label-new-layer").to_string(),
            "model-label-new-layer"
        );
        let message = Message::new("model-label-create-kind")
            .kind("kind", KindTag::Wall)
            .count("count", 2)
            .length("count", 0.25)
            .angle("count", 1.5)
            .text("kind", "A \"b\"")
            .nested("kind", Message::new("model-label-new-layer"));
        assert_eq!(
            message.to_string(),
            "model-label-create-kind(kind=wall, count=2, count=0.25m, count=1.5rad, kind=\"A \\\"b\\\"\", kind=model-label-new-layer)"
        );
    }

    #[test]
    fn unknown_keys_and_argument_names_are_rejected_on_reading() {
        let unknown_key = r#"{"key":"model-no-such-key","args":[]}"#;
        assert!(serde_json::from_str::<Message>(unknown_key).is_err());
        let unknown_arg = r#"{"key":"model-label-new-layer","args":[["nope",{"Count":1}]]}"#;
        assert!(serde_json::from_str::<Message>(unknown_arg).is_err());
    }

    #[test]
    fn keys_and_argument_names_are_unique() {
        for list in [ALL_KEYS, ARG_NAMES] {
            let unique: std::collections::BTreeSet<_> = list.iter().collect();
            assert_eq!(unique.len(), list.len());
        }
        assert!(ALL_KEYS.iter().all(|k| k.starts_with("model-")));
    }
}
