//! Wardrobe items: `ART_DIR/items/` -> `PACKS_DIR/items/`.
//!
//! # Source format
//!
//! `items/palette.txt` - one palette shared by every item (same syntax as a
//! character palette).
//!
//! `items/<id>/item.toml`:
//! ```toml
//! id = "party_hat"          # must equal the folder name
//! name = "Party hat"
//! slot = "head"             # head | face | waist | body | feet | back
//! anchor = "face"           # optional; default: the slot's own anchor
//! pivot = [4, 7]            # pixel of item.txt placed on the anchor
//!
//! [packs.kerrigan]          # optional per-pack fit
//! offset = [0, 1]           # nudge, in pack pixels
//! art = "kerrigan.txt"      # optional own drawing for this pack ...
//! pivot = [5, 7]            # ... with its own pivot (required with art)
//! in_front = ["#1c1f25"]    # optional: the pack's colours (#rrggbb) drawn
//!                           # in front of the item (outline, laptop, tusks)
//! ```
//!
//! `items/<id>/item.txt` (and any per-pack drawing) - the pixel rows, every
//! row the same width (1..=64), at most 64 rows. `.` (or any palette
//! transparent char) is transparent. Lines starting with `#` are comments,
//! blank lines are ignored.
//!
//! Output: `items/<id>/item.toml` (format 1, read by
//! `littleguy_character::Item::load`), `item.png`, one `<pack>.png` per
//! per-pack drawing, and `items/LICENSE.txt`. The output folder is rebuilt
//! from scratch on every run.

use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::{parse_palette, quote, read, write, Result};

const SLOTS: [(&str, &str); 6] = [
    ("head", "head"),
    ("face", "face"),
    ("waist", "waist"),
    ("body", "waist"),
    ("feet", "feet"),
    ("back", "waist"),
];
const ANCHORS: [&str; 6] = ["head", "face", "neck", "waist", "body", "feet"];
const MAX_SIDE: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Meta {
    id: String,
    name: String,
    slot: String,
    #[serde(default)]
    anchor: Option<String>,
    pivot: [i32; 2],
    #[serde(default)]
    packs: BTreeMap<String, PackFit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PackFit {
    #[serde(default)]
    offset: Option<[i32; 2]>,
    #[serde(default)]
    art: Option<String>,
    #[serde(default)]
    pivot: Option<[i32; 2]>,
    #[serde(default)]
    in_front: Vec<String>,
}

type Palette = HashMap<char, Option<[u8; 4]>>;

/// Builds every item under `art_items` into `out_items`. Returns the count.
pub fn build_items(art_items: &Path, out_items: &Path) -> Result<usize> {
    let palette = parse_palette(&art_items.join("palette.txt"))?;
    let mut dirs: Vec<_> = fs::read_dir(art_items)
        .map_err(|e| format!("{}: {e}", art_items.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("item.toml").is_file())
        .collect();
    dirs.sort();
    if out_items.exists() {
        fs::remove_dir_all(out_items).map_err(|e| format!("{}: {e}", out_items.display()))?;
    }
    fs::create_dir_all(out_items).map_err(|e| format!("{}: {e}", out_items.display()))?;
    for dir in &dirs {
        build_item(dir, out_items, &palette)?;
    }
    write(
        &out_items.join("LICENSE.txt"),
        b"Little Guy wardrobe items - art by the Little Guy project\n\
          \n\
          The pixel art in this folder is original to the Little Guy project. It is\n\
          not based on any existing game, mascot or franchise.\n\
          \n\
          License: CC0-1.0 (Creative Commons Zero v1.0 Universal).\n\
          Full text: https://creativecommons.org/publicdomain/zero/1.0/legalcode\n",
    )?;
    Ok(dirs.len())
}

fn build_item(dir: &Path, out_root: &Path, palette: &Palette) -> Result<()> {
    let meta_path = dir.join("item.toml");
    let meta: Meta =
        toml::from_str(&read(&meta_path)?).map_err(|e| format!("{}: {e}", meta_path.display()))?;
    let at = |m: &str| format!("{}: {m}", meta_path.display());
    let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let valid_id = |id: &str| {
        !id.is_empty()
            && id.len() <= 32
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    };
    if !valid_id(&meta.id) || meta.id != folder {
        return Err(at("id must be [a-z0-9_-] and equal the folder name"));
    }
    let Some((_, default_anchor)) = SLOTS.iter().find(|(s, _)| *s == meta.slot) else {
        return Err(at("slot must be head, face, waist, body, feet or back"));
    };
    let anchor = meta.anchor.as_deref().unwrap_or(default_anchor);
    if !ANCHORS.contains(&anchor) {
        return Err(at(&format!("unknown anchor `{anchor}`")));
    }

    let out = out_root.join(&meta.id);
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let (w, h) = draw(&dir.join("item.txt"), &out.join("item.png"), palette)?;
    check_pivot(meta.pivot, w, h).map_err(|m| at(&m))?;

    let mut toml = String::new();
    let _ = writeln!(
        toml,
        "# Generated by tools/packgen from art/items/{} - edit the art, not this file.",
        meta.id
    );
    let _ = writeln!(toml, "format = 1");
    let _ = writeln!(toml, "id = {}", quote(&meta.id));
    let _ = writeln!(toml, "name = {}", quote(&meta.name));
    let _ = writeln!(toml, "slot = {}", quote(&meta.slot));
    let _ = writeln!(toml, "anchor = {}", quote(anchor));
    let _ = writeln!(toml, "image = \"item.png\"");
    let _ = writeln!(toml, "pivot = [{}, {}]", meta.pivot[0], meta.pivot[1]);
    for (pack, fit) in &meta.packs {
        if !valid_id(pack) {
            return Err(at(&format!("`packs.{pack}` is not a valid pack id")));
        }
        let _ = writeln!(toml, "\n[packs.{pack}]");
        if let Some([x, y]) = fit.offset {
            let _ = writeln!(toml, "offset = [{x}, {y}]");
        }
        match (&fit.art, fit.pivot) {
            (Some(art), Some(pivot)) => {
                let png = format!("{pack}.png");
                let (w, h) = draw(&dir.join(art), &out.join(&png), palette)?;
                check_pivot(pivot, w, h).map_err(|m| at(&format!("packs.{pack}: {m}")))?;
                let _ = writeln!(toml, "image = {}", quote(&png));
                let _ = writeln!(toml, "pivot = [{}, {}]", pivot[0], pivot[1]);
            }
            (None, None) => {}
            _ => return Err(at(&format!("packs.{pack}: `art` and `pivot` go together"))),
        }
        if !fit.in_front.is_empty() {
            for c in &fit.in_front {
                let ok = c.len() == 7
                    && c.starts_with('#')
                    && c[1..].bytes().all(|b| b.is_ascii_hexdigit());
                if !ok {
                    return Err(at(&format!("packs.{pack}.in_front: `{c}` is not #rrggbb")));
                }
            }
            let list: Vec<String> = fit.in_front.iter().map(|c| format!("\"{c}\"")).collect();
            let _ = writeln!(toml, "in_front = [{}]", list.join(", "));
        }
    }
    write(&out.join("item.toml"), toml.as_bytes())?;
    println!("packgen: {} -> {}", dir.display(), out.display());
    Ok(())
}

/// Same bound as the loader: each pivot coordinate in -64..=128, so the
/// drawing may sit away from its anchor (neckwear below the face).
fn check_pivot(p: [i32; 2], w: usize, h: usize) -> std::result::Result<(), String> {
    let side = MAX_SIDE as i32;
    if p.iter().any(|v| !(-side..=2 * side).contains(v)) {
        return Err(format!("pivot {p:?} is too far from the {w}x{h} drawing"));
    }
    Ok(())
}

/// Parses a drawing and writes its PNG. Returns its size.
fn draw(src: &Path, png: &Path, palette: &Palette) -> Result<(usize, usize)> {
    let text = read(src)?;
    let mut rows: Vec<Vec<char>> = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let row: Vec<char> = line.chars().collect();
        for (x, c) in row.iter().enumerate() {
            if !palette.contains_key(c) {
                return Err(format!(
                    "{}:{}:{}: `{c}` is not in items/palette.txt",
                    src.display(),
                    i + 1,
                    x + 1
                ));
            }
        }
        if let Some(first) = rows.first() {
            if first.len() != row.len() {
                return Err(format!(
                    "{}:{}: row is {} pixels wide, the first row is {}",
                    src.display(),
                    i + 1,
                    row.len(),
                    first.len()
                ));
            }
        }
        rows.push(row);
    }
    let (w, h) = (rows.first().map_or(0, Vec::len), rows.len());
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!(
            "{}: drawing is {w}x{h}, must be 1..={MAX_SIDE} per side",
            src.display()
        ));
    }
    let mut img = image::RgbaImage::new(w as u32, h as u32);
    for (y, row) in rows.iter().enumerate() {
        for (x, c) in row.iter().enumerate() {
            let rgba = palette[c].unwrap_or([0, 0, 0, 0]);
            img.put_pixel(x as u32, y as u32, image::Rgba(rgba));
        }
    }
    img.save(png)
        .map_err(|e| format!("{}: {e}", png.display()))?;
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tmp(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("lg-packgen-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("art/hat")).unwrap();
        fs::write(
            p.join("art/palette.txt"),
            ". transparent\nK #000000\nR #ff0000\n",
        )
        .unwrap();
        Tmp(p)
    }

    const META: &str = "id = \"hat\"\nname = \"Hat\"\nslot = \"head\"\npivot = [1, 1]\n\n[packs.dog]\noffset = [0, 2]\nart = \"dog.txt\"\npivot = [0, 0]\n";

    #[test]
    fn builds_items_with_per_pack_drawings() {
        let t = tmp("ok");
        let art = t.0.join("art");
        fs::write(art.join("hat/item.toml"), META).unwrap();
        fs::write(art.join("hat/item.txt"), "# a hat\n.K.\nKRK\n").unwrap();
        fs::write(art.join("hat/dog.txt"), "R\n").unwrap();
        let out = t.0.join("out");
        // A stale item from an earlier run is removed.
        fs::create_dir_all(out.join("old")).unwrap();
        assert_eq!(build_items(&art, &out).unwrap(), 1);
        assert!(!out.join("old").exists());
        let toml = fs::read_to_string(out.join("hat/item.toml")).unwrap();
        assert!(toml.contains("anchor = \"head\""), "{toml}");
        assert!(
            toml.contains("[packs.dog]\noffset = [0, 2]\nimage = \"dog.png\"\npivot = [0, 0]"),
            "{toml}"
        );
        let img = image::open(out.join("hat/item.png")).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (3, 2));
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(img.get_pixel(1, 1).0, [255, 0, 0, 255]);
        assert!(out.join("hat/dog.png").is_file());
        assert!(out.join("LICENSE.txt").is_file());
    }

    #[test]
    fn rejects_bad_items() {
        for (meta, txt, what) in [
            (
                META.replace("slot = \"head\"", "slot = \"tail\""),
                ".K.\n",
                "slot",
            ),
            (
                META.replace("id = \"hat\"", "id = \"cap\""),
                ".K.\n",
                "id vs folder",
            ),
            (META.to_string(), ".K.\nKR\n", "ragged rows"),
            (META.to_string(), ".Z.\n", "unknown colour"),
            (
                META.replace("pivot = [1, 1]", "pivot = [1, 999]"),
                ".K.\n",
                "pivot",
            ),
            (
                META.replace("pivot = [0, 0]\n", ""),
                ".K.\n",
                "art without pivot",
            ),
        ] {
            let t = tmp("bad");
            let art = t.0.join("art");
            fs::write(art.join("hat/item.toml"), &meta).unwrap();
            fs::write(art.join("hat/item.txt"), txt).unwrap();
            fs::write(art.join("hat/dog.txt"), "R\n").unwrap();
            assert!(build_items(&art, &t.0.join("out")).is_err(), "{what}");
        }
    }
}
