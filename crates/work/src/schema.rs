//! A strict validator for the JSON Schema subset the tool specs use, so the
//! spec sent to the model is also the contract enforced on its arguments.
//!
//! Supported: `type` (string or array of strings), `enum`, `properties`,
//! `required`, `additionalProperties: false`, `items`, `minLength`,
//! `maxLength`, `minimum`, `maximum`, `minItems`, `maxItems`. Integers must
//! be JSON integers (no `3.0`, no `"3"`).

use serde_json::Value;

fn type_ok(v: &Value, t: &str) -> bool {
    match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        _ => false,
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_f64() => "number",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Validate `v` against `schema`; the error names the offending field.
pub fn validate(v: &Value, schema: &Value) -> Result<(), String> {
    check(v, schema, "arguments")
}

fn check(v: &Value, s: &Value, path: &str) -> Result<(), String> {
    if let Some(t) = s.get("type") {
        let ok = match t {
            Value::String(t) => type_ok(v, t),
            Value::Array(ts) => ts.iter().filter_map(Value::as_str).any(|t| type_ok(v, t)),
            _ => false,
        };
        if !ok {
            return Err(format!("{path}: expected {t}, got {}", type_name(v)).replace('"', ""));
        }
    }
    if let Some(Value::Array(allowed)) = s.get("enum") {
        if !allowed.contains(v) {
            let list: Vec<String> = allowed.iter().map(Value::to_string).collect();
            return Err(format!("{path}: must be one of {}", list.join(", ")));
        }
    }
    match v {
        Value::String(text) => {
            let n = u64::try_from(text.chars().count()).unwrap_or(u64::MAX);
            if let Some(min) = s.get("minLength").and_then(Value::as_u64) {
                if n < min {
                    return Err(format!("{path}: must be at least {min} characters"));
                }
            }
            if let Some(max) = s.get("maxLength").and_then(Value::as_u64) {
                if n > max {
                    return Err(format!("{path}: must be at most {max} characters"));
                }
            }
            if n > 0 && text.trim().is_empty() && s.get("minLength").is_some() {
                return Err(format!("{path}: must not be blank"));
            }
        }
        Value::Number(num) => {
            let x = num.as_f64().unwrap_or(f64::NAN);
            if let Some(min) = s.get("minimum").and_then(Value::as_f64) {
                if x < min {
                    return Err(format!("{path}: must be at least {min}"));
                }
            }
            if let Some(max) = s.get("maximum").and_then(Value::as_f64) {
                if x > max {
                    return Err(format!("{path}: must be at most {max}"));
                }
            }
        }
        Value::Array(items) => {
            let n = u64::try_from(items.len()).unwrap_or(u64::MAX);
            if let Some(min) = s.get("minItems").and_then(Value::as_u64) {
                if n < min {
                    return Err(format!("{path}: needs at least {min} items"));
                }
            }
            if let Some(max) = s.get("maxItems").and_then(Value::as_u64) {
                if n > max {
                    return Err(format!("{path}: at most {max} items"));
                }
            }
            if let Some(item_schema) = s.get("items") {
                for (i, item) in items.iter().enumerate() {
                    check(item, item_schema, &format!("{path}[{i}]"))?;
                }
            }
        }
        Value::Object(map) => {
            let props = s.get("properties").and_then(Value::as_object);
            if let Some(Value::Array(req)) = s.get("required") {
                for r in req.iter().filter_map(Value::as_str) {
                    if !map.contains_key(r) {
                        return Err(format!("{path}: missing required field \"{r}\""));
                    }
                }
            }
            for (k, val) in map {
                match props.and_then(|p| p.get(k)) {
                    Some(ps) => check(val, ps, &format!("{path}.{k}"))?,
                    None if s.get("additionalProperties") == Some(&Value::Bool(false)) => {
                        let known: Vec<&str> = props
                            .map(|p| p.keys().map(String::as_str).collect())
                            .unwrap_or_default();
                        return Err(format!(
                            "{path}: unknown field \"{}\" (allowed: {})",
                            crate::fmt::clip(k, 40),
                            known.join(", ")
                        ));
                    }
                    None => {}
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate;
    use serde_json::json;

    #[test]
    fn subset() {
        let s = json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["n"],
            "properties": {
                "n": {"type": "integer", "minimum": 1},
                "s": {"type": "string", "minLength": 1, "maxLength": 3},
                "e": {"type": "string", "enum": ["a", "b"]},
                "o": {"type": ["string", "null"]},
                "l": {"type": "array", "maxItems": 2, "items": {"type": "string"}}
            }
        });
        assert!(validate(&json!({"n": 1}), &s).is_ok());
        assert!(validate(
            &json!({"n": 1, "o": null, "l": ["x"], "e": "a", "s": "abc"}),
            &s
        )
        .is_ok());
        let bad = [
            (json!([]), "expected object"),
            (json!({}), "missing required field \"n\""),
            (
                json!({"n": 1.0}),
                "arguments.n: expected integer, got number",
            ),
            (json!({"n": "1"}), "expected integer, got string"),
            (json!({"n": 0}), "at least 1"),
            (json!({"n": 1, "x": 1}), "unknown field \"x\""),
            (json!({"n": 1, "s": ""}), "at least 1 characters"),
            (json!({"n": 1, "s": "   "}), "blank"),
            (json!({"n": 1, "s": "abcd"}), "at most 3"),
            (json!({"n": 1, "e": "c"}), "one of"),
            (json!({"n": 1, "o": 3}), "expected"),
            (json!({"n": 1, "l": ["a", 2]}), "arguments.l[1]"),
            (json!({"n": 1, "l": ["a", "b", "c"]}), "at most 2 items"),
        ];
        for (v, want) in bad {
            let e = validate(&v, &s).unwrap_err();
            assert!(e.contains(want), "{v}: {e}");
        }
    }
}
