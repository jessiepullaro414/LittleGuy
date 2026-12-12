//! Reading chats from Microsoft Graph, signing in first when needed.

use crate::auth::{self, Config, Tokens};
use crate::{html, Chat, Msg, Teams};
use littleguy_core::Secret;
use littleguy_mcp::SecretVault;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const GRAPH: &str = "https://graph.microsoft.com/v1.0";
/// Most of one answer read.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

enum Signing {
    Idle,
    Waiting(Instant),
    Failed(String),
    Done,
}

pub struct Graph {
    cfg: Result<Config, String>,
    vault: Arc<dyn SecretVault>,
    rt: tokio::runtime::Runtime,
    http: reqwest::Client,
    tokens: Option<Tokens>,
    signing: Arc<Mutex<Signing>>,
    me: Option<String>,
    /// Graph refused `$expand=members` with the preview: ask for less.
    plain_chats: bool,
    /// How to open the sign-in page (the browser, or nothing in tests).
    open: Arc<dyn Fn(&str) + Send + Sync>,
}

const WAITING: &str = "I opened a browser window to sign in to Microsoft for Teams. Finish \
    signing in there, then ask again.";

impl Graph {
    pub fn new(
        cfg: Result<Config, String>,
        vault: Arc<dyn SecretVault>,
        open: Arc<dyn Fn(&str) + Send + Sync>,
    ) -> Result<Graph, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(40))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("LittleGuy")
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Graph {
            cfg,
            vault,
            rt,
            http,
            tokens: None,
            signing: Arc::new(Mutex::new(Signing::Idle)),
            me: None,
            plain_chats: false,
            open,
        })
    }

    /// Start the browser sign-in on its own thread, unless one is running.
    fn start_sign_in(&self, cfg: &Config) -> String {
        let mut s = self.signing.lock().unwrap();
        if let Signing::Waiting(since) = *s {
            if since.elapsed() < Duration::from_secs(330) {
                return WAITING.into();
            }
        }
        *s = Signing::Waiting(Instant::now());
        drop(s);
        let (cfg, vault, state, open) = (
            cfg.clone(),
            self.vault.clone(),
            self.signing.clone(),
            self.open.clone(),
        );
        std::thread::spawn(move || {
            let done = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())
                .and_then(|rt| rt.block_on(auth::sign_in(&cfg, |u| open(u))))
                .and_then(|t| auth::save(vault.as_ref(), &t));
            *state.lock().unwrap() = match done {
                Ok(()) => Signing::Done,
                Err(e) => Signing::Failed(e),
            };
        });
        format!("Teams (experimental) isn't signed in yet. {WAITING}")
    }

    /// A token to call Graph with, refreshing or signing in when needed.
    fn bearer(&mut self) -> Result<Secret, String> {
        let cfg = self.cfg.clone()?;
        {
            let mut s = self.signing.lock().unwrap();
            match &*s {
                Signing::Waiting(since) if since.elapsed() < Duration::from_secs(330) => {
                    return Err(WAITING.into())
                }
                Signing::Failed(e) => {
                    let e = format!("{e} Ask again to try signing in once more.");
                    *s = Signing::Idle;
                    return Err(e);
                }
                Signing::Done => {
                    *s = Signing::Idle;
                    self.tokens = None;
                }
                _ => {}
            }
        }
        if self.tokens.is_none() {
            self.tokens = auth::load(self.vault.as_ref(), &cfg);
        }
        let Some(t) = &self.tokens else {
            return Err(self.start_sign_in(&cfg));
        };
        if t.fresh() {
            return Ok(Secret::new(t.access.expose()));
        }
        let Some(old) = t.refresh.as_ref().map(|r| Secret::new(r.expose())) else {
            self.tokens = None;
            auth::forget(self.vault.as_ref());
            return Err(self.start_sign_in(&cfg));
        };
        match self.rt.block_on(auth::refresh(&cfg, &old)) {
            Ok(new) => {
                auth::save(self.vault.as_ref(), &new)?;
                let access = Secret::new(new.access.expose());
                self.tokens = Some(new);
                Ok(access)
            }
            // Signed out, the password changed, or it expired: sign in again.
            Err(e) if e.contains("invalid_grant") || e.contains("interaction_required") => {
                self.tokens = None;
                auth::forget(self.vault.as_ref());
                Err(self.start_sign_in(&cfg))
            }
            Err(e) => Err(e),
        }
    }

    fn get(&mut self, url: &url::Url) -> Result<Value, String> {
        for attempt in 0..3 {
            let token = self.bearer()?;
            let ask = self
                .http
                .get(url.clone())
                .bearer_auth(token.expose())
                .header("Accept", "application/json");
            let answer = self.rt.block_on(async {
                let r = ask
                    .send()
                    .await
                    .map_err(|e| format!("I couldn't reach Microsoft: {}", e.without_url()))?;
                let status = r.status().as_u16();
                let wait = r
                    .headers()
                    .get("Retry-After")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok());
                let bytes = r.bytes().await.map_err(|e| e.without_url().to_string())?;
                if bytes.len() > MAX_ANSWER {
                    return Err("Microsoft's answer was too big.".to_string());
                }
                Ok((status, wait, bytes))
            })?;
            let (status, wait, bytes) = answer;
            let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            match status {
                200 => return Ok(v),
                401 if attempt == 0 => {
                    // Maybe just expired: refresh and try once more.
                    if let Some(t) = &mut self.tokens {
                        t.expires = 0;
                    }
                }
                429 | 503 | 504 if attempt < 2 => {
                    std::thread::sleep(Duration::from_secs(wait.unwrap_or(2).min(10)));
                }
                403 => {
                    return Err(format!(
                    "Microsoft won't let this app read that: {} Your workplace may not allow it.",
                    graph_error(&v)
                ))
                }
                _ => {
                    return Err(format!(
                        "Microsoft answered with error {status}: {}",
                        graph_error(&v)
                    ))
                }
            }
        }
        Err("Microsoft kept saying no; try again in a minute.".into())
    }

    fn me(&mut self) -> Result<String, String> {
        if let Some(me) = &self.me {
            return Ok(me.clone());
        }
        let v = self.get(&url(&["me"], &[("$select", "id")]))?;
        let id = v["id"].as_str().unwrap_or_default().to_string();
        self.me = Some(id.clone());
        Ok(id)
    }
}

fn graph_error(v: &Value) -> String {
    let m = v["error"]["message"].as_str().unwrap_or("no reason given");
    m.chars().filter(|c| !c.is_control()).take(200).collect()
}

/// A Graph address from path segments (each escaped) and query pairs.
fn url(path: &[&str], query: &[(&str, &str)]) -> url::Url {
    let mut u = url::Url::parse(GRAPH).expect("a fixed address");
    u.path_segments_mut().expect("a base").extend(path);
    if !query.is_empty() {
        u.query_pairs_mut().extend_pairs(query);
    }
    u
}

fn seconds(v: &Value) -> Option<i64> {
    v.as_str()?
        .parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_second())
}

/// Who sent a message: "You", a person, or an app.
fn sender(from: &Value, me: &str) -> String {
    let user = &from["user"];
    if !me.is_empty() && user["id"].as_str() == Some(me) {
        return "You".into();
    }
    for who in [user, &from["application"], &from["device"]] {
        if let Some(n) = who["displayName"].as_str().filter(|n| !n.is_empty()) {
            return n.to_string();
        }
    }
    "Someone".into()
}

fn body_text(body: &Value) -> String {
    let content = body["content"].as_str().unwrap_or("");
    match body["contentType"].as_str() {
        Some("html") => html::text(content),
        _ => content.trim().to_string(),
    }
}

/// A chat from Graph's `chat` resource.
pub fn chat_of(c: &Value, me: &str) -> Chat {
    let kind = match c["chatType"].as_str() {
        Some("oneOnOne") => "1:1",
        Some("group") => "group",
        Some("meeting") => "meeting",
        _ => "chat",
    };
    let others: Vec<String> = c["members"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| me.is_empty() || m["userId"].as_str() != Some(me))
        .filter_map(|m| m["displayName"].as_str().map(str::to_string))
        .filter(|n| !n.is_empty())
        .collect();
    let preview = &c["lastMessagePreview"];
    let last_at = seconds(&preview["createdDateTime"]);
    let last_from = sender(&preview["from"], me);
    let title = match c["topic"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t.to_string(),
        None => match others.len() {
            0 if last_from != "You" && last_from != "Someone" => last_from.clone(),
            0 => format!("({kind} chat)"),
            1..=3 => others.join(", "),
            n => format!("{} and {} more", others[..3].join(", "), n - 3),
        },
    };
    let read = seconds(&c["viewpoint"]["lastMessageReadDateTime"]);
    let deleted = preview["isDeleted"].as_bool().unwrap_or(false);
    Chat {
        id: c["id"].as_str().unwrap_or_default().to_string(),
        title,
        kind,
        last_at,
        unread: last_from != "You" && matches!((last_at, read), (Some(a), Some(r)) if a > r),
        last_text: if deleted {
            "(deleted)".into()
        } else {
            body_text(&preview["body"])
        },
        last_from,
    }
}

/// A message from Graph's `chatMessage` resource; `None` for Teams' own
/// notices (someone joined, the topic changed) and deleted messages.
pub fn msg_of(m: &Value, me: &str) -> Option<Msg> {
    if m["messageType"].as_str() != Some("message") || !m["deletedDateTime"].is_null() {
        return None;
    }
    let attachments = m["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let kind = a["contentType"].as_str().unwrap_or("");
            match kind {
                "messageReference" => None,
                k if k.starts_with("application/vnd.microsoft.card") => Some("a card".into()),
                _ => a["name"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .map(str::to_string)
                    .or_else(|| Some("a file".into())),
            }
        })
        .collect();
    Some(Msg {
        at: seconds(&m["createdDateTime"])?,
        from: sender(&m["from"], me),
        text: body_text(&m["body"]),
        attachments,
        important: matches!(m["importance"].as_str(), Some("high" | "urgent")),
        edited: !m["lastEditedDateTime"].is_null(),
    })
}

impl Teams for Graph {
    fn chats(&mut self, max: usize) -> Result<Vec<Chat>, String> {
        let me = self.me()?;
        let top = max.min(50).to_string();
        let order = ("$orderby", "lastMessagePreview/createdDateTime desc");
        let mut v = None;
        if !self.plain_chats {
            let full = url(
                &["me", "chats"],
                &[
                    ("$expand", "members,lastMessagePreview"),
                    order,
                    ("$top", &top),
                ],
            );
            match self.get(&full) {
                Ok(x) => v = Some(x),
                Err(e) if e.contains("error 400") => self.plain_chats = true,
                Err(e) => return Err(e),
            }
        }
        let v = match v {
            Some(v) => v,
            None => self.get(&url(
                &["me", "chats"],
                &[("$expand", "lastMessagePreview"), order, ("$top", &top)],
            ))?,
        };
        Ok(v["value"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| chat_of(c, &me))
            .take(max)
            .collect())
    }

    fn messages(&mut self, chat: &str, max: usize) -> Result<Vec<Msg>, String> {
        let me = self.me()?;
        let top = max.min(50).to_string();
        let v = self.get(&url(
            &["chats", chat, "messages"],
            &[("$top", &top), ("$orderby", "createdDateTime desc")],
        ))?;
        Ok(v["value"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| msg_of(m, &me))
            .collect())
    }

    fn now(&self) -> i64 {
        jiff::Timestamp::now().as_second()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chats_from_graph() {
        let c = json!({
            "id": "19:x@unq.gbl.spaces", "topic": null, "chatType": "oneOnOne",
            "viewpoint": {"lastMessageReadDateTime": "2026-12-12T09:00:00Z"},
            "members": [
                {"displayName": "Me Myself", "userId": "me-id"},
                {"displayName": "Sam Lee", "userId": "sam-id"}
            ],
            "lastMessagePreview": {
                "createdDateTime": "2026-12-12T09:14:00.123Z", "isDeleted": false,
                "from": {"user": {"id": "sam-id", "displayName": "Sam Lee"}},
                "body": {"contentType": "html", "content": "<p>are we still on?</p>"}
            }
        });
        let chat = chat_of(&c, "me-id");
        assert_eq!(
            (
                chat.title.as_str(),
                chat.kind,
                chat.unread,
                chat.last_text.as_str()
            ),
            ("Sam Lee", "1:1", true, "are we still on?")
        );
        assert_eq!(chat.last_at, Some(1_797_066_840));
        let mine = json!({"chatType": "group", "topic": "  ",
            "members": [{"displayName": "A", "userId": "1"}, {"displayName": "B", "userId": "2"},
                        {"displayName": "C", "userId": "3"}, {"displayName": "D", "userId": "4"},
                        {"displayName": "E", "userId": "5"}],
            "lastMessagePreview": {"createdDateTime": "2026-12-12T09:14:00Z",
                "from": {"user": {"id": "me-id"}}, "body": {"content": "ok"}}});
        let group = chat_of(&mine, "me-id");
        assert_eq!(group.title, "A, B, C and 2 more");
        assert_eq!((group.last_from.as_str(), group.unread), ("You", false));
    }

    #[test]
    fn messages_from_graph() {
        let m = json!({
            "messageType": "message", "deletedDateTime": null, "lastEditedDateTime": "2026-12-12T09:20:00Z",
            "createdDateTime": "2026-12-12T09:14:00Z", "importance": "urgent",
            "from": {"user": {"id": "sam-id", "displayName": "Sam Lee"}},
            "body": {"contentType": "html", "content": "See <at id=\"0\">Me</at><attachment id=\"a1\"></attachment>"},
            "attachments": [
                {"contentType": "reference", "name": "q4.xlsx"},
                {"contentType": "messageReference", "name": null},
                {"contentType": "application/vnd.microsoft.card.adaptive"}
            ]
        });
        let msg = msg_of(&m, "me-id").unwrap();
        assert_eq!(msg.text, "See @Me");
        assert_eq!(msg.attachments, ["q4.xlsx", "a card"]);
        assert!(msg.important && msg.edited);
        let event =
            json!({"messageType": "systemEventMessage", "createdDateTime": "2026-12-12T09:14:00Z"});
        assert!(msg_of(&event, "me-id").is_none());
        let gone = json!({"messageType": "message", "deletedDateTime": "2026-12-12T09:15:00Z",
            "createdDateTime": "2026-12-12T09:14:00Z"});
        assert!(msg_of(&gone, "me-id").is_none());
    }

    #[test]
    fn addresses_escape_ids() {
        let u = url(
            &["chats", "19:abc@thread.v2", "messages"],
            &[("$top", "20")],
        );
        assert_eq!(
            u.as_str(),
            "https://graph.microsoft.com/v1.0/chats/19:abc@thread.v2/messages?%24top=20"
        );
        let odd = url(&["chats", "a/b?c", "messages"], &[]);
        assert!(odd.as_str().contains("a%2Fb%3Fc"));
    }

    #[test]
    fn not_set_up_and_not_signed_in() {
        let vault: Arc<dyn SecretVault> = Arc::new(littleguy_mcp::MemoryVault::new());
        let mut g = Graph::new(
            Err("set it up".into()),
            vault.clone(),
            Arc::new(|_: &str| {}),
        )
        .unwrap();
        assert_eq!(g.chats(5).unwrap_err(), "set it up");
        let cfg = Config {
            client_id: "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0".into(),
            tenant: "organizations".into(),
        };
        let opened = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = opened.clone();
        let mut g = Graph::new(
            Ok(cfg),
            vault,
            Arc::new(move |u: &str| seen.lock().unwrap().push(u.to_string())),
        )
        .unwrap();
        let first = g.chats(5).unwrap_err();
        assert!(first.contains("isn't signed in yet"), "{first}");
        // A second ask while waiting doesn't open another window.
        let second = g.chats(5).unwrap_err();
        assert!(second.starts_with("I opened a browser window"), "{second}");
        for _ in 0..50 {
            if !opened.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let opened = opened.lock().unwrap();
        assert_eq!(opened.len(), 1);
        assert!(opened[0].starts_with("https://login.microsoftonline.com/organizations/"));
    }
}
