//! The settings form as plain data: built from a config, turned back into one,
//! validation errors mapped to the field that caused them, and the Credential
//! Manager changes a Save implies. No Win32 here, so all of it is unit-tested.
//!
//! Secrets are never part of the form: a password field's text stays in its
//! EDIT control until Save reads it. The form only knows whether a key is
//! stored, whether the user asked to remove it, and (from the caller) whether
//! something was typed.

use littleguy_core::config::{
    mcp_credential_ref, model_credential_ref, AppConfig, ConfigError, McpServer, McpTransport,
    ModelProfile, CALENDAR_CREDENTIAL,
};

/// The state of a stored key or token, as shown in its password field.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyState {
    /// Nothing stored: the field is empty.
    Missing,
    /// A value is stored: the field shows "Stored in Windows Credential Manager".
    Stored,
    /// Stored, but the user pressed "Remove key": deleted on Save.
    Remove,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelForm {
    pub id: String,
    pub base_url: String,
    pub model: String,
    pub context_tokens: String,
    pub max_output_tokens: String,
    pub temperature: String,
    pub timeout_secs: String,
    pub supports_tools: bool,
    pub supports_streaming: bool,
    pub allow_http: bool,
    pub supports_images: bool,
    /// This profile is the one the chat uses (at most one is).
    pub chat: bool,
    pub key: KeyState,
    /// Where the key was stored when the window opened.
    pub old_ref: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ServerForm {
    pub id: String,
    pub url: String,
    pub enabled: bool,
    pub token: KeyState,
    pub old_ref: Option<String>,
    /// A local (stdio) server: shown read-only and saved exactly as loaded.
    pub fixed: Option<McpServer>,
    /// Workspace ids that may use it (as saved), and whether the open
    /// workspace is one of them (the checkbox).
    pub workspaces: Vec<String>,
    pub here: bool,
    /// Read-only tools run without an approval card.
    pub allow_reads: bool,
    /// Tools that run without asking (`always_allow`), as loaded.
    pub always: Vec<String>,
    /// "Ask again": those tools go back to asking on Save.
    pub ask_again: bool,
    /// Loaded from config.toml (so it can sign in), and signed in now.
    pub saved: bool,
    pub signed_in: bool,
}

impl ServerForm {
    pub fn is_local(&self) -> bool {
        self.fixed.is_some()
    }
}

/// A character's picture for the character selector: its idle animation as
/// premultiplied BGRA pixels (0xAARRGGBB), plus the line it greets you with.
#[derive(Clone, PartialEq, Default)]
pub struct Portrait {
    pub w: u32,
    pub h: u32,
    pub frames: Vec<Vec<u32>>,
    /// One duration per frame, in milliseconds.
    pub frame_ms: Vec<u32>,
    pub greeting: String,
}

impl std::fmt::Debug for Portrait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Portrait({}x{}, {} frames)",
            self.w,
            self.h,
            self.frames.len()
        )
    }
}

impl Portrait {
    /// The pack's idle animation (frame 0 alone if it has no idle).
    pub fn of(pack: &littleguy_character::CharacterPack) -> Portrait {
        use littleguy_character::AnimationName;
        let (w, h) = pack.frame_size();
        let anim = pack.animation(AnimationName::Idle);
        let frames = anim
            .frames
            .iter()
            .map(|f| {
                f.rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&[r, g, b, a]| crate::render::premultiply(r, g, b, a))
                    .collect()
            })
            .collect();
        Portrait {
            w,
            h,
            frames,
            frame_ms: anim.frame_ms.clone(),
            greeting: pack
                .manifest()
                .personality
                .get("greeting")
                .cloned()
                .unwrap_or_default(),
        }
    }
}

/// The cheat codes found so far.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct CheatsForm {
    /// In the order of `CHEATS`; whether it is on, for the ones that can be.
    pub found: Vec<(&'static littleguy_rewards::Cheat, bool)>,
    /// What the last one typed did.
    pub said: String,
}

/// One memory of the open workspace, and what Save is to do with it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MemoryRow {
    pub id: String,
    /// Shown as `Mn`.
    pub seq: i64,
    pub text: String,
    /// As saved.
    pub pinned: bool,
    /// The model saved it (`memory_save`), not you.
    pub by_model: bool,
    /// Pinned after Save.
    pub pin: bool,
    /// Deleted on Save.
    pub forget: bool,
}

/// What Save does to one memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryChange {
    Pin { id: String, pinned: bool },
    Forget { id: String },
}

/// The changes to make to the memories, in order.
pub fn memory_changes(rows: &[MemoryRow]) -> Vec<MemoryChange> {
    rows.iter()
        .filter_map(|m| {
            if m.forget {
                Some(MemoryChange::Forget { id: m.id.clone() })
            } else if m.pin != m.pinned {
                Some(MemoryChange::Pin {
                    id: m.id.clone(),
                    pinned: m.pin,
                })
            } else {
                None
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct NotesForm {
    pub on: bool,
    /// As typed.
    pub folder: String,
    /// The model writes up chats.
    pub recap: bool,
    /// Little Guy's data folder, where they can't be.
    pub own: std::path::PathBuf,
}

/// The calendar (docs/calendar.md). Its link is a secret, so like a key
/// it is only "stored" or not here.
#[derive(Clone, Debug, PartialEq)]
pub struct CalendarForm {
    pub on: bool,
    pub link: KeyState,
    /// An .ics file, as typed.
    pub file: String,
}

impl Default for CalendarForm {
    fn default() -> Self {
        Self {
            on: false,
            link: KeyState::Missing,
            file: String::new(),
        }
    }
}

/// "Read my Outlook mail" (see `crate::mail`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MailForm {
    /// On in the open workspace.
    pub here: bool,
    /// `little-guy-mail.exe` beside Little Guy, if it is there.
    pub exe: Option<std::path::PathBuf>,
}

/// "Read my Teams chats" (experimental; see `crate::mail::TEAMS`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TeamsForm {
    /// On in the open workspace.
    pub here: bool,
    /// The app (client) id of the user's app registration, as typed.
    pub client_id: String,
    /// The directory to sign in to, as typed (empty: `organizations`).
    pub tenant: String,
    /// `little-guy-teams.exe` beside Little Guy, if it is there.
    pub exe: Option<std::path::PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct CompanionForm {
    /// Loaded character packs as (id, display name).
    pub characters: Vec<(String, String)>,
    /// One per character, same order; may be shorter (no picture).
    pub portraits: Vec<std::sync::Arc<Portrait>>,
    pub character: usize,
    /// The chat hotkey as typed ("Ctrl+Alt+Space"; empty for none).
    pub hotkey: String,
    /// The screen hotkey as typed ("Ctrl+Alt+Shift+S"; empty for none).
    pub screen_hotkey: String,
    pub quiet: bool,
    pub reduced_motion: bool,
    /// In percent; 0 for Windows' own, which is `windows_text_size`.
    pub text_size: u32,
    pub windows_text_size: u32,
    pub always_on_top: bool,
    pub hide_in_fullscreen: bool,
    /// Read from (and written to) the registry's Run key by the app.
    pub launch_at_login: bool,
    /// Look for a new version once a day.
    pub check_updates: bool,
    /// Limits on the model's tools.
    pub limits: littleguy_core::config::LimitsSection,
    /// The open workspace: (id, name).
    pub workspace: (String, String),
    /// The open workspace's memories (pinned first).
    pub memories: Vec<MemoryRow>,
    pub cheats: CheatsForm,
    pub notes: NotesForm,
    pub mail: MailForm,
    pub calendar: CalendarForm,
    pub teams: TeamsForm,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub models: Vec<ModelForm>,
    /// The profile shown in the Model section.
    pub selected: Option<usize>,
    pub servers: Vec<ServerForm>,
    pub companion: CompanionForm,
    /// Keys and tokens of profiles and servers removed from the form: deleted on Save.
    pub removed_refs: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MField {
    Id,
    BaseUrl,
    Model,
    ApiKey,
    Context,
    MaxOutput,
    Temperature,
    Timeout,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SField {
    Id,
    Url,
    Token,
}

/// A field in the form, for focusing it and outlining it after an error.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Model(usize, MField),
    Server(usize, SField),
    Character,
    Hotkey,
    ScreenHotkey,
    NotesFolder,
    CalendarLink,
    CalendarFile,
    TeamsClient,
    TeamsTenant,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormError {
    pub message: String,
    pub field: Option<Field>,
}

impl FormError {
    fn at(field: Field, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            field: Some(field),
        }
    }
}

/// One Credential Manager change. Applied in order: moves, then stores, then deletes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SecretOp {
    /// Store what was typed into the password field of `field` under `name`.
    Store {
        name: String,
        field: Field,
    },
    /// Move a stored value to a new name (a renamed profile or an old-style name).
    Move {
        from: String,
        to: String,
    },
    Delete(String),
}

fn key_state(stored_at: &Option<String>, exists: &dyn Fn(&str) -> bool) -> KeyState {
    match stored_at {
        Some(r) if exists(r) => KeyState::Stored,
        _ => KeyState::Missing,
    }
}

impl Form {
    /// Build the form from a config. `exists` says whether a credential name has
    /// a stored value (only names that pass the `LittleGuy/` rule are asked).
    pub fn from_config(
        cfg: &AppConfig,
        exists: &dyn Fn(&str) -> bool,
        mut companion: CompanionForm,
    ) -> Form {
        companion.mail.here = crate::mail::on_in(&cfg.mcp_servers, &companion.workspace.0);
        let teams = crate::mail::TEAMS;
        companion.teams.here = teams.on_in(&cfg.mcp_servers, &companion.workspace.0);
        if let Some(t) = cfg.mcp_servers.iter().find(|s| s.id == teams.id) {
            let env = |k: &str| t.env.get(k).cloned().unwrap_or_default();
            companion.teams.client_id = env("LG_TEAMS_CLIENT_ID");
            companion.teams.tenant = match env("LG_TEAMS_TENANT").as_str() {
                "organizations" => String::new(),
                other => other.to_string(),
            };
        }
        let models: Vec<ModelForm> = cfg
            .models
            .iter()
            .map(|m| {
                let at = Some(
                    m.credential_ref
                        .clone()
                        .unwrap_or_else(|| model_credential_ref(&m.id)),
                );
                let key = key_state(&at, exists);
                ModelForm {
                    id: m.id.clone(),
                    base_url: m.base_url.clone(),
                    model: m.model.clone(),
                    context_tokens: m.context_tokens.to_string(),
                    max_output_tokens: m.max_output_tokens.to_string(),
                    temperature: format!("{}", m.temperature),
                    timeout_secs: m.timeout_secs.to_string(),
                    supports_tools: m.supports_tools,
                    supports_streaming: m.supports_streaming,
                    allow_http: m.allow_http,
                    supports_images: m.supports_images,
                    chat: cfg.chat_profile().is_some_and(|c| c.id == m.id),
                    key,
                    old_ref: if key == KeyState::Stored { at } else { None },
                }
            })
            .collect();
        let servers = cfg
            .mcp_servers
            .iter()
            // Mail has its own switch.
            .filter(|s| s.id != crate::mail::ID && s.id != crate::mail::TEAMS.id)
            .map(|s| match s.transport {
                McpTransport::Stdio => ServerForm {
                    id: s.id.clone(),
                    url: String::new(),
                    enabled: s.enabled,
                    token: KeyState::Missing,
                    old_ref: None,
                    fixed: Some(s.clone()),
                    workspaces: s.workspaces.clone(),
                    here: s.workspaces.contains(&companion.workspace.0),
                    allow_reads: s.allow_reads,
                    always: s.always_allow.clone(),
                    ask_again: false,
                    saved: true,
                    signed_in: false,
                },
                McpTransport::StreamableHttp => {
                    let at = Some(
                        s.credential_ref
                            .clone()
                            .unwrap_or_else(|| mcp_credential_ref(&s.id)),
                    );
                    let token = key_state(&at, exists);
                    ServerForm {
                        id: s.id.clone(),
                        url: s.url.clone().unwrap_or_default(),
                        enabled: s.enabled,
                        token,
                        old_ref: if token == KeyState::Stored { at } else { None },
                        fixed: None,
                        workspaces: s.workspaces.clone(),
                        here: s.workspaces.contains(&companion.workspace.0),
                        allow_reads: s.allow_reads,
                        always: s.always_allow.clone(),
                        ask_again: false,
                        saved: true,
                        signed_in: false,
                    }
                }
            })
            .collect();
        Form {
            selected: (!models.is_empty()).then_some(0),
            models,
            servers,
            companion,
            removed_refs: Vec::new(),
        }
    }

    fn unique(base: &str, taken: impl Fn(&str) -> bool) -> String {
        if !taken(base) {
            return base.to_string();
        }
        (2..)
            .map(|n| format!("{base}-{n}"))
            .find(|c| !taken(c))
            .expect("some suffix is free")
    }

    /// Add a profile with the plan's defaults and select it.
    pub fn add_model(&mut self) -> usize {
        let id = Self::unique("profile", |c| self.models.iter().any(|m| m.id == c));
        self.models.push(ModelForm {
            id,
            base_url: String::new(),
            model: String::new(),
            context_tokens: "32768".into(),
            max_output_tokens: "4096".into(),
            temperature: "0.2".into(),
            timeout_secs: "120".into(),
            supports_tools: false,
            supports_streaming: true,
            allow_http: false,
            supports_images: false,
            chat: self.models.is_empty(),
            key: KeyState::Missing,
            old_ref: None,
        });
        let i = self.models.len() - 1;
        self.selected = Some(i);
        i
    }

    /// Remove a profile; its stored key is deleted on Save.
    pub fn remove_model(&mut self, i: usize) {
        if i >= self.models.len() {
            return;
        }
        let m = self.models.remove(i);
        if let Some(r) = m.old_ref {
            self.removed_refs.push(r);
        }
        self.selected = match self.models.len() {
            0 => None,
            n => Some(i.min(n - 1)),
        };
    }

    /// Add a Streamable HTTP server (off until the user ticks Enabled).
    pub fn add_server(&mut self) -> usize {
        let id = Self::unique("server", |c| self.servers.iter().any(|s| s.id == c));
        self.servers.push(ServerForm {
            id,
            url: String::new(),
            enabled: false,
            token: KeyState::Missing,
            old_ref: None,
            fixed: None,
            workspaces: Vec::new(),
            // A server added from a workspace is most likely for it.
            here: true,
            // Reads run without asking unless the user turns it off.
            allow_reads: true,
            always: Vec::new(),
            ask_again: false,
            saved: false,
            signed_in: false,
        });
        self.servers.len() - 1
    }

    /// Remove a server row (local servers are not removable here).
    pub fn remove_server(&mut self, i: usize) {
        if self.servers.get(i).is_none_or(|s| s.is_local()) {
            return;
        }
        let s = self.servers.remove(i);
        if let Some(r) = s.old_ref {
            self.removed_refs.push(r);
        }
    }

    /// The config this form describes. Fields the form does not show (scale,
    /// local servers) come from `base`. Character, quiet mode
    /// and reduced motion live in the database (the tray changes them there),
    /// so `base`'s values are kept and the caller applies the form's choices
    /// through the app.
    pub fn to_config(&self, base: &AppConfig) -> Result<AppConfig, FormError> {
        let mut cfg = base.clone();
        cfg.app.always_on_top = self.companion.always_on_top;
        cfg.app.hide_in_fullscreen = self.companion.hide_in_fullscreen;
        cfg.app.launch_at_login = self.companion.launch_at_login;
        cfg.update.check = self.companion.check_updates;
        cfg.limits = self.companion.limits.clone();
        cfg.app.hotkey = match littleguy_core::hotkey::Hotkey::parse(&self.companion.hotkey) {
            Ok(Some(h)) => h.to_string(),
            Ok(None) => "off".into(),
            Err(e) => return Err(FormError::at(Field::Hotkey, format!("Chat hotkey: {e}."))),
        };
        cfg.app.screen_hotkey =
            match littleguy_core::hotkey::Hotkey::parse(&self.companion.screen_hotkey) {
                Ok(Some(h)) => h.to_string(),
                Ok(None) => "off".into(),
                Err(e) => {
                    return Err(FormError::at(
                        Field::ScreenHotkey,
                        format!("Screen hotkey: {e}."),
                    ))
                }
            };
        let notes = &self.companion.notes;
        cfg.notes.on = notes.on;
        cfg.notes.recap = notes.recap;
        if notes.folder.trim().is_empty() {
            cfg.notes.folder = None;
        } else {
            match crate::notes::check_folder(&notes.folder, &notes.own) {
                Ok(p) if crate::notes::default_folder().as_ref() == Some(&p) => {
                    cfg.notes.folder = None;
                }
                Ok(p) => cfg.notes.folder = Some(p),
                // It doesn't matter while they are off.
                Err(_) if !notes.on => {}
                Err(e) => {
                    return Err(FormError::at(
                        Field::NotesFolder,
                        format!("Notes folder: {e}."),
                    ))
                }
            }
        }
        let cal = &self.companion.calendar;
        cfg.calendar.on = cal.on;
        let file = cal.file.trim().trim_matches('"');
        cfg.calendar.file = if file.is_empty() {
            None
        } else {
            let lower = file.to_ascii_lowercase();
            if lower.starts_with("https://") || lower.starts_with("webcal://") {
                return Err(FormError::at(
                    Field::CalendarFile,
                    "Calendar: a link goes in the Link box above, which keeps it in Windows Credential Manager.",
                ));
            }
            let p = std::path::PathBuf::from(file);
            if !p.is_absolute() || !p.is_file() {
                return Err(FormError::at(
                    Field::CalendarFile,
                    "Calendar: that isn't a file on this computer. Type its full path, or use Browse.",
                ));
            }
            Some(p)
        };
        cfg.models = Vec::with_capacity(self.models.len());
        for (i, m) in self.models.iter().enumerate() {
            let num = |s: &str, f: MField, what: &str| -> Result<u32, FormError> {
                s.trim().parse::<u32>().map_err(|_| {
                    FormError::at(
                        Field::Model(i, f),
                        format!(
                            "{what} for profile \"{}\" must be a whole number.",
                            m.id.trim()
                        ),
                    )
                })
            };
            let temperature = m.temperature.trim().parse::<f32>().map_err(|_| {
                FormError::at(
                    Field::Model(i, MField::Temperature),
                    format!(
                        "Temperature for profile \"{}\" must be a number from 0 to 2.",
                        m.id.trim()
                    ),
                )
            })?;
            let id = m.id.trim().to_string();
            cfg.models.push(ModelProfile {
                credential_ref: Some(model_credential_ref(&id)),
                base_url: m.base_url.trim().to_string(),
                model: m.model.trim().to_string(),
                context_tokens: num(&m.context_tokens, MField::Context, "Context tokens")?,
                max_output_tokens: num(
                    &m.max_output_tokens,
                    MField::MaxOutput,
                    "Max output tokens",
                )?,
                temperature,
                timeout_secs: num(&m.timeout_secs, MField::Timeout, "Timeout")?,
                supports_tools: m.supports_tools,
                supports_streaming: m.supports_streaming,
                allow_http: m.allow_http,
                supports_images: m.supports_images,
                id,
            });
        }
        cfg.app.chat_model = self
            .models
            .iter()
            .find(|m| m.chat)
            .map(|m| m.id.trim().to_string());
        cfg.mcp_servers = self
            .servers
            .iter()
            .map(|s| match &s.fixed {
                Some(f) => {
                    // As saved now (an approval card may have changed it).
                    let mut out = base
                        .mcp_servers
                        .iter()
                        .find(|b| b.id == f.id)
                        .cloned()
                        .unwrap_or_else(|| f.clone());
                    if s.ask_again {
                        out.always_allow.retain(|t| !s.always.contains(t));
                    }
                    out
                }
                None => {
                    let id = s.id.trim().to_string();
                    // Keep what the form doesn't show (workspaces, permissions,
                    // sign-in settings) from the saved entry.
                    let mut out = base
                        .mcp_servers
                        .iter()
                        .find(|b| b.id == id && b.transport == McpTransport::StreamableHttp)
                        .cloned()
                        .unwrap_or_else(|| McpServer {
                            id: id.clone(),
                            transport: McpTransport::StreamableHttp,
                            url: None,
                            command: None,
                            enabled: false,
                            credential_ref: None,
                            workspaces: Vec::new(),
                            allow_reads: false,
                            always_allow: Vec::new(),
                            deny_tools: Vec::new(),
                            oauth_client_id: None,
                            token_env: None,
                            env: Default::default(),
                        });
                    out.url = Some(s.url.trim().to_string());
                    out.enabled = s.enabled;
                    out.credential_ref = Some(mcp_credential_ref(&id));
                    let ws = &self.companion.workspace.0;
                    out.workspaces = s.workspaces.iter().filter(|w| *w != ws).cloned().collect();
                    if s.here && !ws.is_empty() {
                        out.workspaces.push(ws.clone());
                    }
                    out.allow_reads = s.allow_reads;
                    if s.ask_again {
                        // Only the ones shown: a card may have added one since.
                        out.always_allow.retain(|t| !s.always.contains(t));
                    }
                    out
                }
            })
            .collect();
        let mail = &self.companion.mail;
        crate::mail::set(
            &mut cfg.mcp_servers,
            base.mcp_servers.iter().find(|s| s.id == crate::mail::ID),
            &self.companion.workspace.0,
            mail.here,
            mail.exe.as_deref(),
        )
        .map_err(|message| FormError {
            message,
            field: None,
        })?;
        self.teams_to(&mut cfg, base)?;
        match cfg.validate() {
            Ok(()) => Ok(cfg),
            Err(e) => {
                let message = match &e {
                    ConfigError::Invalid(m) => m.clone(),
                    other => other.to_string(),
                };
                Err(FormError {
                    field: self.field_for(&message),
                    message,
                })
            }
        }
    }

    fn teams_to(&self, cfg: &mut AppConfig, base: &AppConfig) -> Result<(), FormError> {
        use littleguy_teams::auth::{is_guid, is_tenant};
        let t = &self.companion.teams;
        let client = t.client_id.trim().to_ascii_lowercase();
        let tenant = match t.tenant.trim().to_ascii_lowercase() {
            s if s.is_empty() => "organizations".to_string(),
            s => s,
        };
        if t.here && !is_guid(&client) {
            return Err(FormError::at(
                Field::TeamsClient,
                "Teams: the app (client) id looks like 0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0. docs/teams.md says where to find it.",
            ));
        }
        if t.here && !is_tenant(&tenant) {
            return Err(FormError::at(
                Field::TeamsTenant,
                "Teams: the directory is the Directory (tenant) ID from your app registration, or your company's domain.",
            ));
        }
        let env = [
            ("LG_TEAMS_CLIENT_ID".to_string(), client),
            ("LG_TEAMS_TENANT".to_string(), tenant),
        ]
        .into();
        let teams = crate::mail::TEAMS;
        teams
            .set(
                &mut cfg.mcp_servers,
                base.mcp_servers.iter().find(|s| s.id == teams.id),
                &self.companion.workspace.0,
                t.here,
                t.exe.as_deref(),
                env,
            )
            .map_err(|message| FormError {
                message,
                field: None,
            })
    }

    /// The field a `AppConfig::validate` message is about, if it can be told.
    pub fn field_for(&self, msg: &str) -> Option<Field> {
        let quoted = |s: &str| -> Option<String> {
            // Debug-formatted ids: "work"
            let start = s.find('"')? + 1;
            let end = start + s[start..].find('"')?;
            Some(s[start..end].to_string())
        };
        let model = |id: &str| self.models.iter().rposition(|m| m.id.trim() == id);
        let server = |id: &str| self.servers.iter().rposition(|s| s.id.trim() == id);
        if let Some(rest) = msg.strip_prefix("model id ") {
            return model(&quoted(rest)?).map(|i| Field::Model(i, MField::Id));
        }
        if let Some(rest) = msg.strip_prefix("mcp server id ") {
            return server(&quoted(rest)?).map(|i| Field::Server(i, SField::Id));
        }
        if msg.starts_with("app.hotkey") {
            return Some(Field::Hotkey);
        }
        if msg.starts_with("app.screen_hotkey") {
            return Some(Field::ScreenHotkey);
        }
        if msg.starts_with("notes.folder") {
            return Some(Field::NotesFolder);
        }
        if msg.starts_with("calendar.") {
            return Some(Field::CalendarFile);
        }
        if let Some(rest) = msg.strip_prefix("models.") {
            let end = rest.find(['.', ':']).unwrap_or(rest.len());
            let i = model(&rest[..end])?;
            let tail = &rest[end..];
            let f = if tail.starts_with(".base_url") {
                MField::BaseUrl
            } else if tail.starts_with(".model") {
                MField::Model
            } else if tail.contains("max_output_tokens") {
                MField::MaxOutput
            } else if tail.contains("temperature") {
                MField::Temperature
            } else if tail.contains("timeout_secs") {
                MField::Timeout
            } else {
                MField::Id
            };
            return Some(Field::Model(i, f));
        }
        if let Some(rest) = msg.strip_prefix("mcp_servers.") {
            let end = rest.find(['.', ':']).unwrap_or(rest.len());
            let i = server(&rest[..end])?;
            let f = if rest[end..].contains("url") {
                SField::Url
            } else {
                SField::Id
            };
            return Some(Field::Server(i, f));
        }
        msg.starts_with("app.character").then_some(Field::Character)
    }

    /// What Save must do in Credential Manager. `typed(field)` says whether the
    /// user typed something into that password field. Credential names are
    /// derived from ids, so a renamed profile's key moves with it.
    pub fn secret_ops(&self, typed: &dyn Fn(Field) -> bool) -> Vec<SecretOp> {
        let mut moves = Vec::new();
        let mut stores = Vec::new();
        let mut deletes: Vec<String> = self.removed_refs.clone();
        // Names that hold a key after Save: never deleted.
        let mut keep: Vec<String> = Vec::new();
        let items = self
            .models
            .iter()
            .enumerate()
            .map(|(i, m)| {
                (
                    Field::Model(i, MField::ApiKey),
                    model_credential_ref(m.id.trim()),
                    m.key,
                    &m.old_ref,
                )
            })
            .chain(
                self.servers
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| !s.is_local())
                    .map(|(i, s)| {
                        (
                            Field::Server(i, SField::Token),
                            mcp_credential_ref(s.id.trim()),
                            s.token,
                            &s.old_ref,
                        )
                    }),
            );
        let cal = &self.companion.calendar;
        let cal_old = (cal.link != KeyState::Missing).then(|| CALENDAR_CREDENTIAL.to_string());
        let items = items.chain([(
            Field::CalendarLink,
            CALENDAR_CREDENTIAL.to_string(),
            cal.link,
            &cal_old,
        )]);
        for (field, name, state, old) in items {
            if typed(field) {
                stores.push(SecretOp::Store {
                    name: name.clone(),
                    field,
                });
                keep.push(name.clone());
                if let Some(o) = old.as_ref().filter(|o| **o != name) {
                    deletes.push(o.clone());
                }
                continue;
            }
            match (state, old) {
                (KeyState::Remove, Some(o)) => deletes.push(o.clone()),
                (KeyState::Stored, Some(o)) if *o != name => {
                    moves.push(SecretOp::Move {
                        from: o.clone(),
                        to: name.clone(),
                    });
                    keep.push(name);
                }
                (KeyState::Stored, _) => keep.push(name),
                _ => {}
            }
        }
        let mut out = moves;
        out.extend(stores);
        let mut seen = Vec::new();
        for d in deletes {
            if !keep.contains(&d) && !seen.contains(&d) {
                seen.push(d.clone());
                out.push(SecretOp::Delete(d));
            }
        }
        out
    }
}

/// A config error on one line, for the settings banner, the startup message
/// and the log. TOML parse errors quote the offending line under a caret
/// diagram; that quote is dropped, because the line may hold a secret someone
/// pasted into config.toml by mistake.
pub fn condense_config_error(msg: &str) -> String {
    let diagram = |l: &str| {
        let t = l.trim_start();
        t.starts_with('|')
            || t.starts_with('^')
            || t.split_once('|').is_some_and(|(n, _)| {
                !n.trim().is_empty() && n.trim().chars().all(|c| c.is_ascii_digit())
            })
    };
    let parts: Vec<&str> = msg
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !diagram(l))
        .collect();
    parts
        .join(" - ")
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../../config.example.toml");

    #[test]
    fn a_portrait_is_the_idle_animation() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/walrus");
        let pack = littleguy_character::CharacterPack::load(&dir).unwrap();
        let p = Portrait::of(&pack);
        assert_eq!((p.w, p.h), (32, 32));
        let idle = pack.animation(littleguy_character::AnimationName::Idle);
        assert_eq!(p.frames.len(), idle.frames.len());
        assert_eq!(p.frame_ms, idle.frame_ms);
        assert!(p.frames.iter().all(|f| f.len() == 32 * 32));
        // Premultiplied: no pixel is brighter than its alpha.
        for px in p.frames.iter().flatten() {
            let a = px >> 24;
            assert!([16, 8, 0].iter().all(|sh| (px >> sh) & 0xff <= a));
        }
        assert_eq!(p.greeting, "Ahoy! Need a flipper?");
    }

    fn companion() -> CompanionForm {
        CompanionForm {
            characters: vec![("walrus".into(), "Walrus".into())],
            portraits: Vec::new(),
            character: 0,
            hotkey: littleguy_core::hotkey::DEFAULT_HOTKEY.into(),
            screen_hotkey: littleguy_core::hotkey::DEFAULT_SCREEN_HOTKEY.into(),
            quiet: false,
            reduced_motion: false,
            text_size: 0,
            windows_text_size: 100,
            always_on_top: true,
            hide_in_fullscreen: true,
            launch_at_login: false,
            check_updates: true,
            limits: Default::default(),
            workspace: ("ws-1".into(), "General".into()),
            memories: Vec::new(),
            cheats: CheatsForm::default(),
            notes: NotesForm {
                recap: true,
                own: "C:\\lg-own".into(),
                ..NotesForm::default()
            },
            mail: MailForm::default(),
            calendar: CalendarForm::default(),
            teams: TeamsForm::default(),
        }
    }

    fn base() -> AppConfig {
        AppConfig::parse(EXAMPLE).unwrap()
    }

    fn none(_: &str) -> bool {
        false
    }

    #[test]
    fn outlook_mail_per_workspace() {
        let cfg = base();
        let servers = cfg.mcp_servers.len();
        let mut f = Form::from_config(&cfg, &none, companion());
        assert!(!f.companion.mail.here);
        f.companion.mail.here = true;
        let e = f.to_config(&cfg).unwrap_err();
        assert!(e.message.contains("little-guy-mail.exe"), "{}", e.message);
        f.companion.mail.exe = Some("C:\\Apps\\little-guy-mail.exe".into());
        let on = f.to_config(&cfg).unwrap();
        assert_eq!(on.mcp_servers.len(), servers + 1);
        assert!(crate::mail::on_in(&on.mcp_servers, "ws-1"));
        // Its own switch, not a card among the tool servers.
        let again = Form::from_config(&on, &none, companion());
        assert!(again.companion.mail.here);
        assert_eq!(again.servers.len(), servers);
        let mut off = again.clone();
        off.companion.mail.here = false;
        let gone = off.to_config(&on).unwrap().mcp_servers;
        assert_eq!(gone.len(), servers);
        assert!(gone.iter().all(|s| s.id != crate::mail::ID));
    }

    #[test]
    fn calendar_link_and_file() {
        let cfg = base();
        let mut f = Form::from_config(&cfg, &none, companion());
        assert_eq!(f.to_config(&cfg).unwrap().calendar, cfg.calendar);
        // A typed link is stored; nothing else is done with it here.
        f.companion.calendar.on = true;
        let ops = f.secret_ops(&|fld| fld == Field::CalendarLink);
        assert_eq!(
            ops,
            vec![SecretOp::Store {
                name: CALENDAR_CREDENTIAL.into(),
                field: Field::CalendarLink
            }]
        );
        let out = f.to_config(&cfg).unwrap();
        assert!(out.calendar.on);
        assert_eq!(out.calendar.file, None);
        // Kept, then forgotten.
        f.companion.calendar.link = KeyState::Stored;
        assert!(f.secret_ops(&|_| false).is_empty());
        f.companion.calendar.link = KeyState::Remove;
        assert_eq!(
            f.secret_ops(&|_| false),
            vec![SecretOp::Delete(CALENDAR_CREDENTIAL.into())]
        );
        // A file must be one; a link never goes in the file's box.
        let dir = std::env::temp_dir().join(format!("lg-cal-form-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ics = dir.join("work.ics");
        std::fs::write(&ics, "BEGIN:VCALENDAR").unwrap();
        f.companion.calendar.file = ics.display().to_string();
        assert_eq!(f.to_config(&cfg).unwrap().calendar.file, Some(ics.clone()));
        for bad in ["https://example.com/a.ics", "webcal://x/y", "nope.ics"] {
            f.companion.calendar.file = bad.into();
            let e = f.to_config(&cfg).unwrap_err();
            assert_eq!(e.field, Some(Field::CalendarFile), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn teams_is_experimental_and_checked() {
        let cfg = base();
        let servers = cfg.mcp_servers.len();
        let mut f = Form::from_config(&cfg, &none, companion());
        f.companion.teams.here = true;
        f.companion.teams.exe = Some("C:\\Apps\\little-guy-teams.exe".into());
        assert_eq!(
            f.to_config(&cfg).unwrap_err().field,
            Some(Field::TeamsClient)
        );
        f.companion.teams.client_id = " 0F1E2D3C-4B5A-6978-8796-A5B4C3D2E1F0 ".into();
        f.companion.teams.tenant = "bad/tenant".into();
        assert_eq!(
            f.to_config(&cfg).unwrap_err().field,
            Some(Field::TeamsTenant)
        );
        f.companion.teams.tenant = String::new();
        let on = f.to_config(&cfg).unwrap();
        let t = on
            .mcp_servers
            .iter()
            .find(|s| s.id == "teams-chats")
            .unwrap();
        assert_eq!(
            t.env["LG_TEAMS_CLIENT_ID"],
            "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"
        );
        assert_eq!(t.env["LG_TEAMS_TENANT"], "organizations");
        let again = Form::from_config(&on, &none, companion());
        assert!(again.companion.teams.here);
        assert_eq!(again.companion.teams.tenant, "");
        assert_eq!(again.servers.len(), servers, "not a card among the servers");
        let mut off = again.clone();
        off.companion.teams.here = false;
        let gone = off.to_config(&on).unwrap();
        assert!(gone.mcp_servers.iter().all(|s| s.id != "teams-chats"));
    }

    #[test]
    fn notes_folder() {
        let cfg = base();
        let mut f = Form::from_config(&cfg, &none, companion());
        assert_eq!(f.to_config(&cfg).unwrap().notes, cfg.notes);
        f.companion.notes.on = true;
        f.companion.notes.folder = "C:\\Notes".into();
        let out = f.to_config(&cfg).unwrap();
        assert!(out.notes.on);
        assert_eq!(out.notes.folder, Some("C:\\Notes".into()));
        // The usual one isn't written down.
        let usual = crate::notes::default_folder().unwrap();
        f.companion.notes.folder = usual.display().to_string();
        assert_eq!(f.to_config(&out).unwrap().notes.folder, None);
        f.companion.notes.folder = "notes".into();
        let e = f.to_config(&cfg).unwrap_err();
        assert_eq!(e.field, Some(Field::NotesFolder));
        f.companion.notes.on = false;
        assert!(f.to_config(&cfg).is_ok());
    }

    #[test]
    fn round_trips_with_derived_credential_names() {
        let cfg = base();
        let f = Form::from_config(&cfg, &none, companion());
        assert_eq!(f.selected, Some(0));
        let out = f.to_config(&cfg).unwrap();
        let mut want = cfg.clone();
        want.models[0].credential_ref = Some("LittleGuy/model/work".into());
        want.mcp_servers[0].credential_ref = Some("LittleGuy/mcp/jira".into());
        // Saving names the chat profile explicitly (it was the implicit first).
        want.app.chat_model = Some("work".into());
        assert_eq!(out, want);
    }

    #[test]
    fn companion_choices_go_to_config_but_db_settings_stay_as_loaded() {
        let mut cfg = base();
        cfg.app.quiet_mode = true;
        let mut c = companion();
        c.always_on_top = false;
        c.hide_in_fullscreen = false;
        c.quiet = false;
        let f = Form::from_config(&cfg, &none, c);
        let out = f.to_config(&cfg).unwrap();
        assert!(!out.app.always_on_top && !out.app.hide_in_fullscreen);
        assert!(
            out.app.quiet_mode,
            "quiet mode is the database's, not the form's"
        );
        assert_eq!(out.app.character, "walrus");
    }

    #[test]
    fn local_servers_are_kept_verbatim_and_not_removable() {
        let mut cfg = base();
        let mut gh = cfg.mcp_servers[0].clone();
        gh.id = "gh".into();
        gh.transport = McpTransport::Stdio;
        gh.url = None;
        gh.command = Some(vec!["gh-mcp.exe".into(), "--read-only".into()]);
        gh.enabled = true;
        gh.credential_ref = Some("LittleGuy/gh-token".into());
        cfg.mcp_servers.push(gh);
        let mut f = Form::from_config(&cfg, &|_| true, companion());
        assert!(f.servers[1].is_local());
        f.remove_server(1);
        assert_eq!(f.servers.len(), 2);
        let out = f.to_config(&cfg).unwrap();
        assert_eq!(out.mcp_servers[1], cfg.mcp_servers[1]);
        // And no secret work is planned for it.
        assert!(f
            .secret_ops(&|_| false)
            .iter()
            .all(|op| !format!("{op:?}").contains("gh-token")));
    }

    #[test]
    fn bad_numbers_name_their_field() {
        let cfg = base();
        let mut f = Form::from_config(&cfg, &none, companion());
        f.models[0].context_tokens = "lots".into();
        let e = f.to_config(&cfg).unwrap_err();
        assert_eq!(e.field, Some(Field::Model(0, MField::Context)));
        f.models[0].context_tokens = "8192".into();
        f.models[0].temperature = "warm".into();
        let e = f.to_config(&cfg).unwrap_err();
        assert_eq!(e.field, Some(Field::Model(0, MField::Temperature)));
    }

    #[test]
    fn validation_errors_name_their_field() {
        let cfg = base();
        let mut f = Form::from_config(&cfg, &none, companion());
        let check = |f: &Form, want: Field| {
            let e = f.to_config(&cfg).unwrap_err();
            assert_eq!(e.field, Some(want), "{}", e.message);
        };
        f.models[0].base_url = "http://gw.example.invalid/v1".into();
        check(&f, Field::Model(0, MField::BaseUrl));
        f.models[0].base_url = "https://gw.example.invalid/v1".into();
        f.models[0].model = " ".into();
        check(&f, Field::Model(0, MField::Model));
        f.models[0].model = "m".into();
        f.models[0].max_output_tokens = "999999".into();
        check(&f, Field::Model(0, MField::MaxOutput));
        f.models[0].max_output_tokens = "1024".into();
        f.models[0].temperature = "3".into();
        check(&f, Field::Model(0, MField::Temperature));
        f.models[0].temperature = "0.5".into();
        f.models[0].timeout_secs = "0".into();
        check(&f, Field::Model(0, MField::Timeout));
        f.models[0].timeout_secs = "60".into();
        f.models[0].id = "Not Valid".into();
        check(&f, Field::Model(0, MField::Id));
        f.models[0].id = "work".into();
        let i = f.add_model();
        f.models[i].id = "work".into();
        f.models[i].base_url = "https://b.invalid".into();
        f.models[i].model = "m".into();
        check(&f, Field::Model(1, MField::Id)); // the repeat, not the original
        f.remove_model(1);
        f.servers[0].url = "ftp://x".into();
        check(&f, Field::Server(0, SField::Url));
        f.servers[0].url = "https://mcp.invalid".into();
        f.servers[0].id = "".into();
        check(&f, Field::Server(0, SField::Id));
    }

    #[test]
    fn chat_profile_flows_through() {
        let cfg = base();
        let mut f = Form::from_config(&cfg, &none, companion());
        // Unset in the file: the first profile is the chat profile.
        assert!(f.models[0].chat);
        let out = f.to_config(&cfg).unwrap();
        assert_eq!(out.app.chat_model.as_deref(), Some(f.models[0].id.as_str()));
        // A new profile is not the chat profile when one exists already.
        let i = f.add_model();
        assert!(!f.models[i].chat);
        // None ticked: nothing written, and the app falls back to the first.
        f.models[0].chat = false;
        f.remove_model(i);
        let out = f.to_config(&cfg).unwrap();
        assert_eq!(out.app.chat_model, None);
    }

    #[test]
    fn allow_http_flows_through() {
        let cfg = base();
        let mut f = Form::from_config(&cfg, &none, companion());
        f.models[0].allow_http = true;
        f.models[0].base_url = "http://192.168.0.50:8080/v1".into();
        let out = f.to_config(&cfg).unwrap();
        assert!(out.models[0].allow_http);
        f.models[0].allow_http = false;
        let e = f.to_config(&cfg).unwrap_err();
        assert_eq!(e.field, Some(Field::Model(0, MField::BaseUrl)));
    }

    #[test]
    fn hotkey_and_images_flow_through() {
        let cfg = base();
        let mut f = Form::from_config(&cfg, &none, companion());
        f.companion.hotkey = "ctrl + shift + l".into();
        f.models[0].supports_images = true;
        let out = f.to_config(&cfg).unwrap();
        assert_eq!(out.app.hotkey, "Ctrl+Shift+L");
        assert!(out.models[0].supports_images);
        f.companion.hotkey = "   ".into();
        assert_eq!(f.to_config(&cfg).unwrap().app.hotkey, "off");
        f.companion.hotkey = "Shift+A".into();
        let e = f.to_config(&cfg).unwrap_err();
        assert_eq!(e.field, Some(Field::Hotkey));
        assert!(e.message.starts_with("Chat hotkey:"), "{}", e.message);
    }

    #[test]
    fn memory_changes_are_only_what_changed() {
        let row = |id: &str, pinned, pin, forget| MemoryRow {
            id: id.into(),
            seq: 1,
            text: "t".into(),
            pinned,
            by_model: false,
            pin,
            forget,
        };
        let rows = [
            row("a", true, true, false),
            row("b", false, true, false),
            row("c", true, false, false),
            row("d", true, false, true),
        ];
        assert_eq!(
            memory_changes(&rows),
            vec![
                MemoryChange::Pin {
                    id: "b".into(),
                    pinned: true
                },
                MemoryChange::Pin {
                    id: "c".into(),
                    pinned: false
                },
                MemoryChange::Forget { id: "d".into() },
            ]
        );
    }

    #[test]
    fn screen_hotkey_flows_through_and_is_checked() {
        let cfg = base();
        let mut f = Form::from_config(&cfg, &none, companion());
        f.companion.screen_hotkey = "win + shift + k".into();
        assert_eq!(f.to_config(&cfg).unwrap().app.screen_hotkey, "Shift+Win+K");
        f.companion.screen_hotkey = String::new();
        assert_eq!(f.to_config(&cfg).unwrap().app.screen_hotkey, "off");
        f.companion.screen_hotkey = "S".into();
        let e = f.to_config(&cfg).unwrap_err();
        assert_eq!(e.field, Some(Field::ScreenHotkey));
        assert!(e.message.starts_with("Screen hotkey:"), "{}", e.message);
        // The same keys as the chat's: the config says no, at that field.
        f.companion.screen_hotkey = f.companion.hotkey.clone();
        let e = f.to_config(&cfg).unwrap_err();
        assert_eq!(e.field, Some(Field::ScreenHotkey), "{}", e.message);
    }

    #[test]
    fn new_items_get_unique_ids_and_safe_defaults() {
        let mut f = Form::from_config(&AppConfig::default(), &none, companion());
        assert_eq!(f.selected, None);
        let a = f.add_model();
        let b = f.add_model();
        assert_eq!(
            (f.models[a].id.as_str(), f.models[b].id.as_str()),
            ("profile", "profile-2")
        );
        assert_eq!(f.selected, Some(b));
        let s = f.add_server();
        assert!(!f.servers[s].enabled, "new servers start off");
        f.remove_model(b);
        assert_eq!(f.selected, Some(0));
        f.remove_model(0);
        assert_eq!(f.selected, None);
    }

    // ---- Credential Manager planning ----

    fn stored(cfg: &AppConfig) -> Form {
        Form::from_config(cfg, &|_| true, companion())
    }

    #[test]
    fn nothing_changed_means_no_vault_writes() {
        let mut cfg = base();
        cfg.models[0].credential_ref = Some("LittleGuy/model/work".into());
        cfg.mcp_servers[0].credential_ref = Some("LittleGuy/mcp/jira".into());
        assert!(stored(&cfg).secret_ops(&|_| false).is_empty());
        // Nothing stored at all: nothing to do either.
        assert!(Form::from_config(&cfg, &none, companion())
            .secret_ops(&|_| false)
            .is_empty());
    }

    #[test]
    fn old_style_names_move_to_the_derived_name() {
        let f = stored(&base()); // credential_ref = "LittleGuy/work" in the example
        let ops = f.secret_ops(&|_| false);
        assert_eq!(
            ops,
            vec![
                SecretOp::Move {
                    from: "LittleGuy/work".into(),
                    to: "LittleGuy/model/work".into()
                },
                SecretOp::Move {
                    from: "LittleGuy/jira".into(),
                    to: "LittleGuy/mcp/jira".into()
                },
            ]
        );
    }

    #[test]
    fn typed_key_is_stored_and_replaces_an_old_name() {
        let f = stored(&base());
        let key = Field::Model(0, MField::ApiKey);
        let ops = f.secret_ops(&|fld| fld == key);
        assert!(ops.contains(&SecretOp::Store {
            name: "LittleGuy/model/work".into(),
            field: key
        }));
        assert!(ops.contains(&SecretOp::Delete("LittleGuy/work".into())));
    }

    #[test]
    fn remove_key_deletes_and_typing_wins_over_remove() {
        let mut cfg = base();
        cfg.models[0].credential_ref = Some("LittleGuy/model/work".into());
        let mut f = stored(&cfg);
        f.models[0].key = KeyState::Remove;
        let ops = f.secret_ops(&|_| false);
        assert!(ops.contains(&SecretOp::Delete("LittleGuy/model/work".into())));
        let key = Field::Model(0, MField::ApiKey);
        let ops = f.secret_ops(&|fld| fld == key);
        assert!(ops.contains(&SecretOp::Store {
            name: "LittleGuy/model/work".into(),
            field: key
        }));
        assert!(!ops.iter().any(|o| matches!(o, SecretOp::Delete(_))));
    }

    #[test]
    fn removed_items_lose_their_keys() {
        let mut cfg = base();
        cfg.mcp_servers[0].credential_ref = Some("LittleGuy/mcp/jira".into());
        let mut f = stored(&cfg);
        f.remove_server(0);
        let ops = f.secret_ops(&|_| false);
        assert!(ops.contains(&SecretOp::Delete("LittleGuy/mcp/jira".into())));
    }

    #[test]
    fn rename_then_reuse_the_old_name_never_deletes_the_new_key() {
        let mut cfg = base();
        cfg.models[0].credential_ref = Some("LittleGuy/model/work".into());
        cfg.mcp_servers.clear();
        let mut f = stored(&cfg);
        f.models[0].id = "old-work".into();
        let i = f.add_model();
        f.models[i].id = "work".into();
        let typed = Field::Model(i, MField::ApiKey);
        let ops = f.secret_ops(&|fld| fld == typed);
        assert_eq!(
            ops,
            vec![
                SecretOp::Move {
                    from: "LittleGuy/model/work".into(),
                    to: "LittleGuy/model/old-work".into()
                },
                SecretOp::Store {
                    name: "LittleGuy/model/work".into(),
                    field: typed
                },
            ]
        );
    }

    #[test]
    fn condensed_config_errors_drop_the_quoted_line() {
        let e =
            AppConfig::parse("[app]\ncharacter = \"walrus\"\napi_key = \"sk-not-a-real-key\"\n")
                .expect_err("unknown keys are refused")
                .to_string();
        assert!(
            e.contains("sk-not-a-real-key"),
            "the raw error quotes the line: {e}"
        );
        let short = condense_config_error(&e);
        assert!(!short.contains("sk-not-a-real-key"), "{short}");
        assert!(!short.contains('\n'));
        assert!(short.contains("line 3"), "{short}");
        assert!(short.contains("unknown field"), "{short}");
        assert_eq!(condense_config_error("plain message."), "plain message");
    }

    #[test]
    fn the_workspace_box_adds_and_removes_only_this_workspace() {
        let mut cfg = base();
        cfg.mcp_servers[0].workspaces = vec!["ws-2".into()];
        let mut f = Form::from_config(&cfg, &none, companion());
        assert!(!f.servers[0].here);
        f.servers[0].here = true;
        f.servers[0].allow_reads = true;
        let out = f.to_config(&cfg).unwrap();
        assert_eq!(out.mcp_servers[0].workspaces, vec!["ws-2", "ws-1"]);
        assert!(out.mcp_servers[0].allow_reads);
        let mut f = Form::from_config(&out, &none, companion());
        assert!(f.servers[0].here);
        f.servers[0].here = false;
        let out = f.to_config(&out).unwrap();
        assert_eq!(out.mcp_servers[0].workspaces, vec!["ws-2"]);
    }

    #[test]
    fn ask_again_drops_only_the_tools_shown() {
        let mut cfg = base();
        cfg.mcp_servers[0].always_allow = vec!["create_issue".into(), "add_comment".into()];
        let mut f = Form::from_config(&cfg, &none, companion());
        assert_eq!(f.servers[0].always, ["create_issue", "add_comment"]);
        // Untouched, they stay.
        let out = f.to_config(&cfg).unwrap();
        assert_eq!(
            out.mcp_servers[0].always_allow,
            cfg.mcp_servers[0].always_allow
        );
        // A card always allowed another one while Settings was open.
        let mut now = cfg.clone();
        now.mcp_servers[0].always_allow.push("send_message".into());
        f.servers[0].ask_again = true;
        let out = f.to_config(&now).unwrap();
        assert_eq!(out.mcp_servers[0].always_allow, ["send_message"]);
    }

    #[test]
    fn local_servers_can_ask_again_and_keep_card_changes() {
        let mut cfg = base();
        let mut gh = cfg.mcp_servers[0].clone();
        gh.id = "gh".into();
        gh.transport = McpTransport::Stdio;
        gh.url = None;
        gh.command = Some(vec!["gh-mcp.exe".into()]);
        gh.always_allow = vec!["create_issue".into()];
        cfg.mcp_servers.push(gh);
        let mut f = Form::from_config(&cfg, &none, companion());
        let mut now = cfg.clone();
        now.mcp_servers[1].always_allow.push("add_comment".into());
        assert_eq!(
            f.to_config(&now).unwrap().mcp_servers[1].always_allow,
            ["create_issue", "add_comment"]
        );
        f.servers[1].ask_again = true;
        assert_eq!(
            f.to_config(&now).unwrap().mcp_servers[1].always_allow,
            ["add_comment"]
        );
    }

    #[test]
    fn limits_flow_through() {
        let cfg = base();
        let mut c = companion();
        c.limits.tool_steps = 20;
        c.limits.call_seconds = 600;
        let f = Form::from_config(&cfg, &none, c);
        let out = f.to_config(&cfg).unwrap();
        assert_eq!((out.limits.tool_steps, out.limits.call_seconds), (20, 600));
        assert!(out.validate().is_ok());
    }
}
