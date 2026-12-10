//! Where secrets live: Windows Credential Manager in the app, memory in tests.
//!
//! Large sign-in token sets are split over numbered entries
//! (`LittleGuy/mcp/<id>/oauth/0`, `/1`, ...) because one generic credential
//! holds at most 2,560 bytes (core caps it at 2,048). Entry 0 starts with a
//! header naming the part count, the total length and a SHA-256 of the whole,
//! and is written last, so a half-finished save reads as "not signed in", never
//! as a wrong token.

use std::collections::HashMap;
use std::sync::Mutex;

use littleguy_core::credentials::MAX_SECRET_BYTES;
use littleguy_core::Secret;

use crate::error::McpError;
use crate::util::sha256_hex;

/// A name -> secret store with Credential Manager's rules: names start with
/// `LittleGuy/`, values are UTF-8 of at most [`MAX_SECRET_BYTES`].
pub trait SecretVault: Send + Sync {
    fn store(&self, name: &str, value: &Secret) -> Result<(), McpError>;
    fn load(&self, name: &str) -> Result<Option<Secret>, McpError>;
    fn delete(&self, name: &str) -> Result<bool, McpError>;
}

/// Windows Credential Manager through `littleguy_core::credentials`.
#[derive(Debug, Default, Clone, Copy)]
pub struct CredentialManager;

#[cfg(windows)]
impl SecretVault for CredentialManager {
    fn store(&self, name: &str, value: &Secret) -> Result<(), McpError> {
        littleguy_core::credentials::store(name, value)
            .map_err(|e| McpError::Credentials(e.to_string()))
    }
    fn load(&self, name: &str) -> Result<Option<Secret>, McpError> {
        littleguy_core::credentials::load(name).map_err(|e| McpError::Credentials(e.to_string()))
    }
    fn delete(&self, name: &str) -> Result<bool, McpError> {
        littleguy_core::credentials::delete(name).map_err(|e| McpError::Credentials(e.to_string()))
    }
}

#[cfg(not(windows))]
impl SecretVault for CredentialManager {
    fn store(&self, _: &str, _: &Secret) -> Result<(), McpError> {
        Err(McpError::Credentials("only available on Windows".into()))
    }
    fn load(&self, _: &str) -> Result<Option<Secret>, McpError> {
        Ok(None)
    }
    fn delete(&self, _: &str) -> Result<bool, McpError> {
        Ok(false)
    }
}

/// An in-memory vault with the same name and size rules, for tests.
#[derive(Default)]
pub struct MemoryVault {
    map: Mutex<HashMap<String, String>>,
}

impl MemoryVault {
    pub fn new() -> Self {
        Self::default()
    }
    /// Names currently stored (tests inspect the chunking).
    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.map.lock().unwrap().keys().cloned().collect();
        v.sort();
        v
    }
    /// Raw stored text (tests only).
    pub fn raw(&self, name: &str) -> Option<String> {
        self.map.lock().unwrap().get(name).cloned()
    }
}

impl SecretVault for MemoryVault {
    fn store(&self, name: &str, value: &Secret) -> Result<(), McpError> {
        if !littleguy_core::config::is_credential_ref(name) {
            return Err(McpError::Credentials(
                "not a Little Guy credential name".into(),
            ));
        }
        let v = value.expose();
        if v.is_empty() || v.len() > MAX_SECRET_BYTES {
            return Err(McpError::Credentials("secret is empty or too large".into()));
        }
        self.map.lock().unwrap().insert(name.into(), v.into());
        Ok(())
    }
    fn load(&self, name: &str) -> Result<Option<Secret>, McpError> {
        Ok(self.map.lock().unwrap().get(name).map(Secret::new))
    }
    fn delete(&self, name: &str) -> Result<bool, McpError> {
        Ok(self.map.lock().unwrap().remove(name).is_some())
    }
}

/// Most parts one value may be split into (32 KB of token data).
pub const MAX_PARTS: usize = 16;
const HEADER_PREFIX: &str = "lgparts1 ";

fn part_name(base: &str, i: usize) -> String {
    format!("{base}/{i}")
}

/// Store `value` under `base/0`, `base/1`, ... Parts beyond the new count
/// from an earlier, longer value are deleted.
pub fn store_split(vault: &dyn SecretVault, base: &str, value: &Secret) -> Result<(), McpError> {
    let v = value.expose();
    let header_room = 96;
    let first_cap = MAX_SECRET_BYTES - header_room;
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = v;
    let mut cap = first_cap;
    while !rest.is_empty() {
        let mut end = cap.min(rest.len());
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        parts.push(&rest[..end]);
        rest = &rest[end..];
        cap = MAX_SECRET_BYTES;
    }
    if parts.is_empty() {
        return Err(McpError::Credentials("nothing to store".into()));
    }
    if parts.len() > MAX_PARTS {
        return Err(McpError::Credentials(
            "the sign-in tokens are too large to store".into(),
        ));
    }
    let old = part_count(vault, base).unwrap_or(0);
    // Parts 1.. first, the header part last.
    for (i, p) in parts.iter().enumerate().skip(1) {
        vault.store(&part_name(base, i), &Secret::new(*p))?;
    }
    let header = format!(
        "{HEADER_PREFIX}{} {} {}\n{}",
        parts.len(),
        v.len(),
        sha256_hex(v.as_bytes()),
        parts[0]
    );
    vault.store(&part_name(base, 0), &Secret::new(header))?;
    for i in parts.len()..old.max(parts.len()) {
        let _ = vault.delete(&part_name(base, i));
    }
    Ok(())
}

fn part_count(vault: &dyn SecretVault, base: &str) -> Option<usize> {
    let h = vault.load(&part_name(base, 0)).ok()??;
    let line = h.expose().split('\n').next()?.to_string();
    line.strip_prefix(HEADER_PREFIX)?
        .split(' ')
        .next()?
        .parse()
        .ok()
}

/// Load a value written by [`store_split`]. A missing part, a length or
/// checksum mismatch reads as `None` (a half-written save).
pub fn load_split(vault: &dyn SecretVault, base: &str) -> Result<Option<Secret>, McpError> {
    let Some(head) = vault.load(&part_name(base, 0))? else {
        return Ok(None);
    };
    let Some((line, first)) = head.expose().split_once('\n') else {
        return Ok(None);
    };
    let mut f = match line.strip_prefix(HEADER_PREFIX) {
        Some(r) => r.split(' '),
        None => return Ok(None),
    };
    let (Some(n), Some(len), Some(sum)) = (
        f.next().and_then(|x| x.parse::<usize>().ok()),
        f.next().and_then(|x| x.parse::<usize>().ok()),
        f.next(),
    ) else {
        return Ok(None);
    };
    if n == 0 || n > MAX_PARTS {
        return Ok(None);
    }
    let mut out = String::with_capacity(len);
    out.push_str(first);
    for i in 1..n {
        match vault.load(&part_name(base, i))? {
            Some(p) => out.push_str(p.expose()),
            None => return Ok(None),
        }
    }
    if out.len() != len || sha256_hex(out.as_bytes()) != sum {
        return Ok(None);
    }
    Ok(Some(Secret::new(out)))
}

/// Delete every part. Returns whether anything was there.
pub fn delete_split(vault: &dyn SecretVault, base: &str) -> Result<bool, McpError> {
    // The header goes first, so a half-finished delete reads as signed out.
    let mut any = false;
    for i in 0..MAX_PARTS {
        any |= vault.delete(&part_name(base, i))?;
    }
    Ok(any)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_kb_token_round_trips_over_several_entries() {
        let v = MemoryVault::new();
        let big = format!("{{\"access_token\":\"{}\"}}", "a1".repeat(2048));
        store_split(&v, "LittleGuy/mcp/x/oauth", &Secret::new(big.clone())).unwrap();
        let names = v.names();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(names
            .iter()
            .all(|n| n.starts_with("LittleGuy/mcp/x/oauth/")));
        for n in &names {
            assert!(v.raw(n).unwrap().len() <= MAX_SECRET_BYTES);
        }
        assert_eq!(
            load_split(&v, "LittleGuy/mcp/x/oauth")
                .unwrap()
                .unwrap()
                .expose(),
            big
        );

        // A shorter value removes the stale parts.
        store_split(&v, "LittleGuy/mcp/x/oauth", &Secret::new("small")).unwrap();
        assert_eq!(v.names(), vec!["LittleGuy/mcp/x/oauth/0".to_string()]);
        assert_eq!(
            load_split(&v, "LittleGuy/mcp/x/oauth")
                .unwrap()
                .unwrap()
                .expose(),
            "small"
        );

        assert!(delete_split(&v, "LittleGuy/mcp/x/oauth").unwrap());
        assert!(v.names().is_empty());
        assert!(load_split(&v, "LittleGuy/mcp/x/oauth").unwrap().is_none());
        assert!(!delete_split(&v, "LittleGuy/mcp/x/oauth").unwrap());
    }

    #[test]
    fn a_damaged_or_half_written_value_reads_as_absent() {
        let v = MemoryVault::new();
        let big = "z".repeat(5000);
        store_split(&v, "LittleGuy/mcp/y/oauth", &Secret::new(big)).unwrap();
        v.delete("LittleGuy/mcp/y/oauth/1").unwrap();
        assert!(load_split(&v, "LittleGuy/mcp/y/oauth").unwrap().is_none());
        store_split(&v, "LittleGuy/mcp/y/oauth", &Secret::new("z".repeat(5000))).unwrap();
        v.store("LittleGuy/mcp/y/oauth/2", &Secret::new("tampered"))
            .unwrap();
        assert!(load_split(&v, "LittleGuy/mcp/y/oauth").unwrap().is_none());
    }

    #[test]
    fn multibyte_text_splits_on_char_boundaries() {
        let v = MemoryVault::new();
        let s = "\u{1f9ad}".repeat(1500); // 6000 bytes
        store_split(&v, "LittleGuy/mcp/z/oauth", &Secret::new(s.clone())).unwrap();
        assert_eq!(
            load_split(&v, "LittleGuy/mcp/z/oauth")
                .unwrap()
                .unwrap()
                .expose(),
            s
        );
    }

    #[test]
    fn too_large_is_refused() {
        let v = MemoryVault::new();
        let huge = "q".repeat(MAX_SECRET_BYTES * (MAX_PARTS + 1));
        assert!(store_split(&v, "LittleGuy/mcp/q/oauth", &Secret::new(huge)).is_err());
        assert!(v.names().is_empty());
    }

    /// Writes and deletes three entries in the real Credential Manager of the
    /// account running the tests: `cargo test -p littleguy-mcp -- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn four_kb_token_in_the_real_credential_manager() {
        let v = CredentialManager;
        let base = format!("LittleGuy/test-mcp-{}/oauth", crate::util::random_hex(4));
        let big = "t0".repeat(2048);
        store_split(&v, &base, &Secret::new(big.clone())).unwrap();
        assert_eq!(load_split(&v, &base).unwrap().unwrap().expose(), big);
        assert!(delete_split(&v, &base).unwrap());
        assert!(load_split(&v, &base).unwrap().is_none());
    }
}
