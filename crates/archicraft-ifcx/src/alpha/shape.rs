//! What the reader reads of each attribute value (NFR-SEC-003,
//! archicraft-rvz9c).
//!
//! The schemas of the `archicraft::` attributes allow members they do not
//! declare, and the reader reads only those they declare. A tree of a raw
//! value takes tens of times its text, so a member of a crafted file that
//! nothing reads, such as a list of millions of numbers, would need hundreds
//! of megabytes. The reader therefore parses a raw value with its [`Shape`]:
//! the members the shape names become a tree, every other member is read to
//! its end as a tree is and dropped as it is read ([`Skip`]), so the value
//! parses, or fails to, exactly as its tree would. The shapes follow from
//! the reader's own declarations ([`schema::read_by_reader`]), never from
//! those of the file, which may declare anything.
//!
//! A value of the wrong type keeps its type but not its content: a list or
//! an object where the shape has something else is kept empty, so that the
//! reader reports the wrong type as it would of the whole tree without
//! building it. The reader reads the members of a value only once it has
//! the type the shape gives it, and prints no value, so its reports are
//! those of the whole tree. A tree, as tests and the fuzz targets hold
//! files, is read whole.

use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

use serde::Deserialize;
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;
use serde_json::{Map, Number, Value};

use super::schema;
use crate::container::{Key, RAW_VALUE_TOKEN, Skip, raw_value_key_refused};

/// What the reader reads of a value.
#[derive(Debug, PartialEq)]
pub(crate) enum Shape {
    /// The whole value: a place whose declaration says nothing of its
    /// content.
    Whole,
    /// A number, string, boolean or null, kept as it is.
    Scalar,
    /// A list, each item read as the shape.
    List(Box<Shape>),
    /// An object whose members `fields` are read, each as its shape. Other
    /// members are skipped, or, with `keys`, kept as null for a reader that
    /// names them: it reports the tools of the defaults that it does not
    /// know (`ifcx-tool-unknown`).
    Object { fields: HashMap<String, Shape>, keys: bool },
}

impl Shape {
    /// The shape of a value description (IFX-061): its declared members and
    /// items, each with its own shape; a description that inherits others
    /// or declares no content is read whole.
    pub(crate) fn of(description: &Value) -> Self {
        if description.get("inherits").is_some() {
            return Self::Whole;
        }
        match description["dataType"].as_str() {
            Some("Object") => match description
                .pointer("/objectRestrictions/values")
                .and_then(Value::as_object)
            {
                Some(values) => Self::Object {
                    fields: values
                        .iter()
                        .map(|(key, value)| (key.clone(), Self::of(value)))
                        .collect(),
                    keys: false,
                },
                None => Self::Whole,
            },
            Some("Array") => match description.pointer("/arrayRestrictions/value") {
                Some(item) => Self::List(Box::new(Self::of(item))),
                None => Self::Whole,
            },
            Some(_) => Self::Scalar,
            None => Self::Whole,
        }
    }

    /// The value of `raw` as the reader reads it: a tree of what the shape
    /// names, failing exactly when the whole tree fails to parse.
    pub(crate) fn read(&self, raw: &RawValue) -> Result<Value, serde_json::Error> {
        let mut deserializer = serde_json::Deserializer::from_str(raw.get());
        let value = self.deserialize(&mut deserializer)?;
        deserializer.end()?;
        Ok(value)
    }
}

/// The shape of the attribute `id`, if the reader reads it.
pub(crate) fn of_attribute(id: &str) -> Option<&'static Shape> {
    static SHAPES: OnceLock<HashMap<&'static str, Shape>> = OnceLock::new();
    SHAPES
        .get_or_init(|| {
            schema::read_by_reader()
                .into_iter()
                .map(|(id, description)| {
                    let mut shape = Shape::of(&description);
                    if id == schema::PROJECT
                        && let Shape::Object { fields, .. } = &mut shape
                        && let Some(Shape::Object { keys, .. }) = fields.get_mut("toolDefaults")
                    {
                        *keys = true;
                    }
                    (id, shape)
                })
                .collect()
        })
        .get(id)
}

impl<'de> DeserializeSeed<'de> for &Shape {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        match self {
            Shape::Whole => Value::deserialize(deserializer),
            _ => deserializer.deserialize_any(Read(self)),
        }
    }
}

/// Builds the tree of a value as `serde_json` builds a [`Value`], of what
/// the shape names.
struct Read<'s>(&'s Shape);

impl<'de> Visitor<'de> for Read<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("any valid JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(Value::Number(value.into()))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(Number::from_f64(value).map_or(Value::Null, Value::Number))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Value, S::Error> {
        let mut items = Vec::new();
        match self.0 {
            Shape::List(item) => {
                while let Some(value) = seq.next_element_seed(&**item)? {
                    items.push(value);
                }
            }
            _ => while seq.next_element_seed(Skip)?.is_some() {},
        }
        Ok(Value::Array(items))
    }

    fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Value, M::Error> {
        let first = map.next_key_seed(Key)?;
        if first.as_deref() == Some(RAW_VALUE_TOKEN) {
            return Err(raw_value_key_refused());
        }
        let (fields, keys) = match self.0 {
            Shape::Object { fields, keys } => (Some(fields), *keys),
            _ => (None, false),
        };
        let mut values = Map::new();
        let mut key = first;
        while let Some(name) = key {
            match fields.and_then(|fields| fields.get(name.as_ref())) {
                Some(shape) => {
                    let value = map.next_value_seed(shape)?;
                    values.insert(name.into_owned(), value);
                }
                None => {
                    map.next_value_seed(Skip)?;
                    if keys {
                        values.insert(name.into_owned(), Value::Null);
                    }
                }
            }
            key = map.next_key_seed(Key)?;
        }
        Ok(Value::Object(values))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::validate;

    fn raw(text: &str) -> &RawValue {
        serde_json::from_str(text).unwrap()
    }

    /// A shape of the reader's declarations: an object with a number, a
    /// list of objects with a name, and an object whose other members the
    /// reader names.
    fn shape() -> Shape {
        let mut shape = Shape::of(&schema::object(&[
            ("size", schema::real()),
            ("items", schema::array(schema::object(&[("name", schema::string())]))),
            ("named", schema::object(&[("known", schema::integer())])),
        ]));
        if let Shape::Object { fields, .. } = &mut shape
            && let Some(Shape::Object { keys, .. }) = fields.get_mut("named")
        {
            *keys = true;
        }
        shape
    }

    /// NFR-SEC-003: of raw text, a value keeps the members its shape names,
    /// at every depth, and drops the others; the members of an object whose
    /// reader names them stay as null; later members of the same name win,
    /// as in a tree.
    #[test]
    fn a_value_keeps_only_the_members_its_shape_names() {
        let text = r#"{"size": 2.5, "other": [1, {"a": "b"}], "items": [{"name": "x", "extra": [[1, 2]]}, {"no": 1}],
            "named": {"known": 3, "unknown": {"deep": [1]}, "also": 4}, "size": 7}"#;
        assert_eq!(
            shape().read(raw(text)).unwrap(),
            json!({"size": 7, "items": [{"name": "x"}, {}], "named": {"known": 3, "unknown": null, "also": null}})
        );
    }

    /// NFR-SEC-003, PRJ-008: a list or an object where the shape has
    /// another type is kept empty, so the reader reports the wrong type
    /// without its content; a scalar is kept as it is wherever it is.
    #[test]
    fn a_value_of_the_wrong_type_keeps_its_type_but_not_its_content() {
        let text = r#"{"size": [1, 2], "items": {"name": "x"}, "named": [{"known": 1}]}"#;
        assert_eq!(
            shape().read(raw(text)).unwrap(),
            json!({"size": [], "items": {}, "named": []})
        );
        let text = r#"{"size": {"a": 1}, "items": "none", "named": 5}"#;
        assert_eq!(
            shape().read(raw(text)).unwrap(),
            json!({"size": {}, "items": "none", "named": 5})
        );
        for text in [
            "[1, {\"size\": 1}]",
            "\"text\"",
            "-3",
            "18446744073709551615",
            "1.5e300",
            "true",
            "null",
        ] {
            let tree: Value = serde_json::from_str(text).unwrap();
            let expected = if tree.is_array() { json!([]) } else { tree };
            assert_eq!(shape().read(raw(text)).unwrap(), expected, "{text}");
        }
    }

    /// NFR-SEC-003: a value whose tree does not parse does not parse with a
    /// shape either, even in a member nothing reads. An object whose first
    /// key is the raw-value key of `serde_json` is no raw value
    /// (RUSTSEC-2026-0650); text that holds one anyway is refused where its
    /// key ends, at any depth, as the tree parser of a file refuses it
    /// (`validate::parse`). As a later key it is a member like any other.
    #[test]
    fn a_value_parses_as_its_tree_does() {
        for (text, column) in [
            (
                r#"{"$serde_json::private::RawValue": "{\"size\": 1, \"other\": 2}"}"#,
                33,
            ),
            (
                r#"{"items": [{"name": {"$serde_json::private::RawValue": "\"x\""}}]}"#,
                53,
            ),
            (r#"{"other": [{"$serde_json::private::RawValue": 1}]}"#, 44),
        ] {
            assert!(serde_json::from_str::<&RawValue>(text).is_err(), "{text}");
            let refused = shape()
                .deserialize(&mut serde_json::Deserializer::from_str(text))
                .unwrap_err();
            assert_eq!(
                refused.to_string(),
                format!("unsupported nesting of RawValue at line 1 column {column}"),
                "{text}"
            );
        }
        let text = r#"{"size": 1, "$serde_json::private::RawValue": 2}"#;
        assert_eq!(shape().read(raw(text)).unwrap(), json!({"size": 1}));
        for text in [
            r#"{"other": 1e400}"#,
            r#"{"other": "\ud800"}"#,
            r#"{"items": [{"extra": -1e999}]}"#,
        ] {
            assert!(serde_json::from_str::<Value>(text).is_err(), "{text}");
            assert!(shape().read(raw(text)).is_err(), "{text}");
        }
        let deep = format!("{{\"other\": {}{}}}", "[".repeat(200), "]".repeat(200));
        assert!(serde_json::from_str::<Value>(&deep).is_err());
        assert!(shape().read(raw(&deep)).is_err());
    }

    /// A description that inherits others or declares no content is read
    /// whole, an object's members and a list's items as declared.
    #[test]
    fn a_description_without_content_is_read_whole() {
        assert_eq!(Shape::of(&json!({"dataType": "Object"})), Shape::Whole);
        assert_eq!(Shape::of(&json!({"dataType": "Array"})), Shape::Whole);
        assert_eq!(
            Shape::of(&json!({"inherits": ["a"], "dataType": "String"})),
            Shape::Whole
        );
        assert_eq!(Shape::of(&json!({})), Shape::Whole);
        assert_eq!(
            Shape::of(&schema::array(schema::point2())),
            Shape::List(Box::new(Shape::List(Box::new(Shape::Scalar))))
        );
    }

    /// The `archicraft::` attributes of the golden files and of the sample
    /// projects as the writer writes them.
    fn written_attributes() -> Vec<(String, String, String)> {
        let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
        let mut files: Vec<Vec<u8>> = std::fs::read_dir(golden)
            .unwrap()
            .map(|entry| std::fs::read(entry.unwrap().path()).unwrap())
            .collect();
        for (_, build) in archicraft_model::samples::catalogue() {
            let project = build();
            let geometry = archicraft_geometry::ModelGeometry::evaluate(&project);
            let options = crate::WriteOptions {
                author: "Test".into(),
                timestamp: "2026-11-30T12:00:00Z".into(),
                data_version: 1,
            };
            files.push(crate::save(&project, &geometry, &options, false).0);
        }
        let mut attributes = Vec::new();
        for bytes in files {
            let file = validate::parse_raw(&bytes).unwrap();
            for node in &file.data {
                for (id, value) in &node.attributes {
                    if id.starts_with("archicraft::") {
                        attributes.push((node.path.clone(), id.clone(), value.get().to_owned()));
                    }
                }
            }
        }
        attributes
    }

    /// IFX-061, NFR-SEC-003: the reader reads every member the writer
    /// writes: each `archicraft::` attribute of the golden files and the
    /// sample projects has a shape and keeps all of its tree with it. A
    /// member the writer adds without declaring it fails here, before the
    /// reader would skip it.
    #[test]
    fn the_reader_reads_every_member_the_writer_writes() {
        let attributes = written_attributes();
        assert!(attributes.len() > 100, "{}", attributes.len());
        for (path, id, text) in attributes {
            let shape = of_attribute(&id).unwrap_or_else(|| panic!("{id} has no shape"));
            let tree: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(shape.read(raw(&text)).unwrap(), tree, "{path}: {id}");
        }
    }
}
