//! The browser sign-in (authorization code + PKCE S256 over a loopback
//! redirect), token refresh and revocation.

use std::time::Duration;

use littleguy_core::Secret;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use url::Url;

use super::discovery::AuthPlan;
use super::tokens::{TokenResponse, TokenSet};
use crate::error::{clean_server_text, net_error, McpError};
use crate::transport::http::read_capped;
use crate::util::{b64url, now_ms, random_b64url, sha256};

/// The HTTP client for authorization servers: TLS verified, no redirects.
pub(crate) fn auth_client() -> Result<reqwest::Client, McpError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("LittleGuy/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(net_error)
}

/// A PKCE pair: the verifier stays here, the challenge goes in the URL.
pub(crate) struct Pkce {
    pub verifier: Secret,
    pub challenge: String,
}

impl Pkce {
    pub(crate) fn new() -> Pkce {
        let verifier = random_b64url(32); // 43 characters
        let challenge = b64url(&sha256(verifier.as_bytes()));
        Pkce {
            verifier: Secret::new(verifier),
            challenge,
        }
    }
}

fn form(pairs: &[(&str, &str)]) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k, v);
    }
    s.finish()
}

/// POST a form to a token-type endpoint and parse the JSON answer.
async fn post_form(http: &reqwest::Client, u: &Url, body: String) -> Result<Value, McpError> {
    let resp = http
        .post(u.clone())
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(ACCEPT, "application/json")
        .body(body)
        .send()
        .await
        .map_err(net_error)?;
    let status = resp.status();
    let bytes = read_capped(resp, 256 * 1024).await?;
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if status.is_success() {
        if v.is_object() {
            Ok(v)
        } else {
            Err(McpError::Auth("the server's reply was not JSON".into()))
        }
    } else {
        Err(oauth_error(&v, status.as_u16()))
    }
}

/// An OAuth error reply as a message: the error code and a short description.
fn oauth_error(v: &Value, status: u16) -> McpError {
    let code = v.get("error").and_then(Value::as_str).unwrap_or("");
    let desc = v
        .get("error_description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut m = if code.is_empty() {
        format!("HTTP {status}")
    } else {
        clean_server_text(code, 60)
    };
    if !desc.is_empty() {
        m = format!("{m}: {}", clean_server_text(desc, 160));
    }
    McpError::Auth(m)
}

/// Dynamic client registration (RFC 7591) as a public client.
pub(crate) async fn register(
    http: &reqwest::Client,
    endpoint: &Url,
    redirect_uri: &str,
    scope: Option<&str>,
) -> Result<(String, Option<Secret>), McpError> {
    let mut body = json!({
        "client_name": "Little Guy",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    if let Some(s) = scope {
        body["scope"] = json!(s);
    }
    let resp = http
        .post(endpoint.clone())
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json")
        .body(body.to_string())
        .send()
        .await
        .map_err(net_error)?;
    let status = resp.status();
    let bytes = read_capped(resp, 64 * 1024).await?;
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(oauth_error(&v, status.as_u16()));
    }
    let id = v
        .get("client_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .ok_or_else(|| McpError::Auth("client registration returned no client id".into()))?;
    let secret = v
        .get("client_secret")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(Secret::new);
    Ok((id.to_string(), secret))
}

/// The authorization URL the browser opens.
pub(crate) fn authorize_url(
    plan: &AuthPlan,
    client_id: &str,
    redirect_uri: &str,
    pkce: &Pkce,
    state: &str,
) -> Url {
    let mut u = plan.authorization_endpoint.clone();
    {
        let mut q = u.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("code_challenge", &pkce.challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("state", state)
            .append_pair("resource", &plan.resource);
        if let Some(s) = &plan.scope {
            q.append_pair("scope", s);
        }
    }
    u
}

/// Exchange the code for tokens.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn exchange_code(
    http: &reqwest::Client,
    plan: &AuthPlan,
    server_url: &str,
    client_id: &str,
    client_secret: Option<Secret>,
    redirect_uri: &str,
    code: &Secret,
    pkce: &Pkce,
) -> Result<TokenSet, McpError> {
    let mut pairs = vec![
        ("grant_type", "authorization_code"),
        ("code", code.expose()),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id),
        ("code_verifier", pkce.verifier.expose()),
        ("resource", plan.resource.as_str()),
    ];
    if let Some(s) = &client_secret {
        pairs.push(("client_secret", s.expose()));
    }
    let body = Secret::new(form(&pairs));
    let v = post_form(http, &plan.token_endpoint, body.expose().to_string()).await?;
    let r = TokenResponse::parse(&v)?;
    let mut t = TokenSet {
        server_url: server_url.to_string(),
        resource: plan.resource.clone(),
        issuer: plan.issuer.clone(),
        token_endpoint: plan.token_endpoint.to_string(),
        revocation_endpoint: plan.revocation_endpoint.as_ref().map(Url::to_string),
        client_id: client_id.to_string(),
        client_secret,
        access_token: Secret::new(""),
        refresh_token: None,
        expires_at_ms: None,
        scope: plan.scope.clone(),
    };
    t.apply(r, now_ms());
    Ok(t)
}

/// Use the refresh token. On success `t` holds the new tokens.
pub(crate) async fn refresh(http: &reqwest::Client, t: &mut TokenSet) -> Result<(), McpError> {
    let Some(rt) = &t.refresh_token else {
        return Err(McpError::NeedsSignIn);
    };
    let u = Url::parse(&t.token_endpoint).map_err(|_| McpError::NeedsSignIn)?;
    let mut pairs = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", rt.expose()),
        ("client_id", t.client_id.as_str()),
        ("resource", t.resource.as_str()),
    ];
    if let Some(s) = &t.client_secret {
        pairs.push(("client_secret", s.expose()));
    }
    let body = Secret::new(form(&pairs));
    let v = post_form(http, &u, body.expose().to_string()).await?;
    let r = TokenResponse::parse(&v)?;
    t.apply(r, now_ms());
    Ok(())
}

/// Revoke (RFC 7009) the refresh token, or else the access token. Returns
/// whether the server has a revocation endpoint and accepted the call.
pub(crate) async fn revoke(http: &reqwest::Client, t: &TokenSet) -> bool {
    let Some(ep) = t
        .revocation_endpoint
        .as_deref()
        .and_then(|e| Url::parse(e).ok())
    else {
        return false;
    };
    let (tok, hint) = match &t.refresh_token {
        Some(r) => (r.expose(), "refresh_token"),
        None => (t.access_token.expose(), "access_token"),
    };
    let mut pairs = vec![
        ("token", tok),
        ("token_type_hint", hint),
        ("client_id", t.client_id.as_str()),
    ];
    if let Some(s) = &t.client_secret {
        pairs.push(("client_secret", s.expose()));
    }
    let body = Secret::new(form(&pairs));
    match http
        .post(ep)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body.expose().to_string())
        .send()
        .await
    {
        Ok(r) => r.status().is_success(),
        Err(_) => false,
    }
}

/// A loopback listener for the redirect, on 127.0.0.1 and a random port.
pub(crate) struct Loopback {
    listener: TcpListener,
    pub redirect_uri: String,
}

impl Loopback {
    pub(crate) async fn bind() -> Result<Loopback, McpError> {
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| {
            McpError::Auth(format!(
                "could not open the sign-in listener ({})",
                e.kind()
            ))
        })?;
        let port = listener
            .local_addr()
            .map_err(|e| McpError::Auth(format!("sign-in listener ({})", e.kind())))?
            .port();
        Ok(Loopback {
            listener,
            redirect_uri: format!("http://127.0.0.1:{port}/callback"),
        })
    }

    /// Wait for the one valid callback, then close. Requests to other paths
    /// get a 404 and are ignored; a callback with the wrong `state`, an
    /// `error`, or a wrong `iss` ends the sign-in with an error.
    pub(crate) async fn wait(
        self,
        state: &str,
        issuer: &str,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<Secret, McpError> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let accepted = tokio::select! {
                _ = cancel.cancelled() => return Err(McpError::Cancelled),
                _ = tokio::time::sleep_until(deadline) => return Err(McpError::SignInTimeout),
                a = self.listener.accept() => a,
            };
            let Ok((mut sock, peer)) = accepted else {
                continue;
            };
            if !peer.ip().is_loopback() {
                continue;
            }
            let head =
                match tokio::time::timeout(Duration::from_secs(5), read_head(&mut sock)).await {
                    Ok(Some(h)) => h,
                    _ => continue,
                };
            match check_callback(&head, state, issuer) {
                Callback::NotOurs => {
                    page(&mut sock, "404 Not Found", "Not found.").await;
                }
                Callback::Code(code) => {
                    page(
                        &mut sock,
                        "200 OK",
                        "Signed in. You can close this tab and go back to Little Guy.",
                    )
                    .await;
                    return Ok(code);
                }
                Callback::Fail(e) => {
                    page(
                        &mut sock,
                        "400 Bad Request",
                        "Sign-in did not finish. Go back to Little Guy and try again.",
                    )
                    .await;
                    return Err(e);
                }
            }
        }
    }
}

enum Callback {
    NotOurs,
    Code(Secret),
    Fail(McpError),
}

fn check_callback(head: &str, state: &str, issuer: &str) -> Callback {
    let line = head.lines().next().unwrap_or("");
    let mut parts = line.split(' ');
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Callback::NotOurs;
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if method != "GET" || path != "/callback" {
        return Callback::NotOurs;
    }
    let mut code = None;
    let mut got_state = None;
    let mut error = None;
    let mut iss = None;
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        match k.as_ref() {
            "code" => code = Some(Secret::new(v.into_owned())),
            "state" => got_state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "iss" => iss = Some(v.into_owned()),
            _ => {}
        }
    }
    if got_state.as_deref() != Some(state) {
        return Callback::Fail(McpError::StateMismatch);
    }
    if let Some(e) = error {
        return Callback::Fail(McpError::Auth(format!(
            "the sign-in page answered {}",
            clean_server_text(&e, 60)
        )));
    }
    // RFC 9207: when the server says who it is, it must be the one we asked.
    if let Some(i) = iss {
        if i.trim_end_matches('/') != issuer.trim_end_matches('/') {
            return Callback::Fail(McpError::Auth(
                "the sign-in answer came from a different authorization server".into(),
            ));
        }
    }
    match code {
        Some(c) if !c.expose().is_empty() => Callback::Code(c),
        _ => Callback::Fail(McpError::Auth("the sign-in answer had no code".into())),
    }
}

async fn read_head(sock: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = sock.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > 16 * 1024 {
            return None;
        }
    }
    String::from_utf8(buf).ok()
}

/// A fixed page: nothing from the request is echoed back.
async fn page(sock: &mut TcpStream, status: &str, text: &str) {
    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Little Guy</title></head>\
         <body style=\"font-family:sans-serif;margin:3em\"><p>{text}</p></body></html>"
    );
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = sock.write_all(resp.as_bytes()).await;
    let _ = sock.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_is_s256_of_a_43_char_verifier() {
        let p = Pkce::new();
        assert_eq!(p.verifier.expose().len(), 43);
        assert_eq!(p.challenge, b64url(&sha256(p.verifier.expose().as_bytes())));
        // RFC 7636 appendix B vector.
        assert_eq!(
            b64url(&sha256(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_ne!(Pkce::new().verifier.expose(), p.verifier.expose());
    }

    #[test]
    fn callback_checks() {
        let ok = check_callback("GET /callback?code=abc&state=s1 HTTP/1.1\r\n", "s1", "i");
        assert!(matches!(ok, Callback::Code(c) if c.expose() == "abc"));
        assert!(matches!(
            check_callback("GET /callback?code=abc&state=s2 HTTP/1.1\r\n", "s1", "i"),
            Callback::Fail(McpError::StateMismatch)
        ));
        assert!(matches!(
            check_callback("GET /callback?code=abc HTTP/1.1\r\n", "s1", "i"),
            Callback::Fail(McpError::StateMismatch)
        ));
        assert!(matches!(
            check_callback("GET /favicon.ico HTTP/1.1\r\n", "s1", "i"),
            Callback::NotOurs
        ));
        assert!(matches!(
            check_callback("POST /callback?code=a&state=s1 HTTP/1.1\r\n", "s1", "i"),
            Callback::NotOurs
        ));
        assert!(matches!(
            check_callback(
                "GET /callback?error=access_denied&state=s1 HTTP/1.1\r\n",
                "s1",
                "i"
            ),
            Callback::Fail(McpError::Auth(_))
        ));
        assert!(matches!(
            check_callback(
                "GET /callback?code=a&state=s1&iss=https%3A%2F%2Fevil HTTP/1.1\r\n",
                "s1",
                "https://good"
            ),
            Callback::Fail(McpError::Auth(_))
        ));
    }
}
