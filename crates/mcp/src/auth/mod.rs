//! Signing in to MCP servers (OAuth 2.1 as the MCP authorization spec
//! describes it) and the credentials a connection sends. See docs/mcp-auth.md.

mod discovery;
mod flow;
mod tokens;
pub mod vault;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use littleguy_core::config::{McpServer, McpTransport};
use littleguy_core::Secret;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use url::Url;

pub(crate) use tokens::TokenSet;
pub use tokens::{oauth_credential_base, AuthStatus};
use vault::SecretVault;

use crate::error::McpError;
use crate::util::{now_ms, random_b64url};

/// Renew the access token when it has less than this left.
const REFRESH_MARGIN_MS: i64 = 60_000;

/// What a connection sends as `Authorization`.
#[derive(Clone)]
pub(crate) enum Credentials {
    None,
    /// A token the user pasted in Settings (`credential_ref`).
    Static(Arc<Secret>),
    /// Tokens from a browser sign-in, renewed as needed.
    OAuth(Arc<OAuthSession>),
}

impl Credentials {
    /// The bearer token for the next request, renewed first if it is about
    /// to expire.
    pub(crate) async fn bearer(&self) -> Result<Option<Secret>, McpError> {
        match self {
            Credentials::None => Ok(None),
            Credentials::Static(s) => Ok(Some(Secret::new(s.expose()))),
            Credentials::OAuth(o) => o.bearer().await.map(Some),
        }
    }

    /// The current token without renewing (for a best-effort goodbye).
    pub(crate) fn bearer_no_refresh(&self) -> Result<Option<Secret>, McpError> {
        match self {
            Credentials::None => Ok(None),
            Credentials::Static(s) => Ok(Some(Secret::new(s.expose()))),
            Credentials::OAuth(o) => Ok(o.current()),
        }
    }

    /// After a 401: renew once if possible. True if a retry makes sense.
    pub(crate) async fn refresh_after_401(&self) -> bool {
        match self {
            Credentials::OAuth(o) => o.force_refresh().await,
            _ => false,
        }
    }
}

/// A signed-in server's live tokens.
pub(crate) struct OAuthSession {
    server_id: String,
    tokens: tokio::sync::Mutex<TokenSet>,
    vault: Arc<dyn SecretVault>,
    http: reqwest::Client,
    /// Renewal was refused: only a new sign-in helps.
    dead: AtomicBool,
}

impl OAuthSession {
    pub(crate) fn new(
        server_id: &str,
        tokens: TokenSet,
        vault: Arc<dyn SecretVault>,
    ) -> Result<Self, McpError> {
        Ok(Self {
            server_id: server_id.to_string(),
            tokens: tokio::sync::Mutex::new(tokens),
            vault,
            http: flow::auth_client()?,
            dead: AtomicBool::new(false),
        })
    }

    fn current(&self) -> Option<Secret> {
        self.tokens
            .try_lock()
            .ok()
            .map(|t| Secret::new(t.access_token.expose()))
    }

    async fn bearer(&self) -> Result<Secret, McpError> {
        if self.dead.load(Ordering::SeqCst) {
            return Err(McpError::NeedsSignIn);
        }
        let mut t = self.tokens.lock().await;
        let expiring = t
            .expires_at_ms
            .is_some_and(|e| e - now_ms() < REFRESH_MARGIN_MS);
        if expiring {
            if t.refresh_token.is_some() {
                self.renew(&mut t).await?;
            } else if t.expires_at_ms.is_some_and(|e| e <= now_ms()) {
                return Err(McpError::NeedsSignIn);
            }
        }
        Ok(Secret::new(t.access_token.expose()))
    }

    async fn force_refresh(&self) -> bool {
        if self.dead.load(Ordering::SeqCst) {
            return false;
        }
        let mut t = self.tokens.lock().await;
        if t.refresh_token.is_none() {
            self.dead.store(true, Ordering::SeqCst);
            return false;
        }
        self.renew(&mut t).await.is_ok()
    }

    async fn renew(&self, t: &mut TokenSet) -> Result<(), McpError> {
        match flow::refresh(&self.http, t).await {
            Ok(()) => {
                tracing::info!(server = %self.server_id, "MCP sign-in renewed");
                if let Err(e) = tokens::save(self.vault.as_ref(), &self.server_id, t) {
                    tracing::warn!(server = %self.server_id, "could not store renewed tokens: {e}");
                }
                Ok(())
            }
            Err(e @ McpError::Connect(_)) | Err(e @ McpError::Timeout) => Err(e),
            Err(e) => {
                tracing::info!(server = %self.server_id, "MCP sign-in renewal refused: {e}");
                self.dead.store(true, Ordering::SeqCst);
                Err(McpError::NeedsSignIn)
            }
        }
    }
}

/// The credentials a connection to `cfg` should send: sign-in tokens made
/// for this URL, else the pasted token under `credential_ref`, else none.
pub(crate) fn credentials_for(
    cfg: &McpServer,
    vault: &Arc<dyn SecretVault>,
) -> Result<Credentials, McpError> {
    if cfg.transport == McpTransport::StreamableHttp {
        if let Some(t) = tokens::load(vault.as_ref(), &cfg.id)? {
            if Some(&t.server_url) == cfg.url.as_ref() {
                return Ok(Credentials::OAuth(Arc::new(OAuthSession::new(
                    &cfg.id,
                    t,
                    vault.clone(),
                )?)));
            }
        }
    }
    if let Some(r) = &cfg.credential_ref {
        if let Some(s) = vault.load(r)? {
            return Ok(Credentials::Static(Arc::new(s)));
        }
    }
    Ok(Credentials::None)
}

/// Sign-in state for the settings card.
pub(crate) fn auth_status(
    cfg: &McpServer,
    vault: &dyn SecretVault,
) -> Result<AuthStatus, McpError> {
    let Some(url) = cfg.url.as_deref() else {
        return Ok(AuthStatus::NotSignedIn);
    };
    let t = tokens::load(vault, &cfg.id)?;
    Ok(tokens::status(t.as_ref(), url, now_ms()))
}

/// A browser sign-in in progress. Open [`SignIn::authorize_url`] in the
/// default browser, then await [`SignIn::wait`]. The user's password goes
/// only to the server's own page; Little Guy sees the resulting tokens.
pub struct SignIn {
    /// The server's sign-in page, with PKCE challenge, state and resource.
    pub authorize_url: String,
    /// Where the browser is sent back to (`http://127.0.0.1:<port>/callback`).
    pub redirect_uri: String,
    done: oneshot::Receiver<Result<(), McpError>>,
    cancel: CancellationToken,
}

impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn")
            .field("redirect_uri", &self.redirect_uri)
            .finish_non_exhaustive()
    }
}

impl SignIn {
    pub(crate) fn new(
        authorize_url: String,
        redirect_uri: String,
        done: oneshot::Receiver<Result<(), McpError>>,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            authorize_url,
            redirect_uri,
            done,
            cancel,
        }
    }

    /// Wait until the browser comes back (tokens stored), the sign-in fails,
    /// times out, or is cancelled.
    pub async fn wait(self) -> Result<(), McpError> {
        self.done.await.unwrap_or(Err(McpError::Cancelled))
    }

    /// Stop waiting; the listener closes.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// A token that cancels this sign-in (keep it to cancel after `wait`).
    pub fn canceller(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

/// The first half of a sign-in: discovery, the listener, registration and
/// the URL. [`Prepared::finish`] waits for the browser and gets the tokens.
pub(crate) struct Prepared {
    pub authorize_url: Url,
    pub redirect_uri: String,
    server_url: String,
    plan: discovery::AuthPlan,
    loopback: flow::Loopback,
    pkce: flow::Pkce,
    state: String,
    client_id: String,
    client_secret: Option<Secret>,
    http: reqwest::Client,
}

pub(crate) async fn prepare(cfg: &McpServer) -> Result<Prepared, McpError> {
    let server_url = match (&cfg.transport, &cfg.url) {
        (McpTransport::StreamableHttp, Some(u)) => u.clone(),
        _ => {
            return Err(McpError::Config(
                "sign-in is only for servers reached over HTTP".into(),
            ))
        }
    };
    let su = Url::parse(&server_url)
        .map_err(|_| McpError::Config("the server URL is not valid".into()))?;
    if !crate::transport::http::url_allowed(&su) {
        return Err(McpError::Config("the server URL must use https://".into()));
    }
    let http = flow::auth_client()?;
    let plan = discovery::discover(&http, &su).await?;
    let loopback = flow::Loopback::bind().await?;
    let (client_id, client_secret) = match &cfg.oauth_client_id {
        Some(id) => (id.clone(), None),
        None => match &plan.registration_endpoint {
            Some(ep) => flow::register(&http, ep, &loopback.redirect_uri, plan.scope.as_deref()).await?,
            None => {
                return Err(McpError::Auth(
                    "this server does not register apps automatically; enter a client id for it in Settings".into(),
                ))
            }
        },
    };
    let pkce = flow::Pkce::new();
    let state = random_b64url(24);
    let authorize_url =
        flow::authorize_url(&plan, &client_id, &loopback.redirect_uri, &pkce, &state);
    Ok(Prepared {
        authorize_url,
        redirect_uri: loopback.redirect_uri.clone(),
        server_url,
        plan,
        loopback,
        pkce,
        state,
        client_id,
        client_secret,
        http,
    })
}

impl Prepared {
    pub(crate) async fn finish(
        self,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<TokenSet, McpError> {
        let code = self
            .loopback
            .wait(&self.state, &self.plan.issuer, timeout, cancel)
            .await?;
        flow::exchange_code(
            &self.http,
            &self.plan,
            &self.server_url,
            &self.client_id,
            self.client_secret,
            &self.redirect_uri,
            &code,
            &self.pkce,
        )
        .await
    }
}

/// Store tokens from a finished sign-in.
pub(crate) fn store_tokens(
    vault: &dyn SecretVault,
    server_id: &str,
    t: &TokenSet,
) -> Result<(), McpError> {
    tokens::save(vault, server_id, t)
}

/// Revoke (where the server supports it) and delete a server's sign-in.
/// Returns whether anything was stored.
pub(crate) async fn sign_out(
    vault: &Arc<dyn SecretVault>,
    server_id: &str,
) -> Result<bool, McpError> {
    let t = tokens::load(vault.as_ref(), server_id)?;
    if let Some(t) = &t {
        if let Ok(http) = flow::auth_client() {
            let revoked = flow::revoke(&http, t).await;
            tracing::info!(server = %server_id, revoked, "MCP sign-out");
        }
    }
    let deleted = tokens::delete(vault.as_ref(), server_id)?;
    Ok(deleted || t.is_some())
}

/// Delete a server's stored sign-in without contacting it (server removed).
pub(crate) fn forget(vault: &dyn SecretVault, server_id: &str) -> Result<bool, McpError> {
    tokens::delete(vault, server_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault::MemoryVault;

    #[test]
    fn credentials_prefer_sign_in_for_the_same_url_only() {
        let v: Arc<dyn SecretVault> = Arc::new(MemoryVault::new());
        let mut cfg = McpServer {
            id: "jira".into(),
            url: Some("https://mcp.example.invalid/mcp".into()),
            credential_ref: Some("LittleGuy/mcp/jira".into()),
            ..Default::default()
        };
        assert!(matches!(
            credentials_for(&cfg, &v).unwrap(),
            Credentials::None
        ));
        v.store("LittleGuy/mcp/jira", &Secret::new("pasted"))
            .unwrap();
        assert!(matches!(
            credentials_for(&cfg, &v).unwrap(),
            Credentials::Static(_)
        ));
        tokens::save(
            v.as_ref(),
            "jira",
            &tokens::sample("https://mcp.example.invalid/mcp", "a"),
        )
        .unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            assert!(matches!(
                credentials_for(&cfg, &v).unwrap(),
                Credentials::OAuth(_)
            ));
            // The URL changed: the old tokens are not sent to the new address.
            cfg.url = Some("https://other.example.invalid/mcp".into());
            assert!(matches!(
                credentials_for(&cfg, &v).unwrap(),
                Credentials::Static(_)
            ));
        });
    }
}
