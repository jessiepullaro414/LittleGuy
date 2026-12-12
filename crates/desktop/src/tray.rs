//! Notification-area icon and its menu.

use crate::render;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_NONE,
    NIIF_RESPECT_QUIET_TIME, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW,
    NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    SetForegroundWindow, TrackPopupMenu, HICON, HMENU, ICONINFO, MF_CHECKED, MF_POPUP,
    MF_SEPARATOR, MF_STRING, TPM_RETURNCMD, TPM_RIGHTBUTTON,
};

pub const TRAY_ID: u32 = 1;

pub mod cmd {
    pub const TOGGLE_VISIBLE: u32 = 100;
    pub const TOGGLE_CHAT: u32 = 101;
    pub const QUIET: u32 = 102;
    pub const REDUCED_MOTION: u32 = 103;
    pub const OPEN_DATA: u32 = 104;
    pub const SETTINGS: u32 = 105;
    pub const IMPORT_PACK: u32 = 106;
    pub const PAUSE_JOBS: u32 = 107;
    pub const WARDROBE: u32 = 108;
    pub const UPDATE: u32 = 109;
    pub const MAKE_CHARACTER: u32 = 110;
    pub const EXIT: u32 = 199;
    pub const CHARACTER_BASE: u32 = 1000;
}

pub struct MenuState<'a> {
    pub visible: bool,
    pub quiet: bool,
    pub reduced_motion: bool,
    pub jobs_paused: bool,
    pub characters: &'a [(String, String)],
    pub current: usize,
    /// "Install update X", when there is one.
    pub update: Option<String>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_tip(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

pub struct Tray {
    hwnd: HWND,
    callback: u32,
    icon: HICON,
    added: bool,
}

impl Tray {
    pub fn new(hwnd: HWND, callback: u32) -> Self {
        Self {
            hwnd,
            callback,
            icon: HICON::default(),
            added: false,
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: self.callback,
            hIcon: self.icon,
            ..Default::default()
        };
        copy_tip(&mut d.szTip, "Little Guy");
        d
    }

    /// (Re)add the icon. Also called when Explorer restarts (TaskbarCreated).
    pub fn add(&mut self) {
        unsafe {
            let mut d = self.data();
            self.added = Shell_NotifyIconW(NIM_ADD, &d).as_bool();
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
    }

    /// Use a character frame (straight RGBA8) as the icon.
    pub fn set_icon_from_frame(&mut self, rgba: &[u8], w: u32, h: u32, size: u32) {
        let new = icon_from_rgba(rgba, w, h, size);
        if new.is_invalid() {
            return;
        }
        let old = std::mem::replace(&mut self.icon, new);
        if self.added {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &self.data());
            }
        }
        if !old.is_invalid() {
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
    }

    /// A Windows notification from the tray icon. Windows holds it back in
    /// Focus mode / quiet hours (`NIIF_RESPECT_QUIET_TIME`); the caller
    /// checks Little Guy's own quiet mode.
    pub fn notify(&mut self, title: &str, text: &str) {
        if !self.added {
            return;
        }
        let mut d = self.data();
        d.uFlags |= NIF_INFO;
        d.dwInfoFlags = NIIF_NONE | NIIF_RESPECT_QUIET_TIME;
        copy_tip(&mut d.szInfoTitle, title);
        copy_tip(&mut d.szInfo, text);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }

    pub fn remove(&mut self) {
        if self.added {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            }
            self.added = false;
        }
    }

    /// Show the menu at the cursor and return the chosen command (0 = none).
    /// Runs a modal loop, so call it with no app state borrowed.
    pub fn show_menu(hwnd: HWND, s: &MenuState<'_>, preview_base: u32) -> u32 {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return 0;
            };
            let add = |m: HMENU, flags, id: usize, text: &str| {
                let t = wide(text);
                let _ = AppendMenuW(m, flags, id, PCWSTR(t.as_ptr()));
            };
            let check = |on: bool| {
                if on {
                    MF_STRING | MF_CHECKED
                } else {
                    MF_STRING
                }
            };
            add(menu, MF_STRING, cmd::TOGGLE_CHAT as usize, "Open chat");
            add(
                menu,
                MF_STRING,
                cmd::TOGGLE_VISIBLE as usize,
                if s.visible {
                    "Hide Little Guy"
                } else {
                    "Show Little Guy"
                },
            );
            add(menu, MF_SEPARATOR, 0, "");
            add(menu, check(s.quiet), cmd::QUIET as usize, "Quiet mode");
            add(
                menu,
                check(s.reduced_motion),
                cmd::REDUCED_MOTION as usize,
                "Reduced motion",
            );
            if let Ok(sub) = CreatePopupMenu() {
                for (i, (_, name)) in s.characters.iter().enumerate() {
                    add(
                        sub,
                        check(i == s.current),
                        (cmd::CHARACTER_BASE + i as u32) as usize,
                        name,
                    );
                }
                add(sub, MF_SEPARATOR, 0, "");
                add(
                    sub,
                    MF_STRING,
                    cmd::MAKE_CHARACTER as usize,
                    "Make one from a picture...",
                );
                add(
                    sub,
                    MF_STRING,
                    cmd::IMPORT_PACK as usize,
                    "Import character (.zip)...",
                );
                add(menu, MF_POPUP, sub.0 as usize, "Character");
            }
            if let Ok(sub) = CreatePopupMenu() {
                for (i, a) in littleguy_character::AnimationName::ALL.iter().enumerate() {
                    add(
                        sub,
                        MF_STRING,
                        (preview_base + i as u32) as usize,
                        a.as_str(),
                    );
                }
                add(menu, MF_POPUP, sub.0 as usize, "Play animation");
            }
            add(menu, MF_SEPARATOR, 0, "");
            add(
                menu,
                check(s.jobs_paused),
                cmd::PAUSE_JOBS as usize,
                "Pause scheduled jobs",
            );
            add(menu, MF_STRING, cmd::WARDROBE as usize, "Wardrobe...");
            add(menu, MF_STRING, cmd::SETTINGS as usize, "Settings...");
            add(menu, MF_STRING, cmd::OPEN_DATA as usize, "Open data folder");
            add(menu, MF_SEPARATOR, 0, "");
            if let Some(u) = &s.update {
                add(menu, MF_STRING, cmd::UPDATE as usize, u);
            }
            add(menu, MF_STRING, cmd::EXIT as usize, "Exit");
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            // Required so the menu closes when the user clicks elsewhere.
            let _ = SetForegroundWindow(hwnd);
            let chosen = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                None,
                hwnd,
                None,
            );
            let _ = DestroyMenu(menu);
            chosen.0 as u32
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        if !self.icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

fn icon_from_rgba(rgba: &[u8], w: u32, h: u32, size: u32) -> HICON {
    let px = render::resample_square(rgba, w, h, size);
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(color) = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return HICON::default();
        };
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits.cast::<u32>(), px.len());
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}
