//! The global "open the chat" hotkey: parsing `app.hotkey` ("Ctrl+Alt+Space")
//! into modifier flags and a Windows virtual-key code. No Windows calls here,
//! so the config can be validated (and tested) anywhere.

use std::fmt;

/// A parsed hotkey. `vk` is a Windows virtual-key code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u32,
}

/// The default: Ctrl+Alt+Space. (Win+Shift+Space is Windows' own "previous
/// keyboard layout", and Alt+Space opens a window's system menu.)
pub const DEFAULT_HOTKEY: &str = "Ctrl+Alt+Space";

/// The default for sending a picture of the window you're in. With Shift,
/// so it leaves Ctrl+Alt+S to the apps that use it (some IDEs' settings).
pub const DEFAULT_SCREEN_HOTKEY: &str = "Ctrl+Alt+Shift+S";

impl Hotkey {
    /// `"Ctrl+Alt+Space"`, `"Win+Shift+L"`, `"Ctrl+Shift+F9"`, ... Case and
    /// spaces around `+` don't matter. At least one of Ctrl, Alt or Win is
    /// required (Shift alone would steal ordinary typing), and exactly one
    /// key. `Ok(None)` for an empty string or `"off"`: no hotkey.
    pub fn parse(s: &str) -> Result<Option<Hotkey>, String> {
        let s = s.trim();
        if s.is_empty() || s.eq_ignore_ascii_case("off") || s.eq_ignore_ascii_case("none") {
            return Ok(None);
        }
        let mut h = Hotkey {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            vk: 0,
        };
        for part in s.split('+').map(str::trim) {
            let p = part.to_ascii_lowercase();
            let flag = match p.as_str() {
                "ctrl" | "control" => &mut h.ctrl,
                "alt" => &mut h.alt,
                "shift" => &mut h.shift,
                "win" | "windows" | "super" => &mut h.win,
                _ => {
                    if h.vk != 0 {
                        return Err(format!("{s:?} has more than one key besides the modifiers"));
                    }
                    h.vk = key_code(&p).ok_or_else(|| format!("{part:?} is not a key I know"))?;
                    continue;
                }
            };
            if *flag {
                return Err(format!("{s:?} names {part} twice"));
            }
            *flag = true;
        }
        if h.vk == 0 {
            return Err(format!("{s:?} needs a key, like Ctrl+Alt+Space"));
        }
        if !(h.ctrl || h.alt || h.win) {
            return Err(format!("{s:?} needs Ctrl, Alt or Win as well"));
        }
        Ok(Some(h))
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.win, "Win"),
        ] {
            if on {
                write!(f, "{name}+")?;
            }
        }
        f.write_str(&key_name(self.vk))
    }
}

/// Virtual-key code for a key name (lower case).
fn key_code(k: &str) -> Option<u32> {
    let named = match k {
        "space" => 0x20,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "esc" | "escape" => 0x1B,
        "backspace" => 0x08,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "up" => 0x26,
        "down" => 0x28,
        "left" => 0x25,
        "right" => 0x27,
        "`" | "backtick" => 0xC0,
        ";" => 0xBA,
        "," => 0xBC,
        "." => 0xBE,
        "/" => 0xBF,
        "\\" => 0xDC,
        "'" => 0xDE,
        "[" => 0xDB,
        "]" => 0xDD,
        "-" => 0xBD,
        "=" => 0xBB,
        _ => 0,
    };
    if named != 0 {
        return Some(named);
    }
    let b = k.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) {
        return Some(b[0].to_ascii_uppercase() as u32);
    }
    // F1..F24
    if let Some(n) = k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    None
}

fn key_name(vk: u32) -> String {
    match vk {
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x09 => "Tab".into(),
        0x1B => "Esc".into(),
        0x08 => "Backspace".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x26 => "Up".into(),
        0x28 => "Down".into(),
        0x25 => "Left".into(),
        0x27 => "Right".into(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(String::from).unwrap_or_default(),
        0xC0 => "`".into(),
        0xBA => ";".into(),
        0xBC => ",".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xDC => "\\".into(),
        0xDE => "'".into(),
        0xDB => "[".into(),
        0xDD => "]".into(),
        0xBD => "-".into(),
        0xBB => "=".into(),
        _ => format!("key {vk:#x}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints() {
        let h = Hotkey::parse("ctrl + alt + space").unwrap().unwrap();
        assert!(h.ctrl && h.alt && !h.shift && !h.win);
        assert_eq!(h.vk, 0x20);
        assert_eq!(h.to_string(), "Ctrl+Alt+Space");
        let h = Hotkey::parse("Win+Shift+L").unwrap().unwrap();
        assert_eq!((h.win, h.shift, h.vk), (true, true, b'L' as u32));
        assert_eq!(Hotkey::parse("Ctrl+F9").unwrap().unwrap().vk, 0x78);
        assert_eq!(
            Hotkey::parse("Alt+`").unwrap().unwrap().to_string(),
            "Alt+`"
        );
        assert_eq!(
            Hotkey::parse(DEFAULT_HOTKEY).unwrap().unwrap().to_string(),
            DEFAULT_HOTKEY
        );
    }

    #[test]
    fn off_and_mistakes() {
        assert_eq!(Hotkey::parse("").unwrap(), None);
        assert_eq!(Hotkey::parse("off").unwrap(), None);
        assert!(Hotkey::parse("Space").is_err(), "no modifier");
        assert!(Hotkey::parse("Shift+A").is_err(), "shift alone");
        assert!(Hotkey::parse("Ctrl+Alt").is_err(), "no key");
        assert!(Hotkey::parse("Ctrl+A+B").is_err(), "two keys");
        assert!(Hotkey::parse("Ctrl+Ctrl+A").is_err());
        assert!(Hotkey::parse("Ctrl+Banana").is_err());
        assert!(Hotkey::parse("Ctrl+F25").is_err());
    }
}
