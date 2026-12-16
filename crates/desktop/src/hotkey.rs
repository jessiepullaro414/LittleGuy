//! The global hotkeys, registered on the sprite window with
//! `RegisterHotKey`: "open the chat" (`app.hotkey`, Ctrl+Alt+Space by
//! default) and "ask about this window" (`app.screen_hotkey`,
//! Ctrl+Alt+Shift+S). Windows sends `WM_HOTKEY` with the id; pressing one
//! also lets this app take the foreground, so the chat's input gets the
//! keyboard focus.

use littleguy_core::hotkey::Hotkey;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN,
};

/// The id `WM_HOTKEY` carries in `wParam` for the chat hotkey.
pub const ID: i32 = 1;
/// ... and for the screen hotkey.
pub const SCREEN_ID: i32 = 2;

/// Used when another app has the default one.
pub const SPARE: &str = "Ctrl+Alt+Shift+Space";

/// Register `spec` as hotkey `id` on `hwnd` (replacing any earlier
/// registration). Returns the hotkey now active, `Ok(None)` when it is off,
/// or why it could not be registered (another app owns it, or the text is
/// wrong).
pub fn register(hwnd: HWND, id: i32, spec: &str) -> Result<Option<Hotkey>, String> {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), id);
    }
    let Some(h) = Hotkey::parse(spec)? else {
        return Ok(None);
    };
    let mut mods = MOD_NOREPEAT;
    for (on, m) in [
        (h.ctrl, MOD_CONTROL),
        (h.alt, MOD_ALT),
        (h.shift, MOD_SHIFT),
        (h.win, MOD_WIN),
    ] {
        if on {
            mods |= m;
        }
    }
    let what = if id == SCREEN_ID { "screen" } else { "chat" };
    match unsafe { RegisterHotKey(Some(hwnd), id, HOT_KEY_MODIFIERS(mods.0), h.vk) } {
        Ok(()) => Ok(Some(h)),
        Err(_) => Err(format!(
            "{h} is already used by another app, so the {what} hotkey is off. Pick another in Settings (Companion)."
        )),
    }
}
