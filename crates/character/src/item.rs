//! Wardrobe items (phase 7): small pixel-art accessories drawn over a frame at
//! one of the pack's anchors. Built by `tools/packgen` from `art/items/` into
//! `packs/items/<id>/` (see `docs/art-notes.md`, section "Wardrobe").
//!
//! ```text
//! packs/items/party_hat/
//!   item.toml      manifest (below)
//!   item.png       the drawing
//!   kerrigan.png   optional per-pack drawing (named in [packs.<id>])
//! ```
//!
//! ```toml
//! format = 1
//! id = "party_hat"
//! name = "Party hat"
//! slot = "head"            # head | face | waist | body | feet | back
//! anchor = "head"          # optional, defaults to the slot's anchor
//! image = "item.png"
//! pivot = [4, 7]           # the item pixel placed on the anchor
//!
//! [packs.kerrigan]         # optional per-pack fit
//! offset = [0, 1]          # nudge in pack pixels
//! image = "kerrigan.png"   # optional own drawing (then `pivot` is required)
//! pivot = [5, 7]
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::Deserialize;
use thiserror::Error;

use crate::pack::{check_flat_name, io_err, is_link, read_limited, AnchorName, PackError};
use crate::UnknownName;

const MAX_ITEM_TOML: u64 = 16 * 1024;
const MAX_ITEM_PNG: u64 = 256 * 1024;
/// Largest item drawing, in pixels per side.
pub const MAX_ITEM_SIDE: u32 = 64;
const MAX_FITS: usize = 64;
const MAX_NUDGE: i32 = 32;

/// Where an item is worn. One item per slot per character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Slot {
    /// Hats, crowns.
    Head,
    /// Glasses.
    Face,
    /// Scarves, bow ties.
    Waist,
    /// Shoes or a small prop held at the feet.
    Feet,
    /// Sweaters: drawn on the body, under neckwear.
    Body,
    /// Capes, wings: drawn behind the character.
    Back,
}

impl Slot {
    pub const ALL: [Slot; 6] = [
        Slot::Head,
        Slot::Face,
        Slot::Waist,
        Slot::Body,
        Slot::Feet,
        Slot::Back,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Slot::Head => "head",
            Slot::Face => "face",
            Slot::Waist => "waist",
            Slot::Feet => "feet",
            Slot::Body => "body",
            Slot::Back => "back",
        }
    }

    /// The anchor an item in this slot attaches to unless it names another.
    pub fn default_anchor(&self) -> AnchorName {
        match self {
            Slot::Head => AnchorName::Head,
            Slot::Face => AnchorName::Face,
            Slot::Waist => AnchorName::Waist,
            Slot::Feet => AnchorName::Feet,
            // Packs rarely have a `body` anchor; the waist sits on the body.
            Slot::Body | Slot::Back => AnchorName::Waist,
        }
    }

    /// Draw order, lowest first: a cape (behind the character), a sweater, neckwear over it, then glasses,
    /// then hats (a brim may cover a frame's top), then a prop at the feet
    /// in front of all.
    pub fn z(&self) -> u8 {
        match self {
            Slot::Back => 0,
            Slot::Body => 1,
            Slot::Waist => 2,
            Slot::Face => 3,
            Slot::Head => 4,
            Slot::Feet => 5,
        }
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Slot {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Slot::ALL
            .iter()
            .copied()
            .find(|n| n.as_str() == s)
            .ok_or_else(|| UnknownName {
                kind: "slot",
                input: s.to_string(),
            })
    }
}

/// One drawing of an item: straight RGBA8, row-major, plus its pivot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemArt {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The pixel of the drawing that lands on the anchor.
    pub pivot: (i32, i32),
}

/// How an item fits one pack.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fit {
    /// Nudge in pack pixels, added to the anchor.
    pub offset: (i32, i32),
    /// A drawing for this pack only (wider or narrower), if any.
    pub art: Option<ItemArt>,
    /// Colours of the pack's frames that stay in front of the item (an
    /// outline, a laptop, tusks), as RGB.
    pub in_front: Vec<[u8; 3]>,
}

/// A loaded, validated wardrobe item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub slot: Slot,
    pub anchor: AnchorName,
    pub art: ItemArt,
    /// Per pack id.
    pub fits: BTreeMap<String, Fit>,
}

/// Why an item was rejected.
#[derive(Debug, Error)]
pub enum ItemError {
    #[error(transparent)]
    Pack(#[from] PackError),
    #[error("item.toml: {0}")]
    Parse(String),
    #[error("item.toml: `{field}`: {reason}")]
    Field { field: String, reason: String },
}

fn field(f: impl Into<String>, reason: impl Into<String>) -> ItemError {
    ItemError::Field {
        field: f.into(),
        reason: reason.into(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawItem {
    format: u32,
    id: String,
    name: String,
    slot: String,
    #[serde(default)]
    anchor: Option<String>,
    image: String,
    pivot: [i32; 2],
    #[serde(default)]
    packs: BTreeMap<String, RawFit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFit {
    #[serde(default)]
    offset: Option<[i32; 2]>,
    #[serde(default)]
    image: Option<String>,
    #[serde(default)]
    pivot: Option<[i32; 2]>,
    #[serde(default)]
    in_front: Vec<String>,
}

const MAX_IN_FRONT: usize = 16;

/// `#rrggbb` to RGB.
fn hex_rgb(s: &str) -> Option<[u8; 3]> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([v(0)?, v(2)?, v(4)?])
}

/// `[a-z0-9_-]`, 1..=32 characters: the rule for pack and item ids.
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn read_small(path: &Path, max: u64) -> Result<Vec<u8>, ItemError> {
    let meta = fs::symlink_metadata(path).map_err(io_err(path))?;
    if is_link(&meta) || !meta.is_file() {
        return Err(PackError::Symlink {
            name: path.display().to_string(),
        }
        .into());
    }
    let mut f = fs::File::open(path).map_err(io_err(path))?;
    let data = read_limited(&mut f, max).map_err(io_err(path))?;
    if data.len() as u64 > max {
        return Err(PackError::EntryTooLarge {
            name: path.display().to_string(),
            size: data.len() as u64,
            max,
        }
        .into());
    }
    Ok(data)
}

fn load_art(dir: &Path, key: &str, image: &str, pivot: [i32; 2]) -> Result<ItemArt, ItemError> {
    check_flat_name(image).map_err(|r| field(key, r))?;
    if !image.to_ascii_lowercase().ends_with(".png") {
        return Err(field(key, "must be a .png file"));
    }
    let bytes = read_small(&dir.join(image), MAX_ITEM_PNG)?;
    let png_err = |reason: String| {
        ItemError::Pack(PackError::Png {
            file: image.to_string(),
            reason,
        })
    };
    let (w, h) = image::ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Png)
        .into_dimensions()
        .map_err(|e| png_err(e.to_string()))?;
    if w == 0 || h == 0 || w > MAX_ITEM_SIDE || h > MAX_ITEM_SIDE {
        return Err(png_err(format!(
            "{w}x{h}: items are 1..={MAX_ITEM_SIDE} px per side"
        )));
    }
    let rgba = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .map_err(|e| png_err(e.to_string()))?
        .into_rgba8()
        .into_raw();
    let side = MAX_ITEM_SIDE as i32;
    if pivot.iter().any(|v| !(-side..=2 * side).contains(v)) {
        return Err(field(key, "pivot is too far from the drawing"));
    }
    Ok(ItemArt {
        width: w,
        height: h,
        rgba,
        pivot: (pivot[0], pivot[1]),
    })
}

impl Item {
    /// Loads `dir/item.toml` and the drawings it names.
    pub fn load(dir: &Path) -> Result<Item, ItemError> {
        let meta = fs::symlink_metadata(dir).map_err(io_err(dir))?;
        if is_link(&meta) {
            return Err(PackError::Symlink {
                name: dir.display().to_string(),
            }
            .into());
        }
        let bytes = read_small(&dir.join("item.toml"), MAX_ITEM_TOML)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| ItemError::Parse("not UTF-8".into()))?;
        let raw: RawItem = toml::from_str(text).map_err(|e| ItemError::Parse(e.to_string()))?;
        if raw.format != 1 {
            return Err(field("format", "only format 1 is supported"));
        }
        if !valid_id(&raw.id) {
            return Err(field("id", "must be 1..=32 characters of [a-z0-9_-]"));
        }
        let n = raw.name.chars().count();
        if n == 0 || n > 48 {
            return Err(field("name", "must be 1..=48 characters"));
        }
        let slot: Slot = raw
            .slot
            .parse()
            .map_err(|_| field("slot", "must be head, face, waist, body, feet or back"))?;
        let anchor = match &raw.anchor {
            None => slot.default_anchor(),
            Some(a) => a
                .parse()
                .map_err(|e: UnknownName| field("anchor", e.to_string()))?,
        };
        let art = load_art(dir, "image", &raw.image, raw.pivot)?;
        if raw.packs.len() > MAX_FITS {
            return Err(field("packs", format!("at most {MAX_FITS} entries")));
        }
        let mut fits = BTreeMap::new();
        for (pack, rf) in &raw.packs {
            let key = format!("packs.{pack}");
            if !valid_id(pack) {
                return Err(field(key, "is not a valid pack id"));
            }
            let offset = rf.offset.unwrap_or([0, 0]);
            if offset.iter().any(|v| v.abs() > MAX_NUDGE) {
                return Err(field(
                    format!("{key}.offset"),
                    format!("at most {MAX_NUDGE} px"),
                ));
            }
            let art = match (&rf.image, rf.pivot) {
                (Some(image), Some(pivot)) => {
                    Some(load_art(dir, &format!("{key}.image"), image, pivot)?)
                }
                (Some(_), None) => return Err(field(key, "`image` needs a `pivot`")),
                (None, Some(_)) => return Err(field(key, "`pivot` needs an `image`")),
                (None, None) => None,
            };
            if rf.in_front.len() > MAX_IN_FRONT {
                return Err(field(
                    format!("{key}.in_front"),
                    format!("at most {MAX_IN_FRONT} colours"),
                ));
            }
            let in_front = rf
                .in_front
                .iter()
                .map(|c| hex_rgb(c))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| field(format!("{key}.in_front"), "colours are #rrggbb"))?;
            fits.insert(
                pack.clone(),
                Fit {
                    offset: (offset[0], offset[1]),
                    art,
                    in_front,
                },
            );
        }
        Ok(Item {
            id: raw.id,
            name: raw.name,
            slot,
            anchor,
            art,
            fits,
        })
    }

    /// The drawing and nudge to use on `pack_id`.
    pub fn fit_for(&self, pack_id: &str) -> (&ItemArt, (i32, i32)) {
        match self.fits.get(pack_id) {
            Some(fit) => (fit.art.as_ref().unwrap_or(&self.art), fit.offset),
            None => (&self.art, (0, 0)),
        }
    }

    /// The pack's colours that stay in front of this item on `pack_id`.
    pub fn in_front_for(&self, pack_id: &str) -> &[[u8; 3]] {
        self.fits.get(pack_id).map_or(&[], |f| &f.in_front)
    }
}

/// Loads every item folder (one holding `item.toml`) in `dir`, sorted by
/// path. Each result carries its own error; a missing `dir` gives nothing.
pub fn load_items(dir: &Path) -> Vec<(PathBuf, Result<Item, ItemError>)> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = read.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    paths.sort();
    paths
        .into_iter()
        .filter(|p| p.join("item.toml").is_file())
        .map(|p| {
            let r = Item::load(&p);
            (p, r)
        })
        .collect()
}
