//! packgen - turns text pixel art into Little Guy character packs.
//!
//! Usage: `cargo run -p packgen -- [ART_DIR] [PACKS_DIR]` (defaults: `art packs`).
//! Every folder `ART_DIR/<name>/` holding a `meta.toml` becomes the pack
//! `PACKS_DIR/<id>/` (format: docs/character-packs.md): `character.toml`, one
//! horizontal-strip PNG per animation and `LICENSE.txt`.
//! `ART_DIR/items/` (wardrobe items, format in `src/items.rs`) becomes
//! `PACKS_DIR/items/`.
//!
//! # Source art format
//!
//! `meta.toml` - pack metadata, copied into the manifest:
//! ```toml
//! id = "walrus"            # also the output folder name
//! name = "Walrus"
//! version = "0.1.0"
//! author = "Little Guy project"
//! license = "CC0-1.0"
//! frame_width = 32         # optional, default 32
//! frame_height = 32        # optional, default 32
//! ground = { x = 16, y = 31 }
//! [personality]            # optional flavour text
//! greeting = "Ahoy."
//! ```
//!
//! `palette.txt` - one colour per line: `<char> #RRGGBB [comment]` or
//! `<char> transparent`. A char is one printable ASCII character other than
//! `#`, `@` and `_`. Lines starting with `#` are comments.
//!
//! `<animation>.txt` - one file per animation, named after it (`idle.txt`,
//! `blink.txt`, ...; `idle` is required). Lines starting with `#` are comments,
//! blank lines are ignored outside patches. Directives start with `@`:
//!
//! | directive | meaning |
//! |---|---|
//! | `@frame_ms N` | default duration of every frame (16..=10000), required |
//! | `@loop true\|false` | default `true` |
//! | `@frame` | starts a hand-drawn frame: the next `frame_height` lines are its rows, each exactly `frame_width` palette chars |
//! | `@frame REF` | starts a frame copied from REF (pixels and anchors, not `@ms`) |
//! | `@pose NAME` / `@pose NAME REF` | like `@frame`, but the frame is not part of the animation; other frames copy it by NAME |
//! | `@ms N` | duration of the current frame (overrides `@frame_ms`) |
//! | `@anchor NAME X Y` | sets an anchor of the current frame (`head face neck waist body feet`) |
//! | `@patch X Y` | paints the following rows (until a blank line, comment or directive) with their top-left at X,Y; `_` keeps the pixel underneath |
//! | `@shift DX DY` | moves the whole frame; pixels pushed out are lost, anchors follow |
//! | `@rows Y0 Y1 DY` | moves rows Y0..=Y1 by DY; the uncovered edge row is repeated (a 1 px stretch or squash), anchors inside Y0..=Y1 follow |
//! | `@flip` | mirrors the frame left-right (x becomes width-1-x), anchors follow |
//!
//! REF is `N` (frame N of this file, from 0), `NAME` (a pose of this file),
//! `anim:N` or `anim:NAME` (a frame or pose of another animation of the same
//! character). Operations apply in file order to the current frame. If any
//! frame of an animation has an anchor, every frame must have it. Errors name
//! the file and line.

mod items;

use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Animation names known to the behaviour engine, in manifest order.
const KNOWN_ANIMATIONS: [&str; 12] = [
    "idle",
    "blink",
    "shuffle",
    "sleep",
    "wake",
    "think",
    "work",
    "celebrate",
    "dance",
    "notify",
    "error",
    "drag",
];
const ANCHORS: [&str; 6] = ["head", "face", "neck", "waist", "body", "feet"];
const KEEP: char = '_';

type Result<T> = std::result::Result<T, String>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Meta {
    id: String,
    name: String,
    version: String,
    author: String,
    license: String,
    #[serde(default = "default_size")]
    frame_width: u32,
    #[serde(default = "default_size")]
    frame_height: u32,
    ground: Point,
    #[serde(default)]
    personality: BTreeMap<String, String>,
}

fn default_size() -> u32 {
    32
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    x: i32,
    y: i32,
}

#[derive(Clone)]
struct Frame {
    /// Row-major palette chars, `w * h`.
    px: Vec<char>,
    anchors: BTreeMap<&'static str, (i32, i32)>,
    ms: Option<u32>,
}

struct Anim {
    frames: Vec<Frame>,
    poses: HashMap<String, Frame>,
    frame_ms: u32,
    looping: bool,
}

struct Character {
    dir: PathBuf,
    w: usize,
    h: usize,
    palette: HashMap<char, Option<[u8; 4]>>,
    built: HashMap<String, Anim>,
    building: Vec<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let art = PathBuf::from(args.first().map(String::as_str).unwrap_or("art"));
    let out = PathBuf::from(args.get(1).map(String::as_str).unwrap_or("packs"));
    match run(&art, &out) {
        Ok(n) => {
            println!("packgen: wrote {n} pack(s) to {}", out.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("packgen: error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(art: &Path, out: &Path) -> Result<usize> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(art)
        .map_err(|e| format!("{}: {e}", art.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("meta.toml").is_file())
        .collect();
    dirs.sort();
    if dirs.is_empty() {
        return Err(format!(
            "no <character>/meta.toml found under {}",
            art.display()
        ));
    }
    for dir in &dirs {
        build_pack(dir, out)?;
    }
    let art_items = art.join("items");
    if art_items.join("palette.txt").is_file() {
        let n = items::build_items(&art_items, &out.join("items"))?;
        println!(
            "packgen: wrote {n} item(s) to {}",
            out.join("items").display()
        );
    }
    Ok(dirs.len())
}

fn build_pack(dir: &Path, out_root: &Path) -> Result<()> {
    let meta_path = dir.join("meta.toml");
    let meta_text = read(&meta_path)?;
    let meta: Meta =
        toml::from_str(&meta_text).map_err(|e| format!("{}: {e}", meta_path.display()))?;
    let valid_id = !meta.id.is_empty()
        && meta.id.len() <= 32
        && meta
            .id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if !valid_id {
        return Err(format!(
            "{}: id must be [a-z0-9_-], 1..=32 chars",
            meta_path.display()
        ));
    }
    if !(8..=256).contains(&meta.frame_width) || !(8..=256).contains(&meta.frame_height) {
        return Err(format!(
            "{}: frame size must be 8..=256",
            meta_path.display()
        ));
    }
    let (w, h) = (meta.frame_width as usize, meta.frame_height as usize);
    if !inside(meta.ground.x, meta.ground.y, w, h) {
        return Err(format!(
            "{}: ground lies outside the frame",
            meta_path.display()
        ));
    }

    let mut ch = Character {
        dir: dir.to_path_buf(),
        w,
        h,
        palette: parse_palette(&dir.join("palette.txt"))?,
        built: HashMap::new(),
        building: Vec::new(),
    };

    // Every .txt except the palette must be a known animation.
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("txt") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        if stem == "palette" {
            continue;
        }
        if !KNOWN_ANIMATIONS.contains(&stem.as_str()) {
            return Err(format!(
                "{}: `{stem}` is not a known animation name ({})",
                path.display(),
                KNOWN_ANIMATIONS.join(", ")
            ));
        }
        names.push(stem);
    }
    if !names.iter().any(|n| n == "idle") {
        return Err(format!("{}: idle.txt is required", dir.display()));
    }
    for name in &names {
        ch.build(name)?;
    }

    let out = out_root.join(&meta.id);
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    // Remove sheets left over from animations that no longer exist.
    for entry in fs::read_dir(&out).map_err(|e| format!("{}: {e}", out.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("png") {
            fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }

    let mut toml = String::new();
    let _ = writeln!(
        toml,
        "# Generated by tools/packgen from art/{} - edit the art, not this file.",
        dir_name(dir)
    );
    let _ = writeln!(toml, "format = 1");
    let _ = writeln!(toml, "id = {}", quote(&meta.id));
    let _ = writeln!(toml, "name = {}", quote(&meta.name));
    let _ = writeln!(toml, "version = {}", quote(&meta.version));
    let _ = writeln!(toml, "author = {}", quote(&meta.author));
    let _ = writeln!(toml, "license = {}", quote(&meta.license));
    let _ = writeln!(toml, "\nframe_width = {w}\nframe_height = {h}");
    let _ = writeln!(
        toml,
        "\n[ground]\nx = {}\ny = {}",
        meta.ground.x, meta.ground.y
    );
    if !meta.personality.is_empty() {
        let _ = writeln!(toml, "\n[personality]");
        for (k, v) in &meta.personality {
            let _ = writeln!(toml, "{k} = {}", quote(v));
        }
    }

    for name in KNOWN_ANIMATIONS
        .iter()
        .filter(|n| names.iter().any(|m| m == *n))
    {
        let anim = &ch.built[*name];
        let file = format!("{name}.png");
        write_sheet(&ch, anim, &out.join(&file))?;
        let ms: Vec<u32> = anim
            .frames
            .iter()
            .map(|f| f.ms.unwrap_or(anim.frame_ms))
            .collect();
        let _ = writeln!(toml, "\n[animations.{name}]");
        let _ = writeln!(toml, "sheet = {}", quote(&file));
        let _ = writeln!(toml, "frames = {}", anim.frames.len());
        if ms.iter().all(|&m| m == ms[0]) {
            let _ = writeln!(toml, "frame_ms = {}", ms[0]);
        } else {
            let _ = writeln!(toml, "frame_ms = [{}]", join(ms.iter()));
        }
        let _ = writeln!(toml, "loop = {}", anim.looping);
        let used: Vec<&str> = ANCHORS
            .iter()
            .copied()
            .filter(|a| anim.frames[0].anchors.contains_key(a))
            .collect();
        if !used.is_empty() {
            let _ = writeln!(toml, "\n[animations.{name}.anchors]");
            for a in used {
                let pts = anim.frames.iter().map(|f| {
                    let (x, y) = f.anchors[a];
                    format!("[{x}, {y}]")
                });
                let _ = writeln!(toml, "{a:<5} = [{}]", join(pts));
            }
        }
    }
    write(&out.join("character.toml"), toml.as_bytes())?;
    write(&out.join("LICENSE.txt"), license_text(&meta).as_bytes())?;
    println!(
        "packgen: {} -> {} ({} animations)",
        dir.display(),
        out.display(),
        names.len()
    );
    Ok(())
}

impl Character {
    fn build(&mut self, name: &str) -> Result<()> {
        if self.built.contains_key(name) {
            return Ok(());
        }
        if self.building.iter().any(|n| n == name) {
            return Err(format!(
                "{}: animations copy from each other in a cycle: {} -> {name}",
                self.dir.display(),
                self.building.join(" -> ")
            ));
        }
        let path = self.dir.join(format!("{name}.txt"));
        if !path.is_file() {
            return Err(format!("{}: no such animation file", path.display()));
        }
        self.building.push(name.to_string());
        let anim = self.parse_anim(&path);
        self.building.pop();
        let anim = anim?;
        self.check(&path, &anim)?;
        self.built.insert(name.to_string(), anim);
        Ok(())
    }

    fn parse_anim(&mut self, path: &Path) -> Result<Anim> {
        let text = read(path)?;
        let lines: Vec<&str> = text.lines().collect();
        let mut anim = Anim {
            frames: Vec::new(),
            poses: HashMap::new(),
            frame_ms: 0,
            looping: true,
        };
        // The frame being edited: (pose name if it is a pose, frame).
        let mut cur: Option<(Option<String>, Frame)> = None;
        let mut i = 0;
        while i < lines.len() {
            let no = i + 1;
            let line = lines[i].trim_end();
            i += 1;
            let at = |msg: String| format!("{}:{no}: {msg}", path.display());
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            if !line.starts_with('@') {
                return Err(at(format!(
                    "pixel row outside a frame or patch (start frames with @frame): `{line}`"
                )));
            }
            let t: Vec<&str> = line.split_whitespace().collect();
            let args = &t[1..];
            let need = |n: usize| -> Result<()> {
                if args.len() == n {
                    Ok(())
                } else {
                    Err(at(format!(
                        "{} takes {n} argument(s), got {}",
                        t[0],
                        args.len()
                    )))
                }
            };
            match t[0] {
                "@frame_ms" => {
                    need(1)?;
                    anim.frame_ms = parse_ms(args[0]).map_err(at)?;
                }
                "@loop" => {
                    need(1)?;
                    anim.looping = match args[0] {
                        "true" => true,
                        "false" => false,
                        v => return Err(at(format!("@loop must be true or false, got `{v}`"))),
                    };
                }
                "@frame" | "@pose" => {
                    finish(&mut anim, cur.take());
                    let (pose, refr) = if t[0] == "@pose" {
                        if args.is_empty() || args.len() > 2 {
                            return Err(at("usage: @pose NAME [REF]".into()));
                        }
                        let n = args[0];
                        if n.parse::<usize>().is_ok() || n.contains(':') {
                            return Err(at(format!(
                                "pose name `{n}` must not be a number or contain `:`"
                            )));
                        }
                        if anim.poses.contains_key(n) {
                            return Err(at(format!("pose `{n}` defined twice")));
                        }
                        (Some(n.to_string()), args.get(1).copied())
                    } else {
                        if args.len() > 1 {
                            return Err(at("usage: @frame [REF]".into()));
                        }
                        (None, args.first().copied())
                    };
                    let frame = match refr {
                        Some(r) => self.resolve(&anim, r).map_err(at)?,
                        None => {
                            let mut px = Vec::with_capacity(self.w * self.h);
                            for row in 0..self.h {
                                let Some(l) = lines.get(i) else {
                                    return Err(at(format!(
                                        "frame has {row} rows, expected {}",
                                        self.h
                                    )));
                                };
                                let l = l.trim_end();
                                let rno = i + 1;
                                if l.is_empty() || l.starts_with('@') || l.starts_with('#') {
                                    return Err(format!(
                                        "{}:{rno}: frame has {row} rows, expected {}",
                                        path.display(),
                                        self.h
                                    ));
                                }
                                let n = l.chars().count();
                                if n != self.w {
                                    return Err(format!(
                                        "{}:{rno}: row is {n} pixels wide, expected {}",
                                        path.display(),
                                        self.w
                                    ));
                                }
                                for (x, c) in l.chars().enumerate() {
                                    if !self.palette.contains_key(&c) {
                                        return Err(format!(
                                            "{}:{rno}:{}: `{c}` is not in palette.txt",
                                            path.display(),
                                            x + 1
                                        ));
                                    }
                                    px.push(c);
                                }
                                i += 1;
                            }
                            Frame {
                                px,
                                anchors: BTreeMap::new(),
                                ms: None,
                            }
                        }
                    };
                    cur = Some((pose, frame));
                }
                _ => {
                    let Some((_, f)) = cur.as_mut() else {
                        return Err(at(format!("{} before the first @frame or @pose", t[0])));
                    };
                    match t[0] {
                        "@ms" => {
                            need(1)?;
                            f.ms = Some(parse_ms(args[0]).map_err(at)?);
                        }
                        "@anchor" => {
                            need(3)?;
                            let Some(name) = ANCHORS.iter().find(|a| **a == args[0]) else {
                                return Err(at(format!(
                                    "unknown anchor `{}` ({})",
                                    args[0],
                                    ANCHORS.join(", ")
                                )));
                            };
                            let x = parse_int(args[1]).map_err(at)?;
                            let y = parse_int(args[2]).map_err(at)?;
                            if !inside(x, y, self.w, self.h) {
                                return Err(at(format!(
                                    "anchor {name} {x},{y} lies outside the frame"
                                )));
                            }
                            f.anchors.insert(name, (x, y));
                        }
                        "@patch" => {
                            need(2)?;
                            let px0 = parse_int(args[0]).map_err(at)?;
                            let py0 = parse_int(args[1]).map_err(at)?;
                            let mut dy = 0;
                            while let Some(l) = lines.get(i) {
                                let l = l.trim_end();
                                if l.is_empty() || l.starts_with('@') || l.starts_with('#') {
                                    break;
                                }
                                let rno = i + 1;
                                for (dx, c) in l.chars().enumerate() {
                                    if c == KEEP {
                                        continue;
                                    }
                                    if !self.palette.contains_key(&c) {
                                        return Err(format!(
                                            "{}:{rno}:{}: `{c}` is not in palette.txt (use `_` to keep a pixel)",
                                            path.display(),
                                            dx + 1
                                        ));
                                    }
                                    let (x, y) = (px0 + dx as i32, py0 + dy);
                                    if !inside(x, y, self.w, self.h) {
                                        return Err(format!(
                                            "{}:{rno}:{}: patch pixel {x},{y} lies outside the frame",
                                            path.display(),
                                            dx + 1
                                        ));
                                    }
                                    f.px[y as usize * self.w + x as usize] = c;
                                }
                                dy += 1;
                                i += 1;
                            }
                            if dy == 0 {
                                return Err(at("@patch has no rows under it".into()));
                            }
                        }
                        "@shift" => {
                            need(2)?;
                            let dx = parse_int(args[0]).map_err(at)?;
                            let dy = parse_int(args[1]).map_err(at)?;
                            let old = f.px.clone();
                            for y in 0..self.h as i32 {
                                for x in 0..self.w as i32 {
                                    let (sx, sy) = (x - dx, y - dy);
                                    f.px[y as usize * self.w + x as usize] =
                                        if inside(sx, sy, self.w, self.h) {
                                            old[sy as usize * self.w + sx as usize]
                                        } else {
                                            '.'
                                        };
                                }
                            }
                            for p in f.anchors.values_mut() {
                                *p = (p.0 + dx, p.1 + dy);
                            }
                        }
                        "@rows" => {
                            need(3)?;
                            let y0 = parse_int(args[0]).map_err(at)?;
                            let y1 = parse_int(args[1]).map_err(at)?;
                            let dy = parse_int(args[2]).map_err(at)?;
                            if y0 < 0 || y1 < y0 || y1 >= self.h as i32 {
                                return Err(at(format!("@rows needs 0 <= Y0 <= Y1 < {}", self.h)));
                            }
                            let w = self.w;
                            let old = f.px.clone();
                            let row = |y: i32| &old[y as usize * w..(y as usize + 1) * w];
                            let mut put = |y: i32, src: i32| {
                                if (0..self.h as i32).contains(&y) {
                                    f.px[y as usize * w..(y as usize + 1) * w]
                                        .copy_from_slice(row(src));
                                }
                            };
                            for y in y0..=y1 {
                                put(y + dy, y);
                            }
                            // Repeat the edge row into the rows the move uncovered.
                            if dy < 0 {
                                for y in (y1 + dy + 1).max(y0)..=y1 {
                                    put(y, y1);
                                }
                            } else {
                                for y in y0..(y0 + dy).min(y1 + 1) {
                                    put(y, y0);
                                }
                            }
                            for p in f.anchors.values_mut() {
                                if (y0..=y1).contains(&p.1) {
                                    p.1 += dy;
                                }
                            }
                        }
                        "@flip" => {
                            need(0)?;
                            for row in f.px.chunks_mut(self.w) {
                                row.reverse();
                            }
                            for p in f.anchors.values_mut() {
                                p.0 = self.w as i32 - 1 - p.0;
                            }
                        }
                        other => return Err(at(format!("unknown directive `{other}`"))),
                    }
                }
            }
        }
        finish(&mut anim, cur.take());
        if anim.frame_ms == 0 {
            return Err(format!("{}: @frame_ms is required", path.display()));
        }
        Ok(anim)
    }

    fn resolve(&mut self, anim: &Anim, r: &str) -> std::result::Result<Frame, String> {
        let pick = |a: &Anim, key: &str, what: &str| -> std::result::Result<Frame, String> {
            match key.parse::<usize>() {
                Ok(n) => a.frames.get(n).cloned().ok_or_else(|| {
                    format!("{what} has no frame {n} (it has {} so far)", a.frames.len())
                }),
                Err(_) => a
                    .poses
                    .get(key)
                    .cloned()
                    .ok_or_else(|| format!("{what} has no pose `{key}`")),
            }
        };
        // A copy takes pixels and anchors; its duration comes from its own file.
        let mut f = match r.split_once(':') {
            None => pick(anim, r, "this file")?,
            Some((other, key)) => {
                if !KNOWN_ANIMATIONS.contains(&other) {
                    return Err(format!("`{other}` is not a known animation name"));
                }
                self.build(other)?;
                pick(&self.built[other], key, &format!("{other}.txt"))?
            }
        };
        f.ms = None;
        Ok(f)
    }

    fn check(&self, path: &Path, anim: &Anim) -> Result<()> {
        let n = anim.frames.len();
        if !(1..=64).contains(&n) {
            return Err(format!(
                "{}: has {n} frames, must be 1..=64",
                path.display()
            ));
        }
        let first: Vec<&str> = anim.frames[0].anchors.keys().copied().collect();
        for (i, f) in anim.frames.iter().enumerate() {
            let these: Vec<&str> = f.anchors.keys().copied().collect();
            if these != first {
                return Err(format!(
                    "{}: frame {i} has anchors [{}] but frame 0 has [{}]; every frame needs the same anchors",
                    path.display(),
                    these.join(", "),
                    first.join(", ")
                ));
            }
            for (a, &(x, y)) in &f.anchors {
                if !inside(x, y, self.w, self.h) {
                    return Err(format!(
                        "{}: frame {i}: anchor {a} moved outside the frame ({x},{y})",
                        path.display()
                    ));
                }
            }
        }
        Ok(())
    }
}

fn finish(anim: &mut Anim, cur: Option<(Option<String>, Frame)>) {
    match cur {
        Some((Some(name), f)) => {
            anim.poses.insert(name, f);
        }
        Some((None, f)) => anim.frames.push(f),
        None => {}
    }
}

fn parse_palette(path: &Path) -> Result<HashMap<char, Option<[u8; 4]>>> {
    let text = read(path)?;
    let mut pal = HashMap::new();
    for (i, line) in text.lines().enumerate() {
        let at = |m: String| format!("{}:{}: {m}", path.display(), i + 1);
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut t = line.split_whitespace();
        let key = t.next().unwrap_or_default();
        let mut cs = key.chars();
        let (Some(c), None) = (cs.next(), cs.next()) else {
            return Err(at(format!("palette key `{key}` must be one character")));
        };
        if !c.is_ascii_graphic() || matches!(c, '#' | '@' | KEEP) {
            return Err(at(format!(
                "`{c}` cannot be a palette char (printable ASCII except # @ _)"
            )));
        }
        let value = t.next().ok_or_else(|| at(format!("`{c}` has no colour")))?;
        let colour = if value == "transparent" {
            None
        } else {
            Some(
                parse_hex(value)
                    .ok_or_else(|| at(format!("`{value}` is not #RRGGBB or transparent")))?,
            )
        };
        if pal.insert(c, colour).is_some() {
            return Err(at(format!("`{c}` defined twice")));
        }
    }
    if pal.is_empty() {
        return Err(format!("{}: palette is empty", path.display()));
    }
    Ok(pal)
}

fn parse_hex(s: &str) -> Option<[u8; 4]> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255])
}

fn write_sheet(ch: &Character, anim: &Anim, path: &Path) -> Result<()> {
    let (w, h) = (ch.w, ch.h);
    let mut img = image::RgbaImage::new((w * anim.frames.len()) as u32, h as u32);
    for (fi, f) in anim.frames.iter().enumerate() {
        for (i, c) in f.px.iter().enumerate() {
            let rgba = ch.palette[c].unwrap_or([0, 0, 0, 0]);
            img.put_pixel((fi * w + i % w) as u32, (i / w) as u32, image::Rgba(rgba));
        }
    }
    img.save(path)
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn license_text(meta: &Meta) -> String {
    format!(
        "{name} character pack - art by {author}\n\
         \n\
         The pixel art in this pack is original to the Little Guy project. It is\n\
         not based on any existing game, mascot or franchise.\n\
         \n\
         License: CC0-1.0 (Creative Commons Zero v1.0 Universal).\n\
         To the extent possible under law, the authors have waived all copyright\n\
         and related or neighboring rights to this work. You can copy, modify and\n\
         distribute it, even for commercial purposes, without asking permission.\n\
         Full text: https://creativecommons.org/publicdomain/zero/1.0/legalcode\n",
        name = meta.name,
        author = meta.author
    )
}

fn parse_ms(s: &str) -> std::result::Result<u32, String> {
    match s.parse::<u32>() {
        Ok(v) if (16..=10000).contains(&v) => Ok(v),
        _ => Err(format!(
            "frame time `{s}` must be a whole number of ms in 16..=10000"
        )),
    }
}

fn parse_int(s: &str) -> std::result::Result<i32, String> {
    s.parse::<i32>()
        .map_err(|_| format!("`{s}` is not a whole number"))
}

fn inside(x: i32, y: i32, w: usize, h: usize) -> bool {
    x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h
}

fn quote(s: &str) -> String {
    let mut q = String::with_capacity(s.len() + 2);
    q.push('"');
    for c in s.chars() {
        match c {
            '"' => q.push_str("\\\""),
            '\\' => q.push_str("\\\\"),
            '\n' => q.push_str("\\n"),
            '\t' => q.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(q, "\\u{:04X}", c as u32);
            }
            c => q.push(c),
        }
    }
    q.push('"');
    q
}

fn join<T: std::fmt::Display>(it: impl Iterator<Item = T>) -> String {
    it.map(|v| v.to_string()).collect::<Vec<_>>().join(", ")
}

fn dir_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read(p: &Path) -> Result<String> {
    fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn write(p: &Path, bytes: &[u8]) -> Result<()> {
    fs::write(p, bytes).map_err(|e| format!("{}: {e}", p.display()))
}
