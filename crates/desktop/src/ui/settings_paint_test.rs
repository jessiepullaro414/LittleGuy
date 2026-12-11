//! What the settings window leaves on the screen while it scrolls, checked
//! against a clean repaint of the same position. Opens a real window (sample
//! data, shown without taking the focus, never saved), so it only runs when
//! asked for:
//!
//! `cargo test -p little-guy settings_scroll -- --ignored --nocapture`
//!
//! Set `LG_PAINT_DIR` to a folder to also get PNGs of the worst mismatches.

use super::*;
use std::time::Instant;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;

pub(crate) struct Shot {
    w: i32,
    h: i32,
    px: Vec<u32>,
}

/// The window's pixels as they are on its surface now (no repaint).
pub(crate) fn grab(h: HWND) -> Shot {
    unsafe {
        let _ = GdiFlush();
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        let (w, hh) = (rc.right, rc.bottom);
        let src = GetDCEx(Some(h), None, DCX_WINDOW | DCX_CACHE);
        let dc = CreateCompatibleDC(Some(src));
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -hh,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
        let old = SelectObject(dc, bmp.into());
        BitBlt(dc, 0, 0, w, hh, Some(src), 0, 0, SRCCOPY).unwrap();
        let _ = GdiFlush();
        let n = (w * hh) as usize;
        let px = std::slice::from_raw_parts(bits as *const u32, n)
            .iter()
            .map(|p| p & 0x00ff_ffff)
            .collect();
        SelectObject(dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        ReleaseDC(Some(h), src);
        Shot { w, h: hh, px }
    }
}

/// Pixels that differ visibly.
pub(crate) fn diff(a: &Shot, b: &Shot) -> usize {
    let far = |x: u32, y: u32| {
        [0, 8, 16]
            .iter()
            .any(|s| (((x >> s) & 255) as i32 - ((y >> s) & 255) as i32).abs() > 24)
    };
    a.px.iter()
        .zip(&b.px)
        .filter(|(x, y)| far(**x, **y))
        .count()
}

/// One window test at a time: they share the screen and the focus.
pub(crate) fn alone() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Handle the messages waiting, except those of the real mouse: someone may
/// be using the computer.
pub(crate) fn pump() {
    unsafe {
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            if (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&m.message) || m.message == WM_MOUSELEAVE {
                continue;
            }
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

pub(crate) fn save_shot(name: &str, s: &Shot) {
    let Ok(dir) = std::env::var("LG_PAINT_DIR") else {
        return;
    };
    let rgb: Vec<u8> =
        s.px.iter()
            .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
            .collect();
    image::save_buffer(
        std::path::Path::new(&dir).join(name),
        &rgb,
        s.w as u32,
        s.h as u32,
        image::ExtendedColorType::Rgb8,
    )
    .unwrap();
}

pub(crate) fn repaint(h: HWND) {
    unsafe {
        let _ = RedrawWindow(
            Some(h),
            None,
            None,
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
        );
    }
    pump();
}

#[test]
#[ignore = "opens a real window"]
fn settings_scroll_leaves_a_clean_window() {
    let _turn = alone();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::env::set_current_dir(root).unwrap();
    unsafe {
        // Another test may have.
        let _ = register(GetModuleHandleW(None).unwrap().into());
    }
    let mut wa = RECT::default();
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut wa as *mut _ as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    // This screen's own scaling first, then the usual ones.
    let mut bad = Vec::new();
    for dpi in [unsafe { GetDpiForSystem() }, 96, 120, 144, 168, 192] {
        check_at(dpi, wa, &mut bad);
    }
    assert!(
        bad.is_empty(),
        "{}",
        bad.join(
            "
"
        )
    );
}

/// Where every control is, in body pixels.
fn places() -> Vec<(HWND, RECT)> {
    with_settings(|s| {
        s.layout
            .ctls
            .iter()
            .filter_map(|(c, _)| s.hwnd_of(*c))
            .map(|h| {
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetWindowRect(h, &mut rc);
                }
                (h, rc)
            })
            .collect()
    })
    .unwrap()
}

fn check_at(dpi: u32, wa: RECT, bad: &mut Vec<String>) {
    let (base, form) = crate::ui::snapshot::sample_form(false);
    let mut companion = form.companion.clone();
    // Keep the picture still.
    companion.reduced_motion = true;
    companion.launch_at_login = true;
    let characters = companion.characters.len();
    create(OpenData {
        base,
        load_error: None,
        config_path: PathBuf::from("unused.toml"),
        companion,
        work: Rect {
            left: wa.left,
            top: wa.top,
            right: wa.right,
            bottom: wa.bottom,
        },
        dpi,
        topmost: false,
        mcp_signed_in: Vec::new(),
    })
    .unwrap();
    // Saving writes what the box says, so it must say how it is.
    let login = with_settings(|s| s.hwnd_of(Ctl::Login)).flatten().unwrap();
    unsafe {
        let on = SendMessageW(login, BM_GETCHECK, None, None).0;
        assert_eq!(on, BST_CHECKED.0 as isize, "launch at login");
        assert!(IsWindowEnabled(login).as_bool());
    }
    let h = hwnd().unwrap();
    let body = with_settings(|s| s.body).unwrap();
    unsafe {
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
    }
    pump();
    repaint(h);
    println!(
        "dpi {dpi}, scroll range {}",
        with_settings(|s| s.max_scroll()).unwrap()
    );

    // A notched wheel, a fine (high-resolution) wheel, and a touchpad's drizzle.
    for (what, delta, steps) in [("notch", 120, 14), ("fine", 30, 40), ("touchpad", 7, 120)] {
        let (mut t_msg, mut t_all, mut worst) = (0u128, 0u128, 0u128);
        let (mut mid_max, mut settled_max, mut mid_n, mut settled_n) = (0, 0, 0, 0);
        for i in 0..steps * 2 {
            // Down, then back up.
            let d: i16 = if i < steps { -delta } else { delta };
            let t = Instant::now();
            unsafe {
                SendMessageW(
                    body,
                    WM_MOUSEWHEEL,
                    Some(WPARAM(((d as u16 as usize) << 16) & 0xffff_0000)),
                    Some(LPARAM(0)),
                );
            }
            let msg = t.elapsed().as_micros();
            // What the screen can show before the next message is handled.
            let mid = grab(h);
            let t = Instant::now();
            pump();
            let rest = t.elapsed().as_micros();
            let settled = grab(h);
            repaint(h);
            let clean = grab(h);
            let (dm, ds) = (diff(&mid, &clean), diff(&settled, &clean));
            if dm > mid_max {
                save_shot(&format!("{what}-mid.png"), &mid);
                save_shot(&format!("{what}-mid-clean.png"), &clean);
            }
            if ds > settled_max {
                save_shot(&format!("{what}-settled.png"), &settled);
                save_shot(&format!("{what}-settled-clean.png"), &clean);
            }
            mid_max = mid_max.max(dm);
            settled_max = settled_max.max(ds);
            mid_n += (dm > 0) as usize;
            settled_n += (ds > 0) as usize;
            t_msg += msg;
            t_all += msg + rest;
            worst = worst.max(msg + rest);
        }
        let n = (steps * 2) as u128;
        println!(
            "{what}: per step {} us handling + {} us painting, worst {worst} us; \
             half-drawn {mid_n}/{n} (max {mid_max} px); wrong after settling {settled_n}/{n} (max {settled_max} px)",
            t_msg / n,
            (t_all - t_msg) / n,
        );
        if settled_n > 0 {
            bad.push(format!("dpi {dpi}, {what}: drawn wrong after scrolling"));
        }
        if mid_n > 0 {
            bad.push(format!(
                "dpi {dpi}, {what}: the screen can show a half-drawn scroll"
            ));
        }
    }

    // Scrolling leaves every control where the layout puts it.
    for at in [0.0, 333.3, 9999.0, 500.0] {
        with_settings(|s| s.set_scroll(at));
        pump();
        let moved = places();
        with_settings(|s| s.apply_layout());
        pump();
        if moved != places() {
            bad.push(format!("dpi {dpi}: controls out of place at {at}"));
        }
    }

    // The wheel over the profile list scrolls the window.
    with_settings(|s| s.set_scroll(0.0));
    let combo = with_settings(|s| s.fixed.profile).unwrap();
    unsafe {
        SendMessageW(
            combo,
            WM_MOUSEWHEEL,
            Some(WPARAM(((-120i16) as u16 as usize) << 16)),
            Some(LPARAM(0)),
        );
    }
    if with_settings(|s| s.scroll).unwrap() < 1.0 {
        bad.push(format!("dpi {dpi}: the profile list swallowed the wheel"));
    }

    // Changes that lay the window out again.
    let mut still_clean = |what: &str| {
        let now = grab(h);
        repaint(h);
        let clean = grab(h);
        let n = diff(&now, &clean);
        if n > 0 {
            save_shot(&format!("{dpi}-change.png"), &now);
            save_shot(&format!("{dpi}-change-clean.png"), &clean);
            bad.push(format!("dpi {dpi}: {n} px wrong after {what}"));
        }
    };
    with_settings(|s| s.set_scroll(9999.0));
    for i in (0..characters).rev() {
        with_settings(|s| s.select_char(i));
        pump();
        still_clean("picking a character");
    }
    with_settings(|s| s.set_banner(BannerKind::Error, "Something is wrong with this field."));
    pump();
    still_clean("an error banner");
    with_settings(|s| s.set_scroll(123.4));
    with_settings(|s| s.reveal(Ctl::Hotkey));
    still_clean("revealing a field");
    close();
}

/// A cheat code's box, and the words beside it, both turn it on and off.
#[test]
#[ignore = "opens a real window"]
fn settings_words_work_like_their_box() {
    let _turn = alone();
    unsafe {
        let _ = register(GetModuleHandleW(None).unwrap().into());
    }
    let (base, form) = crate::ui::snapshot::sample_form(false);
    create(OpenData {
        base,
        load_error: None,
        config_path: PathBuf::from("unused.toml"),
        companion: form.companion,
        work: Rect::new(0, 0, 1600, 1000),
        dpi: 96,
        topmost: false,
        mcp_signed_in: Vec::new(),
    })
    .unwrap();
    let body = with_settings(|s| s.body).unwrap();
    let mut seen = 0;
    for i in 0..CHEATS.len() {
        let ctl = Ctl::CheatOn(i);
        with_settings(|s| {
            let words = s.layout.items.iter().find_map(|it| match it {
                Item::Check { ctl: c, hit, .. } if *c == ctl => Some(*hit),
                _ => None,
            });
            let Some(r) = words else { return };
            seen += 1;
            s.reveal(ctl);
            let h = s.hwnd_of(ctl).unwrap();
            let on = || unsafe { SendMessageW(h, BM_GETCHECK, None, None).0 };
            let was = on();
            let (x, y) = (r.right - 10.0, (r.top + r.bottom) / 2.0 - s.scroll);
            let k = s.scale();
            let at = ((y * k) as isize) << 16 | (x * k) as isize;
            let (_, action) = s
                .handle(body, WM_LBUTTONDOWN, WPARAM(1), LPARAM(at))
                .unwrap();
            assert!(matches!(action, Action::CheatOn(n) if n == i), "{i}");
            assert_ne!(on(), was, "{i}");
            // And the box.
            assert!(matches!(s.command(ctl, BN_CLICKED), Action::CheatOn(n) if n == i));
        });
    }
    assert!(seen >= 2, "{seen}");
    close();
}
