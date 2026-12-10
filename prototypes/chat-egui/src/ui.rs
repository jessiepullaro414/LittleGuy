//! Look and layout: the speech-bubble panel, message bubbles, Markdown blocks.

use crate::md::{Block, Span};
use crate::{App, Msg, Role};
use eframe::egui::{
    self, text::LayoutJob, vec2, Align, Align2, Color32, Context, FontData, FontDefinitions,
    FontFamily, FontId, Frame, Id, Key, KeyboardShortcut, Label, Layout, Margin, Modifiers, Order,
    Painter, Pos2, Rect, Response, Sense, Shape, Stroke, TextFormat, Ui, UiBuilder,
};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const M: f32 = 18.0; // transparent margin around the bubble (room for the shadow)
const RAD: f32 = 14.0;
const TAIL_W: f32 = 18.0;
const TAIL_H: f32 = 12.0;
const TAIL_FROM_RIGHT: f32 = 48.0;
const BODY: f32 = 14.5;
const FONTS: &str = r"C:\Windows\Fonts\";

#[derive(Clone)]
pub struct Theme {
    pub dark: bool,
    pub icons: bool,
    pub semibold: bool,
    panel: Color32,
    edge: Color32,
    text: Color32,
    dim: Color32,
    user_bg: Color32,
    user_fg: Color32,
    asst_bg: Color32,
    code_bg: Color32,
    inline_bg: Color32,
    link: Color32,
    input_bg: Color32,
    input_edge: Color32,
    accent: Color32,
    accent_hover: Color32,
    hover: Color32,
}

impl Theme {
    pub fn new(dark: bool) -> Self {
        let c = Color32::from_rgb;
        let accent = c(0x8a, 0x5a, 0x3b);
        if dark {
            Theme {
                dark,
                icons: false,
                semibold: false,
                panel: c(0x27, 0x24, 0x21),
                edge: c(0x45, 0x40, 0x3b),
                text: c(0xee, 0xe8, 0xe1),
                dim: c(0xa0, 0x96, 0x8b),
                user_bg: accent,
                user_fg: c(0xff, 0xf8, 0xf1),
                asst_bg: c(0x36, 0x32, 0x2e),
                code_bg: c(0x22, 0x1f, 0x1c),
                inline_bg: c(0x2b, 0x28, 0x25),
                link: c(0x86, 0xb6, 0xe8),
                input_bg: c(0x34, 0x30, 0x2c),
                input_edge: c(0x4a, 0x44, 0x3f),
                accent,
                accent_hover: c(0x9d, 0x69, 0x47),
                hover: Color32::from_white_alpha(18),
            }
        } else {
            Theme {
                dark,
                icons: false,
                semibold: false,
                panel: c(0xfd, 0xfb, 0xf8),
                edge: c(0xe6, 0xdf, 0xd5),
                text: c(0x2b, 0x26, 0x22),
                dim: c(0x8a, 0x81, 0x78),
                user_bg: accent,
                user_fg: c(0xff, 0xf8, 0xf1),
                asst_bg: c(0xf1, 0xec, 0xe5),
                code_bg: c(0xe3, 0xdc, 0xd1),
                inline_bg: c(0xe4, 0xdd, 0xd2),
                link: c(0x2a, 0x6a, 0xa8),
                input_bg: c(0xff, 0xff, 0xff),
                input_edge: c(0xe2, 0xda, 0xcf),
                accent,
                accent_hover: c(0x76, 0x4a, 0x2f),
                hover: Color32::from_black_alpha(16),
            }
        }
    }
}

fn load(name: &str) -> Option<Arc<FontData>> {
    std::fs::read(format!("{FONTS}{name}"))
        .ok()
        .map(|b| Arc::new(FontData::from_owned(b)))
}

/// Fonts (Segoe UI, Cascadia/Consolas, Segoe icon font) and the look of the widgets.
/// Returns (icon font found, semibold font found).
pub fn setup(ctx: &Context, dark: bool, want_icons: bool) -> (bool, bool) {
    let mut fd = FontDefinitions::default();
    let mut prop = fd
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut mono = fd
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    if let Some(f) = load("segoeui.ttf") {
        fd.font_data.insert("segoe".into(), f);
        prop.insert(0, "segoe".into());
    }
    for emoji in ["seguiemj.ttf", "seguisym.ttf"] {
        if let Some(f) = load(emoji) {
            fd.font_data.insert(emoji.into(), f);
            prop.push(emoji.into());
        }
    }
    let mut semibold = prop.clone();
    let has_sb = if let Some(f) = load("seguisb.ttf") {
        fd.font_data.insert("segoe-sb".into(), f);
        semibold.insert(0, "segoe-sb".into());
        true
    } else {
        false
    };
    if let Some(f) = load("CascadiaMono.ttf").or_else(|| load("consola.ttf")) {
        fd.font_data.insert("mono".into(), f);
        mono.insert(0, "mono".into());
    }
    let mut icons = false;
    if want_icons {
        if let Some(f) = load("SegoeIcons.ttf").or_else(|| load("segmdl2.ttf")) {
            fd.font_data.insert("icons".into(), f);
            fd.families
                .insert(FontFamily::Name("icons".into()), vec!["icons".into()]);
            icons = true;
        }
    }
    fd.families
        .insert(FontFamily::Name("semibold".into()), semibold);
    fd.families.insert(FontFamily::Proportional, prop);
    fd.families.insert(FontFamily::Monospace, mono);
    ctx.set_fonts(fd);

    let th = Theme::new(dark);
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.all_styles_mut(|s| {
        s.animation_time = 0.0; // no fades: nothing keeps repainting after an input
        s.visuals = if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        s.visuals.text_cursor.blink = false; // a blinking caret is a timer; keep the app idle
        s.visuals.selection.bg_fill = th.accent.gamma_multiply(if dark { 0.7 } else { 0.35 });
        s.visuals.selection.stroke = Stroke::NONE;
        s.visuals.widgets.inactive.fg_stroke.color = th.text;
        s.visuals.widgets.hovered.fg_stroke.color = th.text;
        s.visuals.widgets.active.fg_stroke.color = th.text;
        s.visuals.window_fill = th.panel;
        s.visuals.panel_fill = th.panel;
        s.visuals.extreme_bg_color = th.input_bg;
        s.visuals.hyperlink_color = th.link;
        s.spacing.item_spacing = vec2(6.0, 6.0);
        s.spacing.button_padding = vec2(14.0, 6.0);
        let mut sc = egui::style::ScrollStyle::floating();
        sc.floating_width = 5.0;
        sc.bar_width = 7.0;
        sc.floating_allocated_width = 0.0;
        s.spacing.scroll = sc;
        let r = egui::CornerRadius::same(16);
        s.visuals.widgets.inactive.corner_radius = r;
        s.visuals.widgets.hovered.corner_radius = r;
        s.visuals.widgets.active.corner_radius = r;
    });
    (icons, has_sb)
}

// ---------------------------------------------------------------- icons

#[derive(Clone, Copy, PartialEq)]
enum Icon {
    Gear,
    Close,
    Copy,
    Check,
}

fn paint_icon(p: &Painter, c: Pos2, icon: Icon, size: f32, col: Color32, glyphs: bool) {
    if glyphs {
        let ch = match icon {
            Icon::Gear => '\u{E713}',
            Icon::Close => '\u{E711}',
            Icon::Copy => '\u{E8C8}',
            Icon::Check => '\u{E73E}',
        };
        p.text(
            c,
            Align2::CENTER_CENTER,
            ch,
            FontId::new(size, FontFamily::Name("icons".into())),
            col,
        );
        return;
    }
    let st = Stroke::new(1.5, col);
    let h = size * 0.38;
    match icon {
        Icon::Close => {
            p.line_segment([c + vec2(-h, -h), c + vec2(h, h)], st);
            p.line_segment([c + vec2(-h, h), c + vec2(h, -h)], st);
        }
        Icon::Check => {
            p.add(Shape::line(
                vec![
                    c + vec2(-h, 0.0),
                    c + vec2(-h * 0.3, h * 0.7),
                    c + vec2(h, -h * 0.6),
                ],
                st,
            ));
        }
        Icon::Copy => {
            let a = Rect::from_center_size(c + vec2(1.5, 1.5), vec2(h * 1.5, h * 1.7));
            let b = a.translate(vec2(-3.5, -3.5));
            p.rect_stroke(a, 2.0, st, egui::StrokeKind::Middle);
            p.rect_stroke(b, 2.0, st, egui::StrokeKind::Middle);
        }
        Icon::Gear => {
            let r = size * 0.27;
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let d = vec2(a.cos(), a.sin());
                p.line_segment(
                    [c + d * (r + 1.0), c + d * (r + 3.6)],
                    Stroke::new(2.4, col),
                );
            }
            p.circle_stroke(c, r, Stroke::new(2.0, col));
            p.circle_stroke(c, r * 0.35, st);
        }
    }
}

fn paint_icon_in(ui: &Ui, th: &Theme, icon: Icon, rect: Rect, resp: &Response) {
    if resp.hovered() {
        ui.painter().rect_filled(rect, rect.width() / 2.0, th.hover);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    paint_icon(
        ui.painter(),
        rect.center(),
        icon,
        rect.width() * 0.55,
        th.dim,
        th.icons,
    );
}

// ---------------------------------------------------------------- panel

fn outline(r: Rect, rad: f32, tail_cx: f32) -> Vec<Pos2> {
    use std::f32::consts::{FRAC_PI_2, PI};
    let mut pts = Vec::new();
    let arc = |pts: &mut Vec<Pos2>, c: Pos2, a0: f32, a1: f32| {
        for i in 0..=8 {
            let a = a0 + (a1 - a0) * i as f32 / 8.0;
            pts.push(c + vec2(a.cos(), a.sin()) * rad);
        }
    };
    arc(&mut pts, r.left_top() + vec2(rad, rad), PI, PI * 1.5);
    arc(
        &mut pts,
        r.right_top() + vec2(-rad, rad),
        PI * 1.5,
        PI * 2.0,
    );
    arc(
        &mut pts,
        r.right_bottom() + vec2(-rad, -rad),
        0.0,
        FRAC_PI_2,
    );
    pts.push(Pos2::new(tail_cx + TAIL_W / 2.0, r.bottom()));
    pts.push(Pos2::new(tail_cx, r.bottom() + TAIL_H));
    pts.push(Pos2::new(tail_cx - TAIL_W / 2.0, r.bottom()));
    arc(&mut pts, r.left_bottom() + vec2(rad, -rad), FRAC_PI_2, PI);
    pts
}

fn paint_bubble(p: &Painter, th: &Theme, r: Rect) {
    let shadow = egui::Shadow {
        offset: [0, 3],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(if th.dark { 120 } else { 52 }),
    };
    p.add(shadow.as_shape(r, RAD));
    let cx = r.right() - TAIL_FROM_RIGHT;
    p.rect_filled(r, RAD, th.panel);
    // Tail: same fill, its base overlaps the body so there is no seam.
    p.add(Shape::convex_polygon(
        vec![
            Pos2::new(cx - TAIL_W / 2.0 - 0.5, r.bottom() - 2.0),
            Pos2::new(cx + TAIL_W / 2.0 + 0.5, r.bottom() - 2.0),
            Pos2::new(cx, r.bottom() + TAIL_H),
        ],
        th.panel,
        Stroke::NONE,
    ));
    // One hairline path around body and tail.
    p.add(Shape::closed_line(
        outline(r, RAD, cx),
        Stroke::new(1.0, th.edge),
    ));
}

pub fn panel(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let win = ui.max_rect();
    let bubble = Rect::from_min_max(
        win.min + vec2(M, M),
        Pos2::new(win.max.x - M, win.max.y - M - TAIL_H),
    );
    paint_bubble(ui.painter(), &app.th, bubble);

    let hdr = Rect::from_min_size(bubble.min, vec2(bubble.width(), 50.0));
    header(app, ui, hdr);

    let inner = Rect::from_min_max(
        Pos2::new(bubble.left() + 14.0, hdr.bottom()),
        Pos2::new(bubble.right() - 14.0, bubble.bottom() - 14.0),
    );
    // The pill's height depends on its text; it is laid out from last pass's height and the
    // pass is redone (before anything is painted) if that height changed.
    let pill = Rect::from_min_max(
        Pos2::new(inner.left(), inner.bottom() - app.pill_h),
        inner.max,
    );
    let mut iui = ui.new_child(UiBuilder::new().max_rect(pill));
    let h = input_bar(app, &mut iui);
    if (h - app.pill_h).abs() > 0.5 {
        app.pill_h = h;
        ctx.request_discard("input height changed");
    }
    let top = inner.bottom() - app.pill_h - 8.0;
    let hist = Rect::from_min_max(
        Pos2::new(bubble.left() + 4.0, hdr.bottom()),
        Pos2::new(bubble.right() - 4.0, top),
    );
    let mut hui = ui.new_child(UiBuilder::new().max_rect(hist));
    hui.set_clip_rect(hist);
    history(app, &mut hui);
    overlays(app, &ctx, bubble);
}

fn header(app: &mut App, ui: &mut Ui, r: Rect) {
    let ctx = ui.ctx().clone();
    let drag = ui.interact(r, Id::unique("drag"), Sense::click_and_drag());
    if drag.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    let th = app.th.clone();
    ui.painter().text(
        Pos2::new(r.left() + 18.0, r.center().y),
        Align2::LEFT_CENTER,
        "Little Guy",
        font(&th, true, false, 16.0),
        th.text,
    );
    let sz = 30.0;
    let close = Rect::from_center_size(
        Pos2::new(r.right() - 14.0 - sz / 2.0, r.center().y),
        vec2(sz, sz),
    );
    let gear = close.translate(vec2(-sz - 2.0, 0.0));
    let rc = ui.interact(close, Id::unique("close"), Sense::click());
    paint_icon_in(ui, &th, Icon::Close, close, &rc);
    if rc.on_hover_text("Close").clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    let rg = ui.interact(gear, Id::unique("gear"), Sense::click());
    paint_icon_in(ui, &th, Icon::Gear, gear, &rg);
    if rg.on_hover_text("Settings").clicked() {
        app.gear();
    }
}

fn input_bar(app: &mut App, ui: &mut Ui) -> f32 {
    let ctx = ui.ctx().clone();
    let th = app.th.clone();
    let streaming = app.streaming();
    let id = Id::unique("input");
    let (mut send, mut stop) = (false, false);
    let pill = Frame::new()
        .fill(th.input_bg)
        .stroke(Stroke::new(1.0, th.input_edge))
        .corner_radius(22)
        .inner_margin(Margin {
            left: 16,
            right: 6,
            top: 5,
            bottom: 5,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let full = ui.available_width();
            ui.horizontal_top(|ui| {
                ui.set_min_height(32.0);
                let w = (ui.available_width() - 38.0).max(40.0);
                egui::ScrollArea::vertical()
                    .id_salt("input_scroll")
                    .max_height(100.0)
                    .max_width(w)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add_space(6.0);
                        let te = egui::TextEdit::multiline(&mut app.input)
                            .id(id)
                            .hint_text(
                                egui::RichText::new("Message Little Guy\u{2026}").color(th.dim),
                            )
                            .desired_width(w)
                            .desired_rows(1)
                            .frame(Frame::NONE)
                            .margin(Margin::ZERO)
                            .font(FontId::proportional(BODY))
                            .text_color(th.text)
                            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
                        let resp = ui.add(te);
                        if resp.has_focus()
                            && ctx.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift)
                        {
                            send = true;
                        }
                        ui.add_space(6.0);
                    });
                let row = ui.min_rect();
                let rect = Rect::from_min_size(
                    Pos2::new(row.left() + full - 32.0, row.bottom() - 32.0),
                    vec2(32.0, 32.0),
                );
                let resp = ui.interact(rect, Id::unique("send"), Sense::click());
                let empty = app.input.trim().is_empty();
                let mut fill = if resp.hovered() {
                    th.accent_hover
                } else {
                    th.accent
                };
                if empty && !streaming {
                    fill = fill.gamma_multiply(0.45);
                } else if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let p = ui.painter();
                p.circle_filled(rect.center(), 16.0, fill);
                let c = rect.center();
                let white = Color32::from_rgb(0xff, 0xf8, 0xf1);
                if streaming {
                    p.rect_filled(Rect::from_center_size(c, vec2(10.0, 10.0)), 2.0, white);
                } else {
                    let st = Stroke::new(2.0, white);
                    p.line_segment([c + vec2(0.0, 6.0), c + vec2(0.0, -6.0)], st);
                    p.add(Shape::line(
                        vec![
                            c + vec2(-5.5, -1.0),
                            c + vec2(0.0, -6.5),
                            c + vec2(5.5, -1.0),
                        ],
                        st,
                    ));
                }
                if resp
                    .on_hover_text(if streaming { "Stop" } else { "Send" })
                    .clicked()
                {
                    if streaming {
                        stop = true;
                    } else {
                        send = true;
                    }
                }
            });
        });
    if stop {
        app.stop_stream();
    }
    if send && !streaming {
        app.send_input();
    }
    if app.take_focus() {
        ctx.memory_mut(|m| m.request_focus(id));
    }
    pill.response.rect.height()
}

// ---------------------------------------------------------------- history

#[derive(Default)]
struct Out {
    link: Option<String>,
    copy: Option<(String, u64)>,
    menu: Option<(usize, Pos2)>,
}

struct Rcx<'a> {
    th: &'a Theme,
    fg: Color32,
    link: Color32,
    code_bg: Color32,
    inline_bg: Color32,
    dim: Color32,
    out: &'a mut Out,
    copied: Option<(u64, Instant)>,
    key: u64,
    n: u64,
    nowrap: bool,
}

fn font(th: &Theme, bold: bool, mono: bool, size: f32) -> FontId {
    if mono {
        FontId::monospace(size * 0.88)
    } else if bold && th.semibold {
        FontId::new(size, FontFamily::Name("semibold".into()))
    } else {
        FontId::proportional(size)
    }
}

type LinkRanges = Vec<(usize, usize, Rc<str>)>;

fn spans_job(
    r: &Rcx,
    spans: &[Span],
    size: f32,
    bold: bool,
    max_w: f32,
) -> (LayoutJob, LinkRanges) {
    let mut job = LayoutJob::default();
    job.wrap.max_width = max_w;
    let mut ranges = Vec::new();
    let mut pos = 0;
    for s in spans {
        let is_link = s.link.is_some();
        let fmt = TextFormat {
            font_id: font(r.th, bold || s.bold, s.code, size),
            color: if is_link { r.link } else { r.fg },
            background: if s.code {
                r.inline_bg
            } else {
                Color32::TRANSPARENT
            },
            italics: s.italic,
            underline: if is_link {
                Stroke::new(1.0, r.link)
            } else {
                Stroke::NONE
            },
            strikethrough: if s.strike {
                Stroke::new(1.0, r.fg)
            } else {
                Stroke::NONE
            },
            line_height: Some((size * 1.5).round()),
            valign: Align::Center,
            ..Default::default()
        };
        job.append(&s.text, 0.0, fmt);
        let n = s.text.chars().count();
        if let Some(l) = &s.link {
            ranges.push((pos, pos + n, l.clone()));
        }
        pos += n;
    }
    (job, ranges)
}

/// One wrapped label for a run of spans; links are hit-tested through the galley.
fn rich(ui: &mut Ui, r: &mut Rcx, spans: &[Span], size: f32, bold: bool) {
    let width = if r.nowrap {
        f32::INFINITY
    } else {
        ui.available_width()
    };
    let (job, ranges) = spans_job(r, spans, size, bold, width);
    let galley = ui.painter().layout_job(job);
    let resp = ui.add(Label::new(galley.clone()).sense(Sense::click()));
    if ranges.is_empty() {
        return;
    }
    if let Some(p) = resp.hover_pos() {
        let idx = galley.cursor_from_pos(p - resp.rect.min).index;
        if let Some((_, _, url)) = ranges
            .iter()
            .find(|(a, b, _)| idx >= egui::text::CharIndex(*a) && idx < egui::text::CharIndex(*b))
        {
            if crate::win::is_openable(url) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    r.out.link = Some(url.to_string());
                }
            }
            resp.on_hover_text(url.as_ref());
        }
    }
}

fn blocks(ui: &mut Ui, r: &mut Rcx, bs: &[Block]) {
    for (i, b) in bs.iter().enumerate() {
        if i > 0 {
            ui.add_space(if matches!(b, Block::Heading(..)) {
                10.0
            } else {
                6.0
            });
        }
        r.n += 1;
        match b {
            Block::Para(sp) => rich(ui, r, sp, BODY, false),
            Block::Heading(n, sp) => {
                let size = match n {
                    1 => 18.0,
                    2 => 16.5,
                    _ => 15.0,
                };
                rich(ui, r, sp, size, true);
            }
            Block::Code { lang, text } => code_block(ui, r, lang, text),
            Block::Rule => {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter()
                    .rect_filled(rect, 0.0, r.dim.gamma_multiply(0.4));
            }
            Block::List { start, items } => {
                for (n, item) in items.iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let (mr, _) = ui.allocate_exact_size(vec2(20.0, 21.0), Sense::hover());
                        let label = match start {
                            Some(s) => format!("{}.", s + n as u64),
                            None => "\u{2022}".to_string(),
                        };
                        ui.painter().text(
                            mr.right_center() - vec2(2.0, 0.0),
                            Align2::RIGHT_CENTER,
                            label,
                            font(r.th, false, false, BODY),
                            r.dim,
                        );
                        ui.vertical(|ui| blocks(ui, r, item));
                    });
                    if n + 1 < items.len() {
                        ui.add_space(2.0);
                    }
                }
            }
            Block::Quote(inner) => {
                let bar = ui.painter().add(Shape::Noop);
                let resp = ui
                    .horizontal_top(|ui| {
                        ui.add_space(10.0);
                        ui.vertical(|ui| blocks(ui, r, inner));
                    })
                    .response;
                let br = Rect::from_min_size(
                    resp.rect.min + vec2(0.0, 2.0),
                    vec2(3.0, resp.rect.height() - 4.0),
                );
                ui.painter()
                    .set(bar, Shape::rect_filled(br, 1.5, r.dim.gamma_multiply(0.6)));
            }
            Block::Table { head, rows } => table(ui, r, head, rows),
        }
    }
}

fn table(ui: &mut Ui, r: &mut Rcx, head: &[Vec<Span>], rows: &[Vec<Vec<Span>>]) {
    Frame::new()
        .fill(r.code_bg)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            r.nowrap = true;
            egui::ScrollArea::horizontal()
                .id_salt(("tscroll", r.key, r.n))
                .auto_shrink([true, true])
                .show(ui, |ui| {
                    egui::Grid::new(("table", r.key, r.n))
                        .spacing([16.0, 3.0])
                        .show(ui, |ui| {
                            for c in head {
                                rich(ui, r, c, 13.5, true);
                            }
                            ui.end_row();
                            for row in rows {
                                for c in row {
                                    rich(ui, r, c, 13.5, false);
                                }
                                ui.end_row();
                            }
                        });
                });
            r.nowrap = false;
        });
}

fn code_block(ui: &mut Ui, r: &mut Rcx, lang: &str, text: &str) {
    let key = r.key * 1000 + r.n;
    let th = r.th;
    Frame::new()
        .fill(r.code_bg)
        .corner_radius(8)
        .inner_margin(Margin {
            left: 12,
            right: 6,
            top: 4,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            ui.painter().text(
                rect.left_center(),
                Align2::LEFT_CENTER,
                if lang.is_empty() { "code" } else { lang },
                font(th, false, false, 12.0),
                r.dim,
            );
            let b = Rect::from_center_size(rect.right_center() - vec2(12.0, 0.0), vec2(24.0, 24.0));
            let resp = ui.interact(b, Id::unique(("copy", key)), Sense::click());
            let done = r
                .copied
                .is_some_and(|(k, t)| k == key && t.elapsed() < Duration::from_millis(1300));
            paint_icon_in(
                ui,
                th,
                if done { Icon::Check } else { Icon::Copy },
                b,
                &resp,
            );
            if resp.on_hover_text("Copy code").clicked() {
                r.out.copy = Some((text.to_string(), key));
            }
            let mut job = LayoutJob::default();
            job.wrap.max_width = ui.available_width();
            job.wrap.break_anywhere = true;
            job.append(
                text,
                0.0,
                TextFormat {
                    font_id: font(th, false, true, 13.5),
                    color: r.fg,
                    line_height: Some(19.0),
                    ..Default::default()
                },
            );
            let galley = ui.painter().layout_job(job);
            ui.add(Label::new(galley));
        });
}

fn message(
    ui: &mut Ui,
    th: &Theme,
    idx: usize,
    m: &Msg,
    copied: Option<(u64, Instant)>,
    out: &mut Out,
) {
    let user = m.role == Role::User;
    let (bg, fg, link) = if user {
        (th.user_bg, th.user_fg, th.user_fg)
    } else {
        (th.asst_bg, th.text, th.link)
    };
    let code_bg = if user {
        th.user_bg.gamma_multiply(0.8)
    } else {
        th.code_bg
    };
    let mut r = Rcx {
        th,
        fg,
        link,
        code_bg,
        inline_bg: if user { code_bg } else { th.inline_bg },
        dim: if user {
            th.user_fg.gamma_multiply(0.75)
        } else {
            th.dim
        },
        out,
        copied,
        key: idx as u64 + 1,
        n: 0,
        nowrap: false,
    };
    const PADX: f32 = 13.0;
    let max_outer = (ui.available_width() * 0.82).floor();
    let max_inner = max_outer - 2.0 * PADX;
    // A lone paragraph shrinks to its text; anything richer uses the full bubble width.
    let inner = match m.blocks.as_slice() {
        [Block::Para(sp)] => {
            let (job, _) = spans_job(&r, sp, BODY, false, max_inner);
            (ui.painter().layout_job(job).size().x.ceil() + 1.0).min(max_inner)
        }
        _ => max_inner,
    };
    let align = if user { Align::Max } else { Align::Min };
    let resp = ui
        .with_layout(Layout::top_down(align), |ui| {
            Frame::new()
                .fill(bg)
                .corner_radius(12)
                .inner_margin(Margin {
                    left: PADX as i8,
                    right: PADX as i8,
                    top: 8,
                    bottom: 9,
                })
                .show(ui, |ui| {
                    ui.set_width(inner.max(8.0));
                    if m.text.is_empty() {
                        ui.add_space(14.0);
                    } else {
                        blocks(ui, &mut r, &m.blocks);
                    }
                })
        })
        .inner
        .response;
    let br = resp.rect;
    // Whole-message copy: hover button next to the bubble, and a right-click menu.
    let btn = if user {
        Rect::from_center_size(
            Pos2::new(br.left() - 18.0, br.top() + 14.0),
            vec2(26.0, 26.0),
        )
    } else {
        Rect::from_center_size(
            Pos2::new(br.right() + 18.0, br.top() + 14.0),
            vec2(26.0, 26.0),
        )
    };
    if let Some(p) = ui.input(|i| i.pointer.hover_pos()) {
        if ui.clip_rect().contains(p) && (br.contains(p) || btn.contains(p)) {
            let key = idx as u64 * 1000 + 999;
            let rb = ui.interact(btn, Id::unique(("msgcopy", idx)), Sense::click());
            let done =
                copied.is_some_and(|(k, t)| k == key && t.elapsed() < Duration::from_millis(1300));
            paint_icon_in(
                ui,
                th,
                if done { Icon::Check } else { Icon::Copy },
                btn,
                &rb,
            );
            if rb.on_hover_text("Copy message").clicked() {
                r.out.copy = Some((m.text.clone(), key));
            }
            if br.contains(p) && ui.input(|i| i.pointer.secondary_clicked()) {
                r.out.menu = Some((idx, p));
            }
        }
    }
}

fn history(app: &mut App, ui: &mut Ui) {
    let mut out = Out::default();
    let mut sa = egui::ScrollArea::vertical()
        .id_salt("history")
        .auto_shrink([false, false])
        .stick_to_bottom(true);
    if let Some(off) = app.force_off {
        sa = sa.vertical_scroll_offset(off);
    }
    let to_bottom = std::mem::take(&mut app.to_bottom);
    sa = sa.animated(false);
    sa.show(ui, |ui| {
        Frame::NONE
            .inner_margin(Margin {
                left: 10,
                right: 10,
                top: 4,
                bottom: 2,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, m) in app.msgs.iter().enumerate() {
                    message(ui, &app.th, i, m, app.copied, &mut out);
                    ui.add_space(8.0);
                }
                let end = ui.allocate_rect(
                    Rect::from_min_size(ui.cursor().min, vec2(1.0, 1.0)),
                    Sense::hover(),
                );
                if to_bottom {
                    end.scroll_to_me(Some(Align::BOTTOM));
                }
            });
    });
    if let Some(l) = out.link {
        app.link = Some(l);
    }
    if let Some((t, key)) = out.copy {
        let ctx = ui.ctx();
        ctx.copy_text(t);
        app.copied = Some((key, Instant::now()));
        ctx.request_repaint_after(Duration::from_millis(1350)); // one shot: flips the check back
        app.menu = None;
    }
    if out.menu.is_some() {
        app.menu = out.menu;
    }
}

// ---------------------------------------------------------------- overlays

fn overlays(app: &mut App, ctx: &Context, bubble: Rect) {
    if let Some((idx, pos)) = app.menu {
        let inner = egui::Area::new(Id::unique("ctxmenu"))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                Frame::popup(ui.style())
                    .corner_radius(8)
                    .inner_margin(Margin::same(4))
                    .show(ui, |ui| {
                        ui.set_min_width(120.0);
                        if ui
                            .add(egui::Button::new("Copy message").frame(false))
                            .clicked()
                        {
                            let t = app
                                .msgs
                                .get(idx)
                                .map(|m| m.text.clone())
                                .unwrap_or_default();
                            ctx.copy_text(t);
                            app.menu = None;
                        }
                    });
            });
        let clicked_out = ctx.input(|i| i.pointer.any_pressed())
            && !inner.response.rect.contains(
                ctx.input(|i| i.pointer.interact_pos())
                    .unwrap_or(Pos2::ZERO),
            );
        if clicked_out || ctx.input(|i| i.key_pressed(Key::Escape)) {
            app.menu = None;
        }
    }
    let Some(url) = app.link.clone() else { return };
    let th = app.th.clone();
    egui::Area::new(Id::unique("scrim"))
        .order(Order::Foreground)
        .fixed_pos(bubble.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(bubble.size(), Sense::click_and_drag());
            ui.painter().rect_filled(
                rect,
                RAD,
                Color32::from_black_alpha(if th.dark { 120 } else { 70 }),
            );
        });
    let mut answer = None;
    egui::Area::new(Id::unique("confirm"))
        .order(Order::Tooltip)
        .pivot(Align2::CENTER_CENTER)
        .fixed_pos(bubble.center())
        .show(ctx, |ui| {
            Frame::new()
                .fill(th.panel)
                .stroke(Stroke::new(1.0, th.edge))
                .corner_radius(12)
                .shadow(egui::Shadow {
                    offset: [0, 4],
                    blur: 16,
                    spread: 0,
                    color: Color32::from_black_alpha(70),
                })
                .inner_margin(Margin::same(16))
                .show(ui, |ui| {
                    ui.set_width(bubble.width() - 70.0);
                    ui.label(
                        egui::RichText::new("Open this link?")
                            .font(font(&th, true, false, 16.0))
                            .color(th.text),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new("It will open in your default browser:")
                            .size(13.0)
                            .color(th.dim),
                    );
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(th.code_bg)
                        .corner_radius(8)
                        .inner_margin(Margin::same(9))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let mut job = LayoutJob::default();
                            job.wrap.max_width = ui.available_width();
                            job.wrap.break_anywhere = true;
                            job.append(
                                &url,
                                0.0,
                                TextFormat {
                                    font_id: font(&th, false, true, 13.5),
                                    color: th.text,
                                    ..Default::default()
                                },
                            );
                            let g = ui.painter().layout_job(job);
                            ui.add(Label::new(g));
                        });
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let open = egui::Button::new(egui::RichText::new("Open").color(th.user_fg))
                            .fill(th.accent)
                            .min_size(vec2(84.0, 32.0));
                        if ui.add(open).clicked() {
                            answer = Some(true);
                        }
                        let cancel = egui::Button::new("Cancel")
                            .fill(th.hover)
                            .min_size(vec2(84.0, 32.0));
                        if ui.add(cancel).clicked() {
                            answer = Some(false);
                        }
                    });
                });
        });
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        answer = Some(false);
    }
    match answer {
        Some(true) => {
            crate::win::open_url(&url);
            app.link = None;
        }
        Some(false) => app.link = None,
        None => {}
    }
}
