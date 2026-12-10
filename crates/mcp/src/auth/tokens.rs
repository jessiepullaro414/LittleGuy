//! A server's sign-in tokens, as kept in Credential Manager.

use littleguy_core::Secret;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::vault::{delete_split, load_split, store_split, SecretVault};
use crate::error::McpError;

/// Credential Manager base name for a server's sign-in tokens; the parts are
/// `<base>/0`, `<base>/1`, ...
pub fn oauth_credential_base(server_id: &str) -> String {
    format!(
        "{}/oauth",
        littleguy_core::config::mcp_credential_ref(server_id)
    )
}

/// What a sign-in produced. Bound to the server URL it was made for: if the
/// URL in the config changes, these tokens are never sent to the new one.
pub(crate) struct TokenSet {
    pub server_url: String,
    pub resource: String,
    pub issuer: String,
    pub token_endpoint: String,
    pub revocation_endpoint: Option<String>,
    pub client_id: String,
    pub client_secret: Option<Secret>,
    pub access_token: Secret,
    pub refresh_token: Option<Secret>,
    pub expires_at_ms: Option<i64>,
    pub scope: Option<String>,
}

impl std::fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenSet")
            .field("issuer", &self.issuer)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("has_refresh_token", &self.refresh_token.is_some())
            .finish_non_exhaustive()
    }
}

/// The stored form. Lives only for the moment of (de)serialisation.
#[derive(Serialize, Deserialize)]
struct Stored {
    v: u32,
    server_url: String,
    resource: String,
    issuer: String,
    token_endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revocation_endpoint: Option<String>,
    client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
}

impl TokenSet {
    fn to_secret(&self) -> Secret {
        let s = Stored {
            v: 1,
            server_url: self.server_url.clone(),
            resource: self.resource.clone(),
            issuer: self.issuer.clone(),
            token_endpoint: self.token_endpoint.clone(),
            revocation_endpoint: self.revocation_endpoint.clone(),
            client_id: self.client_id.clone(),
            client_secret: self.client_secret.as_ref().map(|s| s.expose().to_string()),
            access_token: self.access_token.expose().to_string(),
            refresh_token: self.refresh_token.as_ref().map(|s| s.expose().to_string()),
            expires_at_ms: self.expires_at_ms,
            scope: self.scope.clone(),
        };
        Secret::new(serde_json::to_string(&s).expect("plain struct serialises"))
    }

    fn from_secret(s: &Secret) -> Option<TokenSet> {
        let st: Stored = serde_json::from_str(s.expose()).ok()?;
        if st.v != 1 || st.access_token.is_empty() {
            return None;
        }
        Some(TokenSet {
            server_url: st.server_url,
            resource: st.resource,
            issuer: st.issuer,
            token_endpoint: st.token_endpoint,
            revocation_endpoint: st.revocation_endpoint,
            client_id: st.client_id,
            client_secret: st.client_secret.map(Secret::new),
            access_token: Secret::new(st.access_token),
            refresh_token: st.refresh_token.map(Secret::new),
            expires_at_ms: st.expires_at_ms,
            scope: st.scope,
        })
    }

    /// Apply a token endpoint answer (sign-in or refresh). A refresh answer
    /// without a new refresh token keeps the old one.
    pub(crate) fn apply(&mut self, r: TokenResponse, now_ms: i64) {
        self.access_token = r.access_token;
        if let Some(rt) = r.refresh_token {
            self.refresh_token = Some(rt);
        }
        self.expires_at_ms = r
            .expires_in_s
            .map(|s| now_ms.saturating_add(s.saturating_mul(1000)));
        if r.scope.is_some() {
            self.scope = r.scope;
        }
    }
}

/// A parsed token endpoint answer.
pub(crate) struct TokenResponse {
    pub access_token: Secret,
    pub refresh_token: Option<Secret>,
    pub expires_in_s: Option<i64>,
    pub scope: Option<String>,
}

impl TokenResponse {
    pub(crate) fn parse(v: &Value) -> Result<TokenResponse, McpError> {
        let access = v
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| McpError::Auth("the token reply had no access token".into()))?;
        let ttype = v.get("token_type").and_then(Value::as_str).unwrap_or("");
        if !ttype.eq_ignore_ascii_case("bearer") {
            return Err(McpError::Auth(
                "the server issued a token type Little Guy cannot use".into(),
            ));
        }
        if access.bytes().any(|b| !(0x20..0x7f).contains(&b)) {
            return Err(McpError::Auth(
                "the access token has characters a header cannot carry".into(),
            ));
        }
        let expires_in_s = v.get("expires_in").and_then(|e| {
            e.as_i64()
                .or_else(|| e.as_f64().map(|f| f as i64))
                .or_else(|| e.as_str().and_then(|s| s.parse().ok()))
        });
        Ok(TokenResponse {
            access_token: Secret::new(access),
            refresh_token: v
                .get("refresh_token")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(Secret::new),
            expires_in_s: expires_in_s.filter(|s| *s > 0),
            scope: v.get("scope").and_then(Value::as_str).map(str::to_string),
        })
    }
}

pub(crate) fn save(vault: &dyn SecretVault, server_id: &str, t: &TokenSet) -> Result<(), McpError> {
    store_split(vault, &oauth_credential_base(server_id), &t.to_secret())
}

pub(crate) fn load(vault: &dyn SecretVault, server_id: &str) -> Result<Option<TokenSet>, McpError> {
    Ok(load_split(vault, &oauth_credential_base(server_id))?
        .and_then(|s| TokenSet::from_secret(&s)))
}

pub(crate) fn delete(vault: &dyn SecretVault, server_id: &str) -> Result<bool, McpError> {
    delete_split(vault, &oauth_credential_base(server_id))
}

/// Sign-in state of a server, for its settings card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthStatus {
    /// No sign-in tokens (or tokens made for a different URL).
    NotSignedIn,
    /// Tokens are stored. `expires_at_ms` is the access token's expiry, if
    /// the server said; `refreshable` means Little Guy can renew it silently.
    SignedIn {
        expires_at_ms: Option<i64>,
        refreshable: bool,
    },
    /// The access token has expired and cannot be renewed: sign in again.
    Expired,
}

pub(crate) fn status(t: Option<&TokenSet>, server_url: &str, now_ms: i64) -> AuthStatus {
    match t {
        Some(t) if t.server_url == server_url => {
            let expired = t.expires_at_ms.is_some_and(|e| e <= now_ms);
            if expired && t.refresh_token.is_none() {
                AuthStatus::Expired
            } else {
                AuthStatus::SignedIn {
                    expires_at_ms: t.expires_at_ms,
                    refreshable: t.refresh_token.is_some(),
                }
            }
        }
        _ => AuthStatus::NotSignedIn,
    }
}

#[cfg(test)]
pub(crate) fn sample(server_url: &str, access: &str) -> TokenSet {
    TokenSet {
        server_url: server_url.into(),
        resource: server_url.into(),
        issuer: "https://auth.example.invalid".into(),
        token_endpoint: "https://auth.example.invalid/token".into(),
        revocation_endpoint: None,
        client_id: "c".into(),
        client_secret: None,
        access_token: Secret::new(access),
        refresh_token: Some(Secret::new("r")),
        expires_at_ms: Some(1_000),
        scope: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::vault::MemoryVault;
    use serde_json::json;

    #[test]
    fn round_trip_including_a_4kb_access_token() {
        let v = MemoryVault::new();
        let big = "J".repeat(4096);
        save(&v, "jira", &sample("https://mcp.example.invalid", &big)).unwrap();
        assert!(v.names().len() >= 3);
        let t = load(&v, "jira").unwrap().unwrap();
        assert_eq!(t.access_token.expose(), big);
        assert_eq!(t.refresh_token.unwrap().expose(), "r");
        assert!(!format!("{:?}", load(&v, "jira").unwrap().unwrap()).contains("JJJJ"));
        assert!(delete(&v, "jira").unwrap());
        assert!(load(&v, "jira").unwrap().is_none());
    }

    #[test]
    fn status_is_bound_to_the_url() {
        let t = sample("https://a.example.invalid", "x");
        assert_eq!(
            status(Some(&t), "https://b.example.invalid", 0),
            AuthStatus::NotSignedIn
        );
        assert!(matches!(
            status(Some(&t), "https://a.example.invalid", 5_000),
            AuthStatus::SignedIn {
                refreshable: true,
                ..
            }
        ));
        let mut t2 = sample("https://a.example.invalid", "x");
        t2.refresh_token = None;
        assert_eq!(
            status(Some(&t2), "https://a.example.invalid", 5_000),
            AuthStatus::Expired
        );
    }

    #[test]
    fn token_reply_parsing() {
        let r = TokenResponse::parse(
            &json!({"access_token":"a","token_type":"bearer","expires_in":"60"}),
        )
        .unwrap();
        assert_eq!(r.expires_in_s, Some(60));
        assert!(TokenResponse::parse(&json!({"access_token":"a","token_type":"mac"})).is_err());
        assert!(TokenResponse::parse(&json!({"token_type":"Bearer"})).is_err());
        assert!(
            TokenResponse::parse(&json!({"access_token":"a\nb","token_type":"Bearer"})).is_err()
        );
        let mut t = sample("u", "old");
        t.apply(
            TokenResponse::parse(
                &json!({"access_token":"new","token_type":"Bearer","expires_in":10}),
            )
            .unwrap(),
            100,
        );
        assert_eq!(t.access_token.expose(), "new");
        assert_eq!(t.refresh_token.as_ref().unwrap().expose(), "r", "kept");
        assert_eq!(t.expires_at_ms, Some(10_100));
    }
}
