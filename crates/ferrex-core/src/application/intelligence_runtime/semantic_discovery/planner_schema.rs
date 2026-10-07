//! Private repair hints from the canonical schema. These never accept a plan or
//! replace the schema, typed deserialization, authority or semantic validators.
use super::*;

const MAX_ISSUES: usize = 8;
const MAX_VISITS: usize = 4096;

pub(super) fn feedback(value: &Value, schema: &Value) -> Value {
    let mut remaining = MAX_VISITS;
    let issues = inspect(value, schema, schema, "", "", 0, &mut remaining);
    json!({
        "more_issues_possible": issues.is_empty() || issues.len() >= MAX_ISSUES || remaining == 0,
        "issues": issues,
        "inspect_tool": "read_plan",
        "inspect_arguments": {"include_schema": true}
    })
}

fn pointer(parent: &str, segment: &str) -> String {
    format!("{parent}/{}", segment.replace('~', "~0").replace('/', "~1"))
}

fn issue(instance: &str, schema: &str, keyword: &str) -> Value {
    json!({"instance_path":redacted_excerpt(instance,256),
        "schema_path":schema,"keyword":keyword})
}

fn inspect(
    value: &Value,
    schema: &Value,
    root: &Value,
    instance: &str,
    location: &str,
    depth: usize,
    remaining: &mut usize,
) -> Vec<Value> {
    if depth > 64 || *remaining == 0 {
        *remaining = 0;
        return Vec::new();
    }
    *remaining -= 1;
    if let Some(reference) = schema["$ref"].as_str()
        && let Some(path) = reference.strip_prefix('#')
        && let Some(target) = root.pointer(path)
    {
        return inspect(
            value,
            target,
            root,
            instance,
            path,
            depth + 1,
            remaining,
        );
    }
    if let Some(branches) = schema["anyOf"].as_array() {
        // Tagged alternatives give actionable errors inside the chosen branch,
        // rather than asking the model to change its intended expression kind.
        let matching: Vec<_> = branches
            .iter()
            .enumerate()
            .filter(|(_, branch)| {
                let tag = &branch["properties"]["op"];
                value.get("op").is_some_and(|op| {
                    tag.get("const") == Some(op)
                        || tag["enum"]
                            .as_array()
                            .is_some_and(|items| items.contains(op))
                })
            })
            .collect();
        let candidates: Vec<_> = if matching.is_empty() {
            branches.iter().enumerate().collect()
        } else {
            matching
        };
        let mut best: Option<Vec<Value>> = None;
        for (index, branch) in candidates {
            let found = inspect(
                value,
                branch,
                root,
                instance,
                &format!("{location}/anyOf/{index}"),
                depth + 1,
                remaining,
            );
            if found.is_empty() && *remaining > 0 {
                return found;
            }
            if best
                .as_ref()
                .is_none_or(|previous| found.len() < previous.len())
            {
                best = Some(found);
            }
        }
        return best.unwrap_or_default();
    }
    let mut issues = Vec::new();
    // Use the existing primitive checks individually; errors are classified by
    // their server-owned schema keyword, never by parsing an error message.
    for keyword in [
        "type",
        "const",
        "enum",
        "minLength",
        "maxLength",
        "minItems",
        "maxItems",
        "minimum",
        "maximum",
    ] {
        let Some(expected) = schema.get(keyword) else {
            continue;
        };
        let mut check = serde_json::Map::new();
        check.insert(keyword.to_owned(), expected.clone());
        if IntelligenceJsonSchema::new("plan_repair_hint", Value::Object(check))
            .validate(value)
            .is_err()
        {
            let mut hint =
                issue(instance, &pointer(location, keyword), keyword);
            match keyword {
                "type" => hint["expected_type"] = expected.clone(),
                "enum" => {
                    hint["allowed_values"] =
                        json!(expected.as_array().map(|a| {
                            a.iter().take(64).cloned().collect::<Vec<_>>()
                        }))
                }
                "const" => hint["expected_value"] = expected.clone(),
                _ => hint["bound"] = expected.clone(),
            }
            issues.push(hint);
            if keyword == "type" {
                return issues;
            }
        }
    }
    if let Some(object) = value.as_object() {
        if let Some(required) = schema["required"].as_array() {
            for name in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(name) {
                    let mut hint = issue(
                        &pointer(instance, name),
                        &pointer(location, "required"),
                        "required",
                    );
                    hint["required_property"] = json!(name);
                    issues.push(hint);
                    if issues.len() >= MAX_ISSUES {
                        issues.truncate(MAX_ISSUES);
                        return issues;
                    }
                }
            }
        }
        if let Some(properties) = schema["properties"].as_object() {
            for (name, child) in properties {
                if let Some(value) = object.get(name) {
                    issues.extend(inspect(
                        value,
                        child,
                        root,
                        &pointer(instance, name),
                        &pointer(&pointer(location, "properties"), name),
                        depth + 1,
                        remaining,
                    ));
                    if issues.len() >= MAX_ISSUES {
                        issues.truncate(MAX_ISSUES);
                        return issues;
                    }
                }
            }
            if schema["additionalProperties"] == false {
                for name in
                    object.keys().filter(|name| !properties.contains_key(*name))
                {
                    issues.push(issue(
                        &pointer(instance, name),
                        &pointer(location, "additionalProperties"),
                        "additionalProperties",
                    ));
                    if issues.len() >= MAX_ISSUES {
                        issues.truncate(MAX_ISSUES);
                        return issues;
                    }
                }
            }
        }
    }
    if let Some(items) = value.as_array()
        && let Some(child) = schema.get("items")
    {
        for (index, value) in items.iter().enumerate() {
            issues.extend(inspect(
                value,
                child,
                root,
                &pointer(instance, &index.to_string()),
                &pointer(location, "items"),
                depth + 1,
                remaining,
            ));
            if issues.len() >= MAX_ISSUES || *remaining == 0 {
                break;
            }
        }
    }
    issues.truncate(MAX_ISSUES);
    issues
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_feedback_follows_refs_and_preserves_tagged_branch_intent() {
        let schema = json!({"type":"object","properties":{
            "criteria":{"type":"array","items":{"$ref":"#/$defs/criterion"}},
            "expression":{"anyOf":[
                {"type":"object","properties":{"op":{"const":"all"},"children":{"type":"array"}},"required":["op","children"]},
                {"type":"object","properties":{"op":{"const":"criterion"},"id":{"type":"string"}},"required":["op","id"]}
            ]}},"$defs":{"criterion":{"type":"object","properties":{"field":{"enum":["description","cast"]}},"required":["field"]}}});
        let report = feedback(
            &json!({"criteria":[{"field":"private-invalid-value"}],"expression":{"op":"criterion"}}),
            &schema,
        );
        let issues = report["issues"].as_array().unwrap();
        assert!(issues.iter().any(|i| i["instance_path"]
            == "/criteria/0/field"
            && i["schema_path"] == "/$defs/criterion/properties/field/enum"
            && i["allowed_values"] == json!(["description", "cast"])));
        assert!(issues.iter().any(|i| i["instance_path"] == "/expression/id"
            && i["keyword"] == "required"));
        assert!(!report.to_string().contains("private-invalid-value"));
        assert!(!report.to_string().contains("/expression/children"));
    }

    #[test]
    fn schema_feedback_is_bounded_without_copying_values() {
        let value = json!({"items":[0,1,2,3,4,5,6,7,8,9,10,11]});
        let schema = json!({"type":"object","properties":{"items":{"type":"array","items":{"type":"string"}}}});
        let report = feedback(&value, &schema);
        assert_eq!(report["issues"].as_array().unwrap().len(), MAX_ISSUES);
        assert_eq!(report["more_issues_possible"], true);
    }
}
