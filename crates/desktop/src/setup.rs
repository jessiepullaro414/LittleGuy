//! First-run setup: a short walkthrough in the chat, with buttons. On the
//! first start (no model and never set up) the chat opens with it; `/setup`
//! runs it again. Steps: who keeps you company, a model to chat with (model
//! servers running on this computer are found by asking them, nothing else
//! is looked at), the notes folder, then a few tips.

use littleguy_core::config::ModelProfile;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// The store setting that records setup was done or put off.
pub const SETTING: &str = "setup";

/// Local model servers and their usual ports.
pub const SERVERS: &[(&str, u16)] = &[
    ("Ollama", 11434),
    ("LM Studio", 1234),
    ("llama.cpp", 8080),
    ("Jan", 1337),
    ("KoboldCpp", 5001),
    ("vLLM", 8000),
    ("GPT4All", 4891),
];

/// Most models listed for one server.
const MAX_MODELS: usize = 6;
/// Most bytes read from one answer.
const MAX_ANSWER: u64 = 512 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Start,
    /// Pick a character, or switch to this one.
    Character(Option<String>),
    /// Look for models, or use this one: (port, model id).
    Model(Option<(u16, String)>),
    /// Open Settings (to add an online model).
    Settings,
    /// Offer the notes folder.
    Extras,
    /// Turn notes on, then finish.
    Notes,
    Done,
    Later,
}

pub fn parse(rest: &str) -> Result<Step, String> {
    let (word, more) = match rest.trim().split_once(char::is_whitespace) {
        Some((w, m)) => (w, m.trim()),
        None => (rest.trim(), ""),
    };
    let one = |s: Step| match more.is_empty() {
        true => Ok(s),
        false => Err(format!("`/setup {word}` takes nothing after it.")),
    };
    match word.to_ascii_lowercase().as_str() {
        "" | "start" => one(Step::Start),
        "character" | "characters" => Ok(Step::Character(
            (!more.is_empty()).then(|| more.to_ascii_lowercase()),
        )),
        "model" | "models" if more.is_empty() => Ok(Step::Model(None)),
        "model" | "models" => {
            let (port, model) = more
                .split_once(char::is_whitespace)
                .ok_or("Use `/setup model <port> <model>`, or just `/setup model`.")?;
            let port: u16 = port
                .parse()
                .map_err(|_| format!("{port} isn't a port number."))?;
            if server_name(port).is_none() {
                return Err(format!(
                    "I only look for model servers on the usual ports, and {port} isn't one."
                ));
            }
            Ok(Step::Model(Some((port, model.trim().to_string()))))
        }
        "settings" => one(Step::Settings),
        "extras" => one(Step::Extras),
        "notes" => one(Step::Notes),
        "done" | "finish" => one(Step::Done),
        "later" | "skip" => one(Step::Later),
        _ => Err(
            "`/setup` runs the walkthrough again (or try `/setup model` to look for models)."
                .into(),
        ),
    }
}

pub fn server_name(port: u16) -> Option<&'static str> {
    SERVERS.iter().find(|(_, p)| *p == port).map(|(n, _)| *n)
}

/// A model server found on this computer.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub server: &'static str,
    pub port: u16,
    pub models: Vec<String>,
}

/// Ask each usual port on this computer for its models, all at once. Ports
/// nobody listens on answer straight away; a server gets about a second.
pub fn probe() -> Vec<Found> {
    std::thread::scope(|s| {
        let asks: Vec<_> = SERVERS
            .iter()
            .map(|&(server, port)| s.spawn(move || models_at(port).map(|m| (server, port, m))))
            .collect();
        asks.into_iter()
            .filter_map(|h| h.join().ok().flatten())
            .filter(|(_, _, m)| !m.is_empty())
            .map(|(server, port, models)| Found {
                server,
                port,
                models,
            })
            .collect()
    })
}

/// One plain HTTP/1.0 exchange with this computer (so the answer is never
/// chunked and ends when the server closes): the body of a 200, else `None`.
fn local_http(port: u16, request: &str) -> Option<String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(1200))).ok()?;
    s.set_write_timeout(Some(Duration::from_millis(500))).ok()?;
    s.write_all(request.as_bytes()).ok()?;
    let mut raw = Vec::new();
    s.take(MAX_ANSWER).read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.lines().next()?;
    status
        .split_whitespace()
        .nth(1)
        .filter(|c| *c == "200")
        .map(|_| body.to_string())
}

fn models_at(port: u16) -> Option<Vec<String>> {
    let body = local_http(
        port,
        "GET /v1/models HTTP/1.0\r\nHost: 127.0.0.1\r\nAccept: application/json\r\n\r\n",
    )?;
    parse_models(&body)
}

/// Chat models from an OpenAI-style `/v1/models` answer (embedding models
/// left out), at most a few.
pub fn parse_models(body: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(body).ok()?;
    let list = v["data"].as_array()?;
    Some(
        list.iter()
            .filter_map(|m| m["id"].as_str())
            .map(str::trim)
            .filter(|id| !id.is_empty() && id.len() <= 200 && !id.contains(char::is_whitespace))
            .filter(|id| !id.to_ascii_lowercase().contains("embed"))
            .take(MAX_MODELS)
            .map(str::to_string)
            .collect(),
    )
}

/// Whether Ollama says this model can use tools (`/api/show`); `None` when it
/// doesn't say.
fn ollama_tools(port: u16, model: &str) -> Option<bool> {
    let body = serde_json::json!({ "model": model }).to_string();
    let answer = local_http(
        port,
        &format!(
            "POST /api/show HTTP/1.0\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )?;
    let v: Value = serde_json::from_str(&answer).ok()?;
    let caps = v["capabilities"].as_array()?;
    Some(caps.iter().any(|c| c.as_str() == Some("tools")))
}

/// Whether `model` is still offered on `port`, and if it can use tools.
pub fn check(port: u16, model: &str) -> Result<bool, String> {
    let server = server_name(port).unwrap_or("the model server");
    let models = models_at(port).ok_or(format!(
        "{server} isn't answering on this computer any more. Start it, then try `/setup model` again."
    ))?;
    if !models.iter().any(|m| m == model) {
        return Err(format!(
            "{server} doesn't offer {model}. Try `/setup model` to see what it has."
        ));
    }
    Ok(port == 11434 && ollama_tools(port, model) == Some(true))
}

/// A profile for a model on this computer, with an id none of `taken` has.
pub fn profile(port: u16, model: &str, tools: bool, taken: &[&str]) -> ModelProfile {
    let mut id = "local".to_string();
    let mut n = 2;
    while taken.contains(&id.as_str()) {
        id = format!("local-{n}");
        n += 1;
    }
    ModelProfile {
        id,
        base_url: format!("http://127.0.0.1:{port}/v1"),
        model: model.to_string(),
        credential_ref: None,
        // Ollama's own default window; others usually have at least this.
        context_tokens: if port == 11434 { 4096 } else { 8192 },
        max_output_tokens: 1024,
        temperature: 0.2,
        timeout_secs: 120,
        supports_tools: tools,
        supports_streaming: true,
        allow_http: false,
        supports_images: false,
    }
}

/// A button's label: the model and where it runs, short enough for a row.
pub fn label(model: &str, server: &str) -> String {
    let short: String = model.chars().take(32).collect();
    let short = if short.len() < model.len() {
        format!("{short}...")
    } else {
        short
    };
    format!("{short} ({server})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn steps() {
        assert_eq!(parse(""), Ok(Step::Start));
        assert_eq!(parse(" character "), Ok(Step::Character(None)));
        assert_eq!(
            parse("character Rob"),
            Ok(Step::Character(Some("rob".into())))
        );
        assert_eq!(parse("model"), Ok(Step::Model(None)));
        assert_eq!(
            parse("model 11434 llama3.2:3b"),
            Ok(Step::Model(Some((11434, "llama3.2:3b".into()))))
        );
        assert!(parse("model 9999 x").unwrap_err().contains("usual ports"));
        assert!(parse("model abc x").is_err());
        assert!(parse("model 11434").is_err());
        assert_eq!(parse("LATER"), Ok(Step::Later));
        assert!(parse("done now").is_err());
        assert!(parse("dance").is_err());
    }

    #[test]
    fn models_from_a_list() {
        let body = r#"{"object":"list","data":[{"id":"llama3.2:3b"},{"id":"nomic-embed-text"},
            {"id":"qwen3:8b"},{"id":"bad id"},{"id":""}]}"#;
        assert_eq!(parse_models(body).unwrap(), ["llama3.2:3b", "qwen3:8b"]);
        assert_eq!(parse_models("not json"), None);
        assert_eq!(parse_models("{}"), None);
    }

    #[test]
    fn profiles_get_free_ids() {
        let p = profile(11434, "qwen3:8b", true, &["local", "local-2"]);
        assert_eq!(p.id, "local-3");
        assert_eq!(p.base_url, "http://127.0.0.1:11434/v1");
        assert_eq!((p.context_tokens, p.supports_tools), (4096, true));
        assert_eq!(profile(1234, "m", false, &[]).context_tokens, 8192);
        assert_eq!(label("llama3.2:3b", "Ollama"), "llama3.2:3b (Ollama)");
        assert!(label(&"m".repeat(50), "Jan").contains("..."));
    }

    #[test]
    fn talks_plain_http_to_this_computer() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).unwrap();
            assert!(String::from_utf8_lossy(&buf[..n]).starts_with("GET /v1/models HTTP/1.0"));
            s.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"data\":[{\"id\":\"m1\"}]}")
                .unwrap();
        });
        assert_eq!(models_at(port), Some(vec!["m1".to_string()]));
        t.join().unwrap();
        // Nobody there: no answer, quickly.
        let free = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(models_at(free), None);
    }
}
