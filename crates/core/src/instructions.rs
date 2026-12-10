//! The user's standing instructions for the model: an `AGENTS.md` file (the
//! same convention coding agents use; `agents.md` and `agent.md` also work, in
//! any case) in Little Guy's data folder. Per-workspace files come with
//! workspaces (phase 4).
//!
//! The file is the user's own, so it is trusted as *their* instructions, but it
//! is placed after Little Guy's fixed policy and cannot change what code
//! enforces (approvals, permissions). HTML comments (`<!-- ... -->`) are
//! stripped before sending, so the starter file's hints cost no tokens.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Largest instructions file accepted. Bigger files are refused (not silently cut).
pub const MAX_INSTRUCTIONS_BYTES: u64 = 32 * 1024;

/// Accepted names, in order of preference, compared case-insensitively.
pub const FILE_NAMES: [&str; 2] = ["agents.md", "agent.md"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instructions {
    pub path: PathBuf,
    /// Text to send: BOM removed, CRLF normalised, comments stripped, trimmed.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InstructionsError {
    #[error("{name} is {bytes} bytes; the limit is {MAX_INSTRUCTIONS_BYTES}. Shorten it and it will be picked up on your next message.")]
    TooLarge { name: String, bytes: u64 },
    #[error("{name} is not UTF-8 text. Save it as UTF-8 (Notepad: Save as, Encoding UTF-8).")]
    NotUtf8 { name: String },
    #[error("could not read {name}: {message}")]
    Io { name: String, message: String },
}

/// Find the instructions file in `dir`, if any.
pub fn find(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut found: Vec<(usize, PathBuf)> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file() || t.is_symlink()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            FILE_NAMES
                .iter()
                .position(|n| *n == name)
                .map(|rank| (rank, e.path()))
        })
        .collect();
    found.sort();
    found.into_iter().next().map(|(_, p)| p)
}

/// Read and clean one file. `Ok(None)` when it holds nothing but comments/whitespace.
pub fn read(path: &Path) -> Result<Option<Instructions>, InstructionsError> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let io = |e: std::io::Error| InstructionsError::Io {
        name: name.clone(),
        message: e.to_string(),
    };
    let bytes = std::fs::metadata(path).map_err(io)?.len();
    if bytes > MAX_INSTRUCTIONS_BYTES {
        return Err(InstructionsError::TooLarge { name, bytes });
    }
    let raw = std::fs::read(path).map_err(io)?;
    let raw = raw.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(&raw);
    let text = std::str::from_utf8(raw).map_err(|_| InstructionsError::NotUtf8 { name })?;
    let text = strip_comments(&text.replace("\r\n", "\n"));
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(Instructions {
        path: path.to_path_buf(),
        text: text.to_string(),
    }))
}

/// Remove `<!-- ... -->` blocks. An unclosed comment runs to the end of the file.
pub fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start + 4..].find("-->") {
            Some(end) => rest = &rest[start + 4 + end + 3..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    // Collapse the blank lines that removed comments leave behind.
    let mut collapsed = String::with_capacity(out.len());
    let mut blanks = 0;
    for line in out.lines() {
        if line.trim().is_empty() {
            blanks += 1;
            if blanks > 1 {
                continue;
            }
        } else {
            blanks = 0;
        }
        collapsed.push_str(line.trim_end());
        collapsed.push('\n');
    }
    collapsed
}

/// Re-reads the file only when it appears, disappears or changes (path, size or
/// modified time), so checking before every message costs one directory scan.
#[derive(Debug, Default)]
pub struct InstructionsCache {
    stamp: Option<(PathBuf, u64, Option<SystemTime>)>,
    value: Option<Result<Instructions, InstructionsError>>,
}

impl InstructionsCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current instructions for `dir`: `None` if there is no usable file.
    pub fn get(&mut self, dir: &Path) -> Option<Result<&Instructions, &InstructionsError>> {
        let stamp = find(dir).map(|p| {
            let m = std::fs::metadata(&p).ok();
            let len = m.as_ref().map(|m| m.len()).unwrap_or(0);
            let modified = m.and_then(|m| m.modified().ok());
            (p, len, modified)
        });
        if stamp != self.stamp {
            self.value = stamp.as_ref().and_then(|(p, _, _)| read(p).transpose());
            self.stamp = stamp;
        }
        self.value.as_ref().map(|r| r.as_ref())
    }
}

/// Text of a new `AGENTS.md`. Everything in it is a comment, so an untouched
/// starter sends nothing to the model.
pub const STARTER: &str = "\
# Little Guy instructions

<!--
Write standing instructions for Little Guy here, in plain Markdown.
They are sent with every message, after Little Guy's own rules.
Anything inside these comment markers is NOT sent.
Keep it short: it counts against the model's context. Limit 32 KB.
They can shape tone, format and background; they cannot turn off
approvals or permissions (those are enforced by the app, not the prompt).

Examples:

- Call me Sam. Keep answers short unless I ask for detail.
- I'm an integration engineer. Our stack: (systems, queues, APIs).
- When I say \"the gateway\" I mean (name).
- Weekly reports: bullet points grouped by project, links to tickets.
-->
";

/// Create `AGENTS.md` with the starter text if no instructions file exists yet.
/// Returns the path of the file to open (the existing one, or the new one).
pub fn ensure_starter(dir: &Path) -> std::io::Result<PathBuf> {
    if let Some(p) = find(dir) {
        return Ok(p);
    }
    std::fs::create_dir_all(dir)?;
    let path = dir.join("AGENTS.md");
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(mut f) => {
            use std::io::Write;
            f.write_all(STARTER.replace('\n', "\r\n").as_bytes())?;
            Ok(path)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(path),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("lg-instr-{}", crate::EventId::random()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn none_when_missing() {
        let d = tmp();
        assert_eq!(find(&d), None);
        assert!(InstructionsCache::new().get(&d).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn finds_any_case_and_prefers_agents_md() {
        let d = tmp();
        std::fs::write(d.join("Agent.MD"), "one").unwrap();
        assert_eq!(read(&find(&d).unwrap()).unwrap().unwrap().text, "one");
        std::fs::write(d.join("AGENTS.md"), "two").unwrap();
        assert_eq!(read(&find(&d).unwrap()).unwrap().unwrap().text, "two");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn cleans_bom_crlf_and_comments() {
        let d = tmp();
        let p = d.join("AGENTS.md");
        std::fs::write(
            &p,
            b"\xEF\xBB\xBF# Rules\r\n<!-- hidden\r\nhint -->\r\n\r\n\r\n- Be brief.\r\n",
        )
        .unwrap();
        let i = read(&p).unwrap().unwrap();
        assert_eq!(i.text, "# Rules\n\n- Be brief.");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn untouched_starter_sends_nothing() {
        let d = tmp();
        let p = ensure_starter(&d).unwrap();
        assert_eq!(p.file_name().unwrap(), "AGENTS.md");
        let i = read(&p).unwrap().unwrap();
        assert_eq!(i.text, "# Little Guy instructions");
        // A second call keeps the user's file.
        std::fs::write(&p, "mine").unwrap();
        assert_eq!(ensure_starter(&d).unwrap(), p);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "mine");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn comment_only_file_is_none() {
        let d = tmp();
        let p = d.join("agents.md");
        std::fs::write(&p, "<!-- nothing here -->\n\n").unwrap();
        assert_eq!(read(&p).unwrap(), None);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn unclosed_comment_hides_the_rest() {
        assert_eq!(strip_comments("keep <!-- gone\nstill gone").trim(), "keep");
    }

    #[test]
    fn too_large_and_not_utf8_are_refused() {
        let d = tmp();
        let p = d.join("AGENTS.md");
        std::fs::write(&p, "x".repeat(MAX_INSTRUCTIONS_BYTES as usize + 1)).unwrap();
        assert!(matches!(read(&p), Err(InstructionsError::TooLarge { .. })));
        std::fs::write(&p, [0xff, 0xfe, 0x41, 0x00]).unwrap();
        assert!(matches!(read(&p), Err(InstructionsError::NotUtf8 { .. })));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn cache_picks_up_edits_and_deletion() {
        let d = tmp();
        let p = d.join("AGENTS.md");
        let mut c = InstructionsCache::new();
        std::fs::write(&p, "first").unwrap();
        assert_eq!(c.get(&d).unwrap().unwrap().text, "first");
        std::fs::write(&p, "second, longer").unwrap(); // size changes even if mtime granularity doesn't
        assert_eq!(c.get(&d).unwrap().unwrap().text, "second, longer");
        std::fs::remove_file(&p).unwrap();
        assert!(c.get(&d).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }
}
