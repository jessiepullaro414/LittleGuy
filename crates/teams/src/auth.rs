//! Signing in to Microsoft: authorization code with PKCE, redirected to a
//! listener on this computer, as a public client (no secret). Tokens are kept
//! in Windows Credential Manager, split as the MCP sign-ins are, under the
//! name the app deletes when the Teams switch is turned off everywhere.

use base64::Engine as _;
use littleguy_core::Secret;
use littleguy_mcp::auth::vault::{delete_split, load_split, store_split, SecretVault};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// The tool server's id in Little Guy's config (its tokens are named after it).
pub const SERVER_ID: &str = "teams-chats";
/// Read your own chats, know who you are, and stay signed in.
pub const SCOPES: &str = "offline_access User.Read Chat.Read";
/// How long the browser sign-in may take.
const SIGN_IN_TIME: Duration = Duration::from_secs(300);

/// The app the user registered, and which directory to sign in to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub client_id: String,
    /// `organizations`, a directory's id or its domain.
    pub tenant: String,
}

/// An app (client) id as Microsoft writes them.
pub fn is_guid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
        && parts
            .iter()
            .all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// `organizations`, a directory id or a domain like `example.com`.
pub fn is_tenant(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && !s.starts_with(['.', '-'])
}

impl Config {
    /// From `LG_TEAMS_CLIENT_ID` and `LG_TEAMS_TENANT`, which Little Guy
    /// sets from Settings.
    pub fn from_env() -> Result<Config, String> {
        let client_id = std::env::var("LG_TEAMS_CLIENT_ID").unwrap_or_default();
        let tenant = std::env::var("LG_TEAMS_TENANT")
            .ok()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "organizations".into());
        let cfg = Config {
            client_id: client_id.trim().to_ascii_lowercase(),
            tenant: tenant.trim().to_ascii_lowercase(),
        };
        if !is_guid(&cfg.client_id) {
            return Err("Teams needs the app (client) id of your app registration, set in Little Guy's Settings.".into());
        }
        if !is_tenant(&cfg.tenant) {
            return Err("The Teams directory in Settings isn't a directory id or domain.".into());
        }
        Ok(cfg)
    }

    fn endpoint(&self, what: &str) -> String {
        format!(
            "https://login.microsoftonline.com/{}/oauth2/v2.0/{what}",
            self.tenant
        )
    }
}

/// What a sign-in or refresh gave.
pub struct Tokens {
    pub access: Secret,
    pub refresh: Option<Secret>,
    /// Unix seconds.
    pub expires: i64,
    /// Which app and directory they are for: never used with another.
    pub client_id: String,
    pub tenant: String,
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Tokens {
    /// Still good for at least another minute.
    pub fn fresh(&self) -> bool {
        self.expires > now() + 60
    }
}

fn base() -> String {
    littleguy_mcp::oauth_credential_base(SERVER_ID)
}

/// The stored tokens, if they are for this app and directory.
pub fn load(vault: &dyn SecretVault, cfg: &Config) -> Option<Tokens> {
    let s = load_split(vault, &base()).ok()??;
    let v: Value = serde_json::from_str(s.expose()).ok()?;
    let t = Tokens {
        access: Secret::new(v["access"].as_str()?),
        refresh: v["refresh"].as_str().map(Secret::new),
        expires: v["expires"].as_i64()?,
        client_id: v["client_id"].as_str()?.to_string(),
        tenant: v["tenant"].as_str()?.to_string(),
    };
    (t.client_id == cfg.client_id && t.tenant == cfg.tenant).then_some(t)
}

pub fn save(vault: &dyn SecretVault, t: &Tokens) -> Result<(), String> {
    let v = json!({
        "access": t.access.expose(),
        "refresh": t.refresh.as_ref().map(|r| r.expose()),
        "expires": t.expires,
        "client_id": t.client_id,
        "tenant": t.tenant,
    });
    store_split(vault, &base(), &Secret::new(v.to_string()))
        .map_err(|e| format!("I couldn't keep the sign-in: {e}"))
}

pub fn forget(vault: &dyn SecretVault) {
    let _ = delete_split(vault, &base());
}

fn random(n: usize) -> String {
    let mut buf = vec![0u8; n];
    getrandom::fill(&mut buf).expect("OS random number generator");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&buf)
}

fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("LittleGuy")
        .build()
        .map_err(|e| e.to_string())
}

/// Microsoft's error, short: its code and the first line of what it said.
fn ms_error(v: &Value, status: u16) -> String {
    let code = v["error"].as_str().unwrap_or("");
    let said = v["error_description"]
        .as_str()
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("");
    let said: String = said.chars().filter(|c| !c.is_control()).take(200).collect();
    match (code, said.is_empty()) {
        ("", _) => format!("Microsoft answered with error {status}."),
        (c, true) => format!("Microsoft said {c}."),
        (c, false) => format!("Microsoft said {c}: {said}"),
    }
}

async fn token(cfg: &Config, pairs: &[(&str, &str)]) -> Result<Tokens, String> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    let r = client()?
        .post(cfg.endpoint("token"))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|e| format!("I couldn't reach Microsoft: {}", e.without_url()))?;
    let status = r.status().as_u16();
    let bytes = r.bytes().await.map_err(|e| e.without_url().to_string())?;
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if status != 200 {
        return Err(ms_error(&v, status));
    }
    let access = v["access_token"]
        .as_str()
        .ok_or("Microsoft's answer had no token.")?;
    Ok(Tokens {
        access: Secret::new(access),
        refresh: v["refresh_token"].as_str().map(Secret::new),
        expires: now() + v["expires_in"].as_i64().unwrap_or(3600),
        client_id: cfg.client_id.clone(),
        tenant: cfg.tenant.clone(),
    })
}

/// New tokens from a refresh token. Microsoft may hand back a new refresh
/// token; if it doesn't, the old one is kept.
pub async fn refresh(cfg: &Config, old: &Secret) -> Result<Tokens, String> {
    let mut t = token(
        cfg,
        &[
            ("client_id", &cfg.client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", old.expose()),
            ("scope", SCOPES),
        ],
    )
    .await?;
    if t.refresh.is_none() {
        t.refresh = Some(Secret::new(old.expose()));
    }
    Ok(t)
}

/// The sign-in page's address, for a listener on `port`.
pub fn sign_in_url(cfg: &Config, port: u16, state: &str, challenge: &str) -> String {
    let mut u = url::Url::parse(&cfg.endpoint("authorize")).expect("a fixed address");
    u.query_pairs_mut()
        .append_pair("client_id", &cfg.client_id)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &format!("http://localhost:{port}"))
        .append_pair("response_mode", "query")
        .append_pair("scope", SCOPES)
        .append_pair("state", state)
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("prompt", "select_account");
    u.to_string()
}

/// What came back to the listener: the code, or Microsoft's reason.
pub fn read_callback(request_line: &str, state: &str) -> Option<Result<String, String>> {
    let path = request_line.split(' ').nth(1)?;
    let query = path.strip_prefix("/?")?;
    let mut code = None;
    let mut got_state = None;
    let mut error = None;
    let mut description = None;
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => got_state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            "error_description" => description = Some(v.into_owned()),
            _ => {}
        }
    }
    // Anything without our state is someone else's request: ignored.
    if got_state.as_deref() != Some(state) {
        return None;
    }
    Some(match (code, error) {
        (Some(c), None) => Ok(c),
        (_, e) => {
            let v = json!({"error": e.unwrap_or_default(), "error_description": description.unwrap_or_default()});
            Err(ms_error(&v, 400))
        }
    })
}

const PAGE: &str = "<!DOCTYPE html><meta charset=utf-8><title>Little Guy</title>\
    <body style=\"font-family:sans-serif;margin:3em\"><p>{}</p><p>You can close this tab.</p>";

/// Sign in in the browser: `open` is given the address to open. Waits up
/// to five minutes for the answer.
pub async fn sign_in(cfg: &Config, open: impl Fn(&str)) -> Result<Tokens, String> {
    let v4 = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("I couldn't listen for the sign-in: {e}"))?;
    let port = v4.local_addr().map_err(|e| e.to_string())?.port();
    // Browsers may send "localhost" to either address.
    let v6 = TcpListener::bind(("::1", port)).await.ok();
    let verifier = random(32);
    let state = random(16);
    open(&sign_in_url(cfg, port, &state, &challenge(&verifier)));
    let wait = async {
        loop {
            let accepted = match &v6 {
                Some(v6) => tokio::select! { a = v4.accept() => a, a = v6.accept() => a },
                None => v4.accept().await,
            };
            let Ok((mut sock, _)) = accepted else {
                continue;
            };
            let mut buf = vec![0u8; 8192];
            let n = match tokio::time::timeout(Duration::from_secs(10), sock.read(&mut buf)).await {
                Ok(Ok(n)) => n,
                _ => continue,
            };
            let req = String::from_utf8_lossy(&buf[..n]).into_owned();
            let line = req.lines().next().unwrap_or("");
            let answer = read_callback(line, &state);
            let words = match &answer {
                Some(Ok(_)) => "Little Guy is signed in to Teams.",
                Some(Err(_)) => "The sign-in didn't work. Little Guy will say why.",
                None => "Nothing to see here.",
            };
            let page = PAGE.replace("{}", words);
            let status = if answer.is_some() {
                "200 OK"
            } else {
                "404 Not Found"
            };
            let _ = sock
                .write_all(
                    format!(
                        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                        page.len()
                    )
                    .as_bytes(),
                )
                .await;
            if let Some(a) = answer {
                return a;
            }
        }
    };
    let code = tokio::time::timeout(SIGN_IN_TIME, wait)
        .await
        .map_err(|_| "The sign-in took too long, so I stopped waiting.".to_string())??;
    token(
        cfg,
        &[
            ("client_id", &cfg.client_id),
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &format!("http://localhost:{port}")),
            ("code_verifier", &verifier),
            ("scope", SCOPES),
        ],
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use littleguy_mcp::MemoryVault;

    fn cfg() -> Config {
        Config {
            client_id: "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0".into(),
            tenant: "organizations".into(),
        }
    }

    #[test]
    fn ids_and_directories() {
        assert!(is_guid("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"));
        assert!(!is_guid("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f"));
        assert!(!is_guid("zf1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"));
        assert!(is_tenant("organizations") && is_tenant("example.com"));
        assert!(!is_tenant("evil.com/x") && !is_tenant("") && !is_tenant(".x"));
    }

    #[test]
    fn the_sign_in_address() {
        let u = sign_in_url(&cfg(), 50123, "st", "ch");
        assert!(
            u.starts_with("https://login.microsoftonline.com/organizations/oauth2/v2.0/authorize?")
        );
        for part in [
            "client_id=0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
            "redirect_uri=http%3A%2F%2Flocalhost%3A50123",
            "scope=offline_access+User.Read+Chat.Read",
            "code_challenge_method=S256",
            "state=st",
        ] {
            assert!(u.contains(part), "{part} in {u}");
        }
        // RFC 7636's example.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn callbacks() {
        let ok = read_callback("GET /?code=abc&state=st HTTP/1.1", "st");
        assert_eq!(ok, Some(Ok("abc".into())));
        assert_eq!(
            read_callback("GET /?code=abc&state=other HTTP/1.1", "st"),
            None
        );
        assert_eq!(read_callback("GET /favicon.ico HTTP/1.1", "st"), None);
        let no = read_callback(
            "GET /?error=access_denied&error_description=AADSTS65001%3A+consent+needed&state=st HTTP/1.1",
            "st",
        );
        assert_eq!(
            no,
            Some(Err(
                "Microsoft said access_denied: AADSTS65001: consent needed".into()
            ))
        );
    }

    #[test]
    fn tokens_are_kept_for_their_app_only() {
        let v = MemoryVault::new();
        let t = Tokens {
            access: Secret::new("a".repeat(3000)),
            refresh: Some(Secret::new("r".repeat(1500))),
            expires: now() + 3600,
            client_id: cfg().client_id,
            tenant: cfg().tenant,
        };
        save(&v, &t).unwrap();
        assert!(v
            .names()
            .iter()
            .all(|n| n.starts_with("LittleGuy/mcp/teams-chats/oauth/")));
        let back = load(&v, &cfg()).unwrap();
        assert_eq!(back.access.expose().len(), 3000);
        assert!(back.fresh());
        let other = Config {
            tenant: "example.com".into(),
            ..cfg()
        };
        assert!(load(&v, &other).is_none());
        forget(&v);
        assert!(load(&v, &cfg()).is_none());
    }
}
