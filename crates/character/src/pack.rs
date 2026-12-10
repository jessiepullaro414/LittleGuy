//! Character pack loading and validation (format v1, see `docs/character-packs.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::Deserialize;
use thiserror::Error;

const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_ENTRIES: usize = 64;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
const MAX_RATIO: u64 = 100;
const MAX_PNG_DIM: u32 = 4096;
const MAX_NAME_BYTES: usize = 64;
/// Upper bound for reading a `.zip` file from disk (compressed size).
const MAX_ZIP_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// A name that is not a known animation or anchor.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown {kind} name `{input}`")]
pub struct UnknownName {
    pub kind: &'static str,
    pub input: String,
}

/// Animations known to the behaviour engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AnimationName {
    Idle,
    Blink,
    Shuffle,
    Sleep,
    Wake,
    Think,
    Work,
    Celebrate,
    Dance,
    Notify,
    Error,
    Drag,
}

impl AnimationName {
    pub const ALL: [AnimationName; 12] = [
        AnimationName::Idle,
        AnimationName::Blink,
        AnimationName::Shuffle,
        AnimationName::Sleep,
        AnimationName::Wake,
        AnimationName::Think,
        AnimationName::Work,
        AnimationName::Celebrate,
        AnimationName::Dance,
        AnimationName::Notify,
        AnimationName::Error,
        AnimationName::Drag,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            AnimationName::Idle => "idle",
            AnimationName::Blink => "blink",
            AnimationName::Shuffle => "shuffle",
            AnimationName::Sleep => "sleep",
            AnimationName::Wake => "wake",
            AnimationName::Think => "think",
            AnimationName::Work => "work",
            AnimationName::Celebrate => "celebrate",
            AnimationName::Dance => "dance",
            AnimationName::Notify => "notify",
            AnimationName::Error => "error",
            AnimationName::Drag => "drag",
        }
    }
}

impl fmt::Display for AnimationName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AnimationName {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        AnimationName::ALL
            .iter()
            .copied()
            .find(|n| n.as_str() == s)
            .ok_or_else(|| UnknownName {
                kind: "animation",
                input: s.to_string(),
            })
    }
}

/// Accessory anchor points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AnchorName {
    Head,
    Face,
    Neck,
    Waist,
    Body,
    Feet,
}

impl AnchorName {
    pub const ALL: [AnchorName; 6] = [
        AnchorName::Head,
        AnchorName::Face,
        AnchorName::Neck,
        AnchorName::Waist,
        AnchorName::Body,
        AnchorName::Feet,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            AnchorName::Head => "head",
            AnchorName::Face => "face",
            AnchorName::Neck => "neck",
            AnchorName::Waist => "waist",
            AnchorName::Body => "body",
            AnchorName::Feet => "feet",
        }
    }
}

impl fmt::Display for AnchorName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AnchorName {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        AnchorName::ALL
            .iter()
            .copied()
            .find(|n| n.as_str() == s)
            .ok_or_else(|| UnknownName {
                kind: "anchor",
                input: s.to_string(),
            })
    }
}

/// One decoded frame: straight (not premultiplied) RGBA8, row-major.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A decoded animation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Animation {
    pub frames: Vec<Frame>,
    /// One duration per frame, in milliseconds.
    pub frame_ms: Vec<u32>,
    pub looping: bool,
    /// Per anchor, one point per frame.
    pub anchors: BTreeMap<AnchorName, Vec<(u32, u32)>>,
}

/// The parsed `character.toml` (validated).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub format: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub license: String,
    pub frame_width: u32,
    pub frame_height: u32,
    pub ground: (u32, u32),
    pub personality: BTreeMap<String, String>,
}

/// Why a pack was rejected.
#[derive(Debug, Error)]
pub enum PackError {
    #[error("{path}: {source}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("invalid zip archive: {0}")]
    Zip(String),
    #[error("invalid path `{name}`: {reason}")]
    InvalidPath { name: String, reason: String },
    #[error("file `{name}` is not allowed in a pack (only .toml, .png, .txt, .md and LICENSE)")]
    ForbiddenFile { name: String },
    #[error("`{name}` is a symlink or junction; links are not allowed in packs")]
    Symlink { name: String },
    #[error("too many entries: {count} (at most {max})")]
    TooManyEntries { count: usize, max: usize },
    #[error("`{name}` is too large: {size} bytes (at most {max})")]
    EntryTooLarge { name: String, size: u64, max: u64 },
    #[error("pack is too large in total (at most {max} bytes uncompressed)")]
    TotalTooLarge { max: u64 },
    #[error("`{name}` has a compression ratio above {max}:1")]
    CompressionRatio { name: String, max: u64 },
    #[error("`{name}` is encrypted; encrypted entries are not allowed")]
    Encrypted { name: String },
    #[error(
        "nested directories are not allowed (files at the root or in one top-level folder only)"
    )]
    NestedDirectories,
    #[error("character.toml is missing")]
    ManifestMissing,
    #[error("character.toml is larger than {max} bytes")]
    ManifestTooLarge { max: usize },
    #[error("character.toml: {0}")]
    ManifestParse(String),
    #[error("character.toml: `{field}`: {reason}")]
    Manifest { field: String, reason: String },
    #[error("character.toml: unknown animation `{0}`")]
    UnknownAnimation(String),
    #[error("character.toml: unknown anchor `{anchor}` in animation `{animation}`")]
    UnknownAnchor { animation: String, anchor: String },
    #[error("character.toml: the required `idle` animation is missing")]
    MissingIdle,
    #[error("animation `{animation}` references `{sheet}` which is not in the pack")]
    MissingFile { animation: String, sheet: String },
    #[error("`{file}`: {reason}")]
    Png { file: String, reason: String },
    #[error("`{file}` is {actual:?} px but the manifest needs exactly {expected:?}")]
    SheetSize {
        file: String,
        expected: (u32, u32),
        actual: (u32, u32),
    },
    #[error("animation `{animation}` anchor `{anchor}` has {got} points but the animation has {expected} frames")]
    AnchorCount {
        animation: String,
        anchor: String,
        expected: usize,
        got: usize,
    },
    #[error(
        "animation `{animation}` anchor `{anchor}` point {index} ({x}, {y}) is outside the frame"
    )]
    AnchorOutside {
        animation: String,
        anchor: String,
        index: usize,
        x: u32,
        y: u32,
    },
}

pub(crate) fn io_err(path: &Path) -> impl FnOnce(io::Error) -> PackError + '_ {
    move |source| PackError::Io {
        path: path.display().to_string(),
        source,
    }
}

fn bad(field: impl Into<String>, reason: impl Into<String>) -> PackError {
    PackError::Manifest {
        field: field.into(),
        reason: reason.into(),
    }
}

// ---------------------------------------------------------------------------
// Raw manifest (serde)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    format: u32,
    id: String,
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    license: String,
    frame_width: u32,
    frame_height: u32,
    ground: RawGround,
    #[serde(default)]
    personality: BTreeMap<String, String>,
    animations: BTreeMap<String, RawAnimation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGround {
    x: u32,
    y: u32,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawFrameMs {
    One(u32),
    Many(Vec<u32>),
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAnimation {
    sheet: String,
    frames: u32,
    frame_ms: RawFrameMs,
    #[serde(rename = "loop", default = "default_true")]
    looping: bool,
    #[serde(default)]
    anchors: BTreeMap<String, Vec<[u32; 2]>>,
}

// ---------------------------------------------------------------------------
// Name / path validation
// ---------------------------------------------------------------------------

pub(crate) const RESERVED_STEMS: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Checks a flat file name (no directories). Returns the reason when invalid.
pub(crate) fn check_flat_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("empty name".into());
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(format!("longer than {MAX_NAME_BYTES} bytes"));
    }
    if name == "." || name == ".." {
        return Err("`.` and `..` are not allowed".into());
    }
    for c in name.chars() {
        match c {
            '\0' => return Err("contains a NUL byte".into()),
            '\\' => return Err("contains a backslash".into()),
            '/' => return Err("contains a path separator".into()),
            ':' => return Err("contains `:` (drive letters and streams are not allowed)".into()),
            '<' | '>' | '"' | '|' | '?' | '*' => {
                return Err(format!("contains the character `{c}`"))
            }
            c if c.is_control() => return Err("contains a control character".into()),
            _ => {}
        }
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("ends with a dot or space".into());
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    if RESERVED_STEMS.contains(&stem.as_str()) {
        return Err("reserved device name".into());
    }
    Ok(())
}

fn check_flat(name: &str) -> Result<(), PackError> {
    check_flat_name(name).map_err(|reason| PackError::InvalidPath {
        name: name.to_string(),
        reason,
    })
}

/// Checks the raw (possibly multi-component) path of a zip entry.
fn check_raw_zip_path(raw: &str) -> Result<(), PackError> {
    let err = |reason: &str| PackError::InvalidPath {
        name: raw.to_string(),
        reason: reason.to_string(),
    };
    if raw.contains('\0') {
        return Err(err("contains a NUL byte"));
    }
    if raw.contains('\\') {
        return Err(err("contains a backslash"));
    }
    if raw.starts_with('/') {
        return Err(err("absolute path"));
    }
    if raw.contains(':') {
        return Err(err("contains `:` (drive letter)"));
    }
    let trimmed = raw.strip_suffix('/').unwrap_or(raw);
    for comp in trimmed.split('/') {
        match comp {
            "" => return Err(err("empty path component")),
            "." | ".." => return Err(err("`.` or `..` component")),
            _ => {}
        }
    }
    Ok(())
}

/// Which file types a pack may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileTypes {
    /// The loader: `.toml`, `.png`, `.txt`, `.md` and a bare `LICENSE`.
    Loader,
    /// Import: `.toml`, `.png`, `.txt` and a bare `LICENSE` only.
    Import,
}

fn check_extension(name: &str, types: FileTypes) -> Result<(), PackError> {
    if name.eq_ignore_ascii_case("license") {
        return Ok(());
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match (ext.as_str(), types) {
        ("toml" | "png" | "txt", _) | ("md", FileTypes::Loader) => Ok(()),
        _ => Err(PackError::ForbiddenFile {
            name: name.to_string(),
        }),
    }
}

// ---------------------------------------------------------------------------
// File collection: folder and zip
// ---------------------------------------------------------------------------

pub(crate) type Files = BTreeMap<String, Vec<u8>>;

pub(crate) fn is_link(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT: symlinks, junctions, cloud placeholders.
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

/// Reads a `.zip` file from disk, refusing files over the archive size limit.
pub(crate) fn read_zip_file(path: &Path) -> Result<Vec<u8>, PackError> {
    let meta = fs::symlink_metadata(path).map_err(io_err(path))?;
    if is_link(&meta) {
        return Err(PackError::Symlink {
            name: path.display().to_string(),
        });
    }
    if meta.len() > MAX_ZIP_FILE_BYTES {
        return Err(PackError::EntryTooLarge {
            name: path.display().to_string(),
            size: meta.len(),
            max: MAX_ZIP_FILE_BYTES,
        });
    }
    let mut file = fs::File::open(path).map_err(io_err(path))?;
    let bytes = read_limited(&mut file, MAX_ZIP_FILE_BYTES).map_err(io_err(path))?;
    if bytes.len() as u64 > MAX_ZIP_FILE_BYTES {
        return Err(PackError::EntryTooLarge {
            name: path.display().to_string(),
            size: bytes.len() as u64,
            max: MAX_ZIP_FILE_BYTES,
        });
    }
    Ok(bytes)
}

pub(crate) fn read_limited(reader: &mut impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader.take(limit.saturating_add(1)).read_to_end(&mut buf)?;
    Ok(buf)
}

pub(crate) fn collect_dir(path: &Path, types: FileTypes) -> Result<Files, PackError> {
    let root_meta = fs::symlink_metadata(path).map_err(io_err(path))?;
    if is_link(&root_meta) {
        return Err(PackError::Symlink {
            name: path.display().to_string(),
        });
    }
    let root = fs::canonicalize(path).map_err(io_err(path))?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(&root).map_err(io_err(&root))? {
        entries.push(entry.map_err(io_err(&root))?);
        if entries.len() > MAX_ENTRIES {
            return Err(PackError::TooManyEntries {
                count: entries.len(),
                max: MAX_ENTRIES,
            });
        }
    }
    entries.sort_by_key(|e| e.file_name());

    let mut files = Files::new();
    let mut total = 0u64;
    for entry in entries {
        let file_path = entry.path();
        let name = entry
            .file_name()
            .into_string()
            .map_err(|n| PackError::InvalidPath {
                name: n.to_string_lossy().into_owned(),
                reason: "not valid UTF-8".into(),
            })?;
        let meta = fs::symlink_metadata(&file_path).map_err(io_err(&file_path))?;
        if is_link(&meta) {
            return Err(PackError::Symlink { name });
        }
        if meta.is_dir() {
            return Err(PackError::NestedDirectories);
        }
        check_flat(&name)?;
        check_extension(&name, types)?;
        let canonical = fs::canonicalize(&file_path).map_err(io_err(&file_path))?;
        if !canonical.starts_with(&root) {
            return Err(PackError::Symlink { name });
        }
        if meta.len() > MAX_FILE_BYTES {
            return Err(PackError::EntryTooLarge {
                name,
                size: meta.len(),
                max: MAX_FILE_BYTES,
            });
        }
        let mut file = fs::File::open(&canonical).map_err(io_err(&canonical))?;
        let data = read_limited(&mut file, MAX_FILE_BYTES).map_err(io_err(&canonical))?;
        if data.len() as u64 > MAX_FILE_BYTES {
            return Err(PackError::EntryTooLarge {
                name,
                size: data.len() as u64,
                max: MAX_FILE_BYTES,
            });
        }
        total += data.len() as u64;
        if total > MAX_TOTAL_BYTES {
            return Err(PackError::TotalTooLarge {
                max: MAX_TOTAL_BYTES,
            });
        }
        files.insert(name, data);
    }
    Ok(files)
}

struct ZipMeta {
    index: usize,
    raw: String,
    size: u64,
    compressed: u64,
}

fn zip_err(e: zip::result::ZipError) -> PackError {
    PackError::Zip(e.to_string())
}

pub(crate) fn collect_zip(bytes: &[u8], types: FileTypes) -> Result<Files, PackError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(zip_err)?;
    let count = archive.len();
    if count > MAX_ENTRIES {
        return Err(PackError::TooManyEntries {
            count,
            max: MAX_ENTRIES,
        });
    }

    // Phase 1: metadata only, nothing is decompressed.
    let mut file_metas: Vec<ZipMeta> = Vec::new();
    let mut dir_names: Vec<String> = Vec::new();
    for index in 0..count {
        let entry = archive.by_index_raw(index).map_err(zip_err)?;
        let raw = entry.name().to_string();
        if entry.encrypted() {
            return Err(PackError::Encrypted { name: raw });
        }
        if let Some(mode) = entry.unix_mode() {
            if mode & 0o170000 == 0o120000 {
                return Err(PackError::Symlink { name: raw });
            }
        }
        check_raw_zip_path(&raw)?;
        if entry.is_dir() {
            dir_names.push(raw);
        } else {
            file_metas.push(ZipMeta {
                index,
                raw,
                size: entry.size(),
                compressed: entry.compressed_size(),
            });
        }
    }

    // Layout: all files at the root, or all inside one top-level folder.
    let comps = |raw: &str| raw.split('/').count();
    let at_root = file_metas.iter().all(|m| comps(&m.raw) == 1);
    let prefix: Option<String> = if at_root {
        if !dir_names.is_empty() {
            return Err(PackError::NestedDirectories);
        }
        None
    } else {
        let first = file_metas
            .first()
            .and_then(|m| m.raw.split('/').next())
            .unwrap_or("")
            .to_string();
        let one_folder = file_metas
            .iter()
            .all(|m| comps(&m.raw) == 2 && m.raw.starts_with(&format!("{first}/")));
        let dirs_ok = dir_names.iter().all(|d| d.trim_end_matches('/') == first);
        if !one_folder || !dirs_ok {
            return Err(PackError::NestedDirectories);
        }
        Some(first)
    };

    // Names, extensions, duplicates.
    let mut names: Vec<String> = Vec::with_capacity(file_metas.len());
    let mut seen = BTreeSet::new();
    for m in &file_metas {
        let name = match &prefix {
            Some(p) => m.raw[p.len() + 1..].to_string(),
            None => m.raw.clone(),
        };
        check_flat(&name)?;
        check_extension(&name, types)?;
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(PackError::InvalidPath {
                name,
                reason: "duplicate entry".into(),
            });
        }
        names.push(name);
    }

    // Declared limits, all checked before any decompression.
    let mut declared_total = 0u64;
    for (m, name) in file_metas.iter().zip(&names) {
        if m.size > MAX_FILE_BYTES {
            return Err(PackError::EntryTooLarge {
                name: name.clone(),
                size: m.size,
                max: MAX_FILE_BYTES,
            });
        }
        if m.size > m.compressed.saturating_mul(MAX_RATIO) {
            return Err(PackError::CompressionRatio {
                name: name.clone(),
                max: MAX_RATIO,
            });
        }
        declared_total += m.size;
        if declared_total > MAX_TOTAL_BYTES {
            return Err(PackError::TotalTooLarge {
                max: MAX_TOTAL_BYTES,
            });
        }
    }

    // Phase 2: decompress with size-limited readers; do not trust the headers.
    let mut files = Files::new();
    let mut total = 0u64;
    for (m, name) in file_metas.iter().zip(names) {
        let mut entry = archive.by_index(m.index).map_err(zip_err)?;
        // Never inflate more than the smaller of the per-file and the
        // remaining total budget (plus one byte to notice the overrun).
        let budget = MAX_FILE_BYTES.min(MAX_TOTAL_BYTES - total);
        let data = read_limited(&mut entry, budget)
            .map_err(|e| PackError::Zip(format!("reading `{name}`: {e}")))?;
        let actual = data.len() as u64;
        if actual > budget && budget < MAX_FILE_BYTES {
            return Err(PackError::TotalTooLarge {
                max: MAX_TOTAL_BYTES,
            });
        }
        if actual > MAX_FILE_BYTES {
            return Err(PackError::EntryTooLarge {
                name,
                size: actual,
                max: MAX_FILE_BYTES,
            });
        }
        if actual > m.compressed.saturating_mul(MAX_RATIO) {
            return Err(PackError::CompressionRatio {
                name,
                max: MAX_RATIO,
            });
        }
        total += actual;
        if total > MAX_TOTAL_BYTES {
            return Err(PackError::TotalTooLarge {
                max: MAX_TOTAL_BYTES,
            });
        }
        files.insert(name, data);
    }
    Ok(files)
}

// ---------------------------------------------------------------------------
// Pack building
// ---------------------------------------------------------------------------

/// A loaded, validated character pack.
#[derive(Debug, Clone)]
pub struct CharacterPack {
    manifest: Manifest,
    animations: BTreeMap<AnimationName, Animation>,
}

impl CharacterPack {
    /// Loads a pack from a folder or a `.zip` file.
    pub fn load(path: &Path) -> Result<Self, PackError> {
        let meta = fs::symlink_metadata(path).map_err(io_err(path))?;
        if is_link(&meta) {
            return Err(PackError::Symlink {
                name: path.display().to_string(),
            });
        }
        if meta.is_dir() {
            return Self::from_files(collect_dir(path, FileTypes::Loader)?);
        }
        Self::from_zip_bytes(&read_zip_file(path)?)
    }

    /// Loads a pack from the bytes of a `.zip` archive.
    pub fn from_zip_bytes(bytes: &[u8]) -> Result<Self, PackError> {
        Self::from_files(collect_zip(bytes, FileTypes::Loader)?)
    }

    pub(crate) fn from_files(files: Files) -> Result<Self, PackError> {
        let manifest_bytes = files
            .get("character.toml")
            .ok_or(PackError::ManifestMissing)?;
        if manifest_bytes.len() > MAX_MANIFEST_BYTES {
            return Err(PackError::ManifestTooLarge {
                max: MAX_MANIFEST_BYTES,
            });
        }
        let text = std::str::from_utf8(manifest_bytes)
            .map_err(|_| PackError::ManifestParse("not valid UTF-8".into()))?;
        let raw: RawManifest =
            toml::from_str(text).map_err(|e| PackError::ManifestParse(e.to_string()))?;
        let manifest = validate_manifest(&raw)?;
        let (fw, fh) = (manifest.frame_width, manifest.frame_height);

        let mut animations = BTreeMap::new();
        for (key, ra) in &raw.animations {
            let name: AnimationName = key
                .parse()
                .map_err(|_| PackError::UnknownAnimation(key.clone()))?;
            let anim = build_animation(key, ra, &files, fw, fh)?;
            animations.insert(name, anim);
        }
        if !animations.contains_key(&AnimationName::Idle) {
            return Err(PackError::MissingIdle);
        }
        Ok(CharacterPack {
            manifest,
            animations,
        })
    }

    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    pub fn frame_size(&self) -> (u32, u32) {
        (self.manifest.frame_width, self.manifest.frame_height)
    }

    pub fn ground(&self) -> (u32, u32) {
        self.manifest.ground
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// True only if the pack itself defines this animation.
    pub fn has(&self, name: AnimationName) -> bool {
        self.animations.contains_key(&name)
    }

    /// The animation, or `idle` when the pack does not define it.
    pub fn animation(&self, name: AnimationName) -> &Animation {
        self.animations
            .get(&name)
            .unwrap_or(&self.animations[&AnimationName::Idle])
    }

    /// Names of the animations the pack defines itself.
    pub fn defined(&self) -> BTreeSet<AnimationName> {
        self.animations.keys().copied().collect()
    }
}

fn validate_manifest(raw: &RawManifest) -> Result<Manifest, PackError> {
    if raw.format != 1 {
        return Err(bad(
            "format",
            format!("only format 1 is supported, got {}", raw.format),
        ));
    }
    let id_ok = !raw.id.is_empty()
        && raw.id.len() <= 32
        && raw
            .id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !id_ok {
        return Err(bad("id", "must be 1..=32 characters of [a-z0-9_-]"));
    }
    let name_len = raw.name.chars().count();
    if name_len == 0 || name_len > 48 {
        return Err(bad("name", "must be 1..=48 characters"));
    }
    if raw.version.chars().count() > 16 {
        return Err(bad("version", "must be at most 16 characters"));
    }
    if raw.author.chars().count() > 128 {
        return Err(bad("author", "must be at most 128 characters"));
    }
    if raw.license.chars().count() > 64 {
        return Err(bad("license", "must be at most 64 characters"));
    }
    for (field, v) in [
        ("frame_width", raw.frame_width),
        ("frame_height", raw.frame_height),
    ] {
        if !(8..=256).contains(&v) {
            return Err(bad(field, "must be 8..=256"));
        }
    }
    if raw.ground.x >= raw.frame_width || raw.ground.y >= raw.frame_height {
        return Err(bad("ground", "must lie inside the frame"));
    }
    if raw.personality.len() > 8 {
        return Err(bad("personality", "at most 8 keys"));
    }
    for (k, v) in &raw.personality {
        if v.chars().count() > 200 {
            return Err(bad(format!("personality.{k}"), "at most 200 characters"));
        }
    }
    Ok(Manifest {
        format: raw.format,
        id: raw.id.clone(),
        name: raw.name.clone(),
        version: raw.version.clone(),
        author: raw.author.clone(),
        license: raw.license.clone(),
        frame_width: raw.frame_width,
        frame_height: raw.frame_height,
        ground: (raw.ground.x, raw.ground.y),
        personality: raw.personality.clone(),
    })
}

fn build_animation(
    key: &str,
    ra: &RawAnimation,
    files: &Files,
    fw: u32,
    fh: u32,
) -> Result<Animation, PackError> {
    let field = |f: &str| format!("animations.{key}.{f}");
    if !(1..=64).contains(&ra.frames) {
        return Err(bad(field("frames"), "must be 1..=64"));
    }
    let n = ra.frames as usize;
    let frame_ms = match &ra.frame_ms {
        RawFrameMs::One(v) => vec![*v; n],
        RawFrameMs::Many(v) => {
            if v.len() != n {
                return Err(bad(
                    field("frame_ms"),
                    format!("has {} entries but frames = {}", v.len(), n),
                ));
            }
            v.clone()
        }
    };
    if frame_ms.iter().any(|ms| !(16..=10_000).contains(ms)) {
        return Err(bad(field("frame_ms"), "each value must be 16..=10000"));
    }
    check_flat_name(&ra.sheet).map_err(|reason| bad(field("sheet"), reason))?;
    if !ra.sheet.to_ascii_lowercase().ends_with(".png") {
        return Err(bad(field("sheet"), "must be a .png file"));
    }
    let bytes = files.get(&ra.sheet).ok_or_else(|| PackError::MissingFile {
        animation: key.to_string(),
        sheet: ra.sheet.clone(),
    })?;
    let frames = decode_sheet(&ra.sheet, bytes, fw, fh, ra.frames)?;

    let mut anchors = BTreeMap::new();
    for (aname, points) in &ra.anchors {
        let anchor: AnchorName = aname.parse().map_err(|_| PackError::UnknownAnchor {
            animation: key.to_string(),
            anchor: aname.clone(),
        })?;
        if points.len() != n {
            return Err(PackError::AnchorCount {
                animation: key.to_string(),
                anchor: aname.clone(),
                expected: n,
                got: points.len(),
            });
        }
        let mut out = Vec::with_capacity(n);
        for (index, [x, y]) in points.iter().enumerate() {
            if *x >= fw || *y >= fh {
                return Err(PackError::AnchorOutside {
                    animation: key.to_string(),
                    anchor: aname.clone(),
                    index,
                    x: *x,
                    y: *y,
                });
            }
            out.push((*x, *y));
        }
        anchors.insert(anchor, out);
    }
    Ok(Animation {
        frames,
        frame_ms,
        looping: ra.looping,
        anchors,
    })
}

fn decode_sheet(
    file: &str,
    bytes: &[u8],
    fw: u32,
    fh: u32,
    frames: u32,
) -> Result<Vec<Frame>, PackError> {
    let png_err = |reason: String| PackError::Png {
        file: file.to_string(),
        reason,
    };
    let (w, h) = image::ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png)
        .into_dimensions()
        .map_err(|e| png_err(e.to_string()))?;
    if w > MAX_PNG_DIM || h > MAX_PNG_DIM {
        return Err(png_err(format!(
            "{w}x{h} exceeds {MAX_PNG_DIM}x{MAX_PNG_DIM}"
        )));
    }
    let expected = (frames * fw, fh);
    if (w, h) != expected {
        return Err(PackError::SheetSize {
            file: file.to_string(),
            expected,
            actual: (w, h),
        });
    }
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|e| png_err(e.to_string()))?
        .into_rgba8();
    let raw = img.as_raw();
    let stride = (w as usize) * 4;
    let row_len = (fw as usize) * 4;
    let mut out = Vec::with_capacity(frames as usize);
    for i in 0..frames as usize {
        let mut rgba = Vec::with_capacity(row_len * fh as usize);
        for y in 0..fh as usize {
            let start = y * stride + i * row_len;
            rgba.extend_from_slice(&raw[start..start + row_len]);
        }
        out.push(Frame {
            width: fw,
            height: fh,
            rgba,
        });
    }
    Ok(out)
}

/// Finds packs in `dir`: every subfolder holding a `character.toml`, and every
/// `.zip` file. Sorted by path. Each result carries its own load error.
pub fn discover(dir: &Path) -> Vec<(PathBuf, Result<CharacterPack, PackError>)> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = read.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_zip = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        let candidate = if meta.is_dir() {
            path.join("character.toml").exists()
        } else {
            is_zip
        };
        if candidate {
            let result = CharacterPack::load(&path);
            out.push((path, result));
        }
    }
    out
}
