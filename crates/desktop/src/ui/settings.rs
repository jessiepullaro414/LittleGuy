//! The settings window, opened from the chat's gear and the tray's
//! "Settings..." item. One instance; opening it again brings it to the front.
//!
//! Same visual language as the chat bubble: a borderless DWM-rounded popup, a
//! drawn header with a close button, drawn section headings and labels, and
//! native controls for input (EDIT, password EDIT, checkbox, combobox) on
//! drawn rounded field backgrounds. Buttons are owner-drawn native buttons, so
//! Tab, Space and Enter work. The character is picked from a grid of
//! owner-drawn portrait tiles, one group in the Tab order: the selected tile
//! is the tab stop, arrow keys move between tiles and select them (like radio
//! buttons), and the selected tile plays its idle animation. The middle part scrolls; it is a child window
//! (`WS_EX_CONTROLPARENT`) so the controls are clipped by it.
//!
//! State is a thread-local `RefCell`, borrowed with `try_borrow_mut`. Messages
//! that can arrive mid-borrow (control colours, owner-draw) are handled from
//! thread-local cells. Save and everything that talks to the app or to
//! Credential Manager runs with the borrow released.
//!
//! Secrets: a password field's text is read only when Save stores it, then the
//! control is cleared and the buffer overwritten (`super::take_secret`); it is
//! wrapped in `Secret` and dropped when Save returns. Nothing here logs a value.

use super::form::{
    CompanionForm, Field, Form, FormError, KeyState, MField, Portrait, SField, SecretOp, ServerForm,
};
use super::gfx::{
    self, col, draw_icon, draw_text, inset, metrics, rect, rrect, Gfx, Theme, ICON_CHECK,
    ICON_CHEVRON_DOWN, ICON_CLOSE, ICON_INFO, ICON_WARNING,
};
use super::{colorref, lparam_pt};
use crate::geometry::Rect;
use littleguy_core::config::{AppConfig, LimitsSection};
use littleguy_core::credentials;
use littleguy_rewards::CHEATS;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("LittleGuySettings");
const BODY_CLASS: PCWSTR = w!("LittleGuySettingsBody");

// ---- metrics (DIP) ------------------------------------------------------------
pub const W: f32 = 560.0;
/// Taller content scrolls.
pub const MAX_H: f32 = 620.0;
const HEADER_H: f32 = 52.0;
const FOOTER_H: f32 = 64.0;
const PAD_X: f32 = 24.0;
const FIELD_X: f32 = 160.0;
const FIELD_R: f32 = W - PAD_X;
const FIELD_H: f32 = 32.0;
const ROW_GAP: f32 = 10.0;
const CHECK_H: f32 = 28.0;
const BOX: f32 = 20.0;
const LINK_W: f32 = 96.0;
const CARD_PAD: f32 = 12.0;
const BANNER_MARGIN: f32 = 16.0;
const LINE_STEP: f32 = 40.0;
/// Right edge of the body kept for the scroll thumb.
const THUMB_COL: f32 = 10.0;

const BASE_URL_CUE: &str = "https://your-approved-gateway/v1";
const MCP_URL_CUE: &str = "https://your-approved-mcp-endpoint";
const STORED_CUE: &str = "Stored in Windows Credential Manager";
const REMOVE_CUE: &str = "Will be removed when you save";
const ICS_CUE: &str = "an .ics file on this computer";

/// Control flags kept in each control's GWLP_USERDATA, so the stateless
/// colour and owner-draw handlers know how to paint it.
const F_CARD: isize = 1;
const F_PRIMARY: isize = 2;
const F_LINK: isize = 4;
/// A character tile; its index is kept above the flag bits (`<< 8`).
const F_TILE: isize = 8;

/// Character tiles: columns, height and gap (DIP).
const TILE_COLS: usize = 4;
const TILE_H: f32 = 132.0;
const TILE_GAP: f32 = 10.0;
/// The selected tile's idle animation timer (on the outer window).
const ANIM_TIMER: usize = 7;

// ---- controls -------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MCtl {
    Id,
    BaseUrl,
    Model,
    Key,
    RemoveKey,
    Context,
    MaxOut,
    Temp,
    Timeout,
    Tools,
    Streaming,
    AllowHttp,
    Images,
    Chat,
    Test,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SCtl {
    Id,
    Url,
    Enabled,
    Token,
    RemoveToken,
    Remove,
    Here,
    Reads,
    SignIn,
    /// "Ask again" for the tools that run without asking.
    AskAgain,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ctl {
    ProfileCombo,
    AddProfile,
    RemoveProfile,
    M(usize, MCtl),
    S(usize, SCtl),
    AddServer,
    MailHere,
    TeamsHere,
    TeamsClient,
    TeamsTenant,
    EditInstructions,
    NotesOn,
    NotesFolder,
    NotesBrowse,
    NotesRecap,
    NotesOpen,
    CalOn,
    CalLink,
    /// "Forget link" / "Keep link".
    CalForget,
    CalFile,
    CalBrowse,
    /// A character tile, by index into `CompanionForm::characters`.
    Char(usize),
    /// A memory's Pin/Unpin and Forget/Keep, by index into
    /// `CompanionForm::memories`.
    MemPin(usize),
    MemForget(usize),
    Hotkey,
    ScreenHotkey,
    TextSize,
    Quiet,
    Reduced,
    OnTop,
    HideFs,
    Login,
    Updates,
    /// Where cheat codes are typed, and the button that tries one.
    Cheat,
    CheatEnter,
    /// A found cheat code's box, by index into `CHEATS`.
    CheatOn(usize),
    /// A tool limit's choice, by index into [`LIMITS`].
    Limit(usize),
}

const TEAMS_CLIENT_CUE: &str = "From your app registration";
const TEAMS_TENANT_CUE: &str = "Directory (tenant) ID, or your company's domain";

pub fn ctl_for_field(f: Field) -> Ctl {
    match f {
        Field::Model(i, m) => Ctl::M(
            i,
            match m {
                MField::Id => MCtl::Id,
                MField::BaseUrl => MCtl::BaseUrl,
                MField::Model => MCtl::Model,
                MField::ApiKey => MCtl::Key,
                MField::Context => MCtl::Context,
                MField::MaxOutput => MCtl::MaxOut,
                MField::Temperature => MCtl::Temp,
                MField::Timeout => MCtl::Timeout,
            },
        ),
        Field::Server(i, s) => Ctl::S(
            i,
            match s {
                SField::Id => SCtl::Id,
                SField::Url => SCtl::Url,
                SField::Token => SCtl::Token,
            },
        ),
        Field::Character => Ctl::Char(0),
        Field::Hotkey => Ctl::Hotkey,
        Field::ScreenHotkey => Ctl::ScreenHotkey,
        Field::NotesFolder => Ctl::NotesFolder,
        Field::CalendarLink => Ctl::CalLink,
        Field::CalendarFile => Ctl::CalFile,
        Field::TeamsClient => Ctl::TeamsClient,
        Field::TeamsTenant => Ctl::TeamsTenant,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FieldKind {
    Edit,
    Password,
    Combo,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonStyle {
    Primary,
    Secondary,
    Link,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tone {
    Text,
    Muted,
}

/// Something the body draws, in content coordinates (before scrolling).
enum Item {
    Text {
        x: f32,
        y: f32,
        layout: IDWriteTextLayout,
        tone: Tone,
    },
    Card(D2D_RECT_F),
    /// A field background; the native control sits inside it.
    Field {
        ctl: Ctl,
        rect: D2D_RECT_F,
        kind: FieldKind,
    },
    /// A native checkbox at `boxr` with its drawn label; clicking the label toggles it.
    Check {
        ctl: Ctl,
        boxr: D2D_RECT_F,
        hit: D2D_RECT_F,
        label: IDWriteTextLayout,
        enabled: bool,
    },
    /// An owner-drawn character tile (drawn here only in snapshots).
    Tile {
        idx: usize,
        rect: D2D_RECT_F,
    },
    /// An owner-drawn native button (drawn here only in snapshots).
    Button {
        rect: D2D_RECT_F,
        label: String,
        style: ButtonStyle,
        enabled: bool,
    },
}

/// The body's content: what to draw and where each visible control goes.
pub struct Layout {
    items: Vec<Item>,
    /// Visible controls in Tab order, with their rects (content DIP).
    ctls: Vec<(Ctl, D2D_RECT_F)>,
    pub height: f32,
}

struct Lay<'a> {
    g: &'a Gfx,
    items: Vec<Item>,
    ctls: Vec<(Ctl, D2D_RECT_F)>,
    y: f32,
}

impl Lay<'_> {
    fn text(
        &mut self,
        s: &str,
        fmt: &IDWriteTextFormat,
        x: f32,
        y: f32,
        w: f32,
        tone: Tone,
    ) -> Result<f32> {
        let l = self.g.layout(s, fmt, w)?;
        let h = metrics(&l)?.height;
        self.items.push(Item::Text {
            x,
            y,
            layout: l,
            tone,
        });
        Ok(h)
    }

    fn section(&mut self, title: &str, note: Option<&str>) -> Result<()> {
        self.y += if self.y > 0.0 { 26.0 } else { 14.0 };
        let h = self.text(
            title,
            &self.g.heading,
            PAD_X,
            self.y,
            FIELD_R - PAD_X,
            Tone::Text,
        )?;
        self.y += h + 4.0;
        if let Some(n) = note {
            let h = self.text(
                n,
                &self.g.small,
                PAD_X,
                self.y,
                FIELD_R - PAD_X,
                Tone::Muted,
            )?;
            self.y += h;
        }
        self.y += 12.0;
        Ok(())
    }

    /// A row label, vertically centred on a field-height row at the current y.
    fn label(&mut self, s: &str, row_h: f32) -> Result<()> {
        let l = self.g.layout(s, &self.g.label, FIELD_X - PAD_X - 10.0)?;
        let h = metrics(&l)?.height;
        self.items.push(Item::Text {
            x: PAD_X,
            y: self.y + (row_h - h) / 2.0,
            layout: l,
            tone: Tone::Text,
        });
        Ok(())
    }

    fn field(&mut self, ctl: Ctl, x: f32, w: f32, kind: FieldKind) {
        let r = rect(x, self.y, x + w, self.y + FIELD_H);
        self.items.push(Item::Field { ctl, rect: r, kind });
        self.ctls.push((ctl, r));
    }

    fn button(&mut self, ctl: Ctl, x: f32, w: f32, label: &str, style: ButtonStyle, enabled: bool) {
        let r = rect(x, self.y, x + w, self.y + FIELD_H);
        self.items.push(Item::Button {
            rect: r,
            label: label.into(),
            style,
            enabled,
        });
        self.ctls.push((ctl, r));
    }

    fn check(&mut self, ctl: Ctl, x: f32, row_h: f32, label: &str, enabled: bool) -> Result<f32> {
        let l = self
            .g
            .layout(label, &self.g.label, FIELD_R - x - BOX - 8.0)?;
        let m = metrics(&l)?;
        let cy = self.y + row_h / 2.0;
        let boxr = rect(x, cy - BOX / 2.0, x + BOX, cy + BOX / 2.0);
        let hit = rect(
            x,
            cy - row_h / 2.0,
            x + BOX + 8.0 + m.width + 4.0,
            cy + row_h / 2.0,
        );
        self.items.push(Item::Check {
            ctl,
            boxr,
            hit,
            label: l,
            enabled,
        });
        self.ctls.push((ctl, boxr));
        Ok(BOX + 8.0 + m.width)
    }

    fn row(&mut self) {
        self.y += FIELD_H + ROW_GAP;
    }

    fn labelled(&mut self, label: &str, ctl: Ctl, w: f32, kind: FieldKind) -> Result<()> {
        self.label(label, FIELD_H)?;
        self.field(ctl, FIELD_X, w, kind);
        self.row();
        Ok(())
    }
}

/// Lay out the body for a form. Text is measured with DirectWrite, so this
/// is rebuilt only when the structure changes (add, remove, select, key state).
pub fn build_layout(g: &Gfx, f: &Form) -> Result<Layout> {
    let full = FIELD_R - FIELD_X;
    let mut l = Lay {
        g,
        items: Vec::new(),
        ctls: Vec::new(),
        y: 0.0,
    };
    // ---- Model
    l.section(
        "Model",
        Some("An OpenAI-compatible endpoint. API keys are kept in Windows Credential Manager, never in config.toml."),
    )?;
    l.label("Profile", FIELD_H)?;
    l.field(Ctl::ProfileCombo, FIELD_X, 176.0, FieldKind::Combo);
    l.button(
        Ctl::AddProfile,
        FIELD_X + 184.0,
        68.0,
        "Add",
        ButtonStyle::Secondary,
        true,
    );
    l.button(
        Ctl::RemoveProfile,
        FIELD_X + 260.0,
        full - 260.0,
        "Remove",
        ButtonStyle::Secondary,
        f.selected.is_some(),
    );
    l.row();
    match f.selected.and_then(|i| f.models.get(i).map(|m| (i, m))) {
        None => {
            let h = l.text(
                "No model profiles yet. Press Add to set one up.",
                &g.small,
                FIELD_X,
                l.y - 4.0,
                full,
                Tone::Muted,
            )?;
            l.y += h + 6.0;
        }
        Some((i, m)) => {
            let c = |x| Ctl::M(i, x);
            l.labelled("Profile id", c(MCtl::Id), 176.0, FieldKind::Edit)?;
            l.labelled("Base URL", c(MCtl::BaseUrl), full, FieldKind::Edit)?;
            l.labelled("Model id", c(MCtl::Model), full, FieldKind::Edit)?;
            l.label("API key", FIELD_H)?;
            if m.key == KeyState::Missing {
                l.field(c(MCtl::Key), FIELD_X, full, FieldKind::Password);
            } else {
                l.field(
                    c(MCtl::Key),
                    FIELD_X,
                    full - LINK_W - 4.0,
                    FieldKind::Password,
                );
                let text = if m.key == KeyState::Stored {
                    "Remove key"
                } else {
                    "Keep key"
                };
                l.button(
                    c(MCtl::RemoveKey),
                    FIELD_R - LINK_W,
                    LINK_W,
                    text,
                    ButtonStyle::Link,
                    true,
                );
            }
            l.row();
            l.labelled("Context tokens", c(MCtl::Context), 120.0, FieldKind::Edit)?;
            l.labelled("Max output tokens", c(MCtl::MaxOut), 120.0, FieldKind::Edit)?;
            l.labelled("Temperature", c(MCtl::Temp), 120.0, FieldKind::Edit)?;
            l.labelled("Timeout (s)", c(MCtl::Timeout), 120.0, FieldKind::Edit)?;
            l.label("Capabilities", CHECK_H)?;
            let w = l.check(c(MCtl::Tools), FIELD_X, CHECK_H, "Supports tools", true)?;
            l.check(
                c(MCtl::Streaming),
                FIELD_X + (w + 28.0).max(150.0),
                CHECK_H,
                "Supports streaming",
                true,
            )?;
            l.y += CHECK_H + 2.0;
            l.check(
                c(MCtl::Images),
                FIELD_X,
                CHECK_H,
                "Supports images (screenshots with /clip)",
                true,
            )?;
            l.y += CHECK_H + 4.0;
            l.label("Chat", CHECK_H)?;
            l.check(
                c(MCtl::Chat),
                FIELD_X,
                CHECK_H,
                "Use this profile for chat",
                true,
            )?;
            l.y += CHECK_H + 4.0;
            l.label("Network", CHECK_H)?;
            l.check(
                c(MCtl::AllowHttp),
                FIELD_X,
                CHECK_H,
                "Allow plain HTTP on my local network",
                true,
            )?;
            l.y += CHECK_H;
            let h = l.text(
                "Only for private addresses like 192.168.x.x. Prompts are sent unencrypted.",
                &g.small,
                FIELD_X + BOX + 8.0,
                l.y - 3.0,
                full - BOX - 8.0,
                Tone::Muted,
            )?;
            l.y += h + 10.0;
            l.button(
                c(MCtl::Test),
                FIELD_X,
                210.0,
                "Test connection",
                ButtonStyle::Secondary,
                true,
            );
            l.row();
        }
    }

    // ---- Tool servers
    l.section(
        "Tool servers (MCP)",
        Some("Streamable HTTP servers. Tokens are kept in Windows Credential Manager. New servers start turned off."),
    )?;
    if f.servers.is_empty() {
        let h = l.text(
            "No tool servers yet.",
            &g.small,
            PAD_X,
            l.y - 4.0,
            full,
            Tone::Muted,
        )?;
        l.y += h + 8.0;
    }
    for (i, s) in f.servers.iter().enumerate() {
        let top = l.y;
        let card_at = l.items.len();
        l.y += CARD_PAD;
        match &s.fixed {
            Some(fixed) => {
                let exe = fixed
                    .command
                    .as_ref()
                    .and_then(|c| c.first())
                    .map(|c| {
                        std::path::Path::new(c)
                            .file_name()
                            .map_or(c.clone(), |n| n.to_string_lossy().into_owned())
                    })
                    .unwrap_or_default();
                let h = l.text(
                    &s.id,
                    &g.label,
                    PAD_X,
                    l.y,
                    FIELD_X - PAD_X - 10.0,
                    Tone::Text,
                )?;
                let state = if fixed.enabled { "on" } else { "off" };
                l.text(
                    &format!("Local program: {exe} ({state})"),
                    &g.label,
                    FIELD_X,
                    l.y,
                    full,
                    Tone::Text,
                )?;
                l.y += h + 2.0;
                let h = l.text(
                    "Local programs are set up in config.toml.",
                    &g.small,
                    FIELD_X,
                    l.y,
                    full,
                    Tone::Muted,
                )?;
                l.y += h;
                always_row(&mut l, i, s, full)?;
            }
            None => {
                let c = |x| Ctl::S(i, x);
                l.label("Server id", FIELD_H)?;
                l.field(c(SCtl::Id), FIELD_X, 176.0, FieldKind::Edit);
                l.check(c(SCtl::Enabled), FIELD_X + 192.0, FIELD_H, "Enabled", true)?;
                l.button(
                    c(SCtl::Remove),
                    FIELD_R - 72.0,
                    72.0,
                    "Remove",
                    ButtonStyle::Link,
                    true,
                );
                l.row();
                l.labelled("URL", c(SCtl::Url), full, FieldKind::Edit)?;
                l.label("Token", FIELD_H)?;
                if s.token == KeyState::Missing {
                    l.field(c(SCtl::Token), FIELD_X, full, FieldKind::Password);
                } else {
                    l.field(
                        c(SCtl::Token),
                        FIELD_X,
                        full - LINK_W - 4.0,
                        FieldKind::Password,
                    );
                    let text = if s.token == KeyState::Stored {
                        "Remove token"
                    } else {
                        "Keep token"
                    };
                    l.button(
                        c(SCtl::RemoveToken),
                        FIELD_R - LINK_W,
                        LINK_W,
                        text,
                        ButtonStyle::Link,
                        true,
                    );
                }
                l.y += FIELD_H + ROW_GAP;
                let ws = if f.companion.workspace.1.is_empty() {
                    "this workspace".to_string()
                } else {
                    format!("the {} workspace", f.companion.workspace.1)
                };
                l.check(
                    c(SCtl::Here),
                    FIELD_X,
                    CHECK_H,
                    &format!("Use in {ws}"),
                    true,
                )?;
                l.y += CHECK_H + 4.0;
                l.check(
                    c(SCtl::Reads),
                    FIELD_X,
                    CHECK_H,
                    "Let it read without asking",
                    true,
                )?;
                l.y += CHECK_H + 10.0;
                l.button(
                    c(SCtl::SignIn),
                    FIELD_X,
                    170.0,
                    sign_in_label(s),
                    ButtonStyle::Secondary,
                    s.saved,
                );
                l.y += FIELD_H;
                always_row(&mut l, i, s, full)?;
            }
        }
        l.y += CARD_PAD;
        l.items.insert(
            card_at,
            Item::Card(rect(PAD_X - CARD_PAD, top, FIELD_R + CARD_PAD, l.y)),
        );
        l.y += 10.0;
    }
    l.button(
        Ctl::AddServer,
        PAD_X - CARD_PAD,
        120.0,
        "Add server",
        ButtonStyle::Secondary,
        true,
    );
    l.row();

    // ---- Tool limits
    l.section(
        "Tool limits",
        Some("How far the model may go with its tools in one reply. Small local models do better with fewer, smaller results."),
    )?;
    for (i, spec) in LIMITS.iter().enumerate() {
        l.labelled(spec.label, Ctl::Limit(i), 220.0, FieldKind::Combo)?;
        let h = l.text(spec.help, &g.small, FIELD_X, l.y - 6.0, full, Tone::Muted)?;
        l.y += h + 10.0;
    }

    // ---- Outlook mail
    l.section(
        "Outlook mail and calendar",
        Some(match &f.companion.mail.exe {
            Some(_) => "Lets the model read your mail and calendar in classic Outlook on this computer: list, search and read, never send, answer, move or delete. What it reads goes to your model, so with a cloud model it leaves this computer.",
            None => "Lets the model read your mail and calendar in classic Outlook on this computer. little-guy-mail.exe isn't next to Little Guy, so this can't be turned on here; reinstalling Little Guy puts it back.",
        }),
    )?;
    l.check(
        Ctl::MailHere,
        FIELD_X,
        CHECK_H,
        &format!(
            "Read my Outlook mail and calendar in {}",
            f.companion.workspace.1
        ),
        f.companion.mail.exe.is_some() || f.companion.mail.here,
    )?;
    l.y += CHECK_H + 8.0;

    // ---- Teams (experimental)
    let teams = &f.companion.teams;
    l.section(
        "Teams chats (experimental)",
        Some(match &teams.exe {
            Some(_) => "Experimental: use at your own risk. Lets the model read your Teams chats through a Microsoft sign-in, with an app you register (docs/teams.md says how). Your workplace may not allow it. It only reads: it can't send, edit or react. What it reads goes to your model.",
            None => "Experimental: use at your own risk. little-guy-teams.exe isn't next to Little Guy, so this can't be turned on here; reinstalling Little Guy puts it back.",
        }),
    )?;
    l.check(
        Ctl::TeamsHere,
        FIELD_X,
        CHECK_H,
        &format!("Read my Teams chats in {}", f.companion.workspace.1),
        teams.exe.is_some() || teams.here,
    )?;
    l.y += CHECK_H + 8.0;
    l.label("App (client) ID", FIELD_H)?;
    l.field(Ctl::TeamsClient, FIELD_X, full, FieldKind::Edit);
    l.row();
    l.label("Directory", FIELD_H)?;
    l.field(Ctl::TeamsTenant, FIELD_X, full, FieldKind::Edit);
    l.row();

    // ---- Instructions
    l.section(
        "Instructions",
        Some("Standing instructions sent with every message, from AGENTS.md in Little Guy's data folder. Changes apply on your next message."),
    )?;
    l.button(
        Ctl::EditInstructions,
        PAD_X - CARD_PAD,
        170.0,
        "Edit instructions...",
        ButtonStyle::Secondary,
        true,
    );
    l.row();

    // ---- Memories
    memory_rows(&mut l, &f.companion, full)?;

    // ---- Notes
    l.section(
        "Notes",
        Some("A folder of Markdown files with what's been happening, what needs you, and what Little Guy has learned. You and other AI tools can read and edit them too. They're plain files, so anyone who can open the folder can read them."),
    )?;
    l.check(
        Ctl::NotesOn,
        FIELD_X,
        CHECK_H,
        "Keep notes in a folder",
        true,
    )?;
    l.y += CHECK_H + 8.0;
    l.label("Folder", FIELD_H)?;
    l.field(Ctl::NotesFolder, FIELD_X, full - 106.0, FieldKind::Edit);
    l.button(
        Ctl::NotesBrowse,
        FIELD_R - 96.0,
        96.0,
        "Browse...",
        ButtonStyle::Secondary,
        true,
    );
    l.row();
    l.check(
        Ctl::NotesRecap,
        FIELD_X,
        CHECK_H,
        "Let the model write up each chat",
        true,
    )?;
    l.y += CHECK_H;
    let h = l.text(
        "When a chat has been quiet for 5 minutes, the model notes what's worth keeping.",
        &g.small,
        FIELD_X + 26.0,
        l.y,
        full - 26.0,
        Tone::Muted,
    )?;
    l.y += h + 12.0;
    l.button(
        Ctl::NotesOpen,
        FIELD_X,
        130.0,
        "Open folder",
        ButtonStyle::Secondary,
        true,
    );
    l.row();

    // ---- Calendar
    l.section(
        "Calendar",
        Some("Your meetings in /agenda, /meetings and the notes, and a nudge before each, with its Teams, Zoom or Meet link. Little Guy reads the calendar every 15 minutes while this is on. Anyone with a calendar's link can read it, so the link is kept in Windows Credential Manager."),
    )?;
    l.check(
        Ctl::CalOn,
        FIELD_X,
        CHECK_H,
        "Show my meetings and nudge me before them",
        true,
    )?;
    l.y += CHECK_H + 8.0;
    let cal = &f.companion.calendar;
    l.label("Link", FIELD_H)?;
    if cal.link == KeyState::Missing {
        l.field(Ctl::CalLink, FIELD_X, full, FieldKind::Password);
    } else {
        l.field(
            Ctl::CalLink,
            FIELD_X,
            full - LINK_W - 4.0,
            FieldKind::Password,
        );
        let text = match cal.link {
            KeyState::Remove => "Keep link",
            _ => "Forget link",
        };
        l.button(
            Ctl::CalForget,
            FIELD_R - LINK_W,
            LINK_W,
            text,
            ButtonStyle::Link,
            true,
        );
    }
    l.row();
    l.label("Or a file", FIELD_H)?;
    l.field(Ctl::CalFile, FIELD_X, full - 106.0, FieldKind::Edit);
    l.button(
        Ctl::CalBrowse,
        FIELD_R - 96.0,
        96.0,
        "Browse...",
        ButtonStyle::Secondary,
        true,
    );
    l.row();
    let h = l.text(
        "The link: in Outlook on the web, Settings > Calendar > Shared calendars > Publish a calendar, then the ICS link. In Google Calendar, your calendar's settings > Secret address in iCal format.",
        &g.small,
        FIELD_X,
        l.y - 6.0,
        full,
        Tone::Muted,
    )?;
    l.y += h + 6.0;

    // ---- Companion
    l.section(
        "Companion",
        Some("Pick who keeps you company: click one, or use the arrow keys."),
    )?;
    let comp = &f.companion;
    let tw = (FIELD_R - PAD_X - TILE_GAP * (TILE_COLS - 1) as f32) / TILE_COLS as f32;
    for i in 0..comp.characters.len() {
        let (col, row) = ((i % TILE_COLS) as f32, (i / TILE_COLS) as f32);
        let x = PAD_X + col * (tw + TILE_GAP);
        let y = l.y + row * (TILE_H + TILE_GAP);
        let r = rect(x, y, x + tw, y + TILE_H);
        l.items.push(Item::Tile { idx: i, rect: r });
        l.ctls.push((Ctl::Char(i), r));
    }
    let rows = comp.characters.len().div_ceil(TILE_COLS);
    l.y += rows as f32 * (TILE_H + TILE_GAP) + 2.0;
    let greeting = comp
        .portraits
        .get(comp.character)
        .map(|p| p.greeting.as_str())
        .filter(|g| !g.is_empty());
    if let (Some(g), Some((_, name))) = (greeting, comp.characters.get(comp.character)) {
        let h = l.text(
            &format!("{name}: \u{201C}{g}\u{201D}"),
            &l.g.label,
            PAD_X,
            l.y,
            FIELD_R - PAD_X,
            Tone::Muted,
        )?;
        l.y += h + 16.0;
    } else {
        l.y += 8.0;
    }
    l.labelled("Chat hotkey", Ctl::Hotkey, 220.0, FieldKind::Edit)?;
    let h = l.text(
        "Opens the chat from any app. Leave empty for none.",
        &g.small,
        FIELD_X,
        l.y - 6.0,
        full,
        Tone::Muted,
    )?;
    l.y += h + 10.0;
    l.labelled("Screen hotkey", Ctl::ScreenHotkey, 220.0, FieldKind::Edit)?;
    let h = l.text(
        "Sends a picture of the window you're in to the chat, to ask about. Only when you press it. Leave empty for none.",
        &g.small,
        FIELD_X,
        l.y - 6.0,
        full,
        Tone::Muted,
    )?;
    l.y += h + 10.0;
    l.labelled("Text size", Ctl::TextSize, 220.0, FieldKind::Combo)?;
    let h = l.text(
        "Makes the chat and these windows bigger. In the chat: Ctrl and + or -, or drag its edges for more room.",
        &g.small,
        FIELD_X,
        l.y - 6.0,
        full,
        Tone::Muted,
    )?;
    l.y += h + 10.0;
    l.label("Behaviour", CHECK_H)?;
    for (ctl, text, enabled) in [
        (Ctl::Quiet, "Quiet mode", true),
        (Ctl::Reduced, "Reduced motion", true),
        (Ctl::OnTop, "Always on top", true),
        (Ctl::HideFs, "Hide during full-screen apps", true),
        (Ctl::Login, "Launch at Windows login", true),
        (Ctl::Updates, "Check for updates once a day", true),
    ] {
        l.check(ctl, FIELD_X, CHECK_H, text, enabled)?;
        l.y += CHECK_H + 2.0;
    }

    // ---- Cheat codes
    let cheats = &comp.cheats;
    let note = format!(
        "Psst. Some words do things. Found so far: {} of {}.",
        cheats.found.len(),
        CHEATS.len()
    );
    l.section("Cheat codes", Some(&note))?;
    l.label("Enter a code", FIELD_H)?;
    l.field(Ctl::Cheat, FIELD_X, 220.0, FieldKind::Edit);
    l.button(
        Ctl::CheatEnter,
        FIELD_X + 230.0,
        80.0,
        "Try it",
        ButtonStyle::Secondary,
        true,
    );
    l.row();
    if !cheats.said.is_empty() {
        let h = l.text(&cheats.said, &g.label, FIELD_X, l.y - 4.0, full, Tone::Text)?;
        l.y += h + 10.0;
    }
    if !cheats.found.is_empty() {
        l.label("Found", CHECK_H)?;
        // The ones to turn on and off first.
        for (c, _) in cheats.found.iter().filter(|(c, _)| c.effect().is_some()) {
            let at = CHEATS.iter().position(|x| x.code == c.code).unwrap_or(0);
            let text = format!("{} ({})", c.name, c.code);
            l.check(Ctl::CheatOn(at), FIELD_X, CHECK_H, &text, true)?;
            l.y += CHECK_H + 2.0;
        }
        let rest: Vec<String> = cheats
            .found
            .iter()
            .filter(|(c, _)| c.effect().is_none())
            .map(|(c, _)| format!("{} ({})", c.name, c.code))
            .collect();
        if !rest.is_empty() {
            let h = l.text(
                &rest.join("\n"),
                &g.label,
                FIELD_X,
                l.y + 4.0,
                full,
                Tone::Muted,
            )?;
            l.y += h + 8.0;
        }
    }
    l.y += 14.0;
    Ok(Layout {
        height: l.y,
        items: l.items,
        ctls: l.ctls,
    })
}

// ---- painting -------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BannerKind {
    Error,
    Warning,
    Info,
}

pub struct Banner {
    pub kind: BannerKind,
    pub layout: IDWriteTextLayout,
    /// Strip height (DIP) including its padding.
    pub h: f32,
}

impl Banner {
    pub fn new(g: &Gfx, kind: BannerKind, text: &str) -> Result<Self> {
        let layout = g.layout(text, &g.label, W - 2.0 * BANNER_MARGIN - 52.0)?;
        let h = metrics(&layout)?.height + 20.0;
        Ok(Banner { kind, layout, h })
    }

    /// Space the strip takes below the header.
    fn space(b: Option<&Banner>) -> f32 {
        b.map_or(0.0, |b| b.h + 8.0)
    }
}

/// Everything the paint functions need.
pub struct View<'a> {
    pub g: &'a Gfx,
    pub theme: &'a Theme,
    pub form: &'a Form,
    pub layout: &'a Layout,
    pub title: &'a IDWriteTextLayout,
    pub banner: Option<&'a Banner>,
    /// Outer window size (DIP).
    pub w: f32,
    pub h: f32,
    pub scroll: f32,
    pub hover_close: bool,
    pub focus: Option<Ctl>,
    pub error: Option<Ctl>,
    /// Snapshot: draw stand-ins for the native controls and their values.
    pub stand_ins: bool,
}

impl View<'_> {
    fn body_top(&self) -> f32 {
        HEADER_H + Banner::space(self.banner)
    }
    fn body_h(&self) -> f32 {
        (self.h - FOOTER_H - self.body_top()).max(0.0)
    }
}

pub(super) fn close_rect(w: f32) -> D2D_RECT_F {
    let cy = HEADER_H / 2.0;
    rect(w - 42.0, cy - 16.0, w - 10.0, cy + 16.0)
}

/// Footer button rects: (Save, Cancel), in outer-window DIP.
fn footer_buttons(w: f32, h: f32) -> (D2D_RECT_F, D2D_RECT_F) {
    let y = h - FOOTER_H + (FOOTER_H - 34.0) / 2.0;
    let save = rect(w - PAD_X - 100.0, y, w - PAD_X, y + 34.0);
    let cancel = rect(save.left - 8.0 - 100.0, y, save.left - 8.0, y + 34.0);
    (save, cancel)
}

fn thumb_rect(view_h: f32, content_h: f32, scroll: f32) -> Option<D2D_RECT_F> {
    if content_h <= view_h + 0.5 {
        return None;
    }
    let th = (view_h * view_h / content_h).max(28.0);
    let max = content_h - view_h;
    let t = 3.0 + (view_h - 6.0 - th) * (scroll / max).clamp(0.0, 1.0);
    Some(rect(W - 9.0, t, W - 4.0, t + th))
}

/// Header, banner and footer (the outer window).
pub fn paint_outer(rt: &ID2D1RenderTarget, b: &ID2D1SolidColorBrush, v: &View) {
    unsafe {
        let t = v.theme;
        let set = |c: u32| b.SetColor(&col(c, 1.0));
        set(t.panel);
        rt.FillRectangle(&rect(0.0, 0.0, v.w, v.h), b);
        set(t.text);
        let tm = metrics(v.title).unwrap_or_default();
        draw_text(rt, v.title, b, 22.0, (HEADER_H - tm.height) / 2.0);
        let cr = close_rect(v.w);
        if v.hover_close {
            set(t.hover);
            rt.FillRoundedRectangle(&rrect(cr, 6.0), b);
        }
        set(if v.hover_close { t.text } else { t.text2 });
        draw_icon(rt, v.g, b, ICON_CLOSE, cr, 14.0);
        if let Some(bn) = v.banner {
            let (bg, fg) = match bn.kind {
                BannerKind::Error => (t.error_bg, t.error_text),
                BannerKind::Warning => (t.warn_bg, t.warn_text),
                BannerKind::Info => (t.card, t.text),
            };
            let r = rect(
                BANNER_MARGIN,
                HEADER_H,
                v.w - BANNER_MARGIN,
                HEADER_H + bn.h,
            );
            set(bg);
            rt.FillRoundedRectangle(&rrect(r, 8.0), b);
            set(fg);
            draw_icon(
                rt,
                v.g,
                b,
                if bn.kind == BannerKind::Info {
                    ICON_INFO
                } else {
                    ICON_WARNING
                },
                rect(r.left + 10.0, r.top + 10.0, r.left + 32.0, r.top + 30.0),
                15.0,
            );
            draw_text(rt, &bn.layout, b, r.left + 40.0, r.top + 10.0);
        }
        let top = v.body_top();
        if v.scroll > 0.5 {
            set(t.border);
            rt.FillRectangle(&rect(0.0, top - 1.0, v.w, top), b);
        }
        let fy = v.h - FOOTER_H;
        if v.scroll + v.body_h() < v.layout.height - 0.5 {
            set(t.border);
            rt.FillRectangle(&rect(0.0, fy, v.w, fy + 1.0), b);
        }
        if v.stand_ins {
            let (save, cancel) = footer_buttons(v.w, v.h);
            draw_button(
                rt,
                v.g,
                b,
                t,
                cancel,
                "Cancel",
                ButtonStyle::Secondary,
                true,
                false,
                false,
            );
            draw_button(
                rt,
                v.g,
                b,
                t,
                save,
                "Save",
                ButtonStyle::Primary,
                true,
                false,
                false,
            );
        }
    }
}

/// The scrolling body, drawn with (0,0) at the body's top-left.
pub fn paint_body(rt: &ID2D1RenderTarget, b: &ID2D1SolidColorBrush, v: &View) {
    unsafe {
        let t = v.theme;
        let set = |c: u32| b.SetColor(&col(c, 1.0));
        let bh = v.body_h();
        set(t.panel);
        rt.FillRectangle(&rect(0.0, 0.0, v.w, bh.max(v.layout.height)), b);
        let dy = -v.scroll;
        // Text lands on whole pixels, and a hair past them: Direct2D rounds
        // the baseline, and a line whose baseline falls on half a pixel must
        // round the same way however far the body has scrolled.
        let (mut dpi, mut dpi_y) = (96.0, 96.0);
        rt.GetDpi(&mut dpi, &mut dpi_y);
        let s = dpi_y / 96.0;
        let text_y = |y: f32| ((y * s).round() - (v.scroll * s).round() + 0.03) / s;
        let sh = |r: D2D_RECT_F| rect(r.left, r.top + dy, r.right, r.bottom + dy);
        for item in &v.layout.items {
            match item {
                Item::Card(r) => {
                    set(t.card);
                    rt.FillRoundedRectangle(&rrect(sh(*r), 10.0), b);
                }
                Item::Text { x, y, layout, tone } => {
                    set(if *tone == Tone::Muted {
                        t.text2
                    } else {
                        t.text
                    });
                    draw_text(rt, layout, b, *x, text_y(*y));
                }
                Item::Field { ctl, rect: r, kind } => {
                    let r = sh(*r);
                    let border = if v.error == Some(*ctl) {
                        t.danger
                    } else if v.focus == Some(*ctl) {
                        t.pill_focus
                    } else {
                        t.pill_border
                    };
                    if *kind != FieldKind::Combo || v.stand_ins {
                        set(t.pill);
                        rt.FillRoundedRectangle(&rrect(r, 8.0), b);
                        set(border);
                        let w = if border == t.danger { 1.5 } else { 1.0 };
                        rt.DrawRoundedRectangle(
                            &rrect(inset(r, w / 2.0), 8.0 - w / 2.0),
                            b,
                            w,
                            None,
                        );
                    } else if v.error == Some(*ctl) {
                        set(t.danger);
                        rt.DrawRoundedRectangle(&rrect(inset(r, -2.0), 9.0), b, 1.5, None);
                    }
                    if v.stand_ins {
                        stand_in_field(rt, v, b, *ctl, *kind, r);
                    }
                }
                Item::Check {
                    ctl,
                    boxr,
                    hit,
                    label,
                    enabled,
                } => {
                    let br = sh(*boxr);
                    if v.focus == Some(*ctl) {
                        set(t.pill_focus);
                        rt.DrawRoundedRectangle(&rrect(inset(sh(*hit), -1.0), 6.0), b, 1.0, None);
                    }
                    set(if *enabled { t.text } else { t.text2 });
                    let lm = metrics(label).unwrap_or_default();
                    draw_text(
                        rt,
                        label,
                        b,
                        br.right + 8.0,
                        text_y((boxr.top + boxr.bottom - lm.height) / 2.0),
                    );
                    if v.stand_ins {
                        let on = checked(v.form, *ctl);
                        let r = inset(br, 1.5);
                        if on {
                            set(if *enabled { t.accent } else { t.accent_off });
                            rt.FillRoundedRectangle(&rrect(r, 4.0), b);
                            set(t.accent_text);
                            draw_icon(rt, v.g, b, ICON_CHECK, r, 12.0);
                        } else {
                            set(if t.dark { t.pill } else { 0xFFFFFF });
                            rt.FillRoundedRectangle(&rrect(r, 4.0), b);
                            set(if *enabled { t.text2 } else { t.accent_off });
                            rt.DrawRoundedRectangle(&rrect(inset(r, 0.5), 3.5), b, 1.0, None);
                        }
                    }
                }
                Item::Tile { idx, rect: r } => {
                    if v.stand_ins {
                        let c = &v.form.companion;
                        let name = c.characters.get(*idx).map_or("", |c| c.1.as_str());
                        draw_tile(
                            rt,
                            v.g,
                            b,
                            t,
                            sh(*r),
                            name,
                            c.portraits.get(*idx).map(|p| &**p),
                            0,
                            *idx == c.character,
                            v.focus == Some(Ctl::Char(*idx)),
                            false,
                        );
                    }
                }
                Item::Button {
                    rect: r,
                    label,
                    style,
                    enabled,
                    ..
                } => {
                    if v.stand_ins {
                        draw_button(rt, v.g, b, t, sh(*r), label, *style, *enabled, false, false);
                    }
                }
            }
        }
        if let Some(th) = thumb_rect(bh, v.layout.height, v.scroll) {
            b.SetColor(&col(t.thumb.0, t.thumb.1));
            rt.FillRoundedRectangle(&rrect(th, 2.5), b);
        }
    }
}

/// The text sizes to pick from; Windows' own first.
fn text_size_labels(c: &super::form::CompanionForm) -> Vec<String> {
    let mut out = vec![format!("Same as Windows ({}%)", c.windows_text_size)];
    out.extend(super::TEXT_SIZES.iter().map(|s| format!("{s}%")));
    out
}

fn text_size_index(percent: u32) -> usize {
    let at = super::TEXT_SIZES.iter().position(|s| *s == percent);
    at.map_or(0, |i| i + 1)
}

/// One tool limit in Settings: a choice from a short list.
pub struct LimitSpec {
    label: &'static str,
    help: &'static str,
    choices: &'static [u32],
    get: fn(&LimitsSection) -> u32,
    set: fn(&mut LimitsSection, u32),
    show: fn(u32) -> String,
}

impl LimitSpec {
    fn get(&self, l: &LimitsSection) -> u32 {
        (self.get)(l)
    }

    fn show(&self, v: u32) -> String {
        (self.show)(v)
    }

    /// The choices, with `current` among them (a hand-edited value).
    fn choices(&self, current: u32) -> Vec<u32> {
        let mut c = self.choices.to_vec();
        if !c.contains(&current) {
            c.push(current);
            c.sort_unstable();
        }
        c
    }
}

fn plural(n: u32, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

fn show_seconds(v: u32) -> String {
    if v >= 60 && v.is_multiple_of(60) {
        plural(v / 60, "minute")
    } else {
        plural(v, "second")
    }
}

/// The tool limits, in the order Settings shows them.
pub const LIMITS: [LimitSpec; 4] = [
    LimitSpec {
        label: "Tool calls per reply",
        help: "Most tools the model may use before it has to answer.",
        choices: &[3, 6, 10, 15, 20, 30],
        get: |l| l.tool_steps,
        set: |l, v| l.tool_steps = v,
        show: |v| plural(v, "call"),
    },
    LimitSpec {
        label: "Time to approve",
        help: "How long an approval card waits for you before it counts as no.",
        choices: &[1, 2, 5, 10, 15, 30, 60],
        get: |l| l.answer_minutes,
        set: |l, v| l.answer_minutes = v,
        show: |v| plural(v, "minute"),
    },
    LimitSpec {
        label: "Tool result size",
        help: "How much of one MCP tool's answer the model reads. Bigger uses more of its context.",
        choices: &[4, 7, 16, 32, 64],
        get: |l| l.result_kb,
        set: |l, v| l.result_kb = v,
        show: |v| format!("{v} KB"),
    },
    LimitSpec {
        label: "Tool call time limit",
        help: "How long one MCP tool call may take before Little Guy gives up on it.",
        choices: &[30, 60, 120, 300, 600, 900],
        get: |l| l.call_seconds,
        set: |l, v| l.call_seconds = v,
        show: show_seconds,
    },
];

/// The tools of a server that run without asking, and the button that makes
/// them ask again (nothing when there are none).
fn always_row(l: &mut Lay<'_>, i: usize, s: &ServerForm, full: f32) -> Result<()> {
    if s.always.is_empty() {
        return Ok(());
    }
    const SHOWN: usize = 6;
    let mut names = s
        .always
        .iter()
        .take(SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if s.always.len() > SHOWN {
        names.push_str(&format!(" and {} more", s.always.len() - SHOWN));
    }
    let text = if s.ask_again {
        format!("Will ask again after you save: {names}")
    } else {
        format!("Runs without asking: {names}")
    };
    l.y += 8.0;
    let tone = if s.ask_again { Tone::Text } else { Tone::Muted };
    let w = full - LINK_W - 8.0;
    // Centred on the button's row when it fits on it.
    let h = metrics(&l.g.layout(&text, &l.g.small, w)?)?.height;
    let y = l.y + ((FIELD_H - h) / 2.0).max(0.0);
    l.text(&text, &l.g.small, FIELD_X, y, w, tone)?;
    l.button(
        Ctl::S(i, SCtl::AskAgain),
        FIELD_R - LINK_W,
        LINK_W,
        ask_again_label(s),
        ButtonStyle::Link,
        true,
    );
    l.y += h.max(FIELD_H);
    Ok(())
}

/// Memories shown in Settings; `/memories` in the chat lists them all.
const MEM_SHOWN: usize = 40;

/// The open workspace's memories, each with Pin/Unpin and Forget/Keep.
fn memory_rows(l: &mut Lay<'_>, c: &CompanionForm, full: f32) -> Result<()> {
    let note = format!(
        "What I remember in {}. Pinned ones go into every chat here; I look the others up when I need them. Type \"/remember ...\" in the chat to add one. Changes apply when you save.",
        c.workspace.1
    );
    l.section("Memories", Some(&note))?;
    if c.memories.is_empty() {
        let h = l.text(
            "Nothing yet. Type \"/remember ...\" in the chat, or ask me to remember something.",
            &l.g.small,
            PAD_X,
            l.y,
            full,
            Tone::Muted,
        )?;
        l.y += h;
        return Ok(());
    }
    let w = FIELD_R - PAD_X - 2.0 * LINK_W - 16.0;
    for (i, m) in c.memories.iter().take(MEM_SHOWN).enumerate() {
        let mut text = format!("M{}  {}", m.seq, littleguy_work::fmt::clip(&m.text, 160));
        let mut said = Vec::new();
        if m.forget {
            said.push("forgotten when you save");
        } else if m.pin != m.pinned {
            said.push(if m.pin {
                "pinned when you save"
            } else {
                "unpinned when you save"
            });
        } else if m.pinned {
            said.push("pinned");
        }
        if m.by_model {
            said.push("saved by the model");
        }
        if !said.is_empty() {
            text.push_str(&format!("  ({})", said.join(", ")));
        }
        let tone = if m.forget { Tone::Muted } else { Tone::Text };
        let h = metrics(&l.g.layout(&text, &l.g.small, w)?)?.height;
        let y = l.y + ((FIELD_H - h) / 2.0).max(0.0);
        l.text(&text, &l.g.small, PAD_X, y, w, tone)?;
        l.button(
            Ctl::MemPin(i),
            FIELD_R - 2.0 * LINK_W - 8.0,
            LINK_W,
            if m.pin { "Unpin" } else { "Pin" },
            ButtonStyle::Link,
            !m.forget,
        );
        l.button(
            Ctl::MemForget(i),
            FIELD_R - LINK_W,
            LINK_W,
            if m.forget { "Keep" } else { "Forget" },
            ButtonStyle::Link,
            true,
        );
        l.y += h.max(FIELD_H) + 8.0;
    }
    if c.memories.len() > MEM_SHOWN {
        let more = format!(
            "And {} more: type \"/memories\" in the chat to see them all.",
            c.memories.len() - MEM_SHOWN
        );
        let h = l.text(&more, &l.g.small, PAD_X, l.y + 4.0, full, Tone::Muted)?;
        l.y += h + 4.0;
    }
    Ok(())
}

fn ask_again_label(s: &ServerForm) -> &'static str {
    if s.ask_again {
        "Keep"
    } else {
        "Ask again"
    }
}

fn checked(f: &Form, ctl: Ctl) -> bool {
    let c = &f.companion;
    match ctl {
        Ctl::M(i, MCtl::Tools) => f.models.get(i).is_some_and(|m| m.supports_tools),
        Ctl::M(i, MCtl::Streaming) => f.models.get(i).is_some_and(|m| m.supports_streaming),
        Ctl::M(i, MCtl::AllowHttp) => f.models.get(i).is_some_and(|m| m.allow_http),
        Ctl::M(i, MCtl::Images) => f.models.get(i).is_some_and(|m| m.supports_images),
        Ctl::M(i, MCtl::Chat) => f.models.get(i).is_some_and(|m| m.chat),
        Ctl::S(i, SCtl::Enabled) => f.servers.get(i).is_some_and(|s| s.enabled),
        Ctl::S(i, SCtl::Here) => f.servers.get(i).is_some_and(|s| s.here),
        Ctl::S(i, SCtl::Reads) => f.servers.get(i).is_some_and(|s| s.allow_reads),
        Ctl::Quiet => c.quiet,
        Ctl::Reduced => c.reduced_motion,
        Ctl::OnTop => c.always_on_top,
        Ctl::HideFs => c.hide_in_fullscreen,
        Ctl::Login => c.launch_at_login,
        Ctl::Updates => c.check_updates,
        Ctl::NotesOn => c.notes.on,
        Ctl::MailHere => c.mail.here,
        Ctl::TeamsHere => c.teams.here,
        Ctl::NotesRecap => c.notes.recap,
        Ctl::CalOn => c.calendar.on,
        Ctl::CheatOn(i) => c
            .cheats
            .found
            .iter()
            .any(|(x, on)| *on && x.code == CHEATS[i].code),
        _ => false,
    }
}

/// A field's text value and its cue (placeholder).
fn field_text(f: &Form, ctl: Ctl) -> (String, Option<&'static str>) {
    let key_cue = |k: KeyState| match k {
        KeyState::Missing => None,
        KeyState::Stored => Some(STORED_CUE),
        KeyState::Remove => Some(REMOVE_CUE),
    };
    match ctl {
        Ctl::Hotkey => (
            f.companion.hotkey.clone(),
            Some(littleguy_core::hotkey::DEFAULT_HOTKEY),
        ),
        Ctl::ScreenHotkey => (
            f.companion.screen_hotkey.clone(),
            Some(littleguy_core::hotkey::DEFAULT_SCREEN_HOTKEY),
        ),
        Ctl::NotesFolder => (f.companion.notes.folder.clone(), None),
        Ctl::CalLink => (String::new(), key_cue(f.companion.calendar.link)),
        Ctl::CalFile => (f.companion.calendar.file.clone(), Some(ICS_CUE)),
        Ctl::TeamsClient => (f.companion.teams.client_id.clone(), Some(TEAMS_CLIENT_CUE)),
        Ctl::TeamsTenant => (f.companion.teams.tenant.clone(), Some(TEAMS_TENANT_CUE)),
        Ctl::TextSize => (
            text_size_labels(&f.companion)[text_size_index(f.companion.text_size)].clone(),
            None,
        ),
        Ctl::Limit(i) => (
            LIMITS.get(i).map_or(String::new(), |spec| {
                spec.show(spec.get(&f.companion.limits))
            }),
            None,
        ),
        Ctl::ProfileCombo => (
            f.selected
                .and_then(|i| f.models.get(i))
                .map_or(String::new(), |m| m.id.clone()),
            None,
        ),
        Ctl::M(i, x) => {
            let Some(m) = f.models.get(i) else {
                return (String::new(), None);
            };
            match x {
                MCtl::Id => (m.id.clone(), None),
                MCtl::BaseUrl => (m.base_url.clone(), Some(BASE_URL_CUE)),
                MCtl::Model => (m.model.clone(), Some("as your gateway names it")),
                MCtl::Key => (String::new(), key_cue(m.key)),
                MCtl::Context => (m.context_tokens.clone(), None),
                MCtl::MaxOut => (m.max_output_tokens.clone(), None),
                MCtl::Temp => (m.temperature.clone(), None),
                MCtl::Timeout => (m.timeout_secs.clone(), None),
                _ => (String::new(), None),
            }
        }
        Ctl::S(i, x) => {
            let Some(s) = f.servers.get(i) else {
                return (String::new(), None);
            };
            match x {
                SCtl::Id => (s.id.clone(), None),
                SCtl::Url => (s.url.clone(), Some(MCP_URL_CUE)),
                SCtl::Token => (String::new(), key_cue(s.token)),
                _ => (String::new(), None),
            }
        }
        _ => (String::new(), None),
    }
}

fn stand_in_field(
    rt: &ID2D1RenderTarget,
    v: &View,
    b: &ID2D1SolidColorBrush,
    ctl: Ctl,
    kind: FieldKind,
    r: D2D_RECT_F,
) {
    let (value, cue) = field_text(v.form, ctl);
    let (s, muted) = if value.is_empty() {
        (cue.unwrap_or("").to_string(), true)
    } else {
        (value, false)
    };
    let right = if kind == FieldKind::Combo { 30.0 } else { 10.0 };
    if let Ok(l) = v.g.layout(&s, &v.g.label, r.right - r.left - 10.0 - right) {
        unsafe {
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let m = metrics(&l).unwrap_or_default();
        b.set_color(if muted { v.theme.text2 } else { v.theme.text });
        draw_text(
            rt,
            &l,
            b,
            r.left + 11.0,
            (r.top + r.bottom - m.height) / 2.0,
        );
    }
    if kind == FieldKind::Combo {
        b.set_color(v.theme.text2);
        draw_icon(
            rt,
            v.g,
            b,
            ICON_CHEVRON_DOWN,
            rect(r.right - 30.0, r.top, r.right - 6.0, r.bottom),
            11.0,
        );
    }
}

trait SetColor {
    fn set_color(&self, rgb: u32);
}

impl SetColor for ID2D1SolidColorBrush {
    fn set_color(&self, rgb: u32) {
        unsafe { self.SetColor(&col(rgb, 1.0)) }
    }
}

/// One button face. Used by WM_DRAWITEM (through a DC render target) and by snapshots.
#[allow(clippy::too_many_arguments)]
pub fn draw_button(
    rt: &ID2D1RenderTarget,
    g: &Gfx,
    b: &ID2D1SolidColorBrush,
    t: &Theme,
    r: D2D_RECT_F,
    label: &str,
    style: ButtonStyle,
    enabled: bool,
    focused: bool,
    pressed: bool,
) {
    unsafe {
        let rr = rrect(inset(r, 0.5), 8.0);
        let fg = match style {
            ButtonStyle::Primary => {
                b.set_color(match (enabled, pressed) {
                    (false, _) => t.accent_off,
                    (true, true) => t.user_bg,
                    (true, false) => t.accent,
                });
                rt.FillRoundedRectangle(&rr, b);
                if enabled {
                    t.accent_text
                } else {
                    t.accent_off_text
                }
            }
            ButtonStyle::Secondary => {
                b.set_color(if pressed { t.hover } else { t.pill });
                rt.FillRoundedRectangle(&rr, b);
                b.set_color(t.pill_border);
                rt.DrawRoundedRectangle(&rr, b, 1.0, None);
                if enabled {
                    t.text
                } else {
                    t.accent_off_text
                }
            }
            ButtonStyle::Link => {
                if pressed {
                    b.set_color(t.hover);
                    rt.FillRoundedRectangle(&rr, b);
                }
                if enabled {
                    t.link
                } else {
                    t.text2
                }
            }
        };
        if focused {
            b.set_color(t.pill_focus);
            rt.DrawRoundedRectangle(&rrect(inset(r, 1.5), 7.0), b, 1.5, None);
        }
        let fmt = if style == ButtonStyle::Link {
            &g.label
        } else {
            &g.button
        };
        if let Ok(l) = g.dw.CreateTextLayout(
            &gfx::wide(label),
            fmt,
            (r.right - r.left).max(1.0),
            (r.bottom - r.top).max(1.0),
        ) {
            let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            b.set_color(fg);
            draw_text(rt, &l, b, r.left, r.top);
        }
    }
}

/// One character tile: the character standing on a little shadow, its name
/// below. The selected one has an accent border and a check badge. Used by
/// WM_DRAWITEM and by snapshots.
#[allow(clippy::too_many_arguments)]
pub fn draw_tile(
    rt: &ID2D1RenderTarget,
    g: &Gfx,
    b: &ID2D1SolidColorBrush,
    t: &Theme,
    r: D2D_RECT_F,
    name: &str,
    portrait: Option<&Portrait>,
    frame: usize,
    selected: bool,
    focused: bool,
    pressed: bool,
) {
    const NAME_H: f32 = 30.0;
    unsafe {
        let rr = rrect(inset(r, 1.0), 10.0);
        b.set_color(if pressed {
            t.hover
        } else if selected {
            t.card
        } else {
            t.pill
        });
        rt.FillRoundedRectangle(&rr, b);
        if selected {
            b.set_color(t.accent);
            rt.DrawRoundedRectangle(&rrect(inset(r, 1.5), 9.5), b, 2.5, None);
        } else {
            b.set_color(t.pill_border);
            rt.DrawRoundedRectangle(&rr, b, 1.0, None);
        }
        if focused {
            b.set_color(t.pill_focus);
            rt.DrawRoundedRectangle(&rrect(inset(r, 5.0), 7.0), b, 1.5, None);
        }
        let area = rect(
            r.left + 10.0,
            r.top + 10.0,
            r.right - 10.0,
            r.bottom - NAME_H,
        );
        if let Some(p) = portrait.filter(|p| p.w > 0 && p.h > 0 && !p.frames.is_empty()) {
            let px = &p.frames[frame % p.frames.len()];
            // Whole-number scale, so the pixels stay square and crisp.
            let k = ((area.right - area.left) / p.w as f32)
                .min((area.bottom - area.top) / p.h as f32)
                .floor()
                .max(1.0);
            let (dw, dh) = (p.w as f32 * k, p.h as f32 * k);
            let x0 = ((area.left + area.right - dw) / 2.0).round();
            let y0 = (area.bottom - dh).round();
            let cx = x0 + dw / 2.0;
            b.SetColor(&col(t.text, if t.dark { 0.22 } else { 0.10 }));
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: windows_numerics::Vector2 {
                        x: cx,
                        y: y0 + dh - k * 0.5,
                    },
                    radiusX: dw * 0.3,
                    radiusY: k * 1.5,
                },
                b,
            );
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            if px.len() == (p.w * p.h) as usize {
                if let Ok(bmp) = rt.CreateBitmap(
                    D2D_SIZE_U {
                        width: p.w,
                        height: p.h,
                    },
                    Some(px.as_ptr() as *const _),
                    p.w * 4,
                    &props,
                ) {
                    rt.DrawBitmap(
                        &bmp,
                        Some(&rect(x0, y0, x0 + dw, y0 + dh)),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                        None,
                    );
                }
            }
        }
        if selected {
            let d = 20.0;
            let br = rect(
                r.right - 8.0 - d,
                r.top + 8.0,
                r.right - 8.0,
                r.top + 8.0 + d,
            );
            b.set_color(t.accent);
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: windows_numerics::Vector2 {
                        x: (br.left + br.right) / 2.0,
                        y: (br.top + br.bottom) / 2.0,
                    },
                    radiusX: d / 2.0,
                    radiusY: d / 2.0,
                },
                b,
            );
            b.set_color(t.accent_text);
            draw_icon(rt, g, b, ICON_CHECK, br, 11.0);
        }
        let nr = rect(
            r.left + 4.0,
            r.bottom - NAME_H - 2.0,
            r.right - 4.0,
            r.bottom - 4.0,
        );
        if let Ok(l) = g.dw.CreateTextLayout(
            &gfx::wide(name),
            &g.button,
            (nr.right - nr.left).max(1.0),
            (nr.bottom - nr.top).max(1.0),
        ) {
            let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = l.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            b.set_color(t.text);
            draw_text(rt, &l, b, nr.left, nr.top);
        }
    }
}

// ---- the window -----------------------------------------------------------------

/// What the app hands the settings window when it opens.
pub struct OpenData {
    /// The config to edit: config.toml as it is on disk now, or (if that does
    /// not load) what the app is running with.
    pub base: AppConfig,
    /// Why config.toml did not load, if it didn't.
    pub load_error: Option<String>,
    pub config_path: PathBuf,
    pub companion: CompanionForm,
    /// The walrus's monitor.
    pub work: Rect,
    pub dpi: u32,
    pub topmost: bool,
    /// Servers with a browser sign-in stored.
    pub mcp_signed_in: Vec<String>,
}

/// The companion choices to apply after a successful Save.
pub struct Applied {
    pub character: Option<String>,
    pub quiet: bool,
    pub reduced_motion: bool,
    /// In percent; 0 for Windows' own.
    pub text_size: u32,
    /// The workspace Settings showed, and what to do to its memories.
    pub workspace: String,
    pub memories: Vec<super::form::MemoryChange>,
}

#[derive(Default, Clone, Copy)]
struct ModelCtls {
    id: HWND,
    base_url: HWND,
    model: HWND,
    key: HWND,
    remove_key: HWND,
    context: HWND,
    max_out: HWND,
    temp: HWND,
    timeout: HWND,
    tools: HWND,
    streaming: HWND,
    allow_http: HWND,
    images: HWND,
    chat: HWND,
    test: HWND,
}

impl ModelCtls {
    fn get(&self, c: MCtl) -> HWND {
        match c {
            MCtl::Id => self.id,
            MCtl::BaseUrl => self.base_url,
            MCtl::Model => self.model,
            MCtl::Key => self.key,
            MCtl::RemoveKey => self.remove_key,
            MCtl::Context => self.context,
            MCtl::MaxOut => self.max_out,
            MCtl::Temp => self.temp,
            MCtl::Timeout => self.timeout,
            MCtl::Tools => self.tools,
            MCtl::Streaming => self.streaming,
            MCtl::AllowHttp => self.allow_http,
            MCtl::Images => self.images,
            MCtl::Chat => self.chat,
            MCtl::Test => self.test,
        }
    }
    fn all(&self) -> [HWND; 15] {
        [
            self.id,
            self.base_url,
            self.model,
            self.key,
            self.remove_key,
            self.context,
            self.max_out,
            self.temp,
            self.timeout,
            self.tools,
            self.streaming,
            self.allow_http,
            self.images,
            self.chat,
            self.test,
        ]
    }
}

#[derive(Default, Clone, Copy)]
struct ServerCtls {
    id: HWND,
    url: HWND,
    enabled: HWND,
    token: HWND,
    remove_token: HWND,
    remove: HWND,
    here: HWND,
    reads: HWND,
    sign_in: HWND,
    ask_again: HWND,
}

impl ServerCtls {
    fn get(&self, c: SCtl) -> HWND {
        match c {
            SCtl::Id => self.id,
            SCtl::Url => self.url,
            SCtl::Enabled => self.enabled,
            SCtl::Token => self.token,
            SCtl::RemoveToken => self.remove_token,
            SCtl::Remove => self.remove,
            SCtl::Here => self.here,
            SCtl::Reads => self.reads,
            SCtl::SignIn => self.sign_in,
            SCtl::AskAgain => self.ask_again,
        }
    }
    fn all(&self) -> [HWND; 10] {
        [
            self.id,
            self.url,
            self.enabled,
            self.token,
            self.remove_token,
            self.remove,
            self.here,
            self.reads,
            self.sign_in,
            self.ask_again,
        ]
    }
}

#[derive(Default, Clone, Copy)]
struct Fixed {
    profile: HWND,
    add_profile: HWND,
    remove_profile: HWND,
    add_server: HWND,
    mail_here: HWND,
    teams_here: HWND,
    teams_client: HWND,
    teams_tenant: HWND,
    instructions: HWND,
    notes_on: HWND,
    notes_folder: HWND,
    notes_browse: HWND,
    notes_recap: HWND,
    notes_open: HWND,
    cal_on: HWND,
    cal_link: HWND,
    cal_forget: HWND,
    cal_file: HWND,
    cal_browse: HWND,
    hotkey: HWND,
    screen_hotkey: HWND,
    text_size: HWND,
    /// One combo per entry of [`LIMITS`].
    limits: [HWND; 4],
    quiet: HWND,
    reduced: HWND,
    on_top: HWND,
    hide_fs: HWND,
    login: HWND,
    updates: HWND,
    cheat: HWND,
    cheat_enter: HWND,
    save: HWND,
    cancel: HWND,
}

/// Colours for the stateless control handlers.
#[derive(Clone, Copy)]
struct Style {
    theme: Theme,
    field: HBRUSH,
    panel: HBRUSH,
    card: HBRUSH,
}

thread_local! {
    static SETTINGS: RefCell<Option<Settings>> = const { RefCell::new(None) };
    static STYLE: Cell<Option<Style>> = const { Cell::new(None) };
    static DCRT: RefCell<Option<ID2D1DCRenderTarget>> = const { RefCell::new(None) };
    static HWND_CELL: Cell<isize> = const { Cell::new(0) };
    /// The window's `Settings::dpi`, for messages that come while it is in use.
    static DPI: Cell<u32> = const { Cell::new(96) };
    /// For the tiles' owner-draw: each character's picture, which one is
    /// selected, and the selected one's animation frame.
    static PORTRAITS: RefCell<Vec<Arc<Portrait>>> = const { RefCell::new(Vec::new()) };
    static SEL: Cell<usize> = const { Cell::new(0) };
    static FRAME: Cell<usize> = const { Cell::new(0) };
}

/// The open settings window (for the message loop's IsDialogMessage).
pub fn hwnd() -> Option<HWND> {
    let h = HWND_CELL.get();
    (h != 0).then_some(HWND(h as *mut _))
}

struct Settings {
    hwnd: HWND,
    body: HWND,
    dpi: u32,
    gfx: Rc<Gfx>,
    theme: Theme,
    /// One DC render target for both windows, bound to the paint DC each
    /// time. Measured: two retained HWND targets kept about 8 MB of private
    /// memory after the window closed; this keeps no window-sized buffer.
    dc: Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)>,
    form: Form,
    base: AppConfig,
    config_path: PathBuf,
    models: Vec<ModelCtls>,
    servers: Vec<ServerCtls>,
    fixed: Fixed,
    /// One owner-drawn button per character.
    tiles: Vec<HWND>,
    /// One box per cheat code that can be on or off (none for the others).
    cheat_on: Vec<HWND>,
    /// Link buttons of the memories shown.
    mem_pin: Vec<HWND>,
    mem_forget: Vec<HWND>,
    font: HFONT,
    line_px: i32,
    layout: Layout,
    title: IDWriteTextLayout,
    banner: Option<Banner>,
    scroll: f32,
    hover_close: bool,
    tracking: bool,
    focus: Option<Ctl>,
    error: Option<Ctl>,
    thumb_drag: Option<(f32, f32)>,
    wheel_lines: u32,
    /// Wheel travel not scrolled yet (DIP): less than a pixel, or waiting for
    /// the wheel messages queued behind it.
    wheel: f32,
    /// A connection test in flight: (job, profile index).
    testing: Option<(littleguy_agent::JobId, usize)>,
}

enum Action {
    None,
    Close,
    Save,
    Focus(HWND),
    Test(usize),
    SignIn(usize),
    EditInstructions,
    NotesBrowse,
    NotesOpen,
    CalBrowse,
    /// Try the cheat code typed.
    Cheat,
    CheatOn(usize),
}

fn with_settings<R>(f: impl FnOnce(&mut Settings) -> R) -> Option<R> {
    SETTINGS.with(|s| match s.try_borrow_mut() {
        Ok(mut g) => g.as_mut().map(f),
        Err(_) => None,
    })
}

pub fn register(instance: HINSTANCE) -> Result<()> {
    unsafe {
        let cursor = LoadCursorW(None, IDC_ARROW)?;
        for name in [CLASS, BODY_CLASS] {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(proc_),
                hInstance: instance,
                hCursor: cursor,
                lpszClassName: name,
                ..Default::default()
            };
            if RegisterClassExW(&wc) == 0 {
                return Err(windows::core::Error::from_thread());
            }
        }
    }
    Ok(())
}

/// Bring the open window to the front.
/// config.toml changed outside the window (an approval card's "always
/// allow"): keep what the form doesn't show from the new file, so saving the
/// open window doesn't undo it.
pub fn refresh_base(cfg: &AppConfig) {
    with_settings(|s| s.base = cfg.clone());
}

pub fn open_existing() {
    if let Some(h) = hwnd() {
        unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Open the window, or bring the open one to the front.
pub fn open(data: OpenData) {
    if hwnd().is_some() {
        open_existing();
        return;
    }
    match create(data) {
        Ok(first) => unsafe {
            if let Some(h) = hwnd() {
                let _ = ShowWindow(h, SW_SHOW);
                let _ = SetForegroundWindow(h);
            }
            if let Some(f) = first {
                let _ = SetFocus(Some(f));
            }
        },
        Err(e) => tracing::error!(error = %e, "settings window could not be created"),
    }
}

/// Close without saving.
pub fn close() {
    let Some(h) = hwnd() else { return };
    unsafe {
        let _ = DestroyWindow(h);
    }
    HWND_CELL.set(0);
    if let Some(s) = SETTINGS.with(|s| s.borrow_mut().take()) {
        drop(s);
    }
    PORTRAITS.with(|p| p.borrow_mut().clear());
    DCRT.with(|d| d.borrow_mut().take());
    if let Some(st) = STYLE.take() {
        unsafe {
            let _ = DeleteObject(st.field.into());
            let _ = DeleteObject(st.panel.into());
            let _ = DeleteObject(st.card.into());
        }
    }
}

impl Drop for Settings {
    fn drop(&mut self) {
        if !self.font.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.font.into());
            }
        }
    }
}

fn set_style(theme: Theme) {
    let s = unsafe {
        Style {
            theme,
            field: CreateSolidBrush(colorref(theme.pill)),
            panel: CreateSolidBrush(colorref(theme.panel)),
            card: CreateSolidBrush(colorref(theme.card)),
        }
    };
    if let Some(old) = STYLE.replace(Some(s)) {
        unsafe {
            let _ = DeleteObject(old.field.into());
            let _ = DeleteObject(old.panel.into());
            let _ = DeleteObject(old.card.into());
        }
    }
}

fn create(data: OpenData) -> Result<Option<HWND>> {
    let gfx = gfx::shared()?;
    let theme = Theme::system();
    set_style(theme);
    let s = data.dpi.max(96) as f32 / 96.0;
    DPI.set(data.dpi);
    let mut form = Form::from_config(
        &data.base,
        &|name| credentials::exists(name).unwrap_or(false),
        data.companion,
    );
    for s in &mut form.servers {
        s.signed_in = data.mcp_signed_in.contains(&s.id);
    }
    let layout = build_layout(&gfx, &form)?;
    let warning = data.load_error.map(|e| {
        format!(
            "config.toml has an error and was not loaded: {}. Saving will replace it.",
            super::form::condense_config_error(&e)
        )
    });
    let banner = match &warning {
        Some(w) => Some(Banner::new(&gfx, BannerKind::Warning, w)?),
        None => None,
    };
    let title = gfx.layout("Settings", &gfx.title_fmt, 300.0)?;
    let want_h = HEADER_H + Banner::space(banner.as_ref()) + layout.height + FOOTER_H;
    let work_h = (data.work.bottom - data.work.top) as f32 / s;
    let h_dip = want_h.min(MAX_H).min(work_h - 24.0).max(320.0);
    let (pw, ph) = ((W * s).round() as i32, (h_dip * s).round() as i32);
    let x = (data.work.left + data.work.right - pw) / 2;
    let y = (data.work.top + data.work.bottom - ph) / 2;
    unsafe {
        let instance: HINSTANCE =
            windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?.into();
        let mut ex = WINDOW_EX_STYLE(0);
        if data.topmost {
            ex |= WS_EX_TOPMOST;
        }
        let hwnd = CreateWindowExW(
            ex,
            CLASS,
            w!("Little Guy settings"),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
            x,
            y,
            pw,
            ph,
            None,
            None,
            Some(instance),
            None,
        )?;
        super::dwm_frame(hwnd, theme.dark, theme.border);
        HWND_CELL.set(hwnd.0 as isize);
        let body = CreateWindowExW(
            WS_EX_CONTROLPARENT | WS_EX_NOPARENTNOTIFY,
            BODY_CLASS,
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN,
            0,
            0,
            10,
            10,
            Some(hwnd),
            None,
            Some(instance),
            None,
        )?;
        let mut wheel_lines = 3u32;
        let _ = SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some(&mut wheel_lines as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let (font, line_px) = super::control_font(data.dpi, 13.5, hwnd);
        let mut st = Settings {
            hwnd,
            body,
            dpi: data.dpi,
            gfx,
            theme,
            dc: None,
            form,
            base: data.base,
            config_path: data.config_path,
            models: Vec::new(),
            servers: Vec::new(),
            fixed: Fixed::default(),
            tiles: Vec::new(),
            cheat_on: Vec::new(),
            mem_pin: Vec::new(),
            mem_forget: Vec::new(),
            font,
            line_px,
            layout,
            title,
            banner,
            scroll: 0.0,
            hover_close: false,
            tracking: false,
            focus: None,
            error: None,
            thumb_drag: None,
            wheel_lines,
            wheel: 0.0,
            testing: None,
        };
        st.create_fixed()?;
        for i in 0..st.form.models.len() {
            let c = st.create_model(i)?;
            st.models.push(c);
        }
        for i in 0..st.form.servers.len() {
            let c = st.create_server(i)?;
            st.servers.push(c);
        }
        st.fill_profile_combo();
        st.fill_text_sizes();
        st.fill_limits();
        st.place_body();
        st.apply_layout();
        st.start_anim();
        let first = st
            .models
            .first()
            .map(|m| m.id)
            .or(Some(st.fixed.add_profile));
        SETTINGS.with(|s| *s.borrow_mut() = Some(st));
        Ok(first)
    }
}

impl Settings {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn size_dip(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let s = self.scale();
        (rc.right as f32 / s, rc.bottom as f32 / s)
    }

    fn view(&self) -> View<'_> {
        let (w, h) = self.size_dip();
        View {
            g: &self.gfx,
            theme: &self.theme,
            form: &self.form,
            layout: &self.layout,
            title: &self.title,
            banner: self.banner.as_ref(),
            w,
            h,
            scroll: self.scroll,
            hover_close: self.hover_close,
            focus: self.focus,
            error: self.error,
            stand_ins: false,
        }
    }

    // ---- control creation ----

    fn child(
        &self,
        parent: HWND,
        class: PCWSTR,
        style: WINDOW_STYLE,
        text: &str,
        flags: isize,
    ) -> Result<HWND> {
        unsafe {
            let t = HSTRING::from(text);
            let h = CreateWindowExW(
                WS_EX_NOPARENTNOTIFY,
                class,
                &t,
                // Siblings must not draw into each other while they move.
                WS_CHILD | WS_TABSTOP | WS_CLIPSIBLINGS | style,
                0,
                0,
                10,
                10,
                Some(parent),
                None,
                None,
                None,
            )?;
            SendMessageW(
                h,
                WM_SETFONT,
                Some(WPARAM(self.font.0 as usize)),
                Some(LPARAM(0)),
            );
            SetWindowLongPtrW(h, GWLP_USERDATA, flags);
            let dark = self.theme.dark;
            if class == w!("BUTTON") && dark {
                let _ = SetWindowTheme(h, w!("DarkMode_Explorer"), None);
            }
            if class == w!("COMBOBOX") && dark {
                let _ = SetWindowTheme(h, w!("DarkMode_CFD"), None);
                let mut info = COMBOBOXINFO {
                    cbSize: std::mem::size_of::<COMBOBOXINFO>() as u32,
                    ..Default::default()
                };
                if GetComboBoxInfo(h, &mut info).is_ok() {
                    let _ = SetWindowTheme(info.hwndList, w!("DarkMode_Explorer"), None);
                }
            }
            Ok(h)
        }
    }

    fn edit(&self, text: &str, password: bool, cue: Option<&str>, card: bool) -> Result<HWND> {
        let mut style = WINDOW_STYLE(ES_AUTOHSCROLL as u32);
        if password {
            style |= WINDOW_STYLE(ES_PASSWORD as u32);
        }
        let h = self.child(
            self.body,
            w!("EDIT"),
            style,
            text,
            if card { F_CARD } else { 0 },
        )?;
        unsafe {
            SendMessageW(
                h,
                EM_SETLIMITTEXT,
                Some(WPARAM(if password { 2048 } else { 512 })),
                None,
            );
            SendMessageW(h, EM_SETMARGINS, Some(WPARAM(3)), Some(LPARAM(0)));
        }
        set_cue(h, cue);
        Ok(h)
    }

    fn check(&self, on: bool, enabled: bool, card: bool) -> Result<HWND> {
        let h = self.child(
            self.body,
            w!("BUTTON"),
            WINDOW_STYLE((BS_AUTOCHECKBOX | BS_NOTIFY) as u32),
            "",
            if card { F_CARD } else { 0 },
        )?;
        unsafe {
            SendMessageW(
                h,
                BM_SETCHECK,
                Some(WPARAM(
                    if on { BST_CHECKED.0 } else { BST_UNCHECKED.0 } as usize
                )),
                None,
            );
            let _ = EnableWindow(h, enabled);
        }
        Ok(h)
    }

    fn button(&self, parent: HWND, text: &str, flags: isize, enabled: bool) -> Result<HWND> {
        let h = self.child(
            parent,
            w!("BUTTON"),
            WINDOW_STYLE((BS_OWNERDRAW | BS_NOTIFY) as u32),
            text,
            flags,
        )?;
        unsafe {
            let _ = EnableWindow(h, enabled);
        }
        Ok(h)
    }

    fn combo(&self) -> Result<HWND> {
        let h = self.child(
            self.body,
            w!("COMBOBOX"),
            WINDOW_STYLE(CBS_DROPDOWNLIST as u32) | WS_VSCROLL,
            "",
            0,
        )?;
        unsafe {
            let _ = SetWindowSubclass(h, Some(combo_proc), 1, 0);
        }
        Ok(h)
    }

    fn create_fixed(&mut self) -> Result<()> {
        let c = &self.form.companion;
        let (quiet, reduced, on_top, hide, login, updates) = (
            c.quiet,
            c.reduced_motion,
            c.always_on_top,
            c.hide_in_fullscreen,
            c.launch_at_login,
            c.check_updates,
        );
        let f = Fixed {
            profile: self.combo()?,
            add_profile: self.button(self.body, "Add", 0, true)?,
            remove_profile: self.button(self.body, "Remove", 0, true)?,
            add_server: self.button(self.body, "Add server", 0, true)?,
            mail_here: self.check(c.mail.here, true, false)?,
            teams_here: self.check(c.teams.here, true, false)?,
            teams_client: self.edit(&c.teams.client_id, false, Some(TEAMS_CLIENT_CUE), false)?,
            teams_tenant: self.edit(&c.teams.tenant, false, Some(TEAMS_TENANT_CUE), false)?,
            instructions: self.button(self.body, "Edit instructions...", 0, true)?,
            notes_on: self.check(c.notes.on, true, false)?,
            notes_folder: self.edit(&c.notes.folder, false, None, false)?,
            notes_browse: self.button(self.body, "Browse...", 0, true)?,
            notes_recap: self.check(c.notes.recap, true, false)?,
            notes_open: self.button(self.body, "Open folder", 0, true)?,
            cal_on: self.check(c.calendar.on, true, false)?,
            cal_link: self.edit(
                "",
                true,
                match c.calendar.link {
                    KeyState::Missing => None,
                    KeyState::Stored => Some(STORED_CUE),
                    KeyState::Remove => Some(REMOVE_CUE),
                },
                false,
            )?,
            cal_forget: self.button(self.body, "Forget link", F_LINK, true)?,
            cal_file: self.edit(&c.calendar.file, false, Some(ICS_CUE), false)?,
            cal_browse: self.button(self.body, "Browse...", 0, true)?,
            hotkey: self.edit(
                &self.form.companion.hotkey,
                false,
                Some(littleguy_core::hotkey::DEFAULT_HOTKEY),
                false,
            )?,
            screen_hotkey: self.edit(
                &self.form.companion.screen_hotkey,
                false,
                Some(littleguy_core::hotkey::DEFAULT_SCREEN_HOTKEY),
                false,
            )?,
            text_size: self.combo()?,
            limits: [self.combo()?, self.combo()?, self.combo()?, self.combo()?],
            quiet: self.check(quiet, true, false)?,
            reduced: self.check(reduced, true, false)?,
            on_top: self.check(on_top, true, false)?,
            hide_fs: self.check(hide, true, false)?,
            login: self.check(login, true, false)?,
            updates: self.check(updates, true, false)?,
            cheat: self.edit("", false, None, false)?,
            cheat_enter: self.button(self.body, "Try it", 0, true)?,
            cancel: self.button(self.hwnd, "Cancel", 0, true)?,
            save: self.button(self.hwnd, "Save", F_PRIMARY, true)?,
        };
        unsafe {
            // Enter in a field sends IDOK, Esc IDCANCEL (IsDialogMessage).
            SetWindowLongPtrW(f.save, GWLP_ID, IDOK.0 as isize);
            SetWindowLongPtrW(f.cancel, GWLP_ID, IDCANCEL.0 as isize);
            // The tiles are one group: arrow keys move inside it and stop
            // at the checkboxes, which start the next group.
            add_style(f.quiet, WS_GROUP.0);
        }
        self.fixed = f;
        let c = &self.form.companion;
        let mut tiles = Vec::with_capacity(c.characters.len());
        for (i, (_, name)) in c.characters.iter().enumerate() {
            let h = self.button(self.body, name, F_TILE | ((i as isize) << 8), true)?;
            if i == 0 {
                add_style(h, WS_GROUP.0);
            }
            tiles.push(h);
        }
        self.tiles = tiles;
        self.cheat_on = CHEATS
            .iter()
            .map(|c| match c.effect() {
                Some(_) => self.check(false, true, false),
                None => Ok(HWND::default()),
            })
            .collect::<Result<_>>()?;
        self.tick_cheats();
        let shown = c.memories.len().min(MEM_SHOWN);
        self.mem_pin = (0..shown)
            .map(|_| self.button(self.body, "", F_LINK, true))
            .collect::<Result<_>>()?;
        self.mem_forget = (0..shown)
            .map(|_| self.button(self.body, "", F_LINK, true))
            .collect::<Result<_>>()?;
        PORTRAITS.with(|p| *p.borrow_mut() = c.portraits.clone());
        SEL.set(c.character);
        FRAME.set(0);
        self.set_tab_stops();
        Ok(())
    }

    /// Tick the boxes of the cheat codes that are on.
    fn tick_cheats(&self) {
        for (i, h) in self.cheat_on.iter().enumerate() {
            if h.is_invalid() {
                continue;
            }
            let on = checked(&self.form, Ctl::CheatOn(i));
            let state = if on { BST_CHECKED } else { BST_UNCHECKED };
            unsafe {
                SendMessageW(*h, BM_SETCHECK, Some(WPARAM(state.0 as usize)), None);
            }
        }
    }

    /// Show what came of a cheat code, or of a box's click.
    fn show_cheats(&mut self, cheats: super::form::CheatsForm) {
        // The rest of what is typed stays as it is.
        self.read_controls();
        self.form.companion.cheats = cheats;
        self.tick_cheats();
        self.rebuild();
        // All of what was found if it fits, but the box at least.
        self.set_scroll(self.max_scroll());
        self.reveal(Ctl::Cheat);
    }

    /// Only the selected tile is a tab stop (radio-button style).
    fn set_tab_stops(&self) {
        for (i, h) in self.tiles.iter().enumerate() {
            unsafe {
                let st = GetWindowLongPtrW(*h, GWL_STYLE) as u32;
                let want = if i == self.form.companion.character {
                    st | WS_TABSTOP.0
                } else {
                    st & !WS_TABSTOP.0
                };
                if want != st {
                    SetWindowLongPtrW(*h, GWL_STYLE, want as isize);
                }
            }
        }
    }

    /// Pick character `i`: redraw the old and new tiles, move the tab stop,
    /// show its greeting and start its idle animation.
    fn select_char(&mut self, i: usize) {
        let old = self.form.companion.character;
        if i == old || i >= self.tiles.len() {
            return;
        }
        self.form.companion.character = i;
        SEL.set(i);
        self.set_tab_stops();
        for j in [old, i] {
            if let Some(h) = self.tiles.get(j) {
                unsafe {
                    let _ = InvalidateRect(Some(*h), None, false);
                }
            }
        }
        // The greeting below the grid changes.
        self.rebuild();
        self.start_anim();
    }

    /// (Re)start the selected tile's idle animation from its first frame;
    /// none with reduced motion on, or for a one-frame idle.
    fn start_anim(&self) {
        FRAME.set(0);
        unsafe {
            let _ = KillTimer(Some(self.hwnd), ANIM_TIMER);
        }
        if self.reduced_motion() {
            self.redraw_selected();
            return;
        }
        if let Some(ms) = self.frame_ms(0) {
            unsafe {
                SetTimer(Some(self.hwnd), ANIM_TIMER, ms, None);
            }
        }
        self.redraw_selected();
    }

    fn reduced_motion(&self) -> bool {
        unsafe {
            SendMessageW(self.fixed.reduced, BM_GETCHECK, None, None).0 == BST_CHECKED.0 as isize
        }
    }

    /// How long the selected character shows frame `n`, if its idle moves.
    fn frame_ms(&self, n: usize) -> Option<u32> {
        PORTRAITS.with(|p| {
            let p = p.borrow();
            let p = p.get(self.form.companion.character)?;
            (p.frames.len() > 1).then(|| p.frame_ms.get(n).copied().unwrap_or(150).max(30))
        })
    }

    fn redraw_selected(&self) {
        if let Some(h) = self.tiles.get(self.form.companion.character) {
            unsafe {
                let _ = InvalidateRect(Some(*h), None, false);
            }
        }
    }

    fn next_frame(&self) {
        let n = PORTRAITS.with(|p| {
            p.borrow()
                .get(self.form.companion.character)
                .map_or(1, |p| p.frames.len().max(1))
        });
        let f = (FRAME.get() + 1) % n;
        FRAME.set(f);
        match self.frame_ms(f) {
            Some(ms) if !self.reduced_motion() => unsafe {
                SetTimer(Some(self.hwnd), ANIM_TIMER, ms, None);
            },
            _ => unsafe {
                let _ = KillTimer(Some(self.hwnd), ANIM_TIMER);
            },
        }
        self.redraw_selected();
    }

    fn create_model(&self, i: usize) -> Result<ModelCtls> {
        let m = self.form.models[i].clone();
        let key_cue = match m.key {
            KeyState::Missing => None,
            KeyState::Stored => Some(STORED_CUE),
            KeyState::Remove => Some(REMOVE_CUE),
        };
        Ok(ModelCtls {
            id: self.edit(&m.id, false, None, false)?,
            base_url: self.edit(&m.base_url, false, Some(BASE_URL_CUE), false)?,
            model: self.edit(&m.model, false, Some("as your gateway names it"), false)?,
            key: self.edit("", true, key_cue, false)?,
            remove_key: self.button(self.body, "Remove key", F_LINK, true)?,
            context: self.edit(&m.context_tokens, false, None, false)?,
            max_out: self.edit(&m.max_output_tokens, false, None, false)?,
            temp: self.edit(&m.temperature, false, None, false)?,
            timeout: self.edit(&m.timeout_secs, false, None, false)?,
            tools: self.check(m.supports_tools, true, false)?,
            streaming: self.check(m.supports_streaming, true, false)?,
            allow_http: self.check(m.allow_http, true, false)?,
            images: self.check(m.supports_images, true, false)?,
            chat: self.check(m.chat, true, false)?,
            test: self.button(self.body, "Test connection", 0, true)?,
        })
    }

    fn create_server(&self, i: usize) -> Result<ServerCtls> {
        let s = self.form.servers[i].clone();
        let ask_again = self.button(self.body, ask_again_label(&s), F_LINK | F_CARD, true)?;
        if s.is_local() {
            return Ok(ServerCtls {
                ask_again,
                ..Default::default()
            });
        }
        let cue = match s.token {
            KeyState::Missing => None,
            KeyState::Stored => Some(STORED_CUE),
            KeyState::Remove => Some(REMOVE_CUE),
        };
        Ok(ServerCtls {
            id: self.edit(&s.id, false, None, true)?,
            url: self.edit(&s.url, false, Some(MCP_URL_CUE), true)?,
            enabled: self.check(s.enabled, true, true)?,
            token: self.edit("", true, cue, true)?,
            remove_token: self.button(self.body, "Remove token", F_LINK | F_CARD, true)?,
            remove: self.button(self.body, "Remove", F_LINK | F_CARD, true)?,
            here: self.check(s.here, true, true)?,
            reads: self.check(s.allow_reads, true, true)?,
            sign_in: self.button(self.body, sign_in_label(&s), 0, s.saved)?,
            ask_again,
        })
    }

    fn fill_profile_combo(&self) {
        unsafe {
            let c = self.fixed.profile;
            SendMessageW(c, CB_RESETCONTENT, None, None);
            for (i, m) in self.form.models.iter().enumerate() {
                let id = self
                    .models
                    .get(i)
                    .map_or(m.id.clone(), |h| super::window_text(h.id));
                let t = HSTRING::from(if id.is_empty() {
                    "(no id)"
                } else {
                    id.as_str()
                });
                SendMessageW(c, CB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
            }
            let sel = self.form.selected.unwrap_or(usize::MAX);
            SendMessageW(c, CB_SETCURSEL, Some(WPARAM(sel)), None);
            let _ = EnableWindow(self.fixed.remove_profile, self.form.selected.is_some());
        }
    }

    fn fill_text_sizes(&self) {
        let c = &self.form.companion;
        for label in text_size_labels(c) {
            let t = HSTRING::from(label);
            unsafe {
                SendMessageW(
                    self.fixed.text_size,
                    CB_ADDSTRING,
                    None,
                    Some(LPARAM(t.as_ptr() as isize)),
                );
            }
        }
        let sel = WPARAM(text_size_index(c.text_size));
        unsafe {
            SendMessageW(self.fixed.text_size, CB_SETCURSEL, Some(sel), None);
        }
    }

    fn fill_limits(&self) {
        for (spec, h) in LIMITS.iter().zip(self.fixed.limits) {
            let now = spec.get(&self.form.companion.limits);
            let choices = spec.choices(now);
            for v in &choices {
                let t = HSTRING::from(spec.show(*v));
                unsafe {
                    SendMessageW(h, CB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
                }
            }
            let at = choices.iter().position(|v| *v == now).unwrap_or(0);
            unsafe {
                SendMessageW(h, CB_SETCURSEL, Some(WPARAM(at)), None);
            }
        }
    }

    fn hwnd_of(&self, ctl: Ctl) -> Option<HWND> {
        let f = &self.fixed;
        let h = match ctl {
            Ctl::ProfileCombo => f.profile,
            Ctl::AddProfile => f.add_profile,
            Ctl::RemoveProfile => f.remove_profile,
            Ctl::AddServer => f.add_server,
            Ctl::MailHere => f.mail_here,
            Ctl::TeamsHere => f.teams_here,
            Ctl::TeamsClient => f.teams_client,
            Ctl::TeamsTenant => f.teams_tenant,
            Ctl::EditInstructions => f.instructions,
            Ctl::NotesOn => f.notes_on,
            Ctl::NotesFolder => f.notes_folder,
            Ctl::NotesBrowse => f.notes_browse,
            Ctl::NotesRecap => f.notes_recap,
            Ctl::NotesOpen => f.notes_open,
            Ctl::CalOn => f.cal_on,
            Ctl::CalLink => f.cal_link,
            Ctl::CalForget => f.cal_forget,
            Ctl::CalFile => f.cal_file,
            Ctl::CalBrowse => f.cal_browse,
            Ctl::Char(i) => *self.tiles.get(i)?,
            Ctl::Hotkey => f.hotkey,
            Ctl::ScreenHotkey => f.screen_hotkey,
            Ctl::TextSize => f.text_size,
            Ctl::Limit(i) => *f.limits.get(i)?,
            Ctl::Quiet => f.quiet,
            Ctl::Reduced => f.reduced,
            Ctl::OnTop => f.on_top,
            Ctl::HideFs => f.hide_fs,
            Ctl::Login => f.login,
            Ctl::Updates => f.updates,
            Ctl::Cheat => f.cheat,
            Ctl::CheatEnter => f.cheat_enter,
            Ctl::CheatOn(i) => *self.cheat_on.get(i)?,
            Ctl::MemPin(i) => *self.mem_pin.get(i)?,
            Ctl::MemForget(i) => *self.mem_forget.get(i)?,
            Ctl::M(i, c) => self.models.get(i)?.get(c),
            Ctl::S(i, c) => self.servers.get(i)?.get(c),
        };
        (!h.is_invalid()).then_some(h)
    }

    fn ctl_of(&self, h: HWND) -> Option<Ctl> {
        let f = &self.fixed;
        for (ctl, hh) in [
            (Ctl::ProfileCombo, f.profile),
            (Ctl::AddProfile, f.add_profile),
            (Ctl::RemoveProfile, f.remove_profile),
            (Ctl::AddServer, f.add_server),
            (Ctl::EditInstructions, f.instructions),
            (Ctl::NotesOn, f.notes_on),
            (Ctl::MailHere, f.mail_here),
            (Ctl::TeamsHere, f.teams_here),
            (Ctl::TeamsClient, f.teams_client),
            (Ctl::TeamsTenant, f.teams_tenant),
            (Ctl::NotesFolder, f.notes_folder),
            (Ctl::NotesBrowse, f.notes_browse),
            (Ctl::NotesRecap, f.notes_recap),
            (Ctl::NotesOpen, f.notes_open),
            (Ctl::CalOn, f.cal_on),
            (Ctl::CalLink, f.cal_link),
            (Ctl::CalForget, f.cal_forget),
            (Ctl::CalFile, f.cal_file),
            (Ctl::CalBrowse, f.cal_browse),
            (Ctl::Hotkey, f.hotkey),
            (Ctl::ScreenHotkey, f.screen_hotkey),
            (Ctl::TextSize, f.text_size),
            (Ctl::Quiet, f.quiet),
            (Ctl::Reduced, f.reduced),
            (Ctl::OnTop, f.on_top),
            (Ctl::HideFs, f.hide_fs),
            (Ctl::Login, f.login),
            (Ctl::Updates, f.updates),
            (Ctl::Cheat, f.cheat),
            (Ctl::CheatEnter, f.cheat_enter),
        ] {
            if hh == h {
                return Some(ctl);
            }
        }
        if let Some(i) = self.tiles.iter().position(|t| *t == h) {
            return Some(Ctl::Char(i));
        }
        if let Some(i) = self.cheat_on.iter().position(|t| *t == h) {
            return Some(Ctl::CheatOn(i));
        }
        if let Some(i) = self.mem_pin.iter().position(|t| *t == h) {
            return Some(Ctl::MemPin(i));
        }
        if let Some(i) = self.mem_forget.iter().position(|t| *t == h) {
            return Some(Ctl::MemForget(i));
        }
        if let Some(i) = self.fixed.limits.iter().position(|t| *t == h) {
            return Some(Ctl::Limit(i));
        }
        const M: [MCtl; 15] = [
            MCtl::Id,
            MCtl::BaseUrl,
            MCtl::Model,
            MCtl::Key,
            MCtl::RemoveKey,
            MCtl::Context,
            MCtl::MaxOut,
            MCtl::Temp,
            MCtl::Timeout,
            MCtl::Tools,
            MCtl::Streaming,
            MCtl::AllowHttp,
            MCtl::Images,
            MCtl::Chat,
            MCtl::Test,
        ];
        const S: [SCtl; 10] = [
            SCtl::Id,
            SCtl::Url,
            SCtl::Enabled,
            SCtl::Token,
            SCtl::RemoveToken,
            SCtl::Remove,
            SCtl::Here,
            SCtl::Reads,
            SCtl::SignIn,
            SCtl::AskAgain,
        ];
        for (i, m) in self.models.iter().enumerate() {
            if let Some(c) = M.iter().find(|c| m.get(**c) == h) {
                return Some(Ctl::M(i, *c));
            }
        }
        for (i, s) in self.servers.iter().enumerate() {
            if let Some(c) = S.iter().find(|c| s.get(**c) == h) {
                return Some(Ctl::S(i, *c));
            }
        }
        None
    }

    // ---- layout ----

    fn body_rect_px(&self) -> RECT {
        let (_, h) = self.size_dip();
        let s = self.scale();
        let top = HEADER_H + Banner::space(self.banner.as_ref());
        RECT {
            left: 0,
            top: (top * s).round() as i32,
            right: (W * s).round() as i32,
            bottom: ((h - FOOTER_H) * s).round() as i32,
        }
    }

    fn body_h(&self) -> f32 {
        let r = self.body_rect_px();
        (r.bottom - r.top) as f32 / self.scale()
    }

    fn place_body(&mut self) {
        let r = self.body_rect_px();
        unsafe {
            let _ = SetWindowPos(
                self.body,
                None,
                r.left,
                r.top,
                r.right - r.left,
                (r.bottom - r.top).max(1),
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
            );
            let (w, h) = self.size_dip();
            let s = self.scale();
            let (save, cancel) = footer_buttons(w, h);
            for (b, r) in [(self.fixed.save, save), (self.fixed.cancel, cancel)] {
                let _ = SetWindowPos(
                    b,
                    None,
                    (r.left * s).round() as i32,
                    (r.top * s).round() as i32,
                    ((r.right - r.left) * s).round() as i32,
                    ((r.bottom - r.top) * s).round() as i32,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        self.scroll = self.snap(self.scroll);
    }

    fn max_scroll(&self) -> f32 {
        (self.layout.height - self.body_h()).max(0.0)
    }

    /// A scroll position in range, on a whole pixel: scrolling then moves
    /// the drawing and the controls by exactly the same amount.
    fn snap(&self, v: f32) -> f32 {
        let s = self.scale();
        (v.clamp(0.0, self.max_scroll()) * s).round() / s
    }

    fn rebuild(&mut self) {
        match build_layout(&self.gfx, &self.form) {
            Ok(l) => self.layout = l,
            Err(e) => tracing::warn!(error = %e, "settings layout failed"),
        }
        self.scroll = self.snap(self.scroll);
        self.apply_layout();
    }

    /// Put every visible control where the layout says (scrolled), in Tab
    /// order, and hide the rest.
    fn apply_layout(&mut self) {
        let s = self.scale();
        let px = |v: f32| (v * s).round() as i32;
        let mut visible: Vec<HWND> = Vec::new();
        let mut prev: Option<HWND> = None;
        let line = self.line_px;
        for (ctl, r) in &self.layout.ctls {
            let Some(h) = self.hwnd_of(*ctl) else {
                continue;
            };
            let top = r.top - self.scroll;
            let kind = self.layout.items.iter().find_map(|it| match it {
                Item::Field { ctl: c, kind, .. } if c == ctl => Some(*kind),
                _ => None,
            });
            let (x, y, w, hh) = match kind {
                Some(FieldKind::Edit) | Some(FieldKind::Password) => {
                    let y = px(top) + (px(FIELD_H) - line) / 2;
                    (px(r.left + 8.0), y, px(r.right - r.left - 16.0), line)
                }
                Some(FieldKind::Combo) => {
                    unsafe {
                        SendMessageW(
                            h,
                            CB_SETITEMHEIGHT,
                            Some(WPARAM(usize::MAX)),
                            Some(LPARAM((px(FIELD_H) - 6).max(line) as isize)),
                        );
                    }
                    (px(r.left), px(top), px(r.right - r.left), px(200.0))
                }
                None => (
                    px(r.left),
                    px(top),
                    px(r.right - r.left),
                    px(r.bottom - r.top),
                ),
            };
            unsafe {
                let after = prev.unwrap_or(HWND_TOP);
                let _ = SetWindowPos(
                    h,
                    Some(after),
                    x,
                    y,
                    w.max(1),
                    hh.max(1),
                    // Not the old pixels: another control may have been
                    // moved over them already.
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOCOPYBITS,
                );
            }
            prev = Some(h);
            visible.push(h);
        }
        let all: Vec<HWND> = self
            .models
            .iter()
            .flat_map(|m| m.all())
            .chain(self.servers.iter().flat_map(|s| s.all()))
            .chain([
                self.fixed.profile,
                self.fixed.add_profile,
                self.fixed.remove_profile,
                self.fixed.add_server,
                self.fixed.mail_here,
                self.fixed.teams_here,
                self.fixed.teams_client,
                self.fixed.teams_tenant,
                self.fixed.notes_on,
                self.fixed.notes_folder,
                self.fixed.notes_browse,
                self.fixed.notes_recap,
                self.fixed.notes_open,
                self.fixed.cal_on,
                self.fixed.cal_link,
                self.fixed.cal_forget,
                self.fixed.cal_file,
                self.fixed.cal_browse,
                self.fixed.hotkey,
                self.fixed.screen_hotkey,
                self.fixed.text_size,
                self.fixed.quiet,
                self.fixed.reduced,
                self.fixed.on_top,
                self.fixed.hide_fs,
                self.fixed.login,
                self.fixed.updates,
            ])
            .chain(self.cheat_on.iter().copied())
            .chain(self.mem_pin.iter().copied())
            .chain(self.mem_forget.iter().copied())
            .chain(self.fixed.limits)
            .filter(|h| !h.is_invalid())
            .collect();
        for h in all {
            if !visible.contains(&h) {
                unsafe {
                    let _ = ShowWindow(h, SW_HIDE);
                }
            }
        }
        self.invalidate_all();
        self.flush();
    }

    fn invalidate_all(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            let _ = InvalidateRect(Some(self.body), None, false);
        }
    }

    /// Paint everything that is waiting for it now: the drawing first, then
    /// the controls on it.
    fn flush(&mut self) {
        for h in [self.hwnd, self.body] {
            if unsafe { GetUpdateRect(h, None, false) }.as_bool() {
                self.paint(h);
            }
        }
        unsafe {
            let _ = RedrawWindow(Some(self.hwnd), None, None, RDW_UPDATENOW | RDW_ALLCHILDREN);
        }
    }

    /// Where the scroll thumb's column starts in the body.
    fn thumb_left_px(&self) -> i32 {
        ((W - THUMB_COL) * self.scale()).floor() as i32
    }

    /// Which separator lines show: content above, content below.
    fn more_content(&self) -> (bool, bool) {
        (
            self.scroll > 0.5,
            self.scroll + self.body_h() < self.layout.height - 0.5,
        )
    }

    /// Scroll to `v`: the body and the controls on it move as one block, and
    /// only the strip that came into view is drawn, before this returns.
    /// Moving the controls one by one instead lets the screen show them
    /// half moved, and lets one copy pixels of another it passes over.
    fn set_scroll(&mut self, v: f32) {
        let v = self.snap(v);
        let s = self.scale();
        let px = |v: f32| (v * s).round() as i32;
        let dy = px(self.scroll) - px(v);
        if dy == 0 {
            return;
        }
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() || IsIconic(self.hwnd).as_bool() {
                self.scroll = v;
                self.apply_layout();
                return;
            }
            // What is still unpainted would be moved along unpainted.
            self.flush();
            let before = self.more_content();
            self.scroll = v;
            let mut rc = RECT::default();
            let _ = GetClientRect(self.body, &mut rc);
            // The scroll thumb stays out of the move and is drawn anew.
            let bar = self.thumb_left_px();
            let content = RECT { right: bar, ..rc };
            let thumb = RECT { left: bar, ..rc };
            let _ = HideCaret(None);
            ScrollWindowEx(
                self.body,
                0,
                dy,
                None,
                Some(&content),
                None,
                None,
                SW_SCROLLCHILDREN | SW_INVALIDATE,
            );
            if GetUpdateRect(self.body, None, false).as_bool() {
                self.paint(self.body);
            }
            let _ = InvalidateRect(Some(self.body), Some(&thumb), false);
            if self.more_content() != before {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            self.flush();
            let _ = ShowCaret(None);
        }
    }

    /// Scroll so a control (and its field) is fully visible.
    fn reveal(&mut self, ctl: Ctl) {
        let Some((_, r)) = self.layout.ctls.iter().find(|(c, _)| *c == ctl) else {
            return;
        };
        let (top, bottom) = (r.top - 8.0, r.bottom + 8.0);
        let bh = self.body_h();
        if top < self.scroll {
            self.set_scroll(top);
        } else if bottom > self.scroll + bh {
            self.set_scroll(bottom - bh);
        }
    }

    fn set_banner(&mut self, kind: BannerKind, text: &str) {
        self.banner = Banner::new(&self.gfx, kind, text).ok();
        self.place_body();
        self.apply_layout();
    }

    fn apply_dpi(&mut self, dpi: u32) {
        self.dpi = dpi;
        DPI.set(dpi);
        let (font, line) = super::control_font(dpi, 13.5, self.hwnd);
        let old = std::mem::replace(&mut self.font, font);
        self.line_px = line;
        let all: Vec<HWND> = self
            .models
            .iter()
            .flat_map(|m| m.all())
            .chain(self.servers.iter().flat_map(|s| s.all()))
            .chain(self.tiles.iter().copied())
            .chain(self.mem_pin.iter().copied())
            .chain(self.mem_forget.iter().copied())
            .chain(self.fixed.limits)
            .chain([
                self.fixed.profile,
                self.fixed.hotkey,
                self.fixed.screen_hotkey,
                self.fixed.text_size,
                self.fixed.save,
                self.fixed.cancel,
                self.fixed.add_profile,
                self.fixed.remove_profile,
                self.fixed.add_server,
                self.fixed.teams_client,
                self.fixed.teams_tenant,
                self.fixed.notes_folder,
                self.fixed.notes_browse,
                self.fixed.notes_open,
                self.fixed.cal_link,
                self.fixed.cal_forget,
                self.fixed.cal_file,
                self.fixed.cal_browse,
                self.fixed.cheat,
                self.fixed.cheat_enter,
            ])
            .filter(|h| !h.is_invalid())
            .collect();
        unsafe {
            for h in all {
                SendMessageW(
                    h,
                    WM_SETFONT,
                    Some(WPARAM(font.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
            if !old.is_invalid() {
                let _ = DeleteObject(old.into());
            }
        }
    }

    // ---- painting ----

    fn paint(&mut self, which: HWND) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(which, &mut ps);
            let is_body = which == self.body;
            if self.dc.is_none() {
                if let Ok(rt) = super::dc_target(&self.gfx.d2d) {
                    if let Ok(b) = rt.CreateSolidColorBrush(&col(0, 1.0), None) {
                        self.dc = Some((rt, b));
                    }
                }
            }
            let part = ps.rcPaint;
            // Scrolling redraws the thumb's column on its own: bind just
            // that. Otherwise the whole window, or Direct2D may put a line
            // of text a pixel off from where a full repaint has it.
            let mut rc = part;
            if !(is_body && part.left >= self.thumb_left_px()) {
                let _ = GetClientRect(which, &mut rc);
            }
            let mut lost = false;
            if let Some((rt, b)) = self.dc.as_ref().filter(|_| !IsRectEmpty(&part).as_bool()) {
                rt.SetDpi(self.dpi as f32, self.dpi as f32);
                if rt.BindDC(ps.hdc, &rc).is_ok() {
                    let v = self.view();
                    let s = self.scale();
                    rt.BeginDraw();
                    rt.SetTransform(&windows_numerics::Matrix3x2::translation(
                        -rc.left as f32 / s,
                        -rc.top as f32 / s,
                    ));
                    rt.PushAxisAlignedClip(
                        &rect(
                            part.left as f32 / s,
                            part.top as f32 / s,
                            part.right as f32 / s,
                            part.bottom as f32 / s,
                        ),
                        D2D1_ANTIALIAS_MODE_ALIASED,
                    );
                    if is_body {
                        paint_body(rt, b, &v);
                    } else {
                        paint_outer(rt, b, &v);
                    }
                    rt.PopAxisAlignedClip();
                    lost = rt
                        .EndDraw(None, None)
                        .is_err_and(|e| e.code() == D2DERR_RECREATE_TARGET);
                }
            }
            if lost {
                self.dc = None;
                let _ = InvalidateRect(Some(which), None, false);
            }
            let _ = EndPaint(which, &ps);
        }
    }

    // ---- actions ----

    fn select_profile(&mut self, i: Option<usize>) {
        self.form.selected = i.filter(|i| *i < self.form.models.len());
        self.fill_profile_combo();
        self.rebuild();
    }

    fn toggle_key(&mut self, ctl: Ctl) {
        let (state, edit) = match ctl {
            Ctl::M(i, _) => (
                self.form.models.get_mut(i).map(|m| &mut m.key),
                self.models.get(i).map(|c| c.key),
            ),
            Ctl::S(i, _) => (
                self.form.servers.get_mut(i).map(|s| &mut s.token),
                self.servers.get(i).map(|c| c.token),
            ),
            Ctl::CalForget => (
                Some(&mut self.form.companion.calendar.link),
                Some(self.fixed.cal_link),
            ),
            _ => return,
        };
        let (Some(state), Some(edit)) = (state, edit) else {
            return;
        };
        *state = match *state {
            KeyState::Stored => KeyState::Remove,
            KeyState::Remove => KeyState::Stored,
            KeyState::Missing => KeyState::Missing,
        };
        set_cue(
            edit,
            Some(if *state == KeyState::Remove {
                REMOVE_CUE
            } else {
                STORED_CUE
            }),
        );
        let label = match (ctl, *state) {
            (Ctl::CalForget, KeyState::Remove) => "Keep link",
            (Ctl::CalForget, _) => "Forget link",
            (Ctl::M(..), KeyState::Remove) => "Keep key",
            (Ctl::M(..), _) => "Remove key",
            (_, KeyState::Remove) => "Keep token",
            _ => "Remove token",
        };
        if let Some(h) = self.hwnd_of(ctl) {
            unsafe {
                let _ = SetWindowTextW(h, &HSTRING::from(label));
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
        self.rebuild();
    }

    fn command(&mut self, ctl: Ctl, code: u32) -> Action {
        let focus_in = matches!(code, EN_SETFOCUS | BN_SETFOCUS) || code == CBN_SETFOCUS;
        let focus_out = matches!(code, EN_KILLFOCUS | BN_KILLFOCUS) || code == CBN_KILLFOCUS;
        if focus_in {
            // Arrow keys move focus between tiles; focus picks, like a radio.
            if let Ctl::Char(i) = ctl {
                self.select_char(i);
            }
            self.focus = Some(ctl);
            self.reveal(ctl);
            self.invalidate_all();
            return Action::None;
        }
        if focus_out {
            if self.focus == Some(ctl) {
                self.focus = None;
                self.invalidate_all();
            }
            return Action::None;
        }
        if code == EN_CHANGE {
            if self.error == Some(ctl) {
                self.error = None;
                self.invalidate_all();
            }
            if let Ctl::M(i, MCtl::Id) = ctl {
                // Keep the profile list in step with the id being typed.
                if let Some(h) = self.models.get(i).map(|m| m.id) {
                    let id = super::window_text(h);
                    unsafe {
                        let c = self.fixed.profile;
                        SendMessageW(c, CB_DELETESTRING, Some(WPARAM(i)), None);
                        let t = HSTRING::from(if id.is_empty() {
                            "(no id)"
                        } else {
                            id.as_str()
                        });
                        SendMessageW(
                            c,
                            CB_INSERTSTRING,
                            Some(WPARAM(i)),
                            Some(LPARAM(t.as_ptr() as isize)),
                        );
                        SendMessageW(c, CB_SETCURSEL, Some(WPARAM(i)), None);
                    }
                }
            }
            return Action::None;
        }
        if code == CBN_SELCHANGE && ctl == Ctl::ProfileCombo {
            let i = unsafe { SendMessageW(self.fixed.profile, CB_GETCURSEL, None, None).0 };
            self.select_profile((i >= 0).then_some(i as usize));
            return Action::None;
        }
        if code != BN_CLICKED {
            return Action::None;
        }
        match ctl {
            Ctl::AddProfile => {
                self.read_controls();
                let i = self.form.add_model();
                match self.create_model(i) {
                    Ok(c) => self.models.push(c),
                    Err(e) => {
                        tracing::warn!(error = %e, "could not add profile controls");
                        self.form.remove_model(i);
                        return Action::None;
                    }
                }
                self.select_profile(Some(i));
                return self
                    .models
                    .get(i)
                    .map_or(Action::None, |m| Action::Focus(m.id));
            }
            Ctl::RemoveProfile => {
                if let Some(i) = self.form.selected {
                    self.read_controls();
                    let c = self.models.remove(i);
                    destroy_all(&c.all());
                    self.form.remove_model(i);
                    self.focus = None;
                    self.error = None;
                    self.select_profile(self.form.selected);
                }
            }
            Ctl::AddServer => {
                self.read_controls();
                let i = self.form.add_server();
                match self.create_server(i) {
                    Ok(c) => self.servers.push(c),
                    Err(e) => {
                        tracing::warn!(error = %e, "could not add server controls");
                        self.form.remove_server(i);
                        return Action::None;
                    }
                }
                self.rebuild();
                self.reveal(Ctl::S(i, SCtl::Token));
                return self
                    .servers
                    .get(i)
                    .map_or(Action::None, |s| Action::Focus(s.id));
            }
            Ctl::S(i, SCtl::Remove) => {
                self.read_controls();
                if i < self.servers.len() {
                    let c = self.servers.remove(i);
                    destroy_all(&c.all());
                    self.form.remove_server(i);
                    self.focus = None;
                    self.error = None;
                    self.rebuild();
                }
                return Action::Focus(self.fixed.add_server);
            }
            Ctl::M(_, MCtl::RemoveKey) | Ctl::S(_, SCtl::RemoveToken) | Ctl::CalForget => {
                self.toggle_key(ctl)
            }
            Ctl::CalBrowse => return Action::CalBrowse,
            Ctl::M(i, MCtl::Test) => return Action::Test(i),
            Ctl::S(i, SCtl::SignIn) => return Action::SignIn(i),
            Ctl::S(i, SCtl::AskAgain) => {
                self.read_controls();
                if let Some(s) = self.form.servers.get_mut(i) {
                    s.ask_again = !s.ask_again;
                }
                self.rebuild();
                self.invalidate_all();
            }
            Ctl::M(i, MCtl::Chat) => {
                // One chat profile: ticking this one unticks the others.
                let on = self.models.get(i).is_some_and(|c| unsafe {
                    SendMessageW(c.chat, BM_GETCHECK, None, None).0 == BST_CHECKED.0 as isize
                });
                if on {
                    for (j, c) in self.models.iter().enumerate() {
                        if j != i {
                            unsafe {
                                SendMessageW(c.chat, BM_SETCHECK, Some(WPARAM(0)), None);
                            }
                        }
                    }
                }
                self.read_controls();
            }
            Ctl::EditInstructions => return Action::EditInstructions,
            Ctl::NotesBrowse => return Action::NotesBrowse,
            Ctl::NotesOpen => return Action::NotesOpen,
            Ctl::Char(i) => self.select_char(i),
            Ctl::Reduced => self.start_anim(),
            Ctl::CheatEnter => return Action::Cheat,
            Ctl::CheatOn(i) => return Action::CheatOn(i),
            Ctl::MemPin(i) | Ctl::MemForget(i) => {
                self.read_controls();
                if let Some(m) = self.form.companion.memories.get_mut(i) {
                    match ctl {
                        Ctl::MemForget(_) => m.forget = !m.forget,
                        _ if !m.forget => m.pin = !m.pin,
                        _ => {}
                    }
                }
                self.rebuild();
                self.invalidate_all();
            }
            _ => {}
        }
        Action::None
    }

    /// Copy the controls' (non-secret) values into the form.
    fn read_controls(&mut self) {
        let checked = |h: HWND| unsafe {
            SendMessageW(h, BM_GETCHECK, None, None).0 == BST_CHECKED.0 as isize
        };
        for (m, c) in self.form.models.iter_mut().zip(&self.models) {
            m.id = super::window_text(c.id);
            m.base_url = super::window_text(c.base_url);
            m.model = super::window_text(c.model);
            m.context_tokens = super::window_text(c.context);
            m.max_output_tokens = super::window_text(c.max_out);
            m.temperature = super::window_text(c.temp);
            m.timeout_secs = super::window_text(c.timeout);
            m.supports_tools = checked(c.tools);
            m.supports_streaming = checked(c.streaming);
            m.allow_http = checked(c.allow_http);
            m.supports_images = checked(c.images);
            m.chat = checked(c.chat);
        }
        for (s, c) in self.form.servers.iter_mut().zip(&self.servers) {
            if s.is_local() {
                continue;
            }
            s.id = super::window_text(c.id);
            s.url = super::window_text(c.url);
            s.enabled = checked(c.enabled);
            s.here = checked(c.here);
            s.allow_reads = checked(c.reads);
        }
        let f = &self.fixed;
        // The character is already in the form: tiles set it when picked.
        let comp = &mut self.form.companion;
        comp.hotkey = super::window_text(f.hotkey);
        comp.screen_hotkey = super::window_text(f.screen_hotkey);
        let size = unsafe { SendMessageW(f.text_size, CB_GETCURSEL, None, None) }.0;
        comp.text_size = match size {
            1.. => super::TEXT_SIZES
                .get(size as usize - 1)
                .copied()
                .unwrap_or(0),
            _ => 0,
        };
        for (spec, h) in LIMITS.iter().zip(f.limits) {
            let at = unsafe { SendMessageW(h, CB_GETCURSEL, None, None) }.0;
            let choices = spec.choices(spec.get(&comp.limits));
            if let Some(v) = usize::try_from(at).ok().and_then(|i| choices.get(i)) {
                (spec.set)(&mut comp.limits, *v);
            }
        }
        comp.quiet = checked(f.quiet);
        comp.reduced_motion = checked(f.reduced);
        comp.always_on_top = checked(f.on_top);
        comp.hide_in_fullscreen = checked(f.hide_fs);
        comp.launch_at_login = checked(f.login);
        comp.check_updates = checked(f.updates);
        comp.notes.on = checked(f.notes_on);
        comp.mail.here = checked(f.mail_here);
        comp.teams.here = checked(f.teams_here);
        comp.teams.client_id = super::window_text(f.teams_client);
        comp.teams.tenant = super::window_text(f.teams_tenant);
        comp.notes.folder = super::window_text(f.notes_folder);
        comp.notes.recap = checked(f.notes_recap);
        comp.calendar.on = checked(f.cal_on);
        comp.calendar.file = super::window_text(f.cal_file);
    }

    fn show_error(&mut self, e: &FormError) -> Option<HWND> {
        let ctl = e.field.map(ctl_for_field);
        if let Some(Ctl::M(i, _)) = ctl {
            if self.form.selected != Some(i) {
                self.select_profile(Some(i));
            }
        }
        self.error = ctl;
        self.set_banner(BannerKind::Error, &e.message);
        if let Some(c) = ctl {
            self.reveal(c);
        }
        ctl.and_then(|c| self.hwnd_of(c))
    }

    fn hit_check_label(&self, x: f32, y: f32) -> Option<Ctl> {
        let cy = y + self.scroll;
        self.layout.items.iter().find_map(|it| match it {
            Item::Check {
                ctl, hit, enabled, ..
            } if *enabled && gfx::contains(hit, x, cy) => Some(*ctl),
            _ => None,
        })
    }

    fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<(isize, Action)> {
        let is_body = hwnd == self.body;
        let s = self.scale();
        unsafe {
            match msg {
                WM_PAINT => {
                    self.paint(hwnd);
                    Some((0, Action::None))
                }
                WM_SIZE if !is_body => {
                    self.place_body();
                    self.apply_layout();
                    Some((0, Action::None))
                }
                WM_DPICHANGED if !is_body => {
                    self.apply_dpi(super::zoomed(crate::win::LOWORD(wp.0)));
                    // Apply Windows' suggested rect once the borrow is released
                    // (the move sends WM_SIZE, which needs the state).
                    let r = *(lp.0 as *const RECT);
                    let _ = PostMessageW(
                        Some(hwnd),
                        WM_APP_MOVE,
                        WPARAM(0),
                        LPARAM(Box::into_raw(Box::new(r)) as isize),
                    );
                    Some((0, Action::None))
                }
                WM_COMMAND => {
                    let code = crate::win::HIWORD(wp.0);
                    let id = crate::win::LOWORD(wp.0) as i32;
                    let from = HWND(lp.0 as *mut _);
                    // Enter / Esc from IsDialogMessage arrive as IDOK / IDCANCEL.
                    let save = from == self.fixed.save || (lp.0 == 0 && id == IDOK.0);
                    let cancel = from == self.fixed.cancel || (lp.0 == 0 && id == IDCANCEL.0);
                    // Enter in the cheat codes' box tries what is there.
                    let f = &self.fixed;
                    if save && id == IDOK.0 && [f.cheat, f.cheat_enter].contains(&GetFocus()) {
                        return Some((0, Action::Cheat));
                    }
                    if save || cancel {
                        let a = match (code == BN_CLICKED, save) {
                            (true, true) => Action::Save,
                            (true, false) => Action::Close,
                            _ => Action::None,
                        };
                        return Some((0, a));
                    }
                    let ctl = self.ctl_of(from)?;
                    Some((0, self.command(ctl, code)))
                }
                WM_MOUSEWHEEL => {
                    let delta = crate::win::HIWORD(wp.0) as u16 as i16 as f32 / 120.0;
                    let lines = if self.wheel_lines == u32::MAX {
                        10.0
                    } else {
                        self.wheel_lines.max(1) as f32
                    };
                    self.wheel -= delta * lines * LINE_STEP / 3.0;
                    // A fine wheel or a touchpad sends these faster than a
                    // screen can follow: scroll once for all that wait.
                    let mut m = MSG::default();
                    let more =
                        PeekMessageW(&mut m, None, WM_MOUSEWHEEL, WM_MOUSEWHEEL, PM_NOREMOVE)
                            .as_bool()
                            && (m.hwnd == self.hwnd || IsChild(self.hwnd, m.hwnd).as_bool());
                    if !more {
                        let want = (self.scroll + std::mem::take(&mut self.wheel))
                            .clamp(0.0, self.max_scroll());
                        self.set_scroll(want);
                        self.wheel = want - self.scroll;
                    }
                    Some((0, Action::None))
                }
                WM_MOUSEMOVE => {
                    let (x, y) = lparam_pt(lp);
                    let (x, y) = (x as f32 / s, y as f32 / s);
                    if !self.tracking {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        self.tracking = true;
                    }
                    if is_body {
                        if let Some((y0, s0)) = self.thumb_drag {
                            let bh = self.body_h();
                            let th = (bh * bh / self.layout.height).max(28.0);
                            let ratio = self.max_scroll() / (bh - 6.0 - th).max(1.0);
                            self.set_scroll(s0 + (y - y0) * ratio);
                        }
                    } else {
                        let (w, _) = self.size_dip();
                        let hot = gfx::contains(&close_rect(w), x, y);
                        if hot != self.hover_close {
                            self.hover_close = hot;
                            self.invalidate_all();
                        }
                    }
                    Some((0, Action::None))
                }
                WM_MOUSELEAVE => {
                    self.tracking = false;
                    if self.hover_close {
                        self.hover_close = false;
                        self.invalidate_all();
                    }
                    Some((0, Action::None))
                }
                WM_LBUTTONDOWN => {
                    let (x, y) = lparam_pt(lp);
                    let (x, y) = (x as f32 / s, y as f32 / s);
                    if is_body {
                        if let Some(th) = thumb_rect(self.body_h(), self.layout.height, self.scroll)
                        {
                            if x >= th.left - 6.0 && y >= th.top && y <= th.bottom {
                                self.thumb_drag = Some((y, self.scroll));
                                SetCapture(hwnd);
                                return Some((0, Action::None));
                            }
                        }
                        if let Some(ctl) = self.hit_check_label(x, y) {
                            if let Some(h) = self.hwnd_of(ctl) {
                                let on = SendMessageW(h, BM_GETCHECK, None, None).0
                                    == BST_CHECKED.0 as isize;
                                SendMessageW(
                                    h,
                                    BM_SETCHECK,
                                    Some(WPARAM(
                                        if on { BST_UNCHECKED.0 } else { BST_CHECKED.0 } as usize
                                    )),
                                    None,
                                );
                                // As if the box itself was clicked.
                                let action = match self.command(ctl, BN_CLICKED) {
                                    Action::None => Action::Focus(h),
                                    a => a,
                                };
                                return Some((0, action));
                            }
                        }
                    } else {
                        let (w, _) = self.size_dip();
                        if gfx::contains(&close_rect(w), x, y) {
                            return Some((0, Action::Close));
                        }
                    }
                    Some((0, Action::None))
                }
                WM_LBUTTONUP => {
                    if self.thumb_drag.take().is_some() {
                        let _ = ReleaseCapture();
                    }
                    Some((0, Action::None))
                }
                WM_TIMER if !is_body && wp.0 == ANIM_TIMER => {
                    self.next_frame();
                    Some((0, Action::None))
                }
                WM_CLOSE => Some((0, Action::Close)),
                _ => None,
            }
        }
    }
}

const WM_APP_MOVE: u32 = WM_APP + 20;

/// "Test connection": checks the profile as it is in the form now (saved or
/// not), with the key typed in the field or else the stored one.
fn test_connection(i: usize) {
    let prepared = with_settings(|s| -> Option<std::result::Result<_, Option<HWND>>> {
        if s.testing.is_some() {
            return None;
        }
        s.read_controls();
        let cfg = match s.form.to_config(&s.base) {
            Ok(c) => c,
            Err(e) => return Some(Err(s.show_error(&e))),
        };
        let m = s.form.models.get(i)?;
        let id = m.id.trim().to_string();
        let profile = cfg.models.iter().find(|p| p.id == id)?.clone();
        let typed = s
            .models
            .get(i)
            .map(|c| super::window_text(c.key))
            .filter(|k| !k.is_empty());
        let stored = (m.key == KeyState::Stored).then(|| {
            m.old_ref
                .clone()
                .unwrap_or_else(|| littleguy_core::config::model_credential_ref(&id))
        });
        Some(Ok((profile, typed, stored)))
    });
    let (profile, typed, stored) = match prepared.flatten() {
        Some(Ok(p)) => p,
        Some(Err(focus)) => {
            if let Some(h) = focus {
                unsafe {
                    let _ = SetFocus(Some(h));
                }
            }
            return;
        }
        None => return,
    };
    let key = match (typed, stored) {
        (Some(k), _) => Some(littleguy_core::Secret::new(k)),
        (None, Some(name)) => match credentials::load(&name) {
            Ok(k) => k,
            Err(e) => {
                tracing::warn!(error = %e, "could not read the stored key for a connection test");
                with_settings(|s| {
                    s.set_banner(
                        BannerKind::Error,
                        &format!("Couldn't read the stored API key: {e}"),
                    )
                });
                return;
            }
        },
        (None, None) => None,
    };
    let url = profile.base_url.clone();
    let Some(job) = crate::app::test_connection(profile, key) else {
        return;
    };
    with_settings(|s| {
        s.testing = Some((job, i));
        if let Some(c) = s.models.get(i) {
            unsafe {
                let _ = EnableWindow(c.test, false);
            }
        }
        s.set_banner(BannerKind::Info, &format!("Testing {url} ..."));
    });
}

/// The app delivers a finished connection test here.
fn sign_in_label(s: &super::form::ServerForm) -> &'static str {
    match (s.saved, s.signed_in) {
        (false, _) => "Save, then sign in",
        (true, false) => "Sign in with browser...",
        (true, true) => "Sign out",
    }
}

/// Sign in (or out) for server `i`, which must be saved as shown.
fn sign_in_clicked(i: usize) {
    let target = with_settings(|s| {
        s.read_controls();
        let f = s.form.servers.get(i)?;
        let id = f.id.trim().to_string();
        let saved = s.base.mcp_servers.iter().find(|b| b.id == id);
        if saved.is_none_or(|b| b.url.as_deref().map(str::trim) != Some(f.url.trim())) {
            s.set_banner(
                BannerKind::Error,
                "Save the server first (its id and URL as shown), then sign in.",
            );
            return None;
        }
        Some((id, f.signed_in))
    })
    .flatten();
    let Some((id, signed_in)) = target else {
        return;
    };
    let started = if signed_in {
        crate::app::mcp_sign_out(&id).map(|()| format!("Signing out of {id}..."))
    } else {
        crate::app::mcp_sign_in(&id).map(|()| format!("Starting sign-in to {id}..."))
    };
    with_settings(|s| match started {
        Ok(msg) => s.set_banner(BannerKind::Info, &msg),
        Err(e) => s.set_banner(BannerKind::Error, &e),
    });
}

/// Sign-in news from the app: a banner, and the button's new label when the
/// server's signed-in state changed.
pub fn on_mcp_news(id: &str, msg: &str, signed_in: Option<bool>, failed: bool) {
    with_settings(|s| {
        if let Some(now) = signed_in {
            for (f, c) in s.form.servers.iter_mut().zip(&s.servers) {
                if f.id.trim() == id {
                    f.signed_in = now;
                    let t = HSTRING::from(sign_in_label(f));
                    unsafe {
                        let _ = SetWindowTextW(c.sign_in, &t);
                    }
                }
            }
        }
        let kind = if failed {
            BannerKind::Error
        } else {
            BannerKind::Info
        };
        s.set_banner(kind, msg);
    });
}

pub fn on_test_result(
    job: littleguy_agent::JobId,
    result: std::result::Result<littleguy_agent::ConnectionReport, littleguy_agent::AgentError>,
) {
    with_settings(|s| {
        let Some((j, i)) = s.testing else { return };
        if j != job {
            return;
        }
        s.testing = None;
        if let Some(c) = s.models.get(i) {
            unsafe {
                let _ = EnableWindow(c.test, true);
            }
        }
        let configured = s
            .form
            .models
            .get(i)
            .and_then(|m| m.context_tokens.trim().parse::<u32>().ok());
        match result {
            Ok(r) => s.set_banner(BannerKind::Info, &describe_report(&r, configured)),
            Err(e) => s.set_banner(BannerKind::Error, &format!("Connection test failed: {e}")),
        }
    });
}

fn describe_report(r: &littleguy_agent::ConnectionReport, configured: Option<u32>) -> String {
    let mut out = format!("Connected in {:.1} s.", r.latency.as_secs_f32());
    match &r.models {
        Some(ids) if !r.model_listed => out.push_str(&format!(
            " But the server does not list \"{}\"; it has: {}.",
            r.profile_model,
            ids.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
        )),
        Some(_) => out.push_str(&format!(" \"{}\" is available.", r.profile_model)),
        None => {}
    }
    match r.streaming_worked {
        Some(true) => out.push_str(" Streaming works."),
        Some(false) => out.push_str(" Streaming failed, so replies will arrive all at once."),
        None => {}
    }
    if let Some(n) = r.server_context_tokens {
        match configured {
            Some(c) if c > n => out.push_str(&format!(
                " The server's context is {}, smaller than this profile's {}: lower Context tokens.",
                thousands(n),
                thousands(c)
            )),
            Some(c) => out.push_str(&format!(
                " Server context: {} tokens (this profile uses {}).",
                thousands(n),
                thousands(c)
            )),
            None => out.push_str(&format!(" Server context: {} tokens.", thousands(n))),
        }
    }
    out
}

fn thousands(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn destroy_all(hs: &[HWND]) {
    for h in hs {
        if !h.is_invalid() {
            unsafe {
                let _ = DestroyWindow(*h);
            }
        }
    }
}

fn set_cue(h: HWND, cue: Option<&str>) {
    let t = HSTRING::from(cue.unwrap_or(""));
    unsafe {
        SendMessageW(
            h,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(t.as_ptr() as isize)),
        );
        let _ = InvalidateRect(Some(h), None, true);
    }
}

// ---- Save ---------------------------------------------------------------------

/// What a validated Save needs, gathered with the borrow held.
struct Prepared {
    cfg: AppConfig,
    path: PathBuf,
    ops: Vec<(SecretOp, Option<HWND>, String)>,
    applied: Applied,
}

/// Try the cheat code in the box. What it does happens at once, whether or
/// not the settings are saved.
fn try_cheat() {
    let Some(edit) = with_settings(|s| s.fixed.cheat) else {
        return;
    };
    let typed = super::window_text(edit);
    if typed.trim().is_empty() {
        return;
    }
    let Some(cheats) = crate::app::cheat(&typed) else {
        return;
    };
    let right = littleguy_rewards::find_cheat(&typed).is_some();
    unsafe {
        if right {
            let _ = SetWindowTextW(edit, w!(""));
        }
        let _ = SetFocus(Some(edit));
        // To type over it.
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
    with_settings(|s| s.show_cheats(cheats));
}

/// Pick the notes folder.
fn browse_notes() {
    let at = with_settings(|s| (s.hwnd, s.fixed.notes_folder, s.fixed.notes_on));
    let Some((owner, edit, on)) = at else { return };
    let Some(p) = super::pick::folder(owner) else {
        return;
    };
    // Whoever picks one means to use it.
    unsafe {
        let _ = SetWindowTextW(edit, &windows::core::HSTRING::from(p.as_os_str()));
        let ticked = Some(WPARAM(BST_CHECKED.0 as usize));
        SendMessageW(on, BM_SETCHECK, ticked, None);
    }
}

/// Choose the calendar's .ics file.
fn browse_calendar() {
    let at = with_settings(|s| (s.hwnd, s.fixed.cal_file, s.fixed.cal_on));
    let Some((owner, edit, on)) = at else { return };
    let Some(p) = super::pick::ics_file(owner) else {
        return;
    };
    unsafe {
        let _ = SetWindowTextW(edit, &windows::core::HSTRING::from(p.as_os_str()));
        let ticked = Some(WPARAM(BST_CHECKED.0 as usize));
        SendMessageW(on, BM_SETCHECK, ticked, None);
    }
}

/// Open the notes folder, or say why not.
fn open_notes() {
    let Some((edit, own)) = with_settings(|s| {
        let own = s.form.companion.notes.own.clone();
        (s.fixed.notes_folder, own)
    }) else {
        return;
    };
    let typed = super::window_text(edit);
    let problem = match crate::notes::check_folder(&typed, &own) {
        Ok(p) if p.is_dir() => {
            crate::app::open_folder(&p);
            return;
        }
        Ok(_) => {
            "It isn't there yet. Tick \"Keep notes in a folder\" and Save, and it's made.".into()
        }
        Err(e) => format!("Notes folder: {e}."),
    };
    with_settings(|s| {
        s.show_error(&FormError {
            message: problem,
            field: Some(Field::NotesFolder),
        })
    });
}

/// A found cheat code's box was clicked.
fn cheat_clicked(i: usize) {
    let Some(effect) = CHEATS.get(i).and_then(|c| c.effect()) else {
        return;
    };
    let on = with_settings(|s| {
        let h = *s.cheat_on.get(i)?;
        let state = unsafe { SendMessageW(h, BM_GETCHECK, None, None) };
        Some((h, state.0 == BST_CHECKED.0 as isize))
    });
    let Some((h, on)) = on.flatten() else { return };
    unsafe {
        // Its words may have been clicked instead.
        let _ = SetFocus(Some(h));
    }
    if let Some(cheats) = crate::app::set_effect(effect, on) {
        with_settings(|s| {
            let old = &mut s.form.companion.cheats;
            // Say it where the last one said something; a new line would
            // move the box from under the mouse.
            let said = !old.said.is_empty();
            *old = cheats;
            if !said {
                old.said.clear();
            }
            // Giant and tiny take turns.
            s.tick_cheats();
            if said {
                s.read_controls();
                s.rebuild();
            }
        });
    }
}

fn save() {
    let prepared = with_settings(|s| -> std::result::Result<Prepared, Option<HWND>> {
        s.read_controls();
        let cfg = match s.form.to_config(&s.base) {
            Ok(c) => c,
            Err(e) => return Err(s.show_error(&e)),
        };
        let typed = |f: Field| {
            s.hwnd_of(ctl_for_field(f))
                .is_some_and(|h| unsafe { GetWindowTextLengthW(h) } > 0)
        };
        // The calendar: a link must look like one, and when it's on there
        // must be something to read.
        let cal = &s.form.companion.calendar;
        let link_typed = typed(Field::CalendarLink);
        if link_typed {
            let text = super::window_text(s.fixed.cal_link);
            if let Err(e) = crate::calendar::check_link(&text) {
                return Err(s.show_error(&FormError {
                    message: format!("Calendar: {e}."),
                    field: Some(Field::CalendarLink),
                }));
            }
        }
        if cal.on && !link_typed && cal.link != KeyState::Stored && cfg.calendar.file.is_none() {
            return Err(s.show_error(&FormError {
                message: "Calendar: give its link, or an .ics file, to turn it on.".into(),
                field: Some(Field::CalendarLink),
            }));
        }
        let ops = s
            .form
            .secret_ops(&typed)
            .into_iter()
            .map(|op| {
                let (h, owner) = match &op {
                    SecretOp::Store { field, .. } => (
                        s.hwnd_of(ctl_for_field(*field)),
                        match field {
                            Field::Model(i, _) => format!(
                                "the API key for profile \"{}\"",
                                s.form.models.get(*i).map_or("", |m| m.id.trim())
                            ),
                            Field::Server(i, _) => format!(
                                "the token for server \"{}\"",
                                s.form.servers.get(*i).map_or("", |m| m.id.trim())
                            ),
                            Field::CalendarLink => "the calendar's link".into(),
                            Field::Character
                            | Field::Hotkey
                            | Field::ScreenHotkey
                            | Field::NotesFolder
                            | Field::CalendarFile
                            | Field::TeamsClient
                            | Field::TeamsTenant => String::new(),
                        },
                    ),
                    _ => (None, String::new()),
                };
                (op, h, owner)
            })
            .collect();
        let c = &s.form.companion;
        Ok(Prepared {
            cfg,
            path: s.config_path.clone(),
            ops,
            applied: Applied {
                character: c.characters.get(c.character).map(|c| c.0.clone()),
                quiet: c.quiet,
                reduced_motion: c.reduced_motion,
                text_size: c.text_size,
                workspace: c.workspace.0.clone(),
                memories: super::form::memory_changes(&c.memories),
            },
        })
    });
    let p = match prepared {
        Some(Ok(p)) => p,
        Some(Err(focus)) => {
            if let Some(h) = focus {
                unsafe {
                    let _ = SetFocus(Some(h));
                }
            }
            return;
        }
        None => return,
    };
    if let Err(e) = p.cfg.save(&p.path) {
        tracing::warn!(error = %e, "settings: config not saved");
        let msg = format!("Could not save config.toml: {e}");
        with_settings(|s| {
            s.show_error(&FormError {
                message: msg,
                field: None,
            })
        });
        return;
    }
    tracing::info!(
        models = p.cfg.models.len(),
        servers = p.cfg.mcp_servers.len(),
        "settings saved"
    );
    let problems = run_secret_ops(p.ops, &mut |h: Option<HWND>| h.map(super::take_secret));
    crate::app::apply_settings(&p.cfg, &p.applied);
    if problems.is_empty() {
        close();
        return;
    }
    // The config is saved; what failed is listed and the form now starts from it.
    let message = format!("Settings saved, but {}.", problems.join("; "));
    with_settings(|s| {
        s.base = p.cfg.clone();
        for (i, m) in s.form.models.iter_mut().enumerate() {
            let name = littleguy_core::config::model_credential_ref(m.id.trim());
            let stored = credentials::exists(&name).unwrap_or(false);
            m.key = if stored {
                KeyState::Stored
            } else {
                KeyState::Missing
            };
            m.old_ref = stored.then_some(name);
            if let Some(c) = s.models.get(i) {
                set_cue(c.key, stored.then_some(STORED_CUE));
            }
        }
        for (i, sv) in s.form.servers.iter_mut().enumerate() {
            if sv.is_local() {
                continue;
            }
            let name = littleguy_core::config::mcp_credential_ref(sv.id.trim());
            let stored = credentials::exists(&name).unwrap_or(false);
            sv.token = if stored {
                KeyState::Stored
            } else {
                KeyState::Missing
            };
            sv.old_ref = stored.then_some(name);
            if let Some(c) = s.servers.get(i) {
                set_cue(c.token, stored.then_some(STORED_CUE));
            }
        }
        let stored = crate::calendar::has_link();
        s.form.companion.calendar.link = if stored {
            KeyState::Stored
        } else {
            KeyState::Missing
        };
        set_cue(s.fixed.cal_link, stored.then_some(STORED_CUE));
        s.form.removed_refs.clear();
        s.rebuild();
        s.show_error(&FormError {
            message,
            field: None,
        });
    });
}

/// Carry out Save's credential work in order (moves, stores, deletes). `take`
/// produces the typed secret for a Store from its handle (and clears the
/// field). Returns what failed, in words for the error strip; values are
/// never logged or returned.
fn run_secret_ops<H>(
    ops: Vec<(SecretOp, H, String)>,
    take: &mut dyn FnMut(H) -> Option<littleguy_core::Secret>,
) -> Vec<String> {
    let mut problems: Vec<String> = Vec::new();
    for (op, handle, owner) in ops {
        match op {
            SecretOp::Store { name, .. } => {
                let Some(secret) = take(handle) else { continue };
                if secret.expose().is_empty() {
                    problems.push(format!("{owner} was blank, so nothing was stored"));
                    continue;
                }
                match credentials::store(&name, &secret) {
                    Ok(()) => tracing::info!(credential = %name, "credential stored"),
                    Err(e) => problems.push(format!(
                        "could not store {owner} ({e}); type it again and save"
                    )),
                }
            }
            SecretOp::Move { from, to } => match credentials::load(&from) {
                Ok(Some(v)) => match credentials::store(&to, &v) {
                    Ok(()) => {
                        let _ = credentials::delete(&from);
                        tracing::info!(from = %from, to = %to, "credential moved");
                    }
                    Err(e) => problems.push(format!("could not move a stored key to {to} ({e})")),
                },
                Ok(None) => {}
                Err(e) => problems.push(format!("could not read {from} ({e})")),
            },
            SecretOp::Delete(name) => match credentials::delete(&name) {
                Ok(_) => tracing::info!(credential = %name, "credential deleted"),
                Err(e) => problems.push(format!("could not delete {name} ({e})")),
            },
        }
    }
    problems
}

fn add_style(h: HWND, bits: u32) {
    unsafe {
        let st = GetWindowLongPtrW(h, GWL_STYLE);
        SetWindowLongPtrW(h, GWL_STYLE, st | bits as isize);
    }
}

// ---- window procedure -------------------------------------------------------------

/// WM_DRAWITEM for the owner-drawn buttons: stateless, so it works even when
/// the button repaints while the settings state is borrowed.
fn draw_item(di: &DRAWITEMSTRUCT) {
    let Some(st) = STYLE.get() else { return };
    let Ok(g) = gfx::shared() else { return };
    let flags = unsafe { GetWindowLongPtrW(di.hwndItem, GWLP_USERDATA) };
    let style = if flags & F_PRIMARY != 0 {
        ButtonStyle::Primary
    } else if flags & F_LINK != 0 {
        ButtonStyle::Link
    } else {
        ButtonStyle::Secondary
    };
    let bg = if flags & F_CARD != 0 {
        st.theme.card
    } else {
        st.theme.panel
    };
    let tile = (flags & F_TILE != 0).then_some((flags >> 8) as usize);
    let label = super::window_text(di.hwndItem);
    let enabled = (di.itemState.0 & ODS_DISABLED.0) == 0;
    let focused = (di.itemState.0 & ODS_FOCUS.0) != 0;
    let pressed = (di.itemState.0 & ODS_SELECTED.0) != 0;
    let dpi = DPI.get().max(96) as f32;
    DCRT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            *slot = super::dc_target(&g.d2d).ok();
        }
        let Some(rt) = slot.clone() else { return };
        unsafe {
            rt.SetDpi(dpi, dpi);
            let rc = di.rcItem;
            if rt.BindDC(di.hDC, &rc).is_err() {
                return;
            }
            let Ok(b) = rt.CreateSolidColorBrush(&col(bg, 1.0), None) else {
                return;
            };
            let s = dpi / 96.0;
            let r = rect(
                0.0,
                0.0,
                (rc.right - rc.left) as f32 / s,
                (rc.bottom - rc.top) as f32 / s,
            );
            rt.BeginDraw();
            rt.Clear(Some(&col(bg, 1.0)));
            match tile {
                Some(i) => PORTRAITS.with(|p| {
                    let p = p.borrow();
                    let sel = i == SEL.get();
                    let frame = if sel { FRAME.get() } else { 0 };
                    draw_tile(
                        &rt,
                        &g,
                        &b,
                        &st.theme,
                        r,
                        &label,
                        p.get(i).map(|p| &**p),
                        frame,
                        sel,
                        focused,
                        pressed,
                    );
                }),
                None => draw_button(
                    &rt, &g, &b, &st.theme, r, &label, style, enabled, focused, pressed,
                ),
            }
            if rt.EndDraw(None, None).is_err() {
                *slot = None; // recreated on the next button paint
            }
        }
    });
}

/// The profile list: the wheel over it scrolls the window, not the choice
/// (unless it is dropped down).
unsafe extern "system" fn combo_proc(
    h: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    unsafe {
        if msg == WM_MOUSEWHEEL && SendMessageW(h, CB_GETDROPPEDSTATE, None, None).0 == 0 {
            if let Ok(parent) = GetParent(h) {
                return SendMessageW(parent, msg, Some(wp), Some(lp));
            }
        }
        DefSubclassProc(h, msg, wp, lp)
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        // Stateless messages first: these can arrive while the state is borrowed.
        // By style, not by handle: WM_NCCALCSIZE arrives inside CreateWindowExW,
        // before the handle is known.
        let is_outer = (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_CHILD.0) == 0;
        match msg {
            WM_NCCALCSIZE if is_outer => return LRESULT(0),
            WM_NCACTIVATE if is_outer => return DefWindowProcW(hwnd, msg, wp, LPARAM(-1)),
            WM_ERASEBKGND => return LRESULT(1),
            WM_NCHITTEST if is_outer => {
                let (x, y) = lparam_pt(lp);
                let mut p = POINT { x, y };
                let _ = ScreenToClient(hwnd, &mut p);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let s = DPI.get().max(96) as f32 / 96.0;
                let (dx, dy) = (p.x as f32 / s, p.y as f32 / s);
                if dy < HEADER_H && !gfx::contains(&close_rect(rc.right as f32 / s), dx, dy) {
                    return LRESULT(HTCAPTION as isize);
                }
                return LRESULT(HTCLIENT as isize);
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                if let Some(st) = STYLE.get() {
                    let dc = HDC(wp.0 as *mut _);
                    let ctl = HWND(lp.0 as *mut _);
                    let card = GetWindowLongPtrW(ctl, GWLP_USERDATA) & F_CARD != 0;
                    let (bg, brush) = match msg {
                        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => (st.theme.pill, st.field),
                        _ if card => (st.theme.card, st.card),
                        _ => (st.theme.panel, st.panel),
                    };
                    SetTextColor(dc, colorref(st.theme.text));
                    SetBkColor(dc, colorref(bg));
                    return LRESULT(brush.0 as isize);
                }
            }
            // Sent while the state is borrowed (a child window's change):
            // leave the area marked and paint it when the state is free.
            WM_PAINT if SETTINGS.with(|s| s.try_borrow_mut().is_err()) => return LRESULT(0),
            WM_DRAWITEM => {
                draw_item(&*(lp.0 as *const DRAWITEMSTRUCT));
                return LRESULT(1);
            }
            WM_APP_MOVE => {
                let r = Box::from_raw(lp.0 as *mut RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return LRESULT(0);
            }
            _ => {}
        }
        let r = with_settings(|s| s.handle(hwnd, msg, wp, lp)).flatten();
        match r {
            Some((v, action)) => {
                match action {
                    Action::None => {}
                    Action::Close => close(),
                    Action::Save => save(),
                    Action::Test(i) => test_connection(i),
                    Action::SignIn(i) => sign_in_clicked(i),
                    Action::EditInstructions => crate::app::edit_instructions(),
                    Action::NotesBrowse => browse_notes(),
                    Action::CalBrowse => browse_calendar(),
                    Action::NotesOpen => open_notes(),
                    Action::Cheat => try_cheat(),
                    Action::CheatOn(i) => cheat_clicked(i),
                    Action::Focus(h) => {
                        if !h.is_invalid() {
                            let _ = SetFocus(Some(h));
                        }
                    }
                }
                LRESULT(v)
            }
            None => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
#[path = "settings_paint_test.rs"]
pub(super) mod paint_test;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::form::{Field, MField};
    use littleguy_core::config::model_credential_ref;
    use littleguy_core::Secret;

    #[test]
    fn limit_choices_are_valid_and_keep_a_hand_edited_value() {
        let d = LimitsSection::default();
        let ranges = [
            LimitsSection::TOOL_STEPS,
            LimitsSection::ANSWER_MINUTES,
            LimitsSection::RESULT_KB,
            LimitsSection::CALL_SECONDS,
        ];
        for (spec, r) in LIMITS.iter().zip(ranges) {
            // The default is one of the choices, and every choice is allowed.
            assert!(spec.choices.contains(&spec.get(&d)), "{}", spec.label);
            assert!(spec.choices.iter().all(|v| r.contains(v)), "{}", spec.label);
            let mut l = d.clone();
            (spec.set)(&mut l, *r.end());
            assert_eq!(spec.get(&l), *r.end());
        }
        assert_eq!(LIMITS[0].choices(7), [3, 6, 7, 10, 15, 20, 30]);
        assert_eq!(LIMITS[0].choices(6).len(), 6);
        assert_eq!(LIMITS[3].show(90), "90 seconds");
        assert_eq!(LIMITS[3].show(120), "2 minutes");
        assert_eq!(LIMITS[1].show(1), "1 minute");
        assert_eq!(LIMITS[2].show(7), "7 KB");
    }

    #[test]
    fn thousands_separators() {
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(1500), "1,500");
        assert_eq!(thousands(81920), "81,920");
        assert_eq!(thousands(1048576), "1,048,576");
    }

    /// Runs Save's credential steps against the real Windows Credential
    /// Manager with throwaway names, and removes everything it made.
    /// `cargo test -p little-guy -- --ignored settings_secret_ops_round_trip`
    #[test]
    #[ignore = "writes to the real Windows Credential Manager (cleans up after itself)"]
    fn settings_secret_ops_round_trip() {
        let tag = littleguy_core::EventId::random().short();
        let (a, b) = (
            model_credential_ref(&format!("selftest-{tag}-a")),
            model_credential_ref(&format!("selftest-{tag}-b")),
        );
        let field = Field::Model(0, MField::ApiKey);
        let typed = |v: &str| Some(Secret::new(v.to_string()));
        // Store, then move (a rename), then delete.
        let p = run_secret_ops(
            vec![(
                SecretOp::Store {
                    name: a.clone(),
                    field,
                },
                typed("one"),
                String::new(),
            )],
            &mut |s| s,
        );
        assert!(p.is_empty(), "{p:?}");
        assert!(credentials::exists(&a).unwrap());
        let p = run_secret_ops(
            vec![(
                SecretOp::Move {
                    from: a.clone(),
                    to: b.clone(),
                },
                None,
                String::new(),
            )],
            &mut |s| s,
        );
        assert!(p.is_empty(), "{p:?}");
        assert!(!credentials::exists(&a).unwrap());
        assert_eq!(credentials::load(&b).unwrap().unwrap().expose(), "one");
        // A blank typed value stores nothing and says so.
        let p = run_secret_ops(
            vec![(
                SecretOp::Store {
                    name: a.clone(),
                    field,
                },
                typed(""),
                "the key".into(),
            )],
            &mut |s| s,
        );
        assert_eq!(p.len(), 1);
        assert!(!credentials::exists(&a).unwrap());
        let p = run_secret_ops(
            vec![(SecretOp::Delete(b.clone()), None, String::new())],
            &mut |s| s,
        );
        assert!(p.is_empty(), "{p:?}");
        assert!(!credentials::exists(&b).unwrap());
    }
}
