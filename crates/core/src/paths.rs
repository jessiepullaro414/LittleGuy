//! Where Little Guy keeps its files: `%LOCALAPPDATA%\LittleGuy` (user-local, not
//! roaming). `LITTLEGUY_HOME` overrides it for development and tests.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub root: PathBuf,
}

impl AppPaths {
    pub fn from_env() -> Option<Self> {
        if let Some(h) = std::env::var_os("LITTLEGUY_HOME").filter(|h| !h.is_empty()) {
            return Some(Self::at(PathBuf::from(h)));
        }
        let base = std::env::var_os("LOCALAPPDATA").filter(|h| !h.is_empty())?;
        Some(Self::at(Path::new(&base).join("LittleGuy")))
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }
    pub fn database(&self) -> PathBuf {
        self.root.join("littleguy.db")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }
    /// User-installed character packs (folders or .zip).
    pub fn packs_dir(&self) -> PathBuf {
        self.root.join("packs")
    }

    /// Where scripts start when settings name no approved folders.
    pub fn scripts_dir(&self) -> PathBuf {
        self.root.join("scripts")
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(self.logs_dir())?;
        std::fs::create_dir_all(self.packs_dir())
    }
}
