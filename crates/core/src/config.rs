//! Application configuration (`config.toml`).
//!
//! Secrets never live here: model and MCP credentials are *references* to
//! Windows Credential Manager entries (`credential_ref`). Unknown keys are
//! rejected, so a pasted `api_key = "..."` fails loudly instead of being
//! silently stored in plain text.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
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
    #[serde(default)]
    pub scripts: ScriptsSection,
    #[serde(default, skip_serializing_if = "DigestSection::is_empty")]
    pub digest: DigestSection,
    #[serde(default, skip_serializing_if = "ReachSection::is_default")]
    pub reach: ReachSection,
    #[serde(default, skip_serializing_if = "NotesSection::is_default")]
    pub notes: NotesSection,
    #[serde(default, skip_serializing_if = "UpdateSection::is_default")]
    pub update: UpdateSection,
    #[serde(default, skip_serializing_if = "CalendarSection::is_default")]
    pub calendar: CalendarSection,
    #[serde(default, skip_serializing_if = "LimitsSection::is_default")]
    pub limits: LimitsSection,
}

/// Limits on the model's tools (set in Settings, under MCP servers).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LimitsSection {
    /// Most tool calls the model may make for one reply.
    pub tool_steps: u32,
    /// Minutes you have to answer an approval card.
    pub answer_minutes: u32,
    /// How much of one MCP tool's result the model gets, in KB.
    pub result_kb: u32,
    /// How long one MCP tool call may run, in seconds.
    pub call_seconds: u32,
}

impl Default for LimitsSection {
    fn default() -> Self {
        Self {
            tool_steps: 6,
            answer_minutes: 5,
            result_kb: 7,
            call_seconds: 120,
        }
    }
}

impl LimitsSection {
    pub const TOOL_STEPS: std::ops::RangeInclusive<u32> = 1..=50;
    pub const ANSWER_MINUTES: std::ops::RangeInclusive<u32> = 1..=60;
    pub const RESULT_KB: std::ops::RangeInclusive<u32> = 1..=256;
    pub const CALL_SECONDS: std::ops::RangeInclusive<u32> = 5..=3600;

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Meetings from a calendar (docs/calendar.md). A calendar's link is a
/// secret: it lives in Credential Manager under [`CALENDAR_CREDENTIAL`],
/// never here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CalendarSection {
    /// Look at the calendar (every 15 minutes) and nudge before meetings.
    pub on: bool,
    /// An .ics file to read, when there is no link.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<std::path::PathBuf>,
    /// Minutes before a meeting to say so (0: don't).
    pub nudge_minutes: u32,
}

impl Default for CalendarSection {
    fn default() -> Self {
        Self {
            on: false,
            file: None,
            nudge_minutes: 5,
        }
    }
}

impl CalendarSection {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Updates from the project's GitHub Releases (docs/updates.md).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct UpdateSection {
    /// Look for a new version once a day.
    pub check: bool,
}

impl Default for UpdateSection {
    fn default() -> Self {
        Self { check: true }
    }
}

impl UpdateSection {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The notes folder (docs/notes.md). Set in Settings, or with `/notes`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NotesSection {
    /// Keep notes.
    pub on: bool,
    /// Where; `Little Guy` in the user's own folder if not set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<std::path::PathBuf>,
    /// Have the model write up chats.
    pub recap: bool,
}

impl Default for NotesSection {
    fn default() -> Self {
        Self {
            on: false,
            folder: None,
            recap: true,
        }
    }
}

impl NotesSection {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// What the model may reach outside Little Guy (docs/reach.md). Set with
/// `/reach`, by "Always allow" on an approval card, or by hand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ReachSection {
    /// Web pages, downloads and GitHub runs.
    pub web: bool,
    /// Files on this computer.
    pub files: bool,
    /// Sites whose pages open without asking.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sites: Vec<String>,
    /// Folders that are read (with all that is in them) without asking.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<std::path::PathBuf>,
}

impl Default for ReachSection {
    fn default() -> Self {
        Self {
            web: true,
            files: true,
            sites: Vec::new(),
            folders: Vec::new(),
        }
    }
}

impl ReachSection {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A site's name and nothing else: `example.com`.
pub fn is_site(s: &str) -> bool {
    s.len() <= 253
        && s.contains('.')
        && s.split('.').all(|p| {
            !p.is_empty()
                && p.len() <= 63
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// The end-of-day digest (`/digest`): which folders hold git repositories
/// to read today's commits from. Set with `/digest add <folder>` or by hand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct DigestSection {
    /// A repository, or a folder whose direct subfolders are repositories.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<std::path::PathBuf>,
}

impl DigestSection {
    fn is_empty(&self) -> bool {
        self.folders.is_empty()
    }
}

/// Where saved scripts may run (phase 6). Set by hand in `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct ScriptsSection {
    /// Folders a script may run in; the first is its working folder. Empty
    /// (the default) means no script runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub approved_dirs: Vec<std::path::PathBuf>,
    /// Python interpreter to use instead of `py.exe` / `python.exe`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub python: Option<std::path::PathBuf>,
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
    /// Global shortcut that opens the chat from anywhere ("Ctrl+Alt+Space");
    /// empty or "off" for none. See [`crate::hotkey::Hotkey::parse`].
    #[serde(skip_serializing_if = "is_default_hotkey")]
    pub hotkey: String,
    /// Global shortcut that sends a picture of the window you're in to the
    /// chat ("Ctrl+Alt+Shift+S"); empty or "off" for none.
    #[serde(skip_serializing_if = "is_default_screen_hotkey")]
    pub screen_hotkey: String,
}

fn is_default_hotkey(s: &String) -> bool {
    s == crate::hotkey::DEFAULT_HOTKEY
}

fn is_default_screen_hotkey(s: &String) -> bool {
    s == crate::hotkey::DEFAULT_SCREEN_HOTKEY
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
            hotkey: crate::hotkey::DEFAULT_HOTKEY.into(),
            screen_hotkey: crate::hotkey::DEFAULT_SCREEN_HOTKEY.into(),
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
    /// The model takes pictures (a screenshot with `/clip`). Off by default.
    #[serde(default, skip_serializing_if = "is_false")]
    pub supports_images: bool,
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
    /// Workspace ids that may use this server. Empty (the default) means no
    /// workspace: the server's tools are offered nowhere until it is bound.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<String>,
    /// "Let it read without asking": tools that look read-only (nothing marks
    /// them as a write or delete, and their name is a read or the server
    /// marks them read-only) run without an approval card. On by default:
    /// only changes ask. Written to the file only when turned off.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub allow_reads: bool,
    /// Tool names (as the server lists them) that run without asking. Never
    /// applies to tools that look destructive (delete, remove, ... or
    /// `destructiveHint`): those always ask.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub always_allow: Vec<String>,
    /// Tool names (as the server lists them) never offered to the model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_tools: Vec<String>,
    /// For `streamable_http` sign-in: a client id registered with the
    /// server's authorization server, for servers without dynamic client
    /// registration. Public identifier, not a secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_client_id: Option<String>,
    /// For `stdio`: the environment variable that receives the secret named
    /// by `credential_ref` (e.g. a personal access token).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
    /// For `stdio`: extra non-secret environment variables. The child gets a
    /// small fixed set from Little Guy's environment plus these, nothing else.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

impl Default for McpServer {
    /// An empty, disabled HTTP server entry: a base for struct literals
    /// (`McpServer { id, url, ..Default::default() }`). Not valid on its own.
    fn default() -> Self {
        Self {
            id: String::new(),
            transport: McpTransport::StreamableHttp,
            url: None,
            command: None,
            enabled: false,
            credential_ref: None,
            workspaces: Vec::new(),
            allow_reads: true,
            always_allow: Vec::new(),
            deny_tools: Vec::new(),
            oauth_client_id: None,
            token_env: None,
            env: BTreeMap::new(),
        }
    }
}

impl McpServer {
    /// Whether this server's tools may be offered in `workspace_id`.
    pub fn allowed_in(&self, workspace_id: &str) -> bool {
        self.enabled && self.workspaces.iter().any(|w| w == workspace_id)
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_true(b: &bool) -> bool {
    *b
}

/// Environment variable names that look like they carry a secret; such
/// values belong in Credential Manager (`token_env`), not in `env`.
fn env_name_looks_secret(name: &str) -> bool {
    const WORDS: [&str; 12] = [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "PASS",
        "PAT",
        "KEY",
        "APIKEY",
        "CREDENTIAL",
        "CREDENTIALS",
        "AUTH",
        "COOKIE",
    ];
    name.to_ascii_uppercase()
        .split('_')
        .any(|w| WORDS.contains(&w))
}

fn is_env_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn check_mcp_extras(s: &McpServer) -> Result<(), ConfigError> {
    let bad = |m: String| Err(ConfigError::Invalid(format!("mcp_servers.{}: {m}", s.id)));
    let mut seen = BTreeSet::new();
    for w in &s.workspaces {
        if !is_id(w) || !seen.insert(w.as_str()) {
            return bad(format!("workspace id {w:?} is invalid or repeated"));
        }
    }
    for (field, list) in [
        ("always_allow", &s.always_allow),
        ("deny_tools", &s.deny_tools),
    ] {
        for t in list {
            if t.trim().is_empty() || t.len() > 128 || t.chars().any(char::is_control) {
                return bad(format!(
                    "{field} has an empty, overlong or multi-line tool name"
                ));
            }
        }
    }
    if let Some(c) = &s.oauth_client_id {
        if s.transport != McpTransport::StreamableHttp {
            return bad("oauth_client_id is only for streamable_http".into());
        }
        if c.is_empty() || c.len() > 256 || !c.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
            return bad("oauth_client_id must be 1 to 256 visible ASCII characters".into());
        }
    }
    if s.transport != McpTransport::Stdio && (s.token_env.is_some() || !s.env.is_empty()) {
        return bad("token_env and env are only for stdio".into());
    }
    if let Some(t) = &s.token_env {
        if !is_env_name(t) {
            return bad("token_env is not a valid environment variable name".into());
        }
        if s.credential_ref.is_none() {
            return bad("token_env needs credential_ref (where the secret is stored)".into());
        }
    }
    for (k, v) in &s.env {
        if !is_env_name(k) {
            return bad(format!(
                "env name {k:?} is not a valid environment variable name"
            ));
        }
        if env_name_looks_secret(k) {
            return bad(format!(
                "env {k} looks like a secret; store it in Credential Manager and name it with token_env"
            ));
        }
        if v.len() > 4096 || v.contains('\0') {
            return bad(format!("env {k} is too long or contains a NUL"));
        }
    }
    Ok(())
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
        let l = &self.limits;
        for (name, v, r) in [
            ("tool_steps", l.tool_steps, LimitsSection::TOOL_STEPS),
            (
                "answer_minutes",
                l.answer_minutes,
                LimitsSection::ANSWER_MINUTES,
            ),
            ("result_kb", l.result_kb, LimitsSection::RESULT_KB),
            ("call_seconds", l.call_seconds, LimitsSection::CALL_SECONDS),
        ] {
            if !r.contains(&v) {
                return bad(format!(
                    "limits.{name} must be {} to {}",
                    r.start(),
                    r.end()
                ));
            }
        }
        if self.calendar.nudge_minutes > 120 {
            return bad("calendar.nudge_minutes must be 0 to 120".into());
        }
        if let Some(f) = &self.calendar.file {
            let f = f.to_string_lossy().to_ascii_lowercase();
            if f.contains("://") || f.starts_with("webcal:") {
                return bad("calendar.file is for a file on this computer; a calendar's link is a secret, so it goes in Settings (which keeps it in Windows Credential Manager)".into());
            }
        }
        if self.app.scale > 16 {
            return bad("app.scale must be 0 (auto) to 16".into());
        }
        if let Err(e) = crate::hotkey::Hotkey::parse(&self.app.hotkey) {
            return bad(format!("app.hotkey: {e}"));
        }
        match crate::hotkey::Hotkey::parse(&self.app.screen_hotkey) {
            Err(e) => return bad(format!("app.screen_hotkey: {e}")),
            Ok(Some(s)) if crate::hotkey::Hotkey::parse(&self.app.hotkey) == Ok(Some(s)) => {
                return bad(format!("app.screen_hotkey: {s} is already the chat hotkey"));
            }
            Ok(_) => {}
        }
        for d in &self.digest.folders {
            if !d.is_absolute() {
                return bad(format!(
                    "digest.folders: {} is not a full path",
                    d.display()
                ));
            }
        }
        for s in &self.reach.sites {
            if !is_site(s) {
                return bad(format!("reach.sites: {s:?} isn't a site like example.com"));
            }
        }
        for d in &self.reach.folders {
            if !d.is_absolute() {
                return bad(format!("reach.folders: {} is not a full path", d.display()));
            }
        }
        if let Some(d) = &self.notes.folder {
            if !d.is_absolute() {
                return bad(format!("notes.folder: {} is not a full path", d.display()));
            }
        }
        for d in &self.scripts.approved_dirs {
            if !d.is_absolute() {
                return bad(format!(
                    "scripts.approved_dirs: {} is not a full path",
                    d.display()
                ));
            }
        }
        if let Some(p) = &self.scripts.python {
            if !p.is_absolute() {
                return bad("scripts.python must be a full path".into());
            }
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
            check_mcp_extras(s)?;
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
/// Where a calendar's link is kept.
pub const CALENDAR_CREDENTIAL: &str = "LittleGuy/calendar";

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
    fn old_mcp_entries_still_parse_with_safe_defaults() {
        let t = "[[mcp_servers]]\nid = \"jira\"\ntransport = \"streamable_http\"\nurl = \"https://mcp.example.invalid\"\nenabled = true\n";
        let c = AppConfig::parse(t).unwrap();
        let s = &c.mcp_servers[0];
        assert!(
            s.workspaces.is_empty() && s.allow_reads,
            "reads run without asking"
        );
        assert!(s.always_allow.is_empty() && s.deny_tools.is_empty());
        assert!(!s.allowed_in("general"), "no workspace until bound");
        // The new fields are not written when unset, so old files stay as they were.
        let back = toml::to_string(&c).unwrap();
        assert!(!back.contains("workspaces") && !back.contains("allow_reads"));
    }

    #[test]
    fn mcp_policy_fields() {
        let base = "[[mcp_servers]]\nid = \"gh\"\ntransport = \"streamable_http\"\nurl = \"https://mcp.example.invalid\"\nenabled = true\n";
        let ok = |extra: &str| AppConfig::parse(&format!("{base}{extra}"));
        let c = ok("workspaces = [\"general\", \"0123abcd\"]\nallow_reads = false\nalways_allow = [\"add_comment\"]\ndeny_tools = [\"delete_repo\"]\noauth_client_id = \"little-guy-desktop\"\n").unwrap();
        let s = &c.mcp_servers[0];
        assert!(s.allowed_in("general") && s.allowed_in("0123abcd") && !s.allowed_in("other"));
        assert!(!s.allow_reads);
        assert!(toml::to_string(&c).unwrap().contains("allow_reads = false"));
        assert_eq!(AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap(), c);
        let mut off = s.clone();
        off.enabled = false;
        assert!(!off.allowed_in("general"), "disabled servers are nowhere");
        assert!(ok("workspaces = [\"General Stuff\"]\n").is_err());
        assert!(ok("workspaces = [\"a\", \"a\"]\n").is_err());
        assert!(ok("always_allow = [\"\"]\n").is_err());
        assert!(ok("oauth_client_id = \"has space\"\n").is_err());
        assert!(ok("token_env = \"GH_TOKEN\"\n").is_err(), "stdio only");
        assert!(ok("env = { A = \"b\" }\n").is_err(), "stdio only");
    }

    #[test]
    fn stdio_env_rules() {
        let base =
            "[[mcp_servers]]\nid = \"gh\"\ntransport = \"stdio\"\ncommand = [\"gh-mcp.exe\"]\n";
        let ok = |extra: &str| AppConfig::parse(&format!("{base}{extra}"));
        assert!(ok("credential_ref = \"LittleGuy/mcp/gh\"\ntoken_env = \"GITHUB_PERSONAL_ACCESS_TOKEN\"\nenv = { GITHUB_TOOLSETS = \"issues\" }\n").is_ok());
        assert!(
            ok("token_env = \"GH_TOKEN\"\n").is_err(),
            "needs credential_ref"
        );
        assert!(ok("credential_ref = \"LittleGuy/mcp/gh\"\ntoken_env = \"1BAD\"\n").is_err());
        assert!(
            ok("env = { GITHUB_TOKEN = \"ghp_x\" }\n").is_err(),
            "secret-looking name"
        );
        assert!(ok("env = { API_KEY = \"x\" }\n").is_err());
        assert!(ok("env = { \"A-B\" = \"x\" }\n").is_err());
        assert!(ok("oauth_client_id = \"x\"\n").is_err(), "http only");
    }

    #[test]
    fn mcp_server_default_is_a_base_for_literals() {
        let s = McpServer {
            id: "x".into(),
            url: Some("https://mcp.example.invalid".into()),
            ..Default::default()
        };
        let c = AppConfig {
            mcp_servers: vec![s],
            ..Default::default()
        };
        assert!(c.validate().is_ok());
        assert!(!c.mcp_servers[0].enabled);
    }

    #[test]
    fn script_folders_must_be_full_paths() {
        let ok = AppConfig::parse("[scripts]\napproved_dirs = ['C:\\Work\\scripts']\n").unwrap();
        assert_eq!(ok.scripts.approved_dirs.len(), 1);
        assert!(AppConfig::parse("[scripts]\napproved_dirs = ['scripts']\n").is_err());
        assert!(AppConfig::parse("")
            .unwrap()
            .scripts
            .approved_dirs
            .is_empty());
    }

    #[test]
    fn limits_default_stay_out_of_the_file_and_are_checked() {
        let c = AppConfig::parse("").unwrap();
        assert_eq!(c.limits, LimitsSection::default());
        assert!(!toml::to_string(&c).unwrap().contains("limits"));
        let c = AppConfig::parse("[limits]\ntool_steps = 20\ncall_seconds = 600\n").unwrap();
        assert_eq!((c.limits.tool_steps, c.limits.call_seconds), (20, 600));
        assert_eq!(c.limits.answer_minutes, 5);
        assert!(toml::to_string(&c).unwrap().contains("[limits]"));
        for bad in [
            "tool_steps = 0",
            "answer_minutes = 61",
            "result_kb = 0",
            "call_seconds = 1",
        ] {
            assert!(
                AppConfig::parse(&format!("[limits]\n{bad}\n")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn screen_hotkey_defaults_quietly_and_must_differ() {
        let c = AppConfig::parse("").unwrap();
        assert_eq!(c.app.screen_hotkey, "Ctrl+Alt+Shift+S");
        assert!(!toml::to_string(&c).unwrap().contains("screen_hotkey"));
        let c = AppConfig::parse("[app]\nscreen_hotkey = \"off\"\n").unwrap();
        assert!(toml::to_string(&c)
            .unwrap()
            .contains("screen_hotkey = \"off\""));
        assert!(AppConfig::parse("[app]\nscreen_hotkey = \"Shift+S\"\n").is_err());
        let same =
            AppConfig::parse("[app]\nhotkey = \"Ctrl+Alt+K\"\nscreen_hotkey = \"ctrl+alt+k\"\n");
        assert!(same
            .unwrap_err()
            .to_string()
            .contains("already the chat hotkey"));
    }

    #[test]
    fn bad_character_id_rejected() {
        assert!(AppConfig::parse("[app]\ncharacter = \"../evil\"\n").is_err());
    }

    #[test]
    fn reach_is_on_and_stays_out_of_the_file_until_changed() {
        let c = AppConfig::parse("").unwrap();
        assert!(c.reach.web && c.reach.files);
        assert!(!toml::to_string(&c).unwrap().contains("reach"));
        let c =
            AppConfig::parse("[reach]\nfiles = false\nsites = ['github.com']\nfolders = ['C:\\a']")
                .unwrap();
        assert!(c.reach.web && !c.reach.files);
        assert_eq!(AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap(), c);
        for bad in [
            "https://github.com",
            "GitHub.com",
            "localhost",
            "a..b",
            "*.com",
        ] {
            let t = format!("[reach]\nsites = ['{bad}']");
            assert!(AppConfig::parse(&t).is_err(), "{bad}");
        }
        assert!(AppConfig::parse("[reach]\nfolders = ['docs']").is_err());
    }

    #[test]
    fn updates_are_looked_for_unless_turned_off() {
        let c = AppConfig::parse("").unwrap();
        assert!(c.update.check);
        assert!(!toml::to_string(&c).unwrap().contains("update"));
        let c = AppConfig::parse("[update]\ncheck = false").unwrap();
        assert!(!c.update.check);
        assert_eq!(AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap(), c);
        assert!(AppConfig::parse("[update]\nskip = '1'").is_err());
    }

    #[test]
    fn the_calendar_is_off_and_its_link_never_goes_here() {
        let c = AppConfig::parse("").unwrap();
        assert!(!c.calendar.on);
        assert_eq!(c.calendar.nudge_minutes, 5);
        assert!(!toml::to_string(&c).unwrap().contains("calendar"));
        let c = AppConfig::parse("[calendar]\non = true\nfile = 'C:/cal/work.ics'").unwrap();
        assert!(c.calendar.on);
        assert_eq!(AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap(), c);
        for bad in [
            "[calendar]\nfile = 'https://example.com/cal.ics'",
            "[calendar]\nfile = 'webcal://example.com/cal.ics'",
            "[calendar]\nlink = 'https://example.com/cal.ics'",
            "[calendar]\nnudge_minutes = 500",
        ] {
            assert!(AppConfig::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn notes_are_off_and_stay_out_of_the_file_until_changed() {
        let c = AppConfig::parse("").unwrap();
        assert!(!c.notes.on && c.notes.recap);
        assert!(!toml::to_string(&c).unwrap().contains("notes"));
        let c = AppConfig::parse("[notes]\non = true\nfolder = 'C:\\a'").unwrap();
        assert!(c.notes.on && c.notes.recap);
        assert_eq!(AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap(), c);
        assert!(AppConfig::parse("[notes]\nfolder = 'a'").is_err());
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
