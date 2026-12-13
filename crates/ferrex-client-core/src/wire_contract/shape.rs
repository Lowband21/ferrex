//! Shape probing: what this crate's decoder does at every JSON path a root's
//! fixtures reach.
//!
//! Each probe changes one thing in a copy of a fixture and decodes it again
//! through the root's decoder. The outcome is [`Outcome::Ignored`] (the same
//! projection), [`Outcome::Changes`] (another projection) or
//! [`Outcome::Fails`] (no projection). Outcomes at the same normalized path
//! (array elements as `[]`, map entries as `{}`, the fields of an internally
//! tagged variant as `<variant>`) merge to the worst one.
//!
//! The probes:
//! - **removal** of each key, which tells a required field from an optional
//!   one;
//! - **null** in place of each non-null value;
//! - an **unknown key** added to each object (not maps or external enums);
//! - an **unknown variant** at each registered enum path;
//! - an **unknown string** in place of each other string. A string the
//!   decoder then refuses is constrained, and must be a UUID or date-time
//!   (detected) or be listed in the root's `checked` rules. That catches an
//!   enum the registry does not know.
use super::{Enum, Fixture, Root, Tagging};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// What one mutation of a fixture does to its decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Outcome {
    /// It decodes to the same projection.
    Ignored,
    /// It decodes, to another projection.
    Changes,
    /// It no longer decodes.
    Fails,
}

impl Outcome {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Ignored => "ignored",
            Self::Changes => "changes",
            Self::Fails => "fails",
        }
    }
}

/// The two probes whose non-ignored outcomes the strict-path table lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Probe {
    /// An unknown key added to the object at the path.
    UnknownKey,
    /// An unknown variant at the enum path.
    UnknownVariant,
}

impl Probe {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::UnknownKey => "unknown key",
            Self::UnknownVariant => "unknown variant",
        }
    }
}

const UNKNOWN_KEY: &str = "zz_unknown_key";
const UNKNOWN_STRING: &str = "zz_unknown";
const UNKNOWN_EXTERNAL: &str = "ZzUnknown";

#[derive(Default)]
struct Node {
    types: BTreeSet<&'static str>,
    removal: Option<Outcome>,
    null: Option<Outcome>,
    unknown_key: Option<Outcome>,
    format: BTreeSet<&'static str>,
    variants: BTreeSet<String>,
    unknown_variant: Option<Outcome>,
    opaque: Option<&'static str>,
    /// The first fixture and JSON pointer that reached this path.
    first: Option<(usize, String)>,
}

fn worst(slot: &mut Option<Outcome>, outcome: Outcome) {
    *slot = Some(slot.map_or(outcome, |seen| seen.max(outcome)));
}

/// A root's probed shape.
pub(crate) struct Shape {
    nodes: BTreeMap<String, Node>,
    /// Registry or coverage problems; each one fails the test.
    pub errors: Vec<String>,
}

impl Shape {
    /// Probe every fixture of `root` that decodes.
    pub(crate) fn probe(root: &Root, fixtures: &[Fixture]) -> Self {
        let enums = (root.enums)();
        let mut shape = Shape {
            nodes: BTreeMap::new(),
            errors: Vec::new(),
        };
        for (index, fixture) in fixtures.iter().enumerate() {
            let baseline = match decode(root, fixture, &fixture.body) {
                Ok(projection) => projection,
                Err(()) => {
                    shape.errors.push(format!(
                        "{}: fixture does not decode",
                        fixture.name
                    ));
                    continue;
                }
            };
            let walker = Walker {
                root,
                fixture,
                index,
                baseline,
                enums: &enums,
            };
            walker.walk(&mut shape, &fixture.body, "$", "");
        }
        shape.check_enums(root, fixtures, &enums);
        shape
    }

    /// Every registered enum path was reached, and each variant either
    /// decoded in some fixture or is listed as refused and is refused.
    fn check_enums(
        &mut self,
        root: &Root,
        fixtures: &[Fixture],
        enums: &[(&'static str, Enum)],
    ) {
        for (path, registered) in enums {
            let Some(node) = self.nodes.get(*path) else {
                self.errors
                    .push(format!("{path}: no fixture reaches this enum"));
                continue;
            };
            let refused: BTreeSet<&str> = root
                .refused
                .iter()
                .filter(|(p, _)| p == path)
                .map(|(_, variant)| *variant)
                .collect();
            let seen = node.variants.clone();
            if seen.is_empty() {
                self.errors.push(format!(
                    "{path}: no fixture supplies a non-null enum variant"
                ));
                continue;
            }
            let (index, pointer) = node.first.clone().expect("a reached path");
            let fixture = &fixtures[index];
            for (variant, wire) in &registered.variants {
                // A variant no fixture carries is tried in place of the first
                // value at this path.
                let decodes = seen.contains(variant) || {
                    let mut body = fixture.body.clone();
                    *body.pointer_mut(&pointer).expect("a reached pointer") =
                        wire.clone();
                    decode(root, fixture, &body).is_ok()
                };
                match (decodes, refused.contains(variant.as_str())) {
                    (true, true) => self.errors.push(format!(
                        "{path}: {variant} is listed as refused but decodes"
                    )),
                    (false, false) => self.errors.push(format!(
                        "{path}: the decoder refuses {variant}; list it as refused, or add a fixture that decodes it"
                    )),
                    _ => {}
                }
            }
            let names: BTreeSet<&str> = registered
                .variants
                .iter()
                .map(|(v, _)| v.as_str())
                .collect();
            for variant in seen.iter().map(String::as_str).chain(refused) {
                if !names.contains(variant) {
                    self.errors.push(format!(
                        "{path}: {variant} is not a variant {} registers",
                        registered.name
                    ));
                }
            }
        }
    }

    /// Paths where an unknown key or variant does not leave the projection
    /// alone.
    pub(crate) fn strict(&self) -> BTreeSet<(String, Probe, Outcome)> {
        let mut strict = BTreeSet::new();
        for (path, node) in &self.nodes {
            for (probe, outcome) in [
                (Probe::UnknownKey, node.unknown_key),
                (Probe::UnknownVariant, node.unknown_variant),
            ] {
                if let Some(outcome) =
                    outcome.filter(|o| *o != Outcome::Ignored)
                {
                    strict.insert((path.clone(), probe, outcome));
                }
            }
        }
        strict
    }

    /// One line per path, in path order.
    pub(crate) fn render(
        &self,
        root: &Root,
        enums: &[(&'static str, Enum)],
    ) -> String {
        let mut out = String::new();
        for (path, node) in &self.nodes {
            let mut parts = vec![path.clone()];
            parts
                .push(node.types.iter().copied().collect::<Vec<_>>().join("|"));
            parts.extend(node.format.iter().map(|f| f.to_string()));
            if let Some(removal) = node.removal {
                parts.push(
                    if removal == Outcome::Fails {
                        "required"
                    } else {
                        "optional"
                    }
                    .into(),
                );
            }
            match node.null {
                Some(Outcome::Fails) => parts.push("null:fails".into()),
                Some(_) => parts.push("null:ok".into()),
                None if node.types.contains("null") => {
                    parts.push("null:ok".into())
                }
                None => {}
            }
            if let Some(outcome) = node.unknown_key {
                parts.push(format!("unknown-key:{}", outcome.word()));
            }
            if let Some((_, registered)) = enums.iter().find(|(p, _)| p == path)
            {
                let refused: Vec<&str> = root
                    .refused
                    .iter()
                    .filter(|(p, _)| p == path)
                    .map(|(_, variant)| *variant)
                    .collect();
                let variants = registered
                    .variants
                    .iter()
                    .map(|(v, _)| {
                        if refused.contains(&v.as_str()) {
                            format!("!{v}")
                        } else {
                            v.clone()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                parts.push(format!(
                    "enum {}({}): {variants}",
                    registered.name,
                    registered.tagging.word()
                ));
                if let Some(outcome) = node.unknown_variant {
                    parts.push(format!("unknown-variant:{}", outcome.word()));
                }
            }
            if let Some(note) = node.opaque {
                parts.push(format!("opaque: {note}"));
            }
            out.push_str(&parts.join("  "));
            out.push('\n');
        }
        out
    }
}

/// The projection of `body` decoded as `fixture`'s answer, or `Err` when the
/// decoder refuses it.
fn decode(root: &Root, fixture: &Fixture, body: &Value) -> Result<String, ()> {
    let bytes = serde_json::to_vec(body).expect("a JSON value serialises");
    (root.decode)(fixture.status, fixture.retry_after, &bytes).map_err(|_| ())
}

struct Walker<'a> {
    root: &'a Root,
    fixture: &'a Fixture,
    index: usize,
    baseline: String,
    enums: &'a [(&'static str, Enum)],
}

impl Walker<'_> {
    fn outcome(
        &self,
        pointer: &str,
        mutate: impl FnOnce(&mut Value),
    ) -> Outcome {
        let mut body = self.fixture.body.clone();
        mutate(body.pointer_mut(pointer).expect("a walked pointer"));
        match decode(self.root, self.fixture, &body) {
            Err(()) => Outcome::Fails,
            Ok(projection) if projection == self.baseline => Outcome::Ignored,
            Ok(_) => Outcome::Changes,
        }
    }

    fn node<'s>(
        &self,
        shape: &'s mut Shape,
        path: &str,
        pointer: &str,
    ) -> &'s mut Node {
        let node = shape.nodes.entry(path.to_owned()).or_default();
        if node.first.is_none() {
            node.first = Some((self.index, pointer.to_owned()));
        }
        node
    }

    fn walk(
        &self,
        shape: &mut Shape,
        value: &Value,
        path: &str,
        pointer: &str,
    ) {
        self.node(shape, path, pointer)
            .types
            .insert(json_type(value));
        if let Some((_, note)) =
            self.root.opaque.iter().find(|(p, _)| *p == path)
        {
            let unknown = value
                .is_object()
                .then(|| self.outcome(pointer, add_unknown_key));
            let node = self.node(shape, path, pointer);
            node.opaque = Some(note);
            if let Some(outcome) = unknown {
                worst(&mut node.unknown_key, outcome);
            }
            return;
        }
        if let Some((_, registered)) =
            self.enums.iter().find(|(p, _)| *p == path)
        {
            self.enumeration(shape, registered, value, path, pointer);
            return;
        }
        match value {
            Value::Object(map) if self.root.maps.contains(&path) => {
                for (key, child) in map {
                    self.walk(
                        shape,
                        child,
                        &format!("{path}{{}}"),
                        &child_pointer(pointer, key),
                    );
                }
            }
            Value::Object(map) => {
                let unknown = self.outcome(pointer, add_unknown_key);
                worst(
                    &mut self.node(shape, path, pointer).unknown_key,
                    unknown,
                );
                self.fields(shape, map, path, pointer, None);
            }
            Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    self.walk(
                        shape,
                        child,
                        &format!("{path}[]"),
                        &format!("{pointer}/{index}"),
                    );
                }
            }
            Value::String(text) => {
                let outcome =
                    self.outcome(pointer, |v| *v = UNKNOWN_STRING.into());
                if outcome == Outcome::Fails {
                    let format = if uuid::Uuid::try_parse(text).is_ok() {
                        "uuid"
                    } else if date_time(text) {
                        "date-time"
                    } else if self.root.checked.iter().any(|(p, _)| *p == path)
                    {
                        "checked"
                    } else {
                        shape.errors.push(format!(
                            "{path}: the decoder refuses an unknown string here; register the enum or list the rule in `checked`"
                        ));
                        "unregistered"
                    };
                    self.node(shape, path, pointer).format.insert(format);
                }
            }
            _ => {}
        }
    }

    /// Probe each field of an object: removal, null, then its value.
    fn fields(
        &self,
        shape: &mut Shape,
        map: &serde_json::Map<String, Value>,
        path: &str,
        pointer: &str,
        tag: Option<&str>,
    ) {
        for (key, child) in map {
            if Some(key.as_str()) == tag {
                continue;
            }
            let child_path = format!("{path}.{key}");
            let child_ptr = child_pointer(pointer, key);
            let removal = self.outcome(pointer, |v| {
                v.as_object_mut().expect("an object").remove(key);
            });
            let null = (!child.is_null())
                .then(|| self.outcome(&child_ptr, |v| *v = Value::Null));
            let node = self.node(shape, &child_path, &child_ptr);
            worst(&mut node.removal, removal);
            if let Some(null) = null {
                worst(&mut node.null, null);
            }
            self.walk(shape, child, &child_path, &child_ptr);
        }
    }

    fn enumeration(
        &self,
        shape: &mut Shape,
        registered: &Enum,
        value: &Value,
        path: &str,
        pointer: &str,
    ) {
        // A restricted collection member intentionally has no media ID.
        // Nullability was probed by fields(). Probe variants only at actual
        // values, including when the first row happened to be restricted.
        if value.is_null() {
            return;
        }
        let unknown =
            self.outcome(pointer, |v| *v = registered.tagging.unknown(v));
        let variant = registered.tagging.variant(value);
        {
            let node = self.node(shape, path, pointer);
            worst(&mut node.unknown_variant, unknown);
            if let Some(variant) = &variant {
                if node.variants.is_empty() {
                    node.first = Some((self.index, pointer.to_owned()));
                }
                node.variants.insert(variant.clone());
            }
        }
        let Some(variant) = variant else {
            shape
                .errors
                .push(format!("{path}: not a {} value", registered.name));
            return;
        };
        match (&registered.tagging, value) {
            (Tagging::External, Value::Object(map)) => {
                for (key, child) in map {
                    self.walk(
                        shape,
                        child,
                        &format!("{path}.{key}"),
                        &child_pointer(pointer, key),
                    );
                }
            }
            (Tagging::Internal(tag), Value::Object(map)) => {
                let variant_path = format!("{path}<{variant}>");
                let unknown = self.outcome(pointer, add_unknown_key);
                let node = self.node(shape, &variant_path, pointer);
                node.types.insert("object");
                worst(&mut node.unknown_key, unknown);
                self.fields(shape, map, &variant_path, pointer, Some(tag));
            }
            _ => {}
        }
    }
}

impl Tagging {
    fn word(&self) -> &'static str {
        match self {
            Self::Unit => "unit",
            Self::Internal(_) => "internal",
            Self::External => "external",
        }
    }

    /// The variant name a wire value carries.
    pub(crate) fn variant(&self, value: &Value) -> Option<String> {
        match (self, value) {
            (Self::Unit | Self::External, Value::String(name)) => {
                Some(name.clone())
            }
            (Self::Internal(tag), Value::Object(map)) => {
                map.get(*tag)?.as_str().map(str::to_owned)
            }
            (Self::External, Value::Object(map)) if map.len() == 1 => {
                map.keys().next().cloned()
            }
            _ => None,
        }
    }

    /// `value` with its variant replaced by one no server sends.
    fn unknown(&self, value: &Value) -> Value {
        match (self, value) {
            (Self::Internal(tag), Value::Object(map)) => {
                let mut map = map.clone();
                map.insert((*tag).to_owned(), UNKNOWN_STRING.into());
                Value::Object(map)
            }
            (Self::External, Value::Object(map)) => {
                let payload =
                    map.values().next().cloned().unwrap_or(Value::Null);
                Value::Object(
                    [(UNKNOWN_EXTERNAL.to_owned(), payload)]
                        .into_iter()
                        .collect(),
                )
            }
            (Self::External, _) => UNKNOWN_EXTERNAL.into(),
            _ => UNKNOWN_STRING.into(),
        }
    }
}

fn add_unknown_key(value: &mut Value) {
    value
        .as_object_mut()
        .expect("an object")
        .insert(UNKNOWN_KEY.to_owned(), 1.into());
}

fn child_pointer(pointer: &str, key: &str) -> String {
    format!("{pointer}/{}", key.replace('~', "~0").replace('/', "~1"))
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// An RFC 3339 date-time as chrono writes one (`2026-12-06T01:02:03Z` or with
/// fractional seconds or an offset).
fn date_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digits = |range: std::ops::Range<usize>| {
        bytes
            .get(range)
            .is_some_and(|b| b.iter().all(u8::is_ascii_digit))
    };
    bytes.len() >= 20
        && digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && bytes[10] == b'T'
        && digits(11..13)
        && bytes[13] == b':'
        && digits(14..16)
        && bytes[16] == b':'
        && digits(17..19)
        && (text.ends_with('Z') || text[19..].contains(['+', '-']))
}

mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn variants_and_unknowns_follow_the_tagging() {
        let internal = Tagging::Internal("kind");
        let source = json!({"kind": "catalog", "definition_revision": "r"});
        assert_eq!(
            Tagging::Unit.variant(&json!("ready")),
            Some("ready".into())
        );
        assert_eq!(internal.variant(&source), Some("catalog".into()));
        assert_eq!(
            Tagging::External.variant(&json!({"Movie": "id"})),
            Some("Movie".into())
        );
        assert_eq!(
            Tagging::External.variant(&json!("Unit")),
            Some("Unit".into())
        );
        assert_eq!(Tagging::External.variant(&json!({"A": 1, "B": 2})), None);
        assert_eq!(internal.variant(&json!({"kind": 1})), None);
        assert_eq!(Tagging::Unit.unknown(&json!("ready")), json!("zz_unknown"));
        assert_eq!(
            internal.unknown(&source),
            json!({"kind": "zz_unknown", "definition_revision": "r"})
        );
        assert_eq!(
            Tagging::External.unknown(&json!({"Movie": "id"})),
            json!({"ZzUnknown": "id"})
        );
    }

    #[test]
    fn date_times_are_rfc_3339() {
        assert!(date_time("2026-12-06T01:02:03Z"));
        assert!(date_time("2026-12-06T01:02:03.250+01:00"));
        assert!(!date_time("2026-12-06"));
        assert!(!date_time("2026-12-06 01:02:03Z"));
        assert!(!date_time("lab-v1:2026-12-06T01:02:03Z"));
    }
}
