//! JSON-schema helpers of the tool catalog: `compact` (the post-zod half of `advertisedJsonSchema`, the `z.toJSONSchema`
//! conversion itself stays TypeScript) and `schema-typed-arguments.ts` (`withSchemaTypes`, `nullStructuredItemPaths`).
//! JSON objects keep their key order (serde_json `preserve_order`), because TS compares branches by `JSON.stringify`.
//! Known difference: JS puts integer-like keys ("1", "2") first in an object; schemas with such property names would order differently.
//! Replayed against the real tool schemas of the app and hand-made zod schemas (`tests/schemas.rs`).
use crate::js_text::{js_regex, js_trim, utf16_len};
use fancy_regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::sync::OnceLock;

const MERGEABLE_KEYS: [&str; 4] = ["type", "properties", "required", "additionalProperties"];
const VALIDATION_KEYS: [&str; 13] = [
    "pattern", "minLength", "maxLength", "minItems", "maxItems", "uniqueItems", "minimum", "maximum", "exclusiveMinimum",
    "exclusiveMaximum", "multipleOf", "minProperties", "maxProperties",
];
const SCHEMA_MAPS: [&str; 4] = ["properties", "patternProperties", "definitions", "$defs"];
const VALUE_KEYS: [&str; 4] = ["const", "enum", "default", "examples"];

fn text(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

fn is_bare_any_of(v: &Value) -> Option<&Vec<Value>> {
    let o = v.as_object()?;
    if o.len() == 1 { o.get("anyOf")?.as_array() } else { None }
}

fn is_object_branch(v: &Value) -> bool {
    v.as_object().is_some_and(|o| o.get("type") == Some(&json!("object")) && o.get("properties").is_some_and(Value::is_object) && o.keys().all(|k| MERGEABLE_KEYS.contains(&k.as_str())))
}

fn tag_value(property: Option<&Value>) -> Option<String> {
    let o = property?.as_object()?;
    if let Some(c) = o.get("const").and_then(Value::as_str) {
        return Some(c.to_string());
    }
    match o.get("enum").and_then(Value::as_array) {
        Some(e) if e.len() == 1 => e[0].as_str().map(str::to_string),
        _ => None,
    }
}

fn required_of(branch: &Value) -> Vec<String> {
    branch.get("required").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

fn props(v: &Value) -> &Map<String, Value> {
    v["properties"].as_object().expect("object branch")
}

fn merge_tagged_objects(branches: &[Value]) -> Option<Value> {
    let objects: Vec<&Value> = branches.iter().filter(|b| is_object_branch(b)).collect();
    let first = objects.first()?;
    if objects.len() < 2 || objects.len() != branches.len() {
        return None;
    }
    let tag = props(first).keys().find(|key| {
        let values: Vec<Option<String>> = objects.iter().map(|o| tag_value(props(o).get(*key))).collect();
        values.iter().all(Option::is_some) && values.iter().collect::<HashSet<_>>().len() == values.len()
    })?;
    let mut properties = Map::new();
    let tags: Vec<Value> = objects.iter().filter_map(|o| tag_value(props(o).get(tag))).map(Value::String).collect();
    properties.insert(tag.clone(), json!({ "type": "string", "enum": tags }));
    for object in &objects {
        for (name, property) in props(object) {
            if name == tag {
                continue;
            }
            match properties.get(name).cloned() {
                None => {
                    properties.insert(name.clone(), property.clone());
                }
                Some(seen) => {
                    let mut options = match is_bare_any_of(&seen) {
                        Some(list) => list.clone(),
                        None => vec![seen],
                    };
                    let t = text(property);
                    if !options.iter().any(|o| text(o) == t) {
                        options.push(property.clone());
                        properties.insert(name.clone(), json!({ "anyOf": options }));
                    }
                }
            }
        }
    }
    let required: Vec<Value> = required_of(first).into_iter().filter(|name| name != tag && objects.iter().all(|o| required_of(o).contains(name))).map(Value::String).collect();
    let mut all_required = vec![Value::String(tag.clone())];
    all_required.extend(required);
    let mut result = Map::new();
    result.insert("type".into(), json!("object"));
    result.insert("properties".into(), Value::Object(properties));
    result.insert("required".into(), Value::Array(all_required));
    if objects.iter().all(|o| o.get("additionalProperties") == Some(&Value::Bool(false))) {
        result.insert("additionalProperties".into(), Value::Bool(false));
    }
    Some(Value::Object(result))
}

fn is_scalar(v: &Value) -> bool {
    matches!(v, Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_))
}

fn plain_json(v: &Value) -> Option<Value> {
    if is_scalar(v) {
        return Some(v.clone());
    }
    match v {
        Value::Array(list) => Some(Value::Array(flat(list.iter().map(plain_json)))),
        Value::Object(o) => Some(Value::Object(o.iter().filter_map(|(k, item)| plain_json(item).map(|c| (k.clone(), c))).collect())),
        _ => None,
    }
}

/// JS `flatMap(item => f(item) ?? [])`: an array result is spread one level.
fn flat(results: impl Iterator<Item = Option<Value>>) -> Vec<Value> {
    let mut out = Vec::new();
    for r in results.flatten() {
        match r {
            Value::Array(items) => out.extend(items),
            other => out.push(other),
        }
    }
    out
}

fn compact_map(map: &Value) -> Option<Value> {
    match map {
        Value::Object(o) => Some(Value::Object(o.iter().filter_map(|(name, v)| compact(v).map(|c| (name.clone(), c))).collect())),
        other => compact(other),
    }
}

fn unique_branches(branches: Vec<Value>) -> Vec<Value> {
    let mut seen = HashSet::new();
    branches.into_iter().filter(|b| seen.insert(text(b))).collect()
}

/// `{...a, ...b}`.
fn spread(a: &Map<String, Value>, b: &Map<String, Value>) -> Map<String, Value> {
    let mut out = a.clone();
    for (k, v) in b {
        out.insert(k.clone(), v.clone());
    }
    out
}

fn without(map: &Map<String, Value>, key: &str) -> Map<String, Value> {
    map.iter().filter(|(k, _)| *k != key).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// `compact(schema)`: drops `$schema` and validation keys, copies values plainly, merges `anyOf` and tagged unions.
pub fn compact(schema: &Value) -> Option<Value> {
    if is_scalar(schema) {
        return Some(schema.clone());
    }
    if let Value::Array(list) = schema {
        return Some(Value::Array(flat(list.iter().map(compact))));
    }
    let object = schema.as_object()?;
    let mut result = Map::new();
    for (key, value) in object {
        if key == "$schema" || VALIDATION_KEYS.contains(&key.as_str()) {
            continue;
        }
        let compacted = if VALUE_KEYS.contains(&key.as_str()) {
            plain_json(value)
        } else if SCHEMA_MAPS.contains(&key.as_str()) {
            compact_map(value)
        } else {
            compact(value)
        };
        if let Some(c) = compacted {
            result.insert(key.clone(), c);
        }
    }
    if let Some(Value::Array(any_of)) = result.get("anyOf").cloned() {
        let expanded: Vec<Value> = any_of.into_iter().flat_map(|b| is_bare_any_of(&b).cloned().unwrap_or_else(|| vec![b])).collect();
        let unique = unique_branches(expanded);
        let only_object = if unique.len() == 1 { unique[0].as_object().cloned() } else { None };
        result.insert("anyOf".into(), Value::Array(unique));
        if let Some(only) = only_object {
            result = spread(&only, &without(&result, "anyOf"));
        }
    }
    for union in ["oneOf", "anyOf"] {
        let Some(Value::Array(branches)) = result.get(union).cloned() else { continue };
        if let Some(merged) = merge_tagged_objects(&branches) {
            if utf16_len(&text(&merged)) < utf16_len(&text(&Value::Array(branches))) {
                result = spread(merged.as_object().expect("object"), &without(&result, union));
            }
        }
        break;
    }
    Some(Value::Object(result))
}

// ---- schema-typed-arguments.ts ----------------------------------------------------------------------------------

fn union_of(schema: &Value) -> Vec<Value> {
    ["anyOf", "oneOf"].iter().flat_map(|k| schema.get(*k).and_then(Value::as_array).cloned().unwrap_or_default()).collect()
}

fn branches(schema: &Value) -> Vec<Value> {
    let mut out = vec![schema.clone()];
    for branch in union_of(schema).iter().filter(|b| b.is_object()) {
        out.extend(branches(branch));
    }
    out
}

fn subschema(schema: &Value, part: impl Fn(&Value) -> Vec<Value>) -> Option<Value> {
    let found: Vec<Value> = branches(schema).iter().flat_map(&part).collect();
    match found.len() {
        0 => None,
        1 if found[0].is_object() => Some(found[0].clone()),
        _ => Some(json!({ "anyOf": found })),
    }
}

fn items_schema(schema: &Value) -> Option<Value> {
    subschema(schema, |b| b.get("items").filter(|i| i.is_object()).cloned().into_iter().collect())
}

fn property_schema(schema: &Value, key: &str) -> Option<Value> {
    subschema(schema, |b| {
        if let Some(p) = b.get("properties").and_then(Value::as_object) {
            if let Some(v) = p.get(key) {
                return vec![v.clone()];
            }
        }
        if let Some(a) = b.get("additionalProperties").filter(|a| a.is_object()) {
            return vec![a.clone()];
        }
        if b.get("properties").is_some_and(Value::is_object) && b.get("additionalProperties") != Some(&Value::Bool(false)) {
            return vec![json!({})];
        }
        vec![]
    })
}

fn accepted_types(schema: &Value) -> Option<HashSet<String>> {
    let union = union_of(schema);
    let own = schema.get("type");
    if own.is_none() && union.is_empty() {
        return None;
    }
    let mut types: HashSet<String> = match own {
        Some(Value::String(t)) => [t.clone()].into(),
        Some(Value::Array(list)) => list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => HashSet::new(),
    };
    for branch in &union {
        let branch_types = if branch.is_object() { accepted_types(branch) } else { None };
        types.extend(branch_types?);
    }
    Some(types)
}

fn number_text(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| js_regex(r"^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?$", true, false)).is_match(s).unwrap_or(false)
}

/// JSON floats that are whole numbers become integers (JS has one number type).
fn normalize(v: Value) -> Value {
    match v {
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_991.0 => json!(f as i64),
            _ => Value::Number(n),
        },
        Value::Array(a) => Value::Array(a.into_iter().map(normalize).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, normalize(v))).collect()),
        other => other,
    }
}

fn typed_text(t: &str, types: Option<&HashSet<String>>) -> Value {
    let Some(types) = types else { return json!(t) };
    if types.contains("string") {
        return json!(t);
    }
    let trimmed = js_trim(t);
    if (types.contains("number") || types.contains("integer")) && number_text(trimmed) {
        if let Ok(n) = trimmed.parse::<f64>() {
            if n.fract() == 0.0 && n.is_finite() {
                if n.abs() <= 9_007_199_254_740_991.0 {
                    return json!(n as i64);
                }
            } else if n.is_finite() && types.contains("number") {
                return json!(n);
            }
        }
    }
    if types.contains("boolean") && (trimmed == "true" || trimmed == "false") {
        return json!(trimmed == "true");
    }
    if types.contains("null") && trimmed == "null" {
        return Value::Null;
    }
    if (types.contains("array") && trimmed.starts_with('[')) || (types.contains("object") && trimmed.starts_with('{')) {
        if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
            let ok = if parsed.is_array() { types.contains("array") } else { parsed.is_object() && types.contains("object") };
            if ok {
                return normalize(parsed);
            }
        }
    }
    json!(t)
}

fn typed_value(value: &Value, schema: &Value) -> Value {
    let typed = match value {
        Value::String(t) => typed_text(t, accepted_types(schema).as_ref()),
        other => other.clone(),
    };
    match typed {
        Value::Array(list) => match items_schema(schema) {
            None => Value::Array(list),
            Some(items) => Value::Array(list.iter().map(|i| typed_value(i, &items)).collect()),
        },
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, item)| (k.clone(), match property_schema(schema, k) { None => item.clone(), Some(p) => typed_value(item, &p) }))
                .collect(),
        ),
        other => other,
    }
}

/// `withSchemaTypes(args, schema)`: string values become numbers, booleans, null, arrays or objects where the schema says so.
pub fn with_schema_types(args: &Value, schema: &Value) -> Value {
    let typed = typed_value(args, schema);
    if typed.is_object() { typed } else { args.clone() }
}

fn needs_structure(schema: &Value) -> bool {
    accepted_types(schema).is_some_and(|t| !t.contains("null") && (t.contains("object") || t.contains("array")))
}

fn null_paths(value: &Value, schema: &Value, path: &[String]) -> Vec<String> {
    match value {
        Value::Array(list) => {
            let Some(items) = items_schema(schema) else { return vec![] };
            list.iter()
                .enumerate()
                .flat_map(|(index, item)| {
                    let mut item_path = path.to_vec();
                    item_path.push(index.to_string());
                    if item.is_null() {
                        if needs_structure(&items) { vec![item_path.join(".")] } else { vec![] }
                    } else {
                        null_paths(item, &items, &item_path)
                    }
                })
                .collect()
        }
        Value::Object(o) => o
            .iter()
            .flat_map(|(key, item)| match property_schema(schema, key) {
                None => vec![],
                Some(p) => {
                    let mut next = path.to_vec();
                    next.push(key.clone());
                    null_paths(item, &p, &next)
                }
            })
            .collect(),
        _ => vec![],
    }
}

/// `nullStructuredItemPaths(args, schema)`: paths of `null` array items where the item schema needs an object or array.
pub fn null_structured_item_paths(args: &Value, schema: &Value) -> Vec<String> {
    null_paths(args, schema, &[])
}

pub fn call(name: &str, p: &Value) -> Option<Result<Value, crate::service::ServiceError>> {
    let null = Value::Null;
    Some(Ok(match name {
        "compact" => compact(p.get("schema").unwrap_or(&null)).unwrap_or(Value::Null),
        "withSchemaTypes" => with_schema_types(p.get("args").unwrap_or(&null), p.get("schema").unwrap_or(&null)),
        "nullStructuredItemPaths" => json!(null_structured_item_paths(p.get("args").unwrap_or(&null), p.get("schema").unwrap_or(&null))),
        _ => return None,
    }))
}
