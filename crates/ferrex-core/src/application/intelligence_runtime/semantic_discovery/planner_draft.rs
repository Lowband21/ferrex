//! In-memory server-owned authoring state. JSON pointers address only this draft;
//! no filesystem, SQL, provider, or authorization operation is reachable here.
use super::*;

// Accumulated authoring state is a separate memory resource from the 96 KiB
// compacted conversation window. All 24 bounded dispatches may contribute a
// window of retained edits; generation itself uses the endpoint's native budget.
const MAX_DRAFT_BYTES: usize = PLANNER_MODEL_DISPATCHES * 96 * 1024;
const MAX_READ_BYTES: usize = 96 * 1024;
const IMMUTABLE_PATHS: [&str; 4] = [
    "/version",
    "/explicit_filters",
    "/hard_filters",
    "/recognized_clauses",
];
const EDITABLE_SECTIONS: [&str; 4] =
    ["semantic_criteria", "assumptions", "conflicts", "logic"];

pub(super) struct Draft {
    revision: u64,
    value: Value,
    schema: Value,
}
impl Draft {
    pub fn new(
        filters: &Value,
        recognized_clauses: &Value,
        schema: Value,
    ) -> Self {
        Self {
            revision: 0,
            schema,
            value: json!({"version":4,"explicit_filters":filters,"hard_filters":filters,
            "semantic_criteria":[],"assumptions":[],"recognized_clauses":recognized_clauses,"conflicts":[],
            "logic":{"result_limit":null,"deterministic_filters":[],"expression":null,"clause_mappings":[],"classification_disposition":"deterministic"}}),
        }
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn value(&self) -> &Value {
        &self.value
    }
    pub fn summary(&self) -> Value {
        json!({"revision":self.revision,"editable_sections":EDITABLE_SECTIONS,"immutable_paths":IMMUTABLE_PATHS,"max_retained_bytes":MAX_DRAFT_BYTES,"max_read_bytes":MAX_READ_BYTES,
            "instruction":"Inspect read_plan(include_schema:true), edit small JSON-pointer sections, and submit_plan(revision). Partial edits are not evaluated. Invalid submissions retain this draft for repair."})
    }
    pub fn error(&self, code: &'static str) -> Value {
        json!({"accepted":false,"validated":false,"revision":self.revision,"error_code":code})
    }
    pub fn read_window_error(&self) -> Value {
        let mut result = self.error("read_window_bound");
        result["max_read_bytes"] = json!(MAX_READ_BYTES);
        result["max_retained_bytes"] = json!(MAX_DRAFT_BYTES);
        result["instruction"] = json!(
            "Request fewer or narrower JSON-pointer paths, or inspect the schema alone with paths=[]; the complete draft remains unchanged on the server."
        );
        result
    }
    pub fn matches_revision(&self, args: &Value) -> bool {
        args["revision"].as_u64() == Some(self.revision)
    }
    pub fn read(&self, args: &Value) -> Value {
        let mut result = json!({"validated":true,"revision":self.revision,"immutable_paths":IMMUTABLE_PATHS,"max_retained_bytes":MAX_DRAFT_BYTES,"max_read_bytes":MAX_READ_BYTES});
        if let Some(paths) = args["paths"].as_array() {
            let mut sections = Vec::new();
            for path in paths {
                let Some(path) = path.as_str() else {
                    return self.error("invalid_pointer");
                };
                if pointer(path).is_err() {
                    return self.error("invalid_pointer");
                }
                sections.push(json!({"path":path,"value":self.value.pointer(path),"exists":self.value.pointer(path).is_some()}));
            }
            result["sections"] = json!(sections);
        } else {
            result["draft"] = self.value.clone();
        }
        if args["include_schema"].as_bool() == Some(true) {
            result["schema"] = self.schema.clone();
        }
        if serde_json::to_vec(&result)
            .map_or(true, |bytes| bytes.len() > MAX_READ_BYTES)
        {
            // Never truncate a JSON section or replay the accumulated document
            // into a conversation that cannot hold it. Narrow reads retain the
            // same authoritative revision and document.
            return self.read_window_error();
        }
        result
    }
    /// Every patch is evaluated against a clone; malformed JSON, stale revisions,
    /// forbidden roots, missing parents or invalid indices roll the whole edit back.
    /// Partial schema-invalid data is allowed here and checked only on submit.
    pub fn edit(&mut self, args: &Value) -> Value {
        if !self.matches_revision(args) {
            return self.error("stale_revision");
        }
        let Some(edits) = args["edits"]
            .as_array()
            .filter(|e| !e.is_empty() && e.len() <= 16)
        else {
            return self.error("invalid_edits");
        };
        let mut next = self.value.clone();
        for edit in edits {
            let Some(path) = edit["path"].as_str() else {
                return self.error("invalid_pointer");
            };
            let tokens = match pointer(path) {
                Ok(tokens) => tokens,
                Err(code) => return self.error(code),
            };
            if IMMUTABLE_PATHS.iter().any(|locked| {
                path == *locked
                    || path
                        .strip_prefix(locked)
                        .is_some_and(|suffix| suffix.starts_with('/'))
            }) {
                return self.error("immutable_path");
            }
            if !tokens.first().is_some_and(|section| {
                EDITABLE_SECTIONS.contains(&section.as_str())
            }) {
                return self.error("invalid_pointer");
            }
            let remove = match edit["op"].as_str() {
                None | Some("set") => false,
                Some("remove") => true,
                _ => return self.error("invalid_edit_operation"),
            };
            let value = if remove {
                None
            } else {
                let Some(text) = edit["json"].as_str() else {
                    return self.error("invalid_json");
                };
                if text.len() > MAX_DRAFT_BYTES {
                    return self.error("draft_bound");
                }
                match serde_json::from_str(text) {
                    Ok(value) => Some(value),
                    Err(_) => return self.error("invalid_json"),
                }
            };
            if let Err(code) = apply(&mut next, &tokens, value) {
                return self.error(code);
            }
        }
        if serde_json::to_vec(&next)
            .map_or(true, |bytes| bytes.len() > MAX_DRAFT_BYTES)
        {
            return self.error("draft_bound");
        }
        self.value = next;
        self.revision += 1;
        json!({"validated":true,"revision":self.revision,"applied_edits":edits.len()})
    }
    /// Compatibility with an invalid complete-plan response: import only editable
    /// sections for subsequent small repairs. Immutable controls remain seeded.
    pub fn import(&mut self, content: Option<&str>) -> bool {
        let Some(text) = content else {
            return false;
        };
        let Ok(Value::Object(incoming)) = serde_json::from_str::<Value>(text)
        else {
            return false;
        };
        let mut next = self.value.clone();
        for section in EDITABLE_SECTIONS {
            if let Some(value) = incoming.get(section) {
                next[section] = value.clone();
            }
        }
        if next == self.value
            || serde_json::to_vec(&next)
                .map_or(true, |bytes| bytes.len() > MAX_DRAFT_BYTES)
        {
            return false;
        }
        self.value = next;
        self.revision += 1;
        true
    }
}

fn pointer(path: &str) -> std::result::Result<Vec<String>, &'static str> {
    if path.is_empty() || !path.starts_with('/') || path.len() > 256 {
        return Err("invalid_pointer");
    }
    let mut tokens = Vec::new();
    for token in path[1..].split('/') {
        let mut decoded = String::new();
        let mut chars = token.chars();
        while let Some(c) = chars.next() {
            if c == '~' {
                decoded.push(match chars.next() {
                    Some('0') => '~',
                    Some('1') => '/',
                    _ => return Err("invalid_pointer"),
                });
            } else {
                decoded.push(c);
            }
        }
        tokens.push(decoded);
    }
    if tokens.len() > 32 {
        return Err("invalid_pointer");
    }
    Ok(tokens)
}
fn index(
    token: &str,
    length: usize,
    append: bool,
) -> std::result::Result<usize, &'static str> {
    if append && token == "-" {
        return Ok(length);
    }
    if token.is_empty()
        || (token.len() > 1 && token.starts_with('0'))
        || !token.bytes().all(|c| c.is_ascii_digit())
    {
        return Err("invalid_array_index");
    }
    let n = token.parse::<usize>().map_err(|_| "invalid_array_index")?;
    if n >= length {
        return Err("invalid_array_index");
    }
    Ok(n)
}
fn apply(
    node: &mut Value,
    tokens: &[String],
    value: Option<Value>,
) -> std::result::Result<(), &'static str> {
    let Some((first, rest)) = tokens.split_first() else {
        return Err("invalid_pointer");
    };
    if rest.is_empty() {
        match node {
            Value::Object(object) => {
                if let Some(value) = value {
                    object.insert(first.clone(), value);
                } else if object.remove(first).is_none() {
                    return Err("missing_path");
                }
            }
            Value::Array(array) => {
                let n = index(first, array.len(), value.is_some())?;
                if let Some(value) = value {
                    if n == array.len() {
                        array.push(value);
                    } else {
                        array[n] = value;
                    }
                } else {
                    array.remove(n);
                }
            }
            _ => return Err("missing_parent"),
        }
        return Ok(());
    }
    match node {
        Value::Object(object) => {
            apply(object.get_mut(first).ok_or("missing_parent")?, rest, value)
        }
        Value::Array(array) => {
            let n = index(first, array.len(), false)?;
            apply(&mut array[n], rest, value)
        }
        _ => Err("missing_parent"),
    }
}
pub(super) fn is_serial(name: &str) -> bool {
    matches!(name, "edit_plan" | "submit_plan")
}
pub(super) fn tools() -> Vec<DiscoveryReadOnlyTool> {
    vec![
        stage_tool(
            "read_plan",
            "Inspect current server-owned plan draft/revision and its private authoring schema. No filesystem access.",
            json!({"type":"object","additionalProperties":false,"properties":{"include_schema":{"type":"boolean"},"paths":{"type":"array","maxItems":16,"items":{"type":"string","maxLength":256}}}}),
        ),
        stage_tool(
            "edit_plan",
            "Atomically edit partial draft JSON-pointer sections at the current revision. Set JSON-encoded values or remove members. Does not evaluate/submit; immutable request controls cannot change. Must be the only call in its batch.",
            json!({"type":"object","additionalProperties":false,"required":["revision","edits"],"properties":{"revision":{"type":"integer","minimum":0},"edits":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"object","additionalProperties":false,"required":["path"],"properties":{"path":{"type":"string","maxLength":256},"op":{"type":"string","enum":["set","remove"]},"json":{"type":"string","maxLength":MAX_DRAFT_BYTES}}}}}}),
        ),
        stage_tool(
            "submit_plan",
            "Validate the retained complete draft at this exact revision against schema, identity evidence, whole expression bindings, clause mappings and immutable controls. Invalid submissions retain the draft and return structured repair diagnostics. Must be the only call in its batch.",
            json!({"type":"object","additionalProperties":false,"required":["revision"],"properties":{"revision":{"type":"integer","minimum":0}}}),
        ),
    ]
}
