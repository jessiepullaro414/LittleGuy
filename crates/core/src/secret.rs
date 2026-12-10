//! Wrappers that keep sensitive values out of logs and debug output.

use std::fmt;

/// A secret (API key, token). `Debug` and `Display` never show it; read it with
/// [`Secret::expose`] at the single place that needs it. Dropped memory is
/// overwritten on a best-effort basis.
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        // Best effort only: earlier reallocations may have left copies.
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        for b in bytes.iter_mut() {
            // SAFETY-free volatile-ish wipe: write through a black box so it isn't optimised out.
            *std::hint::black_box(b) = 0;
        }
    }
}

/// Text the user typed (chat, quick capture). Work content can be sensitive, so
/// `Debug` shows only its length; use [`UserText::as_str`] to read it.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct UserText(String);

impl UserText {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn into_string(self) -> String {
        self.0
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for UserText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "UserText({} bytes)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_never_formats() {
        let s = Secret::new("sk-live-abc123");
        assert!(!format!("{s:?}").contains("abc123"));
        assert!(!format!("{s}").contains("abc123"));
        assert_eq!(s.expose(), "sk-live-abc123");
    }

    #[test]
    fn user_text_debug_shows_length_only() {
        let t = UserText::new("ticket ABC-123 password is hunter2");
        let d = format!("{t:?}");
        assert!(!d.contains("hunter2"));
        assert!(d.contains("34 bytes"));
    }
}
