//! A small JSON Schema validator for tool arguments.
//!
//! Supports what tool schemas use in practice: `type` (one or a list),
//! `properties`, `required`, `additionalProperties` (bool or schema),
//! `items`, `enum`, `const`, string and array length, numeric bounds,
//! `anyOf` / `oneOf` / `allOf`, `not`, and local `$ref`s into `$defs` /
//! `definitions`. Unknown keywords (`format`, `pattern`, ...) are not checked.
//! The server validates again; this check is so the user is never asked to
//! approve a call the tool would refuse, and so malformed calls go back to
//! the model with a clear message.

use serde_json::{Map, Value};

const MAX_DEPTH: usize = 32;
/// Largest arguments object accepted (serialized).
pub const MAX_ARGS_BYTES: usize = 64 * 1024;

/// Check `args` against `schema`. The error says what is wrong in one line.
pub fn validate(schema: &Value, args: &Value) -> Result<(), String> {
    if args.to_string().len() > MAX_ARGS_BYTES {
        return Err(format!(
            "the arguments are larger than {MAX_ARGS_BYTES} bytes"
        ));
    }
    check(schema, schema, args, "arguments", 0)
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(n) if n.as_f64().is_some_and(|f| f.fract() == 0.0) => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn type_ok(want: &str, v: &Value) -> bool {
    let got = type_name(v);
    want == got || (want == "number" && got == "integer")
}

fn resolve<'a>(root: &'a Value, r: &str) -> Option<&'a Value> {
    let path = r.strip_prefix("#")?;
    if path.is_empty() {
        return Some(root);
    }
    root.pointer(path)
}

fn check(root: &Value, s: &Value, v: &Value, at: &str, depth: usize) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!("{at}: nested too deeply"));
    }
    let s = match s {
        Value::Bool(true) => return Ok(()),
        Value::Bool(false) => return Err(format!("{at} is not allowed")),
        Value::Object(o) => o,
        _ => return Ok(()),
    };
    if let Some(r) = s.get("$ref").and_then(Value::as_str) {
        match resolve(root, r) {
            Some(target) => check(root, target, v, at, depth + 1)?,
            None => {
                return Err(format!(
                    "{at}: the tool's schema has a reference Little Guy cannot follow"
                ))
            }
        }
    }
    if let Some(t) = s.get("type") {
        let ok = match t {
            Value::String(w) => type_ok(w, v),
            Value::Array(ws) => ws.iter().filter_map(Value::as_str).any(|w| type_ok(w, v)),
            _ => true,
        };
        if !ok {
            return Err(format!(
                "{at} must be {}, not {}",
                type_desc(t),
                type_name(v)
            ));
        }
    }
    if let Some(e) = s.get("enum").and_then(Value::as_array) {
        if !e.iter().any(|x| json_eq(x, v)) {
            let opts: Vec<String> = e.iter().take(10).map(Value::to_string).collect();
            return Err(format!("{at} must be one of {}", opts.join(", ")));
        }
    }
    if let Some(c) = s.get("const") {
        if !json_eq(c, v) {
            return Err(format!("{at} must be {c}"));
        }
    }
    match v {
        Value::String(st) => {
            let n = st.chars().count() as u64;
            if let Some(m) = s.get("minLength").and_then(Value::as_u64) {
                if n < m {
                    return Err(format!("{at} must be at least {m} characters"));
                }
            }
            if let Some(m) = s.get("maxLength").and_then(Value::as_u64) {
                if n > m {
                    return Err(format!("{at} must be at most {m} characters"));
                }
            }
        }
        Value::Number(num) => {
            let x = num.as_f64().unwrap_or(0.0);
            let b = |k: &str| s.get(k).and_then(Value::as_f64);
            if let Some(m) = b("minimum") {
                if x < m {
                    return Err(format!("{at} must be at least {m}"));
                }
            }
            if let Some(m) = b("maximum") {
                if x > m {
                    return Err(format!("{at} must be at most {m}"));
                }
            }
            if let Some(m) = b("exclusiveMinimum") {
                if x <= m {
                    return Err(format!("{at} must be above {m}"));
                }
            }
            if let Some(m) = b("exclusiveMaximum") {
                if x >= m {
                    return Err(format!("{at} must be below {m}"));
                }
            }
        }
        Value::Array(a) => {
            if let Some(m) = s.get("minItems").and_then(Value::as_u64) {
                if (a.len() as u64) < m {
                    return Err(format!("{at} needs at least {m} items"));
                }
            }
            if let Some(m) = s.get("maxItems").and_then(Value::as_u64) {
                if (a.len() as u64) > m {
                    return Err(format!("{at} takes at most {m} items"));
                }
            }
            if let Some(items) = s.get("items") {
                if items.is_object() || items.is_boolean() {
                    for (i, x) in a.iter().enumerate() {
                        check(root, items, x, &format!("{at}[{i}]"), depth + 1)?;
                    }
                }
            }
        }
        Value::Object(o) => check_object(root, s, o, at, depth)?,
        _ => {}
    }
    if let Some(all) = s.get("allOf").and_then(Value::as_array) {
        for sub in all {
            check(root, sub, v, at, depth + 1)?;
        }
    }
    if let Some(any) = s.get("anyOf").and_then(Value::as_array) {
        let mut first_err = None;
        if !any
            .iter()
            .any(|sub| match check(root, sub, v, at, depth + 1) {
                Ok(()) => true,
                Err(e) => {
                    first_err.get_or_insert(e);
                    false
                }
            })
        {
            return Err(
                first_err.unwrap_or_else(|| format!("{at} matches none of the allowed forms"))
            );
        }
    }
    if let Some(one) = s.get("oneOf").and_then(Value::as_array) {
        let n = one
            .iter()
            .filter(|sub| check(root, sub, v, at, depth + 1).is_ok())
            .count();
        if n != 1 {
            return Err(format!("{at} must match exactly one of the allowed forms"));
        }
    }
    if let Some(not) = s.get("not") {
        if check(root, not, v, at, depth + 1).is_ok() {
            return Err(format!("{at} has a form that is not allowed"));
        }
    }
    Ok(())
}

fn check_object(
    root: &Value,
    s: &Map<String, Value>,
    o: &Map<String, Value>,
    at: &str,
    depth: usize,
) -> Result<(), String> {
    if let Some(req) = s.get("required").and_then(Value::as_array) {
        for r in req.iter().filter_map(Value::as_str) {
            if !o.contains_key(r) {
                return Err(format!("{at} is missing the required field \"{r}\""));
            }
        }
    }
    let props = s.get("properties").and_then(Value::as_object);
    for (k, x) in o {
        let field = if at == "arguments" {
            format!("\"{k}\"")
        } else {
            format!("{at}.{k}")
        };
        match props.and_then(|p| p.get(k)) {
            Some(ps) => check(root, ps, x, &field, depth + 1)?,
            None => match s.get("additionalProperties") {
                Some(Value::Bool(false)) => {
                    return Err(format!("{at} has an unknown field \"{k}\""));
                }
                Some(extra @ Value::Object(_)) => check(root, extra, x, &field, depth + 1)?,
                _ => {}
            },
        }
    }
    if let Some(m) = s.get("minProperties").and_then(Value::as_u64) {
        if (o.len() as u64) < m {
            return Err(format!("{at} needs at least {m} fields"));
        }
    }
    if let Some(m) = s.get("maxProperties").and_then(Value::as_u64) {
        if (o.len() as u64) > m {
            return Err(format!("{at} takes at most {m} fields"));
        }
    }
    Ok(())
}

fn type_desc(t: &Value) -> String {
    match t {
        Value::String(s) => a_an(s),
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(a_an)
            .collect::<Vec<_>>()
            .join(" or "),
        _ => "of another type".into(),
    }
}

fn a_an(s: &str) -> String {
    if s.starts_with(['a', 'e', 'i', 'o', 'u']) {
        format!("an {s}")
    } else {
        format!("a {s}")
    }
}

/// JSON equality where 1 and 1.0 are equal.
fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn issue_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "integer", "minimum": 1},
                "status": {"enum": ["open", "closed"]},
                "labels": {"type": "array", "items": {"type": "string", "maxLength": 5}, "maxItems": 2},
                "assignee": {"$ref": "#/$defs/user"},
                "note": {"type": ["string", "null"]}
            },
            "required": ["id"],
            "additionalProperties": false,
            "$defs": {"user": {"type": "object", "properties": {"login": {"type": "string", "minLength": 1}}, "required": ["login"]}}
        })
    }

    #[test]
    fn accepts_good_arguments() {
        let s = issue_schema();
        assert!(validate(&s, &json!({"id": 7})).is_ok());
        assert!(validate(&s, &json!({"id": 7.0, "status": "open", "labels": ["a"], "assignee": {"login": "sam"}, "note": null})).is_ok());
    }

    #[test]
    fn rejects_bad_arguments_with_a_clear_message() {
        let s = issue_schema();
        let e = |v: Value| validate(&s, &v).unwrap_err();
        assert!(e(json!({})).contains("required field \"id\""));
        assert!(e(json!({"id": "7"})).contains("\"id\" must be an integer, not string"));
        assert!(e(json!({"id": 0})).contains("at least 1"));
        assert!(e(json!({"id": 1.5})).contains("integer"));
        assert!(e(json!({"id": 1, "status": "gone"})).contains("one of"));
        assert!(e(json!({"id": 1, "labels": ["toolong"]})).contains("at most 5"));
        assert!(e(json!({"id": 1, "labels": ["a", "b", "c"]})).contains("at most 2 items"));
        assert!(e(json!({"id": 1, "assignee": {}})).contains("login"));
        assert!(e(json!({"id": 1, "extra": true})).contains("unknown field"));
        assert!(e(json!({"id": 1, "note": 3})).contains("a string or a null"));
    }

    #[test]
    fn combinators_and_limits() {
        let s = json!({"anyOf": [{"type": "string"}, {"type": "integer"}]});
        assert!(validate(&s, &json!(1)).is_ok());
        assert!(validate(&s, &json!(true)).is_err());
        let one = json!({"oneOf": [{"type": "number"}, {"type": "integer"}]});
        assert!(validate(&one, &json!(1)).is_err(), "matches both");
        assert!(validate(&one, &json!(1.5)).is_ok());
        let not = json!({"not": {"const": "rm"}});
        assert!(validate(&not, &json!("rm")).is_err());
        let big = json!({"x": "y".repeat(MAX_ARGS_BYTES)});
        assert!(validate(&json!({}), &big).is_err());
        let selfref = json!({"$ref": "#"});
        assert!(validate(&selfref, &json!(1))
            .unwrap_err()
            .contains("deeply"));
        assert!(validate(&json!({"$ref": "https://x.invalid/s"}), &json!(1)).is_err());
    }
}
