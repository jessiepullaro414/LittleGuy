//! Application configuration (`config.toml`).
//!
//! Secrets never live here: model and MCP credentials are *references* to
//! Windows Credential Manager entries (`credential_ref`). Unknown keys are
//! rejected, so a pasted `api_key = "..."` fails loudly instead of being
//! silently stored in plain text.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

/// Largest config file we will read. A config is a few KiB; anything bigger is a mistake.
pub const MAX_CONFIG_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    #[serde(default)]
    pub app: AppSection,
    #[serde(default)]
    pub models: Vec<ModelProfile>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AppSection {
    /// Id of the character pack to show.
    pub character: String,
    pub always_on_top: bool,
    pub quiet_mode: bool,
    pub reduced_motion: bool,
    /// Hide the companion while a full-screen app or presentation is running.
    pub hide_in_fullscreen: bool,
    /// Off by default: the plan asks for explicit consent before starting with Windows.
    pub launch_at_login: bool,
    /// Integer pixel scale; 0 = choose from monitor DPI.
    pub scale: u32,
    /// Id of the model profile the chat uses; unset = the first profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_model: Option<String>,
}

impl Default for AppSection {
    fn default() -> Self {
        Self {
            character: "walrus".into(),
            always_on_top: true,
            quiet_mode: false,
            reduced_motion: false,
            hide_in_fullscreen: true,
            launch_at_login: false,
            scale: 0,
            chat_model: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelProfile {
    pub id: String,
    pub base_url: String,
    pub model: String,
    /// Name of a Windows Credential Manager generic credential, e.g. `LittleGuy/work`.
    pub credential_ref: Option<String>,
    pub context_tokens: u32,
    pub max_output_tokens: u32,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u32,
    #[serde(default)]
    pub supports_tools: bool,
    #[serde(default = "yes")]
    pub supports_streaming: bool,
    /// Allow plain `http://` to a private-network IP address (a model server on
    /// the home or office LAN, such as llama.cpp's server). Off by default;
    /// never allows plain HTTP to a public address.
    #[serde(default)]
    pub allow_http: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServer {
    pub id: String,
    pub transport: McpTransport,
    /// For `streamable_http`.
    pub url: Option<String>,
    /// For `stdio`: the executable and its arguments, never a shell string.
    pub command: Option<Vec<String>>,
    /// Untrusted servers are off until the user turns them on.
    #[serde(default)]
    pub enabled: bool,
    pub credential_ref: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    Stdio,
    StreamableHttp,
}

fn default_temperature() -> f32 {
    0.2
}
fn default_timeout() -> u32 {
    120
}
fn yes() -> bool {
    true
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not read config file: {0}")]
    Io(#[from] std::io::Error),
    #[error("config file is larger than {MAX_CONFIG_BYTES} bytes")]
    TooLarge,
    #[error("config file is not valid TOML for Little Guy: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("invalid config: {0}")]
    Invalid(String),
}

impl AppConfig {
    /// Read and validate a config file. A missing file gives the defaults.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::metadata(path) {
            Ok(m) if m.len() > MAX_CONFIG_BYTES => return Err(ConfigError::TooLarge),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        }
        let text = std::fs::read_to_string(path)?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let cfg: AppConfig = toml::from_str(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// The profile the chat uses: `app.chat_model`, or else the first one.
    pub fn chat_profile(&self) -> Option<&ModelProfile> {
        match &self.app.chat_model {
            Some(id) => self.models.iter().find(|m| &m.id == id),
            None => self.models.first(),
        }
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: String| Err(ConfigError::Invalid(m));
        if !is_id(&self.app.character) {
            return bad(format!(
                "app.character {:?} is not a valid pack id",
                self.app.character
            ));
        }
        if self.app.scale > 16 {
            return bad("app.scale must be 0 (auto) to 16".into());
        }
        let mut ids = BTreeSet::new();
        for m in &self.models {
            if !is_id(&m.id) || !ids.insert(m.id.as_str()) {
                return bad(format!("model id {:?} is invalid or repeated", m.id));
            }
            check_url(
                &m.base_url,
                &format!("models.{}.base_url", m.id),
                m.allow_http,
            )?;
            if m.model.trim().is_empty() {
                return bad(format!("models.{}.model is empty", m.id));
            }
            if let Some(r) = &m.credential_ref {
                check_credential_ref(r, &m.id)?;
            }
            if m.max_output_tokens == 0 || m.max_output_tokens >= m.context_tokens {
                return bad(format!(
                    "models.{}: max_output_tokens must be above 0 and below context_tokens",
                    m.id
                ));
            }
            if !(0.0..=2.0).contains(&m.temperature) {
                return bad(format!("models.{}.temperature must be 0 to 2", m.id));
            }
            if m.timeout_secs == 0 || m.timeout_secs > 3600 {
                return bad(format!("models.{}.timeout_secs must be 1 to 3600", m.id));
            }
        }
        if let Some(id) = &self.app.chat_model {
            if !self.models.iter().any(|m| &m.id == id) {
                return bad(format!(
                    "app.chat_model {id:?} is not one of the model profiles"
                ));
            }
        }
        let mut ids = BTreeSet::new();
        for s in &self.mcp_servers {
            if !is_id(&s.id) || !ids.insert(s.id.as_str()) {
                return bad(format!("mcp server id {:?} is invalid or repeated", s.id));
            }
            match s.transport {
                McpTransport::StreamableHttp => {
                    let Some(u) = &s.url else {
                        return bad(format!("mcp_servers.{}: streamable_http needs url", s.id));
                    };
                    check_url(u, &format!("mcp_servers.{}.url", s.id), false)?;
                    if s.command.is_some() {
                        return bad(format!("mcp_servers.{}: command is only for stdio", s.id));
                    }
                }
                McpTransport::Stdio => match &s.command {
                    Some(c) if !c.is_empty() && !c[0].trim().is_empty() => {}
                    _ => return bad(format!("mcp_servers.{}: stdio needs command", s.id)),
                },
            }
            if let Some(r) = &s.credential_ref {
                check_credential_ref(r, &s.id)?;
            }
        }
        Ok(())
    }

    pub fn model(&self, id: &str) -> Option<&ModelProfile> {
        self.models.iter().find(|m| m.id == id)
    }

    /// Validate, then write atomically (temp file + rename), so a crash or a
    /// full disk never leaves a half-written config. Used by the settings window.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        let body = toml::to_string_pretty(self).map_err(|e| ConfigError::Invalid(e.to_string()))?;
        let text = format!(
            "# Little Guy configuration. Written by the settings window; hand edits are fine.\n\
             # Secrets never go here: API keys live in Windows Credential Manager under credential_ref.\n\n{body}"
        );
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        Ok(())
    }
}

/// `[a-z0-9_-]{1,32}`
pub fn is_id(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// HTTPS only, except plain HTTP to the local machine (mock servers in tests)
/// or, with `allow_private_http`, to a private-network IP literal.
/// Credentials embedded in a URL are refused: they belong in Credential Manager.
fn check_url(url: &str, field: &str, allow_private_http: bool) -> Result<(), ConfigError> {
    let lower = url.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("https://") {
        r
    } else if let Some(r) = lower.strip_prefix("http://") {
        let authority = r.split('/').next().unwrap_or("");
        let local = ["localhost", "127.0.0.1", "[::1]"]
            .iter()
            .any(|h| authority == *h || authority.starts_with(&format!("{h}:")));
        if !local && !(allow_private_http && is_private_ip_authority(authority)) {
            return Err(ConfigError::Invalid(format!(
                "{field}: plain http is only allowed to localhost, or to a private-network IP address with allow_http = true; use https"
            )));
        }
        r
    } else {
        return Err(ConfigError::Invalid(format!(
            "{field} must start with https://"
        )));
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err(ConfigError::Invalid(format!("{field} has no host")));
    }
    if authority.contains('@') {
        return Err(ConfigError::Invalid(format!(
            "{field} contains credentials; use credential_ref instead"
        )));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ConfigError::Invalid(format!("{field} contains whitespace")));
    }
    Ok(())
}

/// `host[:port]` where host is a private IPv4 (10/8, 172.16/12, 192.168/16) or a
/// unique-local IPv6 literal (fc00::/7). Hostnames are refused: they could
/// resolve anywhere.
fn is_private_ip_authority(authority: &str) -> bool {
    use std::net::{Ipv4Addr, Ipv6Addr};
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, port)) = rest.split_once(']') else {
            return false;
        };
        let port_ok = port.is_empty()
            || port
                .strip_prefix(':')
                .is_some_and(|p| p.parse::<u16>().is_ok());
        return port_ok
            && host
                .parse::<Ipv6Addr>()
                .is_ok_and(|ip| (ip.segments()[0] & 0xfe00) == 0xfc00);
    }
    let (host, port_ok) = match authority.split_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().is_ok()),
        None => (authority, true),
    };
    port_ok && host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_private())
}

/// Prefix every credential Little Guy reads must carry. Without it, an edited
/// config could point `credential_ref` at another program's stored secret (say
/// Git's GitHub token) and have it sent to a model endpoint.
pub const CREDENTIAL_PREFIX: &str = "LittleGuy/";

pub fn is_credential_ref(r: &str) -> bool {
    r.len() <= 128
        && r.strip_prefix(CREDENTIAL_PREFIX).is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/_-.".contains(c))
        })
}

/// The Credential Manager name the settings window uses for a model profile's
/// API key: `LittleGuy/model/<id>`.
pub fn model_credential_ref(id: &str) -> String {
    format!("{CREDENTIAL_PREFIX}model/{id}")
}

/// The Credential Manager name the settings window uses for an MCP server's
/// token: `LittleGuy/mcp/<id>`.
pub fn mcp_credential_ref(id: &str) -> String {
    format!("{CREDENTIAL_PREFIX}mcp/{id}")
}

fn check_credential_ref(r: &str, owner: &str) -> Result<(), ConfigError> {
    if is_credential_ref(r) {
        Ok(())
    } else {
        Err(ConfigError::Invalid(format!(
            "{owner}: credential_ref must be a Little Guy credential name like LittleGuy/work, not a secret or another program's entry"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../config.example.toml");

    #[test]
    fn example_config_parses() {
        let c = AppConfig::parse(EXAMPLE).unwrap();
        assert_eq!(c.app.character, "walrus");
        assert_eq!(c.models.len(), 1);
        assert!(!c.mcp_servers[0].enabled);
    }

    #[test]
    fn empty_config_is_defaults() {
        assert_eq!(AppConfig::parse("").unwrap(), AppConfig::default());
    }

    #[test]
    fn missing_file_is_defaults() {
        let p = std::env::temp_dir().join("littleguy-no-such-config-7f3a.toml");
        assert_eq!(AppConfig::load(&p).unwrap(), AppConfig::default());
    }

    #[test]
    fn inline_secret_is_rejected() {
        let t = r#"
            [[models]]
            id = "work"
            base_url = "https://example.invalid/v1"
            model = "m"
            api_key = "sk-123"
            context_tokens = 8192
            max_output_tokens = 1024
        "#;
        assert!(matches!(AppConfig::parse(t), Err(ConfigError::Parse(_))));
    }

    fn model(url: &str) -> String {
        format!(
            "[[models]]\nid = \"m\"\nbase_url = \"{url}\"\nmodel = \"x\"\ncontext_tokens = 8192\nmax_output_tokens = 1024\n"
        )
    }

    #[test]
    fn urls() {
        assert!(AppConfig::parse(&model("https://gw.example.invalid/v1")).is_ok());
        assert!(AppConfig::parse(&model("http://127.0.0.1:8080/v1")).is_ok());
        assert!(AppConfig::parse(&model("http://localhost:9/v1")).is_ok());
        assert!(AppConfig::parse(&model("http://gw.example.invalid/v1")).is_err());
        assert!(AppConfig::parse(&model("https://user:pw@gw.example.invalid/v1")).is_err());
        assert!(AppConfig::parse(&model("ftp://x")).is_err());
        assert!(AppConfig::parse(&model("https:///v1")).is_err());
    }

    #[test]
    fn chat_profile_is_named_or_first() {
        let two = |chat: &str| {
            format!(
                "[app]
{chat}
{}{}",
                model("https://a.example/v1"),
                model("https://b.example/v1").replace("id = \"m\"", "id = \"b\"")
            )
        };
        let c = AppConfig::parse(&two("")).unwrap();
        assert_eq!(c.chat_profile().unwrap().id, "m");
        let c = AppConfig::parse(&two("chat_model = \"b\"")).unwrap();
        assert_eq!(c.chat_profile().unwrap().id, "b");
        assert!(AppConfig::parse(&two("chat_model = \"gone\"")).is_err());
        assert!(AppConfig::default().chat_profile().is_none());
    }

    #[test]
    fn private_lan_http_needs_opt_in() {
        let lan = model("http://192.168.0.50:8080/v1");
        assert!(AppConfig::parse(&lan).is_err());
        let ok = |u: &str| {
            AppConfig::parse(
                &(model(u)
                    + "allow_http = true
"),
            )
            .is_ok()
        };
        assert!(ok("http://192.168.0.50:8080/v1"));
        assert!(ok("http://10.0.0.5/v1"));
        assert!(ok("http://172.20.1.1:8000/v1"));
        assert!(ok("http://[fd12::1]:8080/v1"));
        // Public addresses and hostnames stay https-only even with the opt-in.
        assert!(!ok("http://8.8.8.8/v1"));
        assert!(!ok("http://172.32.0.1/v1"));
        assert!(!ok("http://llm-box.local:8080/v1"));
        assert!(!ok("http://192.168.0.50.evil.example/v1"));
        assert!(!ok("http://[2001:db8::1]/v1"));
        assert!(!ok("http://192.168.0.50:99999/v1"));
    }

    #[test]
    fn output_budget_must_fit_context() {
        let t = model("https://a.invalid").replace("1024", "8192");
        assert!(AppConfig::parse(&t).is_err());
    }

    #[test]
    fn credential_refs_must_be_our_own() {
        assert!(is_credential_ref("LittleGuy/work"));
        assert!(is_credential_ref("LittleGuy/mcp/jira"));
        assert!(!is_credential_ref("LittleGuy/"));
        assert!(!is_credential_ref("git:https://github.com"));
        assert!(!is_credential_ref("MicrosoftAccount:user=x"));
        assert!(!is_credential_ref("littleguy/work"));
        let t = model("https://a.invalid")
            + "credential_ref = \"git:https://github.com\"
";
        assert!(AppConfig::parse(&t).is_err());
    }

    #[test]
    fn derived_credential_refs_are_valid_for_every_valid_id() {
        for id in ["work", "a", "x-1_y", &"z".repeat(32)] {
            assert!(is_id(id));
            assert!(is_credential_ref(&model_credential_ref(id)), "{id}");
            assert!(is_credential_ref(&mcp_credential_ref(id)), "{id}");
        }
        assert_eq!(model_credential_ref("work"), "LittleGuy/model/work");
        assert_eq!(mcp_credential_ref("jira"), "LittleGuy/mcp/jira");
    }

    #[test]
    fn secret_shaped_credential_ref_rejected() {
        let t = model("https://a.invalid") + "credential_ref = \"sk-abc def\"\n";
        assert!(AppConfig::parse(&t).is_err());
    }

    #[test]
    fn duplicate_ids_rejected() {
        let t = model("https://a.invalid") + &model("https://b.invalid");
        assert!(AppConfig::parse(&t).is_err());
    }

    #[test]
    fn stdio_needs_command_array() {
        let t = "[[mcp_servers]]\nid = \"gh\"\ntransport = \"stdio\"\n";
        assert!(AppConfig::parse(t).is_err());
        let t = "[[mcp_servers]]\nid = \"gh\"\ntransport = \"stdio\"\ncommand = [\"gh-mcp.exe\", \"--read-only\"]\n";
        assert!(AppConfig::parse(t).is_ok());
    }

    #[test]
    fn bad_character_id_rejected() {
        assert!(AppConfig::parse("[app]\ncharacter = \"../evil\"\n").is_err());
    }

    #[test]
    fn save_writes_atomically_and_reloads() {
        let dir = std::env::temp_dir().join(format!("lg-cfg-{}", crate::EventId::random()));
        let path = dir.join("config.toml");
        let c = AppConfig::parse(EXAMPLE).unwrap();
        c.save(&path).unwrap();
        assert_eq!(AppConfig::load(&path).unwrap(), c);
        assert!(!path.with_extension("toml.tmp").exists());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Little Guy configuration"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_refuses_invalid_config_and_keeps_the_old_file() {
        let dir = std::env::temp_dir().join(format!("lg-cfg-{}", crate::EventId::random()));
        let path = dir.join("config.toml");
        let good = AppConfig::parse(EXAMPLE).unwrap();
        good.save(&path).unwrap();
        let mut bad = good.clone();
        bad.models[0].base_url = "http://not-local.invalid/v1".into();
        assert!(bad.save(&path).is_err());
        assert_eq!(AppConfig::load(&path).unwrap(), good);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn round_trips() {
        let c = AppConfig::parse(EXAMPLE).unwrap();
        let back = AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(c, back);
    }
}
