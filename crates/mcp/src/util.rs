//! Small shared helpers: randomness, hashing, canonical JSON, redaction.

use base64::Engine as _;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// `n` random bytes from the OS, base64url without padding.
pub(crate) fn random_b64url(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("OS random number generator");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&buf)
}

/// `n` random bytes as lowercase hex.
pub(crate) fn random_hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("OS random number generator");
    hex(&buf)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn sha256(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

/// SHA-256 of `data` as lowercase hex.
pub fn sha256_hex(data: &[u8]) -> String {
    hex(&sha256(data))
}

pub(crate) fn b64url(data: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

/// Canonical JSON: object keys sorted (by UTF-16-agnostic byte order), no
/// whitespace, numbers and strings as serde_json writes them. Two values that
/// are equal as JSON give the same text, so its hash identifies the arguments.
pub fn canonical_json(v: &Value) -> String {
    let mut out = String::new();
    write_canonical(v, &mut out);
    out
}

fn write_canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String((*k).clone()).to_string());
                out.push(':');
                write_canonical(&m[k.as_str()], out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(x, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// Key fragments whose values are hidden in audits, previews and logs.
const SECRET_KEYS: [&str; 14] = [
    "token",
    "password",
    "passwd",
    "secret",
    "authorization",
    "cookie",
    "apikey",
    "credential",
    "privatekey",
    "accesskey",
    "sessionid",
    "bearer",
    "signature",
    "otp",
];

/// Whether a JSON key names something secret (`api_key`, `X-Auth-Token`,
/// `clientSecret`, ...). Case and `-`/`_` are ignored.
pub fn is_secret_key(key: &str) -> bool {
    let k: String = key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    if k == "otp" {
        return true;
    }
    SECRET_KEYS
        .iter()
        .filter(|s| **s != "otp")
        .any(|s| k.contains(s))
}

/// Whether a string value looks like a credential whatever its key is: a
/// bearer header, a JWT, or a well-known token prefix.
pub fn looks_like_secret_value(s: &str) -> bool {
    let t = s.trim();
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("bearer ") || lower.starts_with("basic ") {
        return true;
    }
    // JWT: three base64url parts, the first starting with `eyJ` ({").
    if t.starts_with("eyJ") && t.split('.').count() == 3 && !t.contains(char::is_whitespace) {
        return true;
    }
    const PREFIXES: [&str; 8] = [
        "ghp_",
        "gho_",
        "ghs_",
        "ghu_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
    ];
    PREFIXES.iter().any(|p| t.starts_with(p)) && t.len() >= 20
}

/// A copy of `v` with secret-looking keys' values and secret-looking strings
/// replaced by `"[redacted]"`.
pub fn redact_json(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, x)| {
                    let x = if is_secret_key(k) && !x.is_null() {
                        Value::String("[redacted]".into())
                    } else {
                        redact_json(x)
                    };
                    (k.clone(), x)
                })
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(redact_json).collect()),
        Value::String(s) if looks_like_secret_value(s) => Value::String("[redacted]".into()),
        other => other.clone(),
    }
}

/// One line of a child program's stderr, made safe to log: secrets
/// redacted, control characters removed, cut to `max` bytes.
pub fn redact_line(line: &str, max: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut hide_next = false;
    for word in line.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        if hide_next && lower != "bearer" && lower != "basic" {
            out.push("[redacted]".into());
            hide_next = false;
            continue;
        }
        if lower == "bearer" || lower == "basic" || lower.ends_with("authorization:") {
            out.push(word.to_string());
            hide_next = true;
            continue;
        }
        // key=value or key:value or "key":"value"
        let sep = word.find(['=', ':']);
        if let Some(i) = sep {
            let key = word[..i].trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if !key.is_empty() && is_secret_key(key) && i + 1 < word.len() {
                out.push(format!("{}[redacted]", &word[..=i]));
                continue;
            }
        }
        let bare = word.trim_matches(|c: char| "\"',;()[]{}".contains(c));
        if looks_like_secret_value(bare) || looks_random(bare) {
            out.push("[redacted]".into());
            continue;
        }
        out.push(word.to_string());
    }
    let mut s: String = out
        .join(" ")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
        s.push_str("...");
    }
    s
}

/// A long run of token-alphabet characters mixing letters and digits:
/// probably a key or token.
fn looks_random(s: &str) -> bool {
    s.len() >= 32
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.+/=".contains(c))
        && s.chars().any(|c| c.is_ascii_digit())
        && s.chars().any(|c| c.is_ascii_alphabetic())
        && !s.contains("://")
}

/// Cut `s` to at most `max` bytes on a char boundary.
pub(crate) fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_sorts_keys_at_every_level() {
        let a = json!({"b": 1, "a": {"y": [1, {"d": 2, "c": 3}], "x": "s"}});
        assert_eq!(
            canonical_json(&a),
            r#"{"a":{"x":"s","y":[1,{"c":3,"d":2}]},"b":1}"#
        );
        let b: Value =
            serde_json::from_str(r#"{ "a": {"y":[1,{"c":3,"d":2}],"x":"s"}, "b":1 }"#).unwrap();
        assert_eq!(canonical_json(&a), canonical_json(&b));
        assert_eq!(canonical_json(&json!("q\"\n")), r#""q\"\n""#);
    }

    #[test]
    fn sha256_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn redacts_secret_keys_and_values() {
        let v = json!({
            "title": "Fix login",
            "api_key": "abc",
            "nested": {"X-Auth-Token": "t", "Authorization": "Bearer q", "ok": 1},
            "list": [{"password": "p"}, "Bearer zzz", "plain"],
            "clientSecret": "s",
            "note": "eyJhbGciOi.eyJzdWIiOi.c2ln",
            "empty_token": null
        });
        let r = redact_json(&v);
        let s = r.to_string();
        for leaked in [
            "abc",
            "\"t\"",
            "Bearer q",
            "\"p\"",
            "zzz",
            "\"s\"",
            "eyJhbGciOi",
        ] {
            assert!(!s.contains(leaked), "{leaked} leaked in {s}");
        }
        assert_eq!(r["title"], "Fix login");
        assert_eq!(r["nested"]["ok"], 1);
        assert_eq!(r["list"][2], "plain");
        assert!(r["empty_token"].is_null());
    }

    #[test]
    fn redacts_stderr_lines() {
        let l = redact_line(
            "auth ok token=abc123 Authorization: Bearer sk-xyz \"api_key\":\"k\" id 4f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d",
            500,
        );
        assert!(!l.contains("abc123"), "{l}");
        assert!(!l.contains("sk-xyz"), "{l}");
        assert!(!l.contains("\"k\""), "{l}");
        assert!(!l.contains("4f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d"), "{l}");
        assert!(l.starts_with("auth ok token=[redacted]"));
        assert!(redact_line("listening on stdio", 500) == "listening on stdio");
        assert_eq!(redact_line(&"x ".repeat(100), 10).len(), 13);
        assert!(!redact_line("a\u{7}b", 50).contains('\u{7}'));
    }

    #[test]
    fn secret_keys() {
        for k in [
            "token",
            "accessToken",
            "api-key",
            "API_KEY",
            "client_secret",
            "Cookie",
            "otp",
        ] {
            assert!(is_secret_key(k), "{k}");
        }
        for k in [
            "title",
            "body",
            "issue_id",
            "description",
            "keyword",
            "spotlight",
        ] {
            assert!(!is_secret_key(k), "{k}");
        }
    }
}
