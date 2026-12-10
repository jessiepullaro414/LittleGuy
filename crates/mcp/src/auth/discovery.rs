//! Finding a server's authorization server: the `401` challenge and
//! protected-resource metadata (RFC 9728), then the authorization server's
//! metadata (RFC 8414, or OpenID discovery).

use reqwest::header::{ACCEPT, CONTENT_TYPE, WWW_AUTHENTICATE};
use serde_json::Value;
use url::Url;

use crate::error::{clean_server_text, net_error, McpError};
use crate::transport::http::{read_capped, url_allowed};

const MAX_METADATA_BYTES: usize = 256 * 1024;

/// Everything the browser step and the token calls need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuthPlan {
    /// The `resource` parameter (RFC 8707): the protected resource's id.
    pub resource: String,
    pub issuer: String,
    pub authorization_endpoint: Url,
    pub token_endpoint: Url,
    pub registration_endpoint: Option<Url>,
    pub revocation_endpoint: Option<Url>,
    pub scope: Option<String>,
}

/// The parameters of a `WWW-Authenticate: Bearer ...` challenge.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Challenge {
    pub resource_metadata: Option<String>,
    pub scope: Option<String>,
}

/// Parse the Bearer challenge's auth-params (`key=token` or `key="quoted"`).
pub(crate) fn parse_challenge(header: &str) -> Option<Challenge> {
    let lower = header.to_ascii_lowercase();
    let start = lower.find("bearer")?;
    let rest = &header[start + "bearer".len()..];
    let mut c = Challenge::default();
    let mut s = rest.trim_start();
    while !s.is_empty() {
        let Some(eq) = s.find('=') else { break };
        let key = s[..eq]
            .trim()
            .trim_start_matches(',')
            .trim()
            .to_ascii_lowercase();
        s = s[eq + 1..].trim_start();
        let value;
        if let Some(q) = s.strip_prefix('"') {
            let mut out = String::new();
            let mut chars = q.char_indices();
            let mut end = q.len();
            while let Some((i, ch)) = chars.next() {
                match ch {
                    '\\' => {
                        if let Some((_, n)) = chars.next() {
                            out.push(n);
                        }
                    }
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    _ => out.push(ch),
                }
            }
            value = out;
            s = &q[end.min(q.len())..];
        } else {
            let end = s.find([',', ' ']).unwrap_or(s.len());
            value = s[..end].to_string();
            s = &s[end..];
        }
        s = s.trim_start().trim_start_matches(',').trim_start();
        // A new scheme (another challenge) ends this one.
        if key.contains(' ') {
            break;
        }
        match key.as_str() {
            "resource_metadata" => c.resource_metadata = Some(value),
            "scope" => c.scope = Some(value),
            _ => {}
        }
    }
    Some(c)
}

fn checked_url(s: &str, what: &str) -> Result<Url, McpError> {
    let u =
        Url::parse(s).map_err(|_| McpError::Auth(format!("the {what} address is not valid")))?;
    if !url_allowed(&u) || u.fragment().is_some() {
        return Err(McpError::Auth(format!(
            "the {what} address must use https:// (plain http only on this computer)"
        )));
    }
    Ok(u)
}

async fn get_json(http: &reqwest::Client, u: &Url) -> Result<Option<Value>, McpError> {
    let resp = http
        .get(u.clone())
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(net_error)?;
    if !resp.status().is_success() {
        return Ok(None);
    }
    let body = read_capped(resp, MAX_METADATA_BYTES).await?;
    Ok(serde_json::from_slice(&body).ok().filter(Value::is_object))
}

/// `<origin>/.well-known/<name><path>` (path insertion, RFC 8414 section 3).
fn well_known(base: &Url, name: &str, with_path: bool) -> Url {
    let mut u = base.clone();
    u.set_query(None);
    u.set_fragment(None);
    let path = base.path().trim_end_matches('/');
    let p = if with_path && !path.is_empty() {
        format!("/.well-known/{name}{path}")
    } else {
        format!("/.well-known/{name}")
    };
    u.set_path(&p);
    u
}

/// Same origin, and `server`'s path within `resource`'s.
fn resource_covers(resource: &Url, server: &Url) -> bool {
    resource.origin() == server.origin()
        && server
            .path()
            .trim_end_matches('/')
            .starts_with(resource.path().trim_end_matches('/'))
}

/// Run discovery for the MCP server at `server_url`.
pub(crate) async fn discover(
    http: &reqwest::Client,
    server_url: &Url,
) -> Result<AuthPlan, McpError> {
    // 1. An unauthenticated request; a protected server answers 401.
    let probe = crate::protocol::request(
        0,
        "initialize",
        Some(crate::protocol::initialize_params("0")),
    );
    let resp = http
        .post(server_url.clone())
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .body(probe.to_string())
        .send()
        .await
        .map_err(net_error)?;
    let challenge = if resp.status().as_u16() == 401 {
        resp.headers()
            .get_all(WWW_AUTHENTICATE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(parse_challenge)
            .unwrap_or_default()
    } else {
        Challenge::default()
    };
    drop(resp);

    // 2. Protected resource metadata.
    let mut prm_urls = Vec::new();
    if let Some(m) = &challenge.resource_metadata {
        prm_urls.push(checked_url(m, "resource metadata")?);
    }
    prm_urls.push(well_known(server_url, "oauth-protected-resource", true));
    prm_urls.push(well_known(server_url, "oauth-protected-resource", false));
    prm_urls.dedup();
    let mut prm = None;
    for u in &prm_urls {
        if let Some(v) = get_json(http, u).await? {
            prm = Some(v);
            break;
        }
    }
    let (resource, auth_servers, prm_scopes) = match &prm {
        Some(p) => {
            let r = p.get("resource").and_then(Value::as_str).ok_or_else(|| {
                McpError::Auth("the server's resource metadata names no resource".into())
            })?;
            let ru = checked_url(r, "resource")?;
            if !resource_covers(&ru, server_url) {
                return Err(McpError::Auth(
                    "the server's resource metadata is for a different address".into(),
                ));
            }
            let servers: Vec<String> = p
                .get("authorization_servers")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let scopes = p
                .get("scopes_supported")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .filter(|s| !s.is_empty());
            (r.to_string(), servers, scopes)
        }
        // Older servers (2025-03-26): the authorization server is the MCP
        // server's own origin.
        None => {
            let mut origin = server_url.clone();
            origin.set_path("/");
            origin.set_query(None);
            (
                server_url.as_str().to_string(),
                vec![origin.as_str().trim_end_matches('/').to_string()],
                None,
            )
        }
    };
    if auth_servers.is_empty() {
        return Err(McpError::Auth(
            "the server names no authorization server".into(),
        ));
    }

    // 3. Authorization server metadata, first server that answers.
    let mut last_err = McpError::Auth("this server does not support sign-in".into());
    for issuer in &auth_servers {
        let iu = match checked_url(issuer, "authorization server") {
            Ok(u) => u,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        let has_path = !iu.path().trim_matches('/').is_empty();
        let candidates = if has_path {
            vec![
                well_known(&iu, "oauth-authorization-server", true),
                well_known(&iu, "openid-configuration", true),
                {
                    let mut u = iu.clone();
                    let p = format!(
                        "{}/.well-known/openid-configuration",
                        iu.path().trim_end_matches('/')
                    );
                    u.set_path(&p);
                    u
                },
            ]
        } else {
            vec![
                well_known(&iu, "oauth-authorization-server", false),
                well_known(&iu, "openid-configuration", false),
            ]
        };
        for c in candidates {
            let Some(meta) = get_json(http, &c).await? else {
                continue;
            };
            match plan_from_metadata(&meta, issuer, &resource) {
                Ok(mut plan) => {
                    plan.scope = challenge.scope.clone().or(prm_scopes.clone());
                    return Ok(plan);
                }
                Err(e) => {
                    last_err = e;
                    break;
                }
            }
        }
    }
    Err(last_err)
}

fn plan_from_metadata(meta: &Value, issuer: &str, resource: &str) -> Result<AuthPlan, McpError> {
    let s = |k: &str| meta.get(k).and_then(Value::as_str);
    let got = s("issuer").unwrap_or("");
    if got.trim_end_matches('/') != issuer.trim_end_matches('/') {
        return Err(McpError::Auth(format!(
            "the authorization server's metadata names a different issuer ({})",
            clean_server_text(got, 80)
        )));
    }
    let methods: Vec<&str> = meta
        .get("code_challenge_methods_supported")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !methods.contains(&"S256") {
        return Err(McpError::Auth(
            "the authorization server does not support PKCE (S256), so Little Guy will not sign in to it".into(),
        ));
    }
    if let Some(types) = meta
        .get("response_types_supported")
        .and_then(Value::as_array)
    {
        if !types.iter().any(|t| t == "code") {
            return Err(McpError::Auth(
                "the authorization server does not offer the code flow".into(),
            ));
        }
    }
    let req = |k: &str, what: &str| -> Result<Url, McpError> {
        checked_url(
            s(k).ok_or_else(|| McpError::Auth(format!("the metadata has no {what}")))?,
            what,
        )
    };
    let opt = |k: &str, what: &str| -> Result<Option<Url>, McpError> {
        s(k).map(|v| checked_url(v, what)).transpose()
    };
    Ok(AuthPlan {
        resource: resource.to_string(),
        issuer: got.to_string(),
        authorization_endpoint: req("authorization_endpoint", "authorization endpoint")?,
        token_endpoint: req("token_endpoint", "token endpoint")?,
        registration_endpoint: opt("registration_endpoint", "registration endpoint")?,
        revocation_endpoint: opt("revocation_endpoint", "revocation endpoint")?,
        scope: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn challenge_parsing() {
        let c = parse_challenge(
            r#"Bearer error="invalid_token", resource_metadata="https://mcp.example.invalid/.well-known/oauth-protected-resource/mcp", scope="read write""#,
        )
        .unwrap();
        assert_eq!(
            c.resource_metadata.as_deref(),
            Some("https://mcp.example.invalid/.well-known/oauth-protected-resource/mcp")
        );
        assert_eq!(c.scope.as_deref(), Some("read write"));
        let c = parse_challenge("Bearer realm=x,scope=files").unwrap();
        assert_eq!(c.scope.as_deref(), Some("files"));
        assert!(parse_challenge("Basic realm=\"x\"").is_none());
        let c = parse_challenge(r#"Bearer resource_metadata="a\"b""#).unwrap();
        assert_eq!(c.resource_metadata.as_deref(), Some("a\"b"));
    }

    #[test]
    fn well_known_urls() {
        let u = Url::parse("https://mcp.example.invalid/tenant/mcp?x=1").unwrap();
        assert_eq!(
            well_known(&u, "oauth-protected-resource", true).as_str(),
            "https://mcp.example.invalid/.well-known/oauth-protected-resource/tenant/mcp"
        );
        assert_eq!(
            well_known(&u, "oauth-protected-resource", false).as_str(),
            "https://mcp.example.invalid/.well-known/oauth-protected-resource"
        );
    }

    #[test]
    fn resource_must_cover_the_server() {
        let s = Url::parse("https://mcp.example.invalid/a/mcp").unwrap();
        assert!(resource_covers(
            &Url::parse("https://mcp.example.invalid/a").unwrap(),
            &s
        ));
        assert!(resource_covers(
            &Url::parse("https://mcp.example.invalid/").unwrap(),
            &s
        ));
        assert!(!resource_covers(
            &Url::parse("https://other.example.invalid/a").unwrap(),
            &s
        ));
        assert!(!resource_covers(
            &Url::parse("https://mcp.example.invalid/b").unwrap(),
            &s
        ));
    }

    #[test]
    fn metadata_checks() {
        let good = json!({
            "issuer": "https://auth.example.invalid",
            "authorization_endpoint": "https://auth.example.invalid/authorize",
            "token_endpoint": "https://auth.example.invalid/token",
            "code_challenge_methods_supported": ["S256"],
            "response_types_supported": ["code"]
        });
        let p = plan_from_metadata(&good, "https://auth.example.invalid/", "r").unwrap();
        assert_eq!(
            p.token_endpoint.as_str(),
            "https://auth.example.invalid/token"
        );
        let mut no_pkce = good.clone();
        no_pkce["code_challenge_methods_supported"] = json!(["plain"]);
        assert!(plan_from_metadata(&no_pkce, "https://auth.example.invalid", "r").is_err());
        let mut missing_pkce = good.clone();
        missing_pkce
            .as_object_mut()
            .unwrap()
            .remove("code_challenge_methods_supported");
        assert!(plan_from_metadata(&missing_pkce, "https://auth.example.invalid", "r").is_err());
        assert!(plan_from_metadata(&good, "https://evil.example.invalid", "r").is_err());
        let mut plain = good.clone();
        plain["token_endpoint"] = json!("http://auth.example.invalid/token");
        assert!(plan_from_metadata(&plain, "https://auth.example.invalid", "r").is_err());
    }
}
