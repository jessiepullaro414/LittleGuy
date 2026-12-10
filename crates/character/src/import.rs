//! Installing a user character pack from a folder or a `.zip`.
//!
//! [`import_pack`] reads the source with the pack loader's own collectors
//! (path, link, type, size, count and zip-bomb checks, the latter on the real
//! inflated bytes while streaming), writes only the accepted files into a
//! staging folder inside the user packs directory, loads that folder with
//! [`CharacterPack::load`] and only then moves it into place as
//! `<user_dir>/<id>/`. Nothing in the source is executed or followed.
//!
//! Import is stricter than the loader about file types: only `.png`,
//! `.toml`, `.txt` and a bare `LICENSE` are accepted.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use thiserror::Error;

use crate::pack::{
    collect_dir, collect_zip, discover, io_err, is_link, read_zip_file, CharacterPack, FileTypes,
    Files, PackError, RESERVED_STEMS,
};

/// Folder inside the user packs directory used while importing. It holds no
/// `character.toml` itself, so [`discover`] never lists it.
pub const STAGING_DIR: &str = ".import-staging";

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportOutcome {
    /// The pack is installed at `path`.
    Installed {
        id: String,
        name: String,
        path: PathBuf,
        /// True when an earlier user pack with this id was replaced.
        replaced: bool,
    },
    /// A user pack with this id is already installed at `existing`. Nothing
    /// changed: ask the user, then call again with `replace = true`.
    ConfirmReplace {
        id: String,
        name: String,
        existing: PathBuf,
    },
}

/// Why an import was refused. Nothing was installed.
#[derive(Debug, Error)]
pub enum ImportError {
    /// The source failed a safety check or the pack does not load.
    #[error("the pack was rejected: {0}")]
    Rejected(#[from] PackError),
    /// The source is neither a folder nor a `.zip` file.
    #[error("choose a pack folder or a .zip file")]
    NotAPack,
    /// The id belongs to a pack that ships with the app.
    #[error("`{0}` is a built-in character; a user pack cannot replace it")]
    BundledId(String),
    /// The id cannot be used as a folder name on Windows.
    #[error("`{0}` cannot be used as a pack id")]
    ReservedId(String),
    /// Writing into the user packs directory failed.
    #[error("could not install the pack: {0}")]
    Io(String),
}

fn io(e: impl std::fmt::Display) -> ImportError {
    ImportError::Io(e.to_string())
}

/// Imports the pack at `source` (a folder or a `.zip`) into `user_dir`.
///
/// * `bundled_ids`: ids of the packs that ship with the app; importing one
///   of them is refused (a user pack must never shadow a built-in).
/// * `replace`: when a user pack with the same id exists, `false` returns
///   [`ImportOutcome::ConfirmReplace`] without changing anything; `true`
///   replaces it (the old folder or `.zip` is removed after the new one is
///   in place).
pub fn import_pack(
    source: &Path,
    user_dir: &Path,
    bundled_ids: &[&str],
    replace: bool,
) -> Result<ImportOutcome, ImportError> {
    let files = read_source(source)?;
    fs::create_dir_all(user_dir).map_err(io)?;
    let staging_root = user_dir.join(STAGING_DIR);
    clean_staging(&staging_root);
    fs::create_dir_all(&staging_root).map_err(io)?;
    let stage = staging_root.join(unique_name());
    let result = stage_and_install(&files, &stage, user_dir, bundled_ids, replace);
    let _ = fs::remove_dir_all(&stage);
    let _ = fs::remove_dir(&staging_root);
    result
}

fn read_source(source: &Path) -> Result<Files, ImportError> {
    let meta = fs::symlink_metadata(source).map_err(io_err(source))?;
    if is_link(&meta) {
        return Err(PackError::Symlink {
            name: source.display().to_string(),
        }
        .into());
    }
    if meta.is_dir() {
        return Ok(collect_dir(source, FileTypes::Import)?);
    }
    let is_zip = source
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    if !meta.is_file() || !is_zip {
        return Err(ImportError::NotAPack);
    }
    Ok(collect_zip(&read_zip_file(source)?, FileTypes::Import)?)
}

fn stage_and_install(
    files: &Files,
    stage: &Path,
    user_dir: &Path,
    bundled_ids: &[&str],
    replace: bool,
) -> Result<ImportOutcome, ImportError> {
    fs::create_dir(stage).map_err(io)?;
    for (name, data) in files {
        // Names were checked flat (no separators, `..`, drive or device names).
        fs::write(stage.join(name), data).map_err(io)?;
    }
    let pack = CharacterPack::load(stage)?;
    let id = pack.id().to_string();
    let name = pack.name().to_string();
    if bundled_ids.contains(&id.as_str()) {
        return Err(ImportError::BundledId(id));
    }
    if RESERVED_STEMS.contains(&id.as_str()) {
        return Err(ImportError::ReservedId(id));
    }

    // Everything already in the user dir that claims this id: the folder
    // named after it and any folder or zip whose manifest has the id.
    let target = user_dir.join(&id);
    let mut existing: Vec<PathBuf> = discover(user_dir)
        .into_iter()
        .filter(|(_, r)| r.as_ref().is_ok_and(|p| p.id() == id))
        .map(|(p, _)| p)
        .collect();
    if fs::symlink_metadata(&target).is_ok() && !existing.contains(&target) {
        existing.push(target.clone());
    }
    if let Some(first) = existing.first() {
        if !replace {
            return Ok(ImportOutcome::ConfirmReplace {
                id,
                name,
                existing: first.clone(),
            });
        }
    }

    // Move the old folder aside, put the new one in place, then delete the
    // old one; on failure put the old one back.
    let aside = stage.with_extension("old");
    let had_target = fs::symlink_metadata(&target).is_ok();
    if had_target {
        fs::rename(&target, &aside).map_err(io)?;
    }
    if let Err(e) = fs::rename(stage, &target) {
        if had_target {
            let _ = fs::rename(&aside, &target);
        }
        return Err(io(e));
    }
    if had_target {
        remove_any(&aside);
    }
    for old in existing.iter().filter(|p| **p != target) {
        remove_any(old);
    }
    Ok(ImportOutcome::Installed {
        id,
        name,
        path: target,
        replaced: !existing.is_empty(),
    })
}

fn remove_any(path: &Path) {
    match fs::symlink_metadata(path) {
        // A link is removed as a link, never followed.
        Ok(m) if m.is_dir() && !is_link(&m) => {
            let _ = fs::remove_dir_all(path);
        }
        Ok(m) if m.is_dir() => {
            let _ = fs::remove_dir(path);
        }
        Ok(_) => {
            let _ = fs::remove_file(path);
        }
        Err(_) => {}
    }
}

/// Removes leftovers (older than ten minutes, so a concurrent import is left
/// alone) from an import that stopped half-way.
fn clean_staging(root: &Path) {
    let Ok(m) = fs::symlink_metadata(root) else {
        return;
    };
    if is_link(&m) || !m.is_dir() {
        remove_any(root);
        return;
    }
    let Ok(rd) = fs::read_dir(root) else {
        return;
    };
    for e in rd.flatten() {
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_none_or(|age| age.as_secs() > 600);
        if stale {
            remove_any(&e.path());
        }
    }
}

fn unique_name() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{}-{nanos}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}
