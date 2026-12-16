//! `little-guy.exe --snapshot <out.png> [--scale <px per DIP>]`: draw the chat
//! bubble and the settings window with their real paint code into offscreen
//! WIC bitmaps, save PNGs next to `<out>`, and exit. No window is created, no
//! data folder or Credential Manager entry is touched; it exists to check the
//! look. Native controls (the input, fields, checkboxes, buttons) are drawn as
//! stand-ins with the same geometry.
//!
//! Files: `<out>-chat-bottom.png` (walrus below, tail on the bottom edge),
//! `<out>-chat-top.png` (walrus above, tail on top), `<out>-chat-dark.png`,
//! `<out>-settings-light.png` (real size, scrolled to the top),
//! `<out>-settings-light-full.png` and `<out>-settings-dark-full.png` (all
//! content), `<out>-settings-error.png` (a Save error) and
//! `<out>-settings-warning.png` (config.toml failed to load);
//! `<out>-wardrobe-light.png` and `<out>-wardrobe-dark.png` (run from the
//! repository: they need its `packs` folder); `<out>-maker-light.png` and
//! `<out>-maker-dark.png` ("Make a character" with a made-up pet).

use super::bubble::{self, ChatLabels, Hit, Msg, Res, View};
use super::form::{CompanionForm, Form};
use super::gfx::{col, rect, Gfx, Theme};
use super::settings::{self, Banner, BannerKind};
use super::tail;
use super::{maker, wardrobe};
use crate::geometry::{self, Corner, Rect};
use littleguy_core::config::{AppConfig, McpServer, McpTransport};
use std::mem::ManuallyDrop;
use windows::core::{Interface, Result, HSTRING};
use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    COINIT_DISABLE_OLE1DDE,
};
use windows_numerics::Matrix3x2;

const TRANSCRIPT: &[(bool, &str)] = &[
    (true, "Can you check why the nightly Jira sync failed?"),
    (
        false,
        "I looked at the last **three** runs of the *nightly sync* job.\n\n\
         ### What failed\n\
         1. The `jira-export` step timed out after `300 s`.\n\
         2. The retry hit HTTP `429 Too Many Requests`.\n\n\
         > The 429 means the gateway is rate-limiting us.\n\n\
         A safer retry, with backoff:\n\n\
         ```rust\nfor attempt in 0..5 {\n    match export().await {\n        Err(e) if e.is_rate_limit() => sleep(backoff(attempt)).await,\n        other => return other,\n    }\n}\n```\n\n\
         Details are in the [run log](https://example.invalid/runs/4821).",
    ),
    (true, "Thanks - remind me to raise the limit with the gateway team tomorrow"),
    (
        false,
        "Saved to your inbox. I'm not connected to a model yet - AI chat comes in phase 3.",
    ),
];

fn wic() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn save_png(wic: &IWICImagingFactory, src: &IWICBitmapSource, path: &str) -> Result<()> {
    unsafe {
        let stream = wic.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let enc = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(windows::core::Error::empty)?;
        frame.Initialize(None)?;
        frame.WriteSource(src, std::ptr::null())?;
        frame.Commit()?;
        enc.Commit()
    }
}

/// An offscreen canvas `w` x `h` px drawn in DIPs at `scale`.
struct Canvas {
    wic: IWICImagingFactory,
    bmp: IWICBitmap,
    rt: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    scale: f32,
}

impl Canvas {
    fn new(g: &Gfx, w: u32, h: u32, scale: f32) -> Result<Self> {
        unsafe {
            let wic = wic()?;
            let bmp =
                wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                ..Default::default()
            };
            let rt = g.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = rt.CreateSolidColorBrush(&col(0, 1.0), None)?;
            Ok(Canvas {
                wic,
                bmp,
                rt,
                brush,
                scale,
            })
        }
    }

    fn save(&self, path: &str) -> Result<()> {
        save_png(&self.wic, &self.bmp.cast()?, path)
    }

    /// A bitmap from premultiplied BGRA pixels, sized in px.
    fn bitmap(&self, px: &[u32], w: i32, h: i32) -> Result<ID2D1Bitmap> {
        unsafe {
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * self.scale,
                dpiY: 96.0 * self.scale,
            };
            self.rt.CreateBitmap(
                D2D_SIZE_U {
                    width: w as u32,
                    height: h as u32,
                },
                Some(px.as_ptr() as *const _),
                (w * 4) as u32,
                &props,
            )
        }
    }

    /// Draw a px-sized bitmap with its top-left at (x, y) px.
    fn blit(&self, b: &ID2D1Bitmap, x: i32, y: i32, w: i32, h: i32) {
        let s = self.scale;
        let (x, y) = (x as f32 / s, y as f32 / s);
        unsafe {
            self.rt.DrawBitmap(
                b,
                Some(&rect(x, y, x + w as f32 / s, y + h as f32 / s)),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                None,
            );
        }
    }

    /// A stand-in for DWM's shadow (the real one comes from DWM).
    fn shadow(&self, theme: &Theme, r: D2D_RECT_F) {
        if theme.tail_shadow <= 0.0 {
            return;
        }
        unsafe {
            for i in 0..10 {
                let grow = i as f32 * 1.6;
                self.brush.SetColor(&col(0x000000, 0.022));
                let rr = rect(
                    r.left - grow,
                    r.top - grow * 0.6 + 3.0,
                    r.right + grow,
                    r.bottom + grow + 3.0,
                );
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: rr,
                        radiusX: bubble::DWM_RADIUS + grow,
                        radiusY: bubble::DWM_RADIUS + grow,
                    },
                    &self.brush,
                );
            }
        }
    }

    /// Clip to the DWM-rounded window at `r` (DIP), run `paint`, then draw
    /// DWM's 1 px border.
    fn window(&self, g: &Gfx, theme: &Theme, r: D2D_RECT_F, paint: impl FnOnce()) -> Result<()> {
        unsafe {
            let panel = D2D1_ROUNDED_RECT {
                rect: r,
                radiusX: bubble::DWM_RADIUS,
                radiusY: bubble::DWM_RADIUS,
            };
            let geom = g.d2d.CreateRoundedRectangleGeometry(&panel)?;
            let layer = self.rt.CreateLayer(None)?;
            let params = D2D1_LAYER_PARAMETERS {
                contentBounds: rect(-1e6, -1e6, 1e6, 1e6),
                geometricMask: ManuallyDrop::new(Some(geom.cast()?)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                opacityBrush: ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS_NONE,
            };
            self.rt.PushLayer(&params, &layer);
            paint();
            self.rt.PopLayer();
            drop(ManuallyDrop::into_inner(params.geometricMask));
            let px = 1.0 / self.scale;
            self.brush.SetColor(&col(theme.border, 1.0));
            let inner = D2D1_ROUNDED_RECT {
                rect: rect(
                    r.left + px / 2.0,
                    r.top + px / 2.0,
                    r.right - px / 2.0,
                    r.bottom - px / 2.0,
                ),
                radiusX: bubble::DWM_RADIUS - px / 2.0,
                radiusY: bubble::DWM_RADIUS - px / 2.0,
            };
            self.rt.DrawRoundedRectangle(&inner, &self.brush, px, None);
            Ok(())
        }
    }
}

/// The walrus's idle frame as premultiplied pixels, if the bundled pack is found.
fn walrus(scale: u32) -> Option<(Vec<u32>, i32, i32)> {
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if let Some(d) = std::env::var_os("LITTLEGUY_PACKS") {
        dirs.push(d.into());
    }
    let mut dir = std::env::current_exe()
        .ok()?
        .parent()
        .map(|p| p.to_path_buf());
    for _ in 0..4 {
        let Some(d) = dir else { break };
        dirs.push(d.join("packs"));
        dir = d.parent().map(|p| p.to_path_buf());
    }
    let pack = dirs
        .iter()
        .map(|d| d.join("walrus"))
        .find(|d| d.join("character.toml").is_file())
        .and_then(|d| littleguy_character::CharacterPack::load(&d).ok())?;
    let f = &pack
        .animation(littleguy_character::AnimationName::Idle)
        .frames[0];
    let (w, h) = (f.width * scale, f.height * scale);
    let mut px = vec![0u32; (w * h) as usize];
    crate::render::blit_scaled(&f.rgba, f.width, f.height, scale, false, &mut px);
    Some((px, w as i32, h as i32))
}

fn transcript(g: &Gfx) -> Result<Vec<Msg>> {
    let mut msgs = Vec::new();
    for (user, text) in TRANSCRIPT {
        let mut m = Msg::new(*user, text.to_string());
        g.build(&mut m, bubble::PANEL_W)?;
        msgs.push(m);
    }
    // The newest message: an approval card for a read, with its buttons.
    let req = sample_request();
    let mut m = Msg::new(false, crate::mcp_glue::card(&req, "14:05"));
    m.buttons = crate::mcp_glue::card_buttons(&req)
        .iter()
        .map(|(l, c)| bubble::MsgButton::new(l, c))
        .collect();
    g.build(&mut m, bubble::PANEL_W)?;
    msgs.push(m);
    Ok(msgs)
}

fn sample_request() -> littleguy_mcp::ApprovalRequest {
    littleguy_mcp::ApprovalRequest {
        id: "3f9a1c2e77aa".into(),
        workspace_id: "general".into(),
        conversation_id: None,
        server_id: "tracker".into(),
        tool: "get_issue".into(),
        tool_title: None,
        model_name: "tracker__get_issue".into(),
        class: littleguy_mcp::ToolClass::Unknown,
        arguments: r#"{"id":482}"#.into(),
        args_hash: String::new(),
        preview: "tracker: get_issue
id: 482"
            .into(),
        consequence: "Reads data from tracker.".into(),
        requested_ms: 0,
        expires_ms: 0,
    }
}

/// One chat picture: the walrus in `corner` of a pretend work area, the bubble
/// anchored to it by `geometry::anchor_bubble`, with its tail.
///
/// `typed` is what the input would hold, for the commands it offers.
fn chat(g: &Gfx, theme: &Theme, corner: Corner, typed: &str, scale: f32, path: &str) -> Result<()> {
    let offered = super::suggest::matches(typed);
    let dpi = (96.0 * scale).round() as u32;
    let labels = ChatLabels::new(g)?;
    let mut msgs = transcript(g)?;
    let content_h = bubble::stack(&mut msgs);
    let pscale = geometry::pixel_scale(dpi, 0);
    let (sprite_px, sw, sh) =
        walrus(pscale).unwrap_or((Vec::new(), 32 * pscale as i32, 32 * pscale as i32));
    let (pw, ph, min_h) = super::chat::panel_size(dpi, None, (i32::MAX, i32::MAX));
    let tail_size = tail::size_px(scale);
    let gap = (super::chat::GAP * scale).round() as i32;
    let margin = (28.0 * scale).round() as i32;
    let work = Rect::new(margin, margin, pw + sw, ph + tail_size.height + gap + sh);
    let (sx, sy) = geometry::corner_position(corner, sw, sh, work);
    let sprite = Rect::new(sx, sy, sw, sh);
    let p = geometry::anchor_bubble(sprite, pw, ph, min_h, work, gap, tail_size);
    let (cw, ch) = (work.right + margin, work.bottom + margin);
    let c = Canvas::new(g, cw as u32, ch as u32, scale)?;
    let s = scale;
    let panel = rect(
        p.x as f32 / s,
        p.y as f32 / s,
        (p.x + pw) as f32 / s,
        (p.y + p.h) as f32 / s,
    );
    let (vw, vh) = (panel.right - panel.left, panel.bottom - panel.top);
    let list = bubble::geo(vw, vh, bubble::PILL_MIN_H).list;
    let view_h = list.bottom - list.top;
    unsafe {
        c.rt.BeginDraw();
        c.rt.Clear(Some(&col(theme.desk, 1.0)));
        c.shadow(theme, panel);
        let res = Res::new(&c.rt, theme, 1)?;
        c.window(g, theme, panel, || {
            c.rt.SetTransform(&Matrix3x2::translation(panel.left, panel.top));
            let view = View {
                w: vw,
                h: vh,
                pill_h: bubble::PILL_MIN_H,
                msgs: &msgs,
                content_h,
                scroll: (content_h - view_h).max(0.0),
                hover: match typed {
                    "/w" => Hit::Level,
                    "/" => Hit::Context,
                    _ => Hit::None,
                },
                streaming: false,
                input_empty: true,
                input_focus: true,
                copied: None,
                thumb_drag: false,
                draw_hint: true,
                theme,
                labels: &labels,
                clip: None,
                sel: None,
                suggest: &offered,
                suggest_sel: Some(0),
                level: Some(bubble::Level {
                    level: 12,
                    have: 186,
                    span: 300,
                    gained: 0,
                }),
                context: Some(bubble::Context {
                    used: 12_100,
                    limit: 32_768,
                }),
                grip: Some((
                    geometry::grows_left(sprite, work),
                    p.tail_edge == geometry::TailEdge::Bottom,
                )),
            };
            bubble::paint(&c.rt, g, &res, &view);
            c.rt.SetTransform(&Matrix3x2::identity());
        })?;
        let t = tail::render(
            scale,
            theme.panel,
            theme.border,
            theme.tail_shadow,
            p.tail_edge,
            p.tail_leans_right,
        );
        let tb = c.bitmap(&t.pixels, t.width, t.height)?;
        let (tx, ty) = t.origin(
            p.tail_edge,
            (p.x, p.y, p.x + pw, p.y + p.h),
            p.tail_offset_from_left,
        );
        c.blit(&tb, tx, ty, t.width, t.height);
        if !sprite_px.is_empty() {
            let wb = c.bitmap(&sprite_px, sw, sh)?;
            c.blit(&wb, sx, sy, sw, sh);
        }
        c.rt.EndDraw(None, None)?;
    }
    c.save(path)
}

pub(super) fn sample_form(theme_dark: bool) -> (AppConfig, Form) {
    let mut cfg = AppConfig::parse(include_str!("../../../../config.example.toml"))
        .expect("example config parses");
    cfg.models[0].base_url = "https://gateway.example.invalid/v1".into();
    cfg.models[0].model = "example-model".into();
    cfg.mcp_servers[0].url = Some("https://jira-mcp.example.invalid".into());
    cfg.mcp_servers.push(McpServer {
        id: "github".into(),
        transport: McpTransport::Stdio,
        url: None,
        command: Some(vec![
            "C:\\Tools\\github-mcp-server.exe".into(),
            "stdio".into(),
        ]),
        enabled: true,
        credential_ref: None,
        workspaces: Vec::new(),
        allow_reads: false,
        always_allow: vec!["create_issue".into(), "add_comment".into()],
        deny_tools: Vec::new(),
        oauth_client_id: None,
        token_env: None,
        env: Default::default(),
    });
    // The real packs when run from the repository (packs/), else two names.
    let mut packs: Vec<_> = littleguy_character::discover(std::path::Path::new("packs"))
        .into_iter()
        .filter_map(|(_, p)| p.ok())
        .collect();
    packs.sort_by(|a, b| (a.id() != "walrus", a.name()).cmp(&(b.id() != "walrus", b.name())));
    let (characters, portraits) = if packs.is_empty() {
        (
            vec![
                ("walrus".into(), "Walrus".into()),
                ("penguin".into(), "Penguin".into()),
            ],
            Vec::new(),
        )
    } else {
        (
            packs
                .iter()
                .map(|p| (p.id().to_string(), p.name().to_string()))
                .collect(),
            packs
                .iter()
                .map(|p| std::sync::Arc::new(super::form::Portrait::of(p)))
                .collect(),
        )
    };
    let companion = CompanionForm {
        characters,
        portraits,
        character: 0,
        hotkey: littleguy_core::hotkey::DEFAULT_HOTKEY.into(),
        screen_hotkey: littleguy_core::hotkey::DEFAULT_SCREEN_HOTKEY.into(),
        quiet: theme_dark,
        reduced_motion: false,
        text_size: 0,
        windows_text_size: 100,
        always_on_top: true,
        hide_in_fullscreen: true,
        launch_at_login: false,
        check_updates: true,
        limits: Default::default(),
        workspace: ("general".into(), "General".into()),
        memories: {
            let row =
                |seq: i64, text: &str, pinned, by_model, pin, forget| super::form::MemoryRow {
                    id: format!("m{seq}"),
                    seq,
                    text: text.into(),
                    pinned,
                    by_model,
                    pin,
                    forget,
                };
            vec![
                row(1, "Sam owns the build box.", true, false, true, false),
                row(
                    2,
                    "Release notes go out on Thursdays, after the team call.",
                    true,
                    false,
                    true,
                    true,
                ),
                row(
                    3,
                    "The staging server is staging.example.test.",
                    false,
                    true,
                    true,
                    false,
                ),
                row(
                    4,
                    "Prefers short answers with the command first.",
                    false,
                    true,
                    false,
                    false,
                ),
            ]
        },
        cheats: super::form::CheatsForm {
            found: littleguy_rewards::CHEATS
                .iter()
                .step_by(3)
                .map(|c| (c, c.code == "DOUBLERAINBOW"))
                .collect(),
            said: "Rainbow: on.".into(),
        },
        notes: super::form::NotesForm {
            on: true,
            folder: "C:\\Users\\you\\Little Guy".into(),
            recap: true,
            own: "C:\\lg-own".into(),
        },
        mail: super::form::MailForm {
            here: true,
            exe: Some("C:\\Apps\\Little Guy\\little-guy-mail.exe".into()),
        },
        calendar: super::form::CalendarForm {
            on: true,
            link: super::form::KeyState::Stored,
            file: String::new(),
        },
        teams: super::form::TeamsForm {
            exe: Some("C:\\Apps\\Little Guy\\little-guy-teams.exe".into()),
            ..Default::default()
        },
    };
    // The model's key is stored, the Jira token is not.
    let form = Form::from_config(&cfg, &|name| name.contains("work"), companion);
    (cfg, form)
}

#[allow(clippy::too_many_arguments)]
fn settings_shot(
    g: &Gfx,
    theme: &Theme,
    form: &Form,
    banner: Option<&Banner>,
    error: Option<settings::Ctl>,
    full: bool,
    scale: f32,
    path: &str,
) -> Result<()> {
    let layout = settings::build_layout(g, form)?;
    let title = g.layout("Settings", &g.title_fmt, 300.0)?;
    let bspace = banner.map_or(0.0, |b| b.h + 8.0);
    let h = if full {
        52.0 + bspace + layout.height + 64.0
    } else {
        settings::MAX_H
    };
    let m = 28.0;
    let c = Canvas::new(
        g,
        ((settings::W + 2.0 * m) * scale).round() as u32,
        ((h + 2.0 * m) * scale).round() as u32,
        scale,
    )?;
    let v = settings::View {
        g,
        theme,
        form,
        layout: &layout,
        title: &title,
        banner,
        w: settings::W,
        h,
        scroll: 0.0,
        hover_close: false,
        focus: None,
        error,
        stand_ins: true,
    };
    let win = rect(m, m, m + settings::W, m + h);
    unsafe {
        c.rt.BeginDraw();
        c.rt.Clear(Some(&col(theme.desk, 1.0)));
        c.shadow(theme, win);
        c.window(g, theme, win, || {
            c.rt.SetTransform(&Matrix3x2::translation(m, m));
            settings::paint_outer(&c.rt, &c.brush, &v);
            let top = 52.0 + bspace;
            c.rt.PushAxisAlignedClip(
                &rect(0.0, top, settings::W, h - 64.0),
                D2D1_ANTIALIAS_MODE_ALIASED,
            );
            c.rt.SetTransform(&Matrix3x2::translation(m, m + top));
            settings::paint_body(&c.rt, &c.brush, &v);
            c.rt.SetTransform(&Matrix3x2::translation(m, m));
            c.rt.PopAxisAlignedClip();
            c.rt.SetTransform(&Matrix3x2::identity());
        })?;
        c.rt.EndDraw(None, None)?;
    }
    c.save(path)
}

fn wardrobe_shot(
    g: &Gfx,
    theme: &Theme,
    data: &wardrobe::Data,
    tab: usize,
    scale: f32,
    path: &str,
) -> Result<()> {
    let (m, h) = (28.0, data.height());
    let c = Canvas::new(
        g,
        ((wardrobe::W + 2.0 * m) * scale).round() as u32,
        ((h + 2.0 * m) * scale).round() as u32,
        scale,
    )?;
    let v = wardrobe::View {
        g,
        theme,
        data,
        status: wardrobe::DEFAULT_TIP,
        tab,
        frame: 0,
        hover_close: false,
        stand_ins: true,
    };
    let win = rect(m, m, m + wardrobe::W, m + h);
    unsafe {
        c.rt.BeginDraw();
        c.rt.Clear(Some(&col(theme.desk, 1.0)));
        c.shadow(theme, win);
        c.window(g, theme, win, || {
            c.rt.SetTransform(&Matrix3x2::translation(m, m));
            wardrobe::paint(&c.rt, &c.brush, &v);
            c.rt.SetTransform(&Matrix3x2::identity());
        })?;
        c.rt.EndDraw(None, None)?;
    }
    c.save(path)
}

fn maker_shot(g: &Gfx, theme: &Theme, scale: f32, path: &str) -> Result<()> {
    let m = 28.0;
    let c = Canvas::new(
        g,
        ((maker::W + 2.0 * m) * scale).round() as u32,
        ((maker::H + 2.0 * m) * scale).round() as u32,
        scale,
    )?;
    let state = maker::sample();
    let v = maker::View {
        g,
        theme,
        state: &state,
        ms: 0,
        hover_close: false,
        name_focused: false,
        stand_ins: Some("Pepper"),
    };
    let win = rect(m, m, m + maker::W, m + maker::H);
    unsafe {
        c.rt.BeginDraw();
        c.rt.Clear(Some(&col(theme.desk, 1.0)));
        c.shadow(theme, win);
        c.window(g, theme, win, || {
            c.rt.SetTransform(&Matrix3x2::translation(m, m));
            maker::paint(&c.rt, &c.brush, &v);
            c.rt.SetTransform(&Matrix3x2::identity());
        })?;
        c.rt.EndDraw(None, None)?;
    }
    c.save(path)
}

/// Render every snapshot. `out` names the files (see the module docs).
pub fn run(out: &str, scale: f32) -> Result<Vec<String>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }
    let base = out.strip_suffix(".png").unwrap_or(out).to_string();
    let g = super::gfx::shared()?;
    let (light, dark) = (Theme::light(), Theme::dark());
    let mut written = Vec::new();
    let mut file = |name: &str| {
        let p = format!("{base}-{name}.png");
        written.push(p.clone());
        p
    };
    for (name, theme, corner, typed) in [
        ("chat-bottom", &light, Corner::BottomRight, ""),
        ("chat-top", &light, Corner::TopLeft, ""),
        ("chat-dark", &dark, Corner::BottomLeft, ""),
        ("chat-commands", &light, Corner::BottomRight, "/w"),
        ("chat-commands-dark", &dark, Corner::BottomRight, "/"),
    ] {
        chat(&g, theme, corner, typed, scale, &file(name))?;
    }

    let (cfg, form) = sample_form(false);
    settings_shot(
        &g,
        &light,
        &form,
        None,
        None,
        false,
        scale,
        &file("settings-light"),
    )?;
    settings_shot(
        &g,
        &light,
        &form,
        None,
        None,
        true,
        scale,
        &file("settings-light-full"),
    )?;
    let (_, dark_form) = sample_form(true);
    settings_shot(
        &g,
        &dark,
        &dark_form,
        None,
        None,
        true,
        scale,
        &file("settings-dark-full"),
    )?;

    // A real validation error from Save: plain http to a public host.
    let mut bad = form.clone();
    bad.models[0].base_url = "http://gateway.example.invalid/v1".into();
    let err = bad
        .to_config(&cfg)
        .expect_err("plain http to a public host is refused");
    let banner = Banner::new(&g, BannerKind::Error, &err.message)?;
    let ctl = err.field.map(settings::ctl_for_field);
    settings_shot(
        &g,
        &light,
        &bad,
        Some(&banner),
        ctl,
        false,
        scale,
        &file("settings-error"),
    )?;

    // config.toml did not load at startup.
    let parse_err = AppConfig::parse("[app]\ncharacter = \"walrus\"\napi_key = \"sk-...\"\n")
        .expect_err("unknown keys are refused");
    let text = format!(
        "config.toml has an error and was not loaded: {}. Saving will replace it.",
        super::form::condense_config_error(&parse_err.to_string())
    );
    let banner = Banner::new(&g, BannerKind::Warning, &text)?;
    settings_shot(
        &g,
        &dark,
        &dark_form,
        Some(&banner),
        None,
        false,
        scale,
        &file("settings-warning"),
    )?;
    let packs = std::path::Path::new("packs");
    for (name, theme, pack, worn, tab) in [
        ("head", &light, "walrus", &["top_hat", "cape"][..], 0),
        ("face", &dark, "kirby", &["cool_shades", "gold_chain"], 1),
        ("neck", &light, "fiona", &["crown", "bow_tie"], 2),
        ("body", &dark, "penguin", &["tuxedo", "jetpack"], 3),
        ("feet", &light, "kerrigan", &["pirate_hat", "trophy"], 4),
        ("back", &dark, "rob", &["angel_wings", "halo"], 5),
    ] {
        if let Some(d) = wardrobe::sample(packs, pack, worn) {
            let path = file(&format!("wardrobe-{name}"));
            wardrobe_shot(&g, theme, &d, tab, scale, &path)?;
        }
    }
    maker_shot(&g, &light, scale, &file("maker-light"))?;
    maker_shot(&g, &dark, scale, &file("maker-dark"))?;
    super::gfx::release_shared();
    Ok(written)
}
