use serde_json::{Value, json};
/// Compact field catalog exposed to planners and library query authors.
pub fn field_catalog() -> Value {
    json!({
        "text":["media_kind","title","description","genre","keyword","original_language","spoken_language","production_country","origin_country","certification","series_status","watch_status"],
        "integer":["release_year","runtime_minutes","resolution"],
        "resolved_tmdb_id":["production_company_id","keyword_id","collection_id","network_id"],
        "date":["release_date","first_air_date","last_air_date"],"number":["rating"],"boolean":["in_production"],
        "credit":{"identity":"resolved TMDB person ID","kinds":["cast","crew"],"same_record_fields":["person_id","kind","job","department"],"scopes":["movie","series_aggregate","episode","guest_star"]},
        "builder":"eq(field,value), one_of(field,[values]), between(field,min,max), contains(field,text), credit(person=ID,kind='crew',job='Director'), era(start_year,end_year), premiered(start_year,end_year), all(expr,...), any(expr,...), expr and expr, expr or expr, not expr",
        "unknown":"Missing or incomplete metadata is UNKNOWN, including under NOT. Empty fetched complete lists are known absence.",
        "eras":"Unqualified series eras use original-run overlap. Premiered uses first_air_date. Movies use release_date.",
        "name_resolution":"Resolve people, companies, collections, keywords and networks through entity lookup before identity predicates. Do not infer IDs from names."
    })
}
pub fn compile_builder_tool_schema() -> Value {
    json!({"type":"object","properties":{"builder":{"type":"string","maxLength":32768}},"required":["builder"],"additionalProperties":false})
}
/// JSON schema for the typed AST; unknown fields/operators cannot be discarded.
pub fn expression_json_schema() -> Value {
    let fields = field_catalog();
    let mut names = vec![];
    for k in [
        "text",
        "integer",
        "resolved_tmdb_id",
        "date",
        "number",
        "boolean",
    ] {
        names.extend(fields[k].as_array().unwrap().iter().cloned());
    }
    json!({"$ref":"#/$defs/expression","$defs":{
     "value":{"anyOf":[{"type":"object","properties":{"type":{"type":"string","const":"text"},"value":{"type":"string"}},"required":["type","value"],"additionalProperties":false},{"type":"object","properties":{"type":{"type":"string","const":"date"},"value":{"type":"string","format":"date"}},"required":["type","value"],"additionalProperties":false},{"type":"object","properties":{"type":{"type":"string","const":"integer"},"value":{"type":"integer"}},"required":["type","value"],"additionalProperties":false},{"type":"object","properties":{"type":{"type":"string","const":"number"},"value":{"type":"number"}},"required":["type","value"],"additionalProperties":false},{"type":"object","properties":{"type":{"type":"string","const":"boolean"},"value":{"type":"boolean"}},"required":["type","value"],"additionalProperties":false}]},
     "field":{"type":"string","enum":names},
     "expression":{"anyOf":[{"type":"object","properties":{"op":{"type":"string","enum":["all","any"]},"expressions":{"type":"array","items":{"$ref":"#/$defs/expression"},"minItems":1,"maxItems":64}},"required":["op","expressions"],"additionalProperties":false},{"type":"object","properties":{"op":{"type":"string","const":"not"},"expression":{"$ref":"#/$defs/expression"}},"required":["op","expression"],"additionalProperties":false},{"type":"object","properties":{"op":{"type":"string","const":"predicate"},"predicate":{"$ref":"#/$defs/predicate"}},"required":["op","predicate"],"additionalProperties":false}]},
     "predicate":{"anyOf":[
      {"type":"object","properties":{"op":{"type":"string","const":"equal"},"field":{"$ref":"#/$defs/field"},"value":{"$ref":"#/$defs/value"}},"required":["op","field","value"],"additionalProperties":false},
      {"type":"object","properties":{"op":{"type":"string","const":"in"},"field":{"$ref":"#/$defs/field"},"values":{"type":"array","items":{"$ref":"#/$defs/value"},"minItems":1,"maxItems":128}},"required":["op","field","values"],"additionalProperties":false},
      {"type":"object","properties":{"op":{"type":"string","const":"between"},"field":{"$ref":"#/$defs/field"},"min":{"$ref":"#/$defs/value"},"max":{"$ref":"#/$defs/value"}},"required":["op","field","min","max"],"additionalProperties":false},
      {"type":"object","properties":{"op":{"type":"string","const":"contains"},"field":{"type":"string","enum":["title","description","keyword"]},"text":{"type":"string"}},"required":["op","field","text"],"additionalProperties":false},
      {"type":"object","properties":{"op":{"type":"string","const":"series_run_overlaps"},"start":{"type":"string","format":"date"},"end":{"type":"string","format":"date"}},"required":["op","start","end"],"additionalProperties":false},
      {"type":"object","properties":{"op":{"type":"string","const":"credit"},"credit":{"type":"object","properties":{"person_id":{"type":"integer","minimum":1},"kind":{"type":"string","enum":["cast","crew"]},"job":{"type":["string","null"]},"department":{"type":["string","null"]},"scopes":{"type":"array","items":{"type":"string","enum":["movie","series_aggregate","episode","guest_star"]}}},"required":["person_id","kind","job","department","scopes"],"additionalProperties":false}},"required":["op","credit"],"additionalProperties":false}
     ]}
    }})
}
