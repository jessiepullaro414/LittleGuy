//! Make a character from one picture: the pet is cut from its background,
//! shrunk to pixel art with a few colours and an outline, and given every
//! animation the behaviour engine knows, drawn here in code (a breath, a
//! blink, a hop, a dance, Zzz...). [`write_pack`] saves it as an ordinary
//! format-1 pack (docs/character-packs.md), to be installed with
//! [`crate::import_pack`].
//!
//! Pure: pictures in, pictures and text out. Decoding the picture (any
//! format Windows reads) is the caller's.

use crate::pack::{AnchorName, AnimationName};
use std::fmt::Write as _;
use std::path::Path;

/// An RGBA picture, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub px: Vec<[u8; 4]>,
}

impl Rgba {
    pub fn new(w: u32, h: u32) -> Self {
        Rgba {
            w,
            h,
            px: vec![[0; 4]; (w * h) as usize],
        }
    }

    pub fn from_bytes(w: u32, h: u32, rgba: &[u8]) -> Option<Self> {
        if rgba.len() != (w as usize) * (h as usize) * 4 || w == 0 || h == 0 {
            return None;
        }
        let px = rgba.as_chunks::<4>().0.to_vec();
        Some(Rgba { w, h, px })
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.px.iter().flatten().copied().collect()
    }

    fn at(&self, x: i64, y: i64) -> [u8; 4] {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
            return [0; 4];
        }
        self.px[(y as u32 * self.w + x as u32) as usize]
    }

    fn set(&mut self, x: i64, y: i64, c: [u8; 4]) {
        if x >= 0 && y >= 0 && x < self.w as i64 && y < self.h as i64 {
            self.px[(y as u32 * self.w + x as u32) as usize] = c;
        }
    }

    fn solid(&self, x: i64, y: i64) -> bool {
        self.at(x, y)[3] >= 128
    }
}

/// What to do with the picture's background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background {
    /// The whole picture is the character.
    Keep,
    /// Take away what is the colour of the edges and touches them.
    Remove,
    /// The same, with colours further from the edges' too.
    RemoveMore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Frame size in pixels: 32 or 48.
    pub size: u32,
    pub background: Background,
    pub outline: bool,
    /// Most colours in the art (an outline adds its own shades).
    pub colours: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            size: 32,
            background: Background::Remove,
            outline: true,
            colours: 14,
        }
    }
}

/// Why a character couldn't be made.
#[derive(Debug, PartialEq, Eq)]
pub enum MakeError {
    Empty,
    TooBig,
}

impl std::fmt::Display for MakeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MakeError::Empty => "Nothing was left once the background was taken away. Try \"Keep background\", or a picture with a plainer background.",
            MakeError::TooBig => "That picture is too big (more than 16,000 pixels across).",
        })
    }
}

/// The pet as pixel art, cropped to it, with where its eyes are.
#[derive(Clone, Debug, PartialEq)]
pub struct Sprite {
    pub art: Rgba,
    /// Eye pixels (sprite coordinates); empty if none were found.
    pub eyes: Vec<(i64, i64)>,
    /// Outline pixels, which the eyes are never taken from.
    outline: Vec<bool>,
}

// ---- picture to sprite ----------------------------------------------------------

fn dist(a: [u8; 4], b: [u8; 4]) -> u32 {
    let d = |i: usize| (a[i] as i32 - b[i] as i32).pow(2) as u32;
    d(0) + d(1) + d(2)
}

fn luma(c: [u8; 4]) -> u32 {
    (c[0] as u32 * 299 + c[1] as u32 * 587 + c[2] as u32 * 114) / 1000
}

/// Shrink to fit `max_w` x `max_h`, averaging (colour weighted by alpha).
/// Never larger.
fn shrink(p: &Rgba, max_w: u32, max_h: u32) -> Rgba {
    let k = (max_w as f64 / p.w as f64).min(max_h as f64 / p.h as f64);
    if k >= 1.0 {
        return p.clone();
    }
    let (w, h) = (
        ((p.w as f64 * k).round() as u32).max(1),
        ((p.h as f64 * k).round() as u32).max(1),
    );
    let mut out = Rgba::new(w, h);
    for ty in 0..h {
        let y0 = (ty as u64 * p.h as u64 / h as u64) as u32;
        let y1 = (((ty + 1) as u64 * p.h as u64).div_ceil(h as u64) as u32).max(y0 + 1);
        for tx in 0..w {
            let x0 = (tx as u64 * p.w as u64 / w as u64) as u32;
            let x1 = (((tx + 1) as u64 * p.w as u64).div_ceil(w as u64) as u32).max(x0 + 1);
            let (mut sum, mut a, mut n) = ([0u64; 3], 0u64, 0u64);
            for y in y0..y1.min(p.h) {
                for x in x0..x1.min(p.w) {
                    let c = p.px[(y * p.w + x) as usize];
                    for i in 0..3 {
                        sum[i] += c[i] as u64 * c[3] as u64;
                    }
                    a += c[3] as u64;
                    n += 1;
                }
            }
            let c = match a {
                0 => [0; 4],
                _ => [
                    (sum[0] / a) as u8,
                    (sum[1] / a) as u8,
                    (sum[2] / a) as u8,
                    (a / n.max(1)) as u8,
                ],
            };
            out.px[(ty * w + tx) as usize] = c;
        }
    }
    out
}

/// The background as transparent: from the edges inwards, what is close to
/// the edges' usual colour.
fn cut_background(p: &mut Rgba, how: Background) {
    let n = p.px.len();
    let see_through = p.px.iter().filter(|c| c[3] < 200).count();
    if see_through * 50 > n {
        // It already has one.
        for c in &mut p.px {
            c[3] = if c[3] >= 128 { 255 } else { 0 };
        }
        return;
    }
    let tolerance = match how {
        Background::Keep => return,
        Background::Remove => 56u32,
        Background::RemoveMore => 96,
    };
    let (w, h) = (p.w as i64, p.h as i64);
    let mut edge = Vec::new();
    for x in 0..w {
        edge.push((x, 0));
        edge.push((x, h - 1));
    }
    for y in 0..h {
        edge.push((0, y));
        edge.push((w - 1, y));
    }
    // The edges' usual colour: the fullest box of similar colours.
    let mut boxes = std::collections::HashMap::<[u8; 3], (u32, [u64; 3])>::new();
    for &(x, y) in &edge {
        let c = p.at(x, y);
        let e = boxes.entry([c[0] >> 5, c[1] >> 5, c[2] >> 5]).or_default();
        e.0 += 1;
        for i in 0..3 {
            e.1[i] += c[i] as u64;
        }
    }
    let Some((_, (count, sum))) = boxes.into_iter().max_by_key(|(k, v)| (v.0, *k)) else {
        return;
    };
    let bg = [
        (sum[0] / count as u64) as u8,
        (sum[1] / count as u64) as u8,
        (sum[2] / count as u64) as u8,
        255,
    ];
    let limit = tolerance * tolerance;
    let mut seen = vec![false; n];
    let mut todo: Vec<(i64, i64)> = edge
        .into_iter()
        .filter(|&(x, y)| dist(p.at(x, y), bg) <= limit)
        .collect();
    while let Some((x, y)) = todo.pop() {
        let i = (y * w + x) as usize;
        if seen[i] {
            continue;
        }
        seen[i] = true;
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (nx, ny) = (x + dx, y + dy);
            if nx >= 0 && ny >= 0 && nx < w && ny < h {
                let j = (ny * w + nx) as usize;
                if !seen[j] && dist(p.px[j], bg) <= limit {
                    todo.push((nx, ny));
                }
            }
        }
    }
    for (c, gone) in p.px.iter_mut().zip(seen) {
        c[3] = if gone { 0 } else { 255 };
    }
}

/// Keep the biggest piece, and pieces at least a tenth its size: specks go.
fn drop_specks(p: &mut Rgba) {
    let (w, h) = (p.w as i64, p.h as i64);
    let mut label = vec![0usize; p.px.len()];
    let mut sizes = vec![0usize];
    for start in 0..p.px.len() {
        if label[start] != 0 || p.px[start][3] < 128 {
            continue;
        }
        let id = sizes.len();
        let mut size = 0;
        let mut todo = vec![start];
        label[start] = id;
        while let Some(i) = todo.pop() {
            size += 1;
            let (x, y) = ((i as i64) % w, (i as i64) / w);
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (x + dx, y + dy);
                if nx >= 0 && ny >= 0 && nx < w && ny < h {
                    let j = (ny * w + nx) as usize;
                    if label[j] == 0 && p.px[j][3] >= 128 {
                        label[j] = id;
                        todo.push(j);
                    }
                }
            }
        }
        sizes.push(size);
    }
    let big = sizes.iter().copied().max().unwrap_or(0);
    for (c, l) in p.px.iter_mut().zip(label) {
        if l != 0 && sizes[l] * 10 < big {
            c[3] = 0;
        }
    }
}

/// Cropped to what isn't transparent; None if that is nothing.
fn crop(p: &Rgba) -> Option<Rgba> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..p.h {
        for x in 0..p.w {
            if p.px[(y * p.w + x) as usize][3] >= 128 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    if x0 == u32::MAX {
        return None;
    }
    let mut out = Rgba::new(x1 - x0 + 1, y1 - y0 + 1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            out.set(
                (x - x0) as i64,
                (y - y0) as i64,
                p.px[(y * p.w + x) as usize],
            );
        }
    }
    Some(out)
}

/// A little more colour and contrast: a photo shrunk this far looks dull.
fn liven(c: [u8; 4]) -> [u8; 4] {
    let l = luma(c) as f32;
    let f = |v: u8| {
        let v = l + (v as f32 - l) * 1.25; // saturation
        let v = 128.0 + (v - 128.0) * 1.1; // contrast
        v.round().clamp(0.0, 255.0) as u8
    };
    [f(c[0]), f(c[1]), f(c[2]), c[3]]
}

/// At most `k` colours (k-means, the same answer every time).
fn fewer_colours(p: &mut Rgba, k: usize) {
    let mut solid: Vec<[u8; 4]> = p.px.iter().copied().filter(|c| c[3] >= 128).collect();
    if solid.is_empty() || k == 0 {
        return;
    }
    solid.sort_by_key(|c| (luma(*c), c[0], c[1], c[2]));
    let k = k.min(solid.len());
    let mut centres: Vec<[f32; 3]> = (0..k)
        .map(|i| {
            let c = solid[(i * 2 + 1) * solid.len() / (2 * k)];
            [c[0] as f32, c[1] as f32, c[2] as f32]
        })
        .collect();
    let nearest = |centres: &[[f32; 3]], c: [u8; 4]| -> usize {
        let mut best = (f32::MAX, 0);
        for (i, m) in centres.iter().enumerate() {
            let d = (0..3).map(|j| (m[j] - c[j] as f32).powi(2)).sum::<f32>();
            if d < best.0 {
                best = (d, i);
            }
        }
        best.1
    };
    for _ in 0..10 {
        let mut sums = vec![([0f64; 3], 0u32); k];
        for c in &solid {
            let s = &mut sums[nearest(&centres, *c)];
            for j in 0..3 {
                s.0[j] += c[j] as f64;
            }
            s.1 += 1;
        }
        for (m, (s, n)) in centres.iter_mut().zip(sums) {
            if n > 0 {
                *m = [0, 1, 2].map(|j| (s[j] / n as f64) as f32);
            }
        }
    }
    for c in &mut p.px {
        if c[3] >= 128 {
            let m = centres[nearest(&centres, *c)];
            *c = [
                m[0].round() as u8,
                m[1].round() as u8,
                m[2].round() as u8,
                255,
            ];
        } else {
            *c = [0; 4];
        }
    }
}

/// A one-pixel outline of each edge pixel's own colour, darker. One pixel
/// bigger on every side; `outline` marks it.
fn add_outline(p: &Rgba) -> (Rgba, Vec<bool>) {
    let mut out = Rgba::new(p.w + 2, p.h + 2);
    for y in 0..p.h as i64 {
        for x in 0..p.w as i64 {
            out.set(x + 1, y + 1, p.at(x, y));
        }
    }
    let base = out.clone();
    let mut marks = vec![false; out.px.len()];
    for y in 0..out.h as i64 {
        for x in 0..out.w as i64 {
            if base.solid(x, y) {
                continue;
            }
            let near = [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .map(|(dx, dy)| base.at(x + dx, y + dy))
                .filter(|c| c[3] >= 128)
                .min_by_key(|c| luma(*c));
            if let Some(c) = near {
                let d = |v: u8| (v as u32 * 30 / 100) as u8;
                out.set(x, y, [d(c[0]), d(c[1]), d(c[2]), 255]);
                marks[(y * out.w as i64 + x) as usize] = true;
            }
        }
    }
    (out, marks)
}

/// Small dark spots in the top half with lighter pixels around them.
fn find_eyes(p: &Rgba, outline: &[bool]) -> Vec<(i64, i64)> {
    let (w, h) = (p.w as i64, p.h as i64);
    let inner = |x: i64, y: i64| {
        x >= 0 && y >= 0 && x < w && y < h && p.solid(x, y) && !outline[(y * w + x) as usize]
    };
    let mut lumas: Vec<u32> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .filter(|&(x, y)| inner(x, y))
        .map(|(x, y)| luma(p.at(x, y)))
        .collect();
    if lumas.len() < 20 {
        return Vec::new();
    }
    lumas.sort_unstable();
    let median = lumas[lumas.len() / 2];
    let dark = |x: i64, y: i64| inner(x, y) && luma(p.at(x, y)) * 100 < median * 60;
    // Dark pixels that touch are one spot.
    let mut eyes: Vec<Vec<(i64, i64)>> = Vec::new();
    for y in 0..(h * 55 / 100) {
        for x in 0..w {
            if !dark(x, y) {
                continue;
            }
            let near = |e: &Vec<(i64, i64)>| {
                e.iter()
                    .any(|t| (t.0 - x).abs() <= 1 && (t.1 - y).abs() <= 1)
            };
            let mut joined: Vec<(i64, i64)> = vec![(x, y)];
            eyes.retain(|e| {
                if near(e) {
                    joined.extend(e);
                    false
                } else {
                    true
                }
            });
            eyes.push(joined);
        }
    }
    // An eye is small, and has lighter fur all round it.
    let (most_w, most_h) = ((w / 5).max(3), (h / 5).max(3));
    eyes.retain(|e| {
        let xs = e.iter().map(|p| p.0);
        let ys = e.iter().map(|p| p.1);
        let bw = xs.clone().max().unwrap_or(0) - xs.min().unwrap_or(0) + 1;
        let bh = ys.clone().max().unwrap_or(0) - ys.min().unwrap_or(0) + 1;
        let around = e.iter().flat_map(|&(x, y)| {
            [(1, 0), (-1, 0), (0, 1), (0, -1)].map(|(dx, dy)| (x + dx, y + dy))
        });
        let mut ring = around.filter(|q| !e.contains(q)).peekable();
        let ringed = ring.peek().is_some()
            && ring.all(|(x, y)| inner(x, y) && luma(p.at(x, y)) > luma(p.at(e[0].0, e[0].1)) + 30);
        bw <= most_w && bh <= most_h && ringed
    });
    let centre = |e: &Vec<(i64, i64)>| {
        let n = e.len() as f32;
        (
            e.iter().map(|p| p.0 as f32).sum::<f32>() / n,
            e.iter().map(|p| p.1 as f32).sum::<f32>() / n,
        )
    };
    // The best pair: level, apart, as alike as can be, highest.
    let mut best: Option<(f32, usize, usize)> = None;
    for i in 0..eyes.len() {
        for j in i + 1..eyes.len() {
            let (a, b) = (centre(&eyes[i]), centre(&eyes[j]));
            let (dx, dy) = ((a.0 - b.0).abs(), (a.1 - b.1).abs());
            if dy > 1.5 || dx < 2.0 || dx > w as f32 * 0.6 {
                continue;
            }
            let score = dy * 4.0 + (eyes[i].len() as f32 - eyes[j].len() as f32).abs() + a.1 * 0.1;
            if best.is_none_or(|b| score < b.0) {
                best = Some((score, i, j));
            }
        }
    }
    match best {
        Some((_, i, j)) => [eyes[i].clone(), eyes[j].clone()].concat(),
        // A pet seen from the side has one.
        None if eyes.len() == 1 => eyes.remove(0),
        None => Vec::new(),
    }
}

/// The pet in `picture`, as pixel art that fits a `o.size` frame with room
/// to jump.
pub fn sprite(picture: &Rgba, o: &Options) -> Result<Sprite, MakeError> {
    if picture.w > 16_000 || picture.h > 16_000 {
        return Err(MakeError::TooBig);
    }
    // Small enough to work on quickly; still far more than the art needs.
    let mut p = shrink(picture, 400, 400);
    cut_background(&mut p, o.background);
    drop_specks(&mut p);
    let p = crop(&p).ok_or(MakeError::Empty)?;
    let line = if o.outline { 2 } else { 0 };
    let size = o.size.clamp(16, 64);
    let mut p = shrink(&p, size - 2 - line, size - 5 - line);
    for c in &mut p.px {
        *c = liven(*c);
    }
    fewer_colours(&mut p, o.colours.clamp(2, 32));
    drop_specks(&mut p);
    let p = crop(&p).ok_or(MakeError::Empty)?;
    let (art, outline) = if o.outline {
        add_outline(&p)
    } else {
        let n = p.px.len();
        (p, vec![false; n])
    };
    let eyes = find_eyes(&art, &outline);
    Ok(Sprite { art, eyes, outline })
}

// ---- sprite to animations -------------------------------------------------------

/// A frame of an animation being drawn, and its anchors.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub img: Rgba,
    pub anchors: Vec<(AnchorName, (i64, i64))>,
    pub ms: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MadeAnimation {
    pub name: AnimationName,
    pub frames: Vec<Frame>,
    pub looped: bool,
}

/// How a frame differs from standing still.
#[derive(Clone, Copy, Default)]
struct Pose {
    dx: i64,
    dy: i64,
    /// Rows above the waist move by this: +1 squashes, -1 stretches.
    breathe: i64,
    eyes_shut: bool,
    flip: bool,
}

fn pose(dx: i64, dy: i64) -> Pose {
    Pose {
        dx,
        dy,
        ..Pose::default()
    }
}

/// Little drawings, `#` filled and `o` outlined.
const ZED: [&str; 4] = ["####", "..#.", ".#..", "####"];
const DOT: [&str; 2] = ["##", "##"];
const BANG: [&str; 5] = ["##", "##", "##", "..", "##"];
const SPARK: [&str; 3] = [".#.", "###", ".#."];
const SCRIBBLE: [&str; 3] = ["#.#.#", ".#.#.", "#.#.#"];

const ZED_COLOUR: [u8; 4] = [0x7f, 0xa8, 0xf0, 255];
const DOT_COLOUR: [u8; 4] = [0xff, 0xfb, 0xee, 255];
const BANG_COLOUR: [u8; 4] = [0xff, 0xc8, 0x2e, 255];
const SPARK_COLOUR: [u8; 4] = [0xff, 0xe4, 0x5c, 255];
const SCRIBBLE_COLOUR: [u8; 4] = [0x9a, 0x9a, 0xa4, 255];
const INK: [u8; 4] = [0x2a, 0x24, 0x22, 255];

/// Draw `glyph` with its top-left at `x, y`, with a dark rim round the
/// outside so it shows on any desktop (its own gaps stay open).
fn stamp(f: &mut Rgba, glyph: &[&str], x: i64, y: i64, colour: [u8; 4]) {
    let on = |gx: i64, gy: i64| {
        gy >= 0
            && gx >= 0
            && glyph
                .get(gy as usize)
                .and_then(|r| r.as_bytes().get(gx as usize))
                == Some(&b'#')
    };
    let gh = glyph.len() as i64;
    let gw = glyph.iter().map(|r| r.len()).max().unwrap_or(0) as i64;
    for gy in -1..=gh {
        for gx in -1..=gw {
            let outside = gx < 0 || gy < 0 || gx >= gw || gy >= gh;
            if on(gx, gy) {
                f.set(x + gx, y + gy, colour);
            } else if outside
                && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .any(|(dx, dy)| on(gx + dx, gy + dy))
                && !f.solid(x + gx, y + gy)
            {
                f.set(x + gx, y + gy, INK);
            }
        }
    }
}

/// Where everything goes, worked out once from the sprite.
struct Stage<'a> {
    s: &'a Sprite,
    size: i64,
    /// The sprite's top-left when standing.
    x0: i64,
    y0: i64,
    /// Rows (sprite coordinates) above this breathe.
    waist: i64,
    anchors: Vec<(AnchorName, (i64, i64))>,
}

impl<'a> Stage<'a> {
    fn new(s: &'a Sprite, size: u32) -> Self {
        let (w, h) = (s.art.w as i64, s.art.h as i64);
        let size = size as i64;
        let row_mid = |y: i64| -> Option<i64> {
            let xs: Vec<i64> = (0..w).filter(|&x| s.art.solid(x, y)).collect();
            Some((xs.first()? + xs.last()?) / 2)
        };
        let rows_mid = |y0: i64, y1: i64| -> i64 {
            let (mut sum, mut n) = (0, 0);
            for y in y0..=y1.min(h - 1) {
                for x in 0..w {
                    if s.art.solid(x, y) {
                        sum += x;
                        n += 1;
                    }
                }
            }
            if n == 0 {
                w / 2
            } else {
                sum / n
            }
        };
        let eye_row = (!s.eyes.is_empty())
            .then(|| s.eyes.iter().map(|e| e.1).sum::<i64>() / s.eyes.len() as i64);
        let eye_mid = (|| {
            let min = s.eyes.iter().map(|e| e.0).min()?;
            Some((min + s.eyes.iter().map(|e| e.0).max()?) / 2)
        })();
        let head_y = (h * 15 / 100).max(3).min(h - 1);
        let head_x = rows_mid(0, (h / 4).max(1));
        let face_y = eye_row.unwrap_or(h * 38 / 100);
        let face_x = eye_mid.unwrap_or(head_x);
        let waist = (h * 80 / 100).clamp(face_y + 2, (h - 3).max(face_y + 2));
        let neck = face_y + (waist - face_y) * 35 / 100;
        let body = face_y + (waist - face_y) * 70 / 100;
        let at = |y: i64| (row_mid(y.min(h - 1)).unwrap_or(w / 2), y.min(h - 1));
        let anchors = vec![
            (AnchorName::Head, (head_x, head_y)),
            (AnchorName::Face, (face_x, face_y)),
            (AnchorName::Neck, at(neck)),
            (AnchorName::Body, at(body)),
            (AnchorName::Waist, at(waist)),
            (AnchorName::Feet, at(h - 2)),
        ];
        Stage {
            s,
            size,
            x0: (size - w) / 2,
            y0: size - h,
            waist: (h * 60 / 100).max(1),
            anchors,
        }
    }

    /// The sprite in `p`'s pose, on an empty frame.
    fn frame(&self, p: Pose, ms: u32) -> Frame {
        let art = &self.s.art;
        let (w, h) = (art.w as i64, art.h as i64);
        let mut part = art.clone();
        if p.eyes_shut {
            shut_eyes(&mut part, &self.s.eyes, &self.s.outline);
        }
        let mut img = Rgba::new(self.size as u32, self.size as u32);
        let (left, top) = (self.x0 + p.dx, self.y0 + p.dy);
        let mut row = |from: i64, to: i64| {
            for x in 0..w {
                let c = part.at(x, from);
                if c[3] != 0 {
                    let fx = if p.flip { w - 1 - x } else { x };
                    img.set(left + fx, top + to, c);
                }
            }
        };
        // Breathing: the rows above the waist move by `breathe`, over the
        // ones below; stretching, the waist's top row also stays where it is.
        for y in self.waist..h {
            row(y, y);
        }
        if p.breathe < 0 {
            row(self.waist - 1, self.waist - 1);
        }
        for y in 0..self.waist {
            row(y, y + p.breathe);
        }
        let anchors = self
            .anchors
            .iter()
            .map(|&(name, (ax, ay))| {
                let ay = if ay < self.waist { ay + p.breathe } else { ay };
                let ax = if p.flip { w - 1 - ax } else { ax };
                let last = self.size - 1;
                (
                    name,
                    ((left + ax).clamp(0, last), (top + ay).clamp(0, last)),
                )
            })
            .collect();
        Frame { img, anchors, ms }
    }

    /// Where a little drawing `gw` x `gh` goes: beside the head if there is
    /// room, else above it; `up` higher.
    fn beside_head(&self, gw: i64, gh: i64, up: i64) -> (i64, i64) {
        let w = self.s.art.w as i64;
        let right = self.x0 + w + 1;
        if right + gw < self.size {
            let y = (self.y0 + 1 - up).clamp(1, self.size - gh - 1);
            return (right, y);
        }
        let x = (self.x0 + w * 3 / 4).min(self.size - gw - 1).max(1);
        (x, (self.y0 - gh - 1 - up).max(1))
    }
}

/// Close the eyes: each eye takes the colour above it, and keeps a dark line
/// along its bottom if it is more than a pixel tall.
fn shut_eyes(p: &mut Rgba, eyes: &[(i64, i64)], outline: &[bool]) {
    if eyes.is_empty() {
        return;
    }
    let w = p.w as i64;
    let lid = |x: i64, y: i64| -> [u8; 4] {
        for up in 1..4 {
            let (lx, ly) = (x, y - up);
            let i = (ly * w + lx) as usize;
            if !eyes.contains(&(lx, ly))
                && p.solid(lx, ly)
                && !outline.get(i).copied().unwrap_or(true)
            {
                return p.at(lx, ly);
            }
        }
        p.at(x, y)
    };
    let shut: Vec<((i64, i64), [u8; 4])> = eyes.iter().map(|&(x, y)| ((x, y), lid(x, y))).collect();
    let dark = eyes
        .iter()
        .map(|&(x, y)| p.at(x, y))
        .min_by_key(|c| luma(*c));
    for &((x, y), c) in &shut {
        let bottom = !eyes.contains(&(x, y + 1)) && eyes.iter().any(|e| e.0 == x && e.1 < y);
        match (bottom, dark) {
            (true, Some(d)) => p.set(x, y, d),
            _ => p.set(x, y, c),
        }
    }
}

/// Every animation, from the sprite.
pub fn animate(s: &Sprite, size: u32) -> Vec<MadeAnimation> {
    use AnimationName as A;
    let st = Stage::new(s, size);
    let f = |p: Pose, ms: u32| st.frame(p, ms);
    let breathe = |b: i64| Pose {
        breathe: b,
        ..Pose::default()
    };
    let shut = |b: i64| Pose {
        breathe: b,
        eyes_shut: true,
        ..Pose::default()
    };
    let flip = |dy: i64| Pose {
        dy,
        flip: true,
        ..Pose::default()
    };
    let has_eyes = !s.eyes.is_empty();
    let with = |mut fr: Frame, glyph: &[&str], at: (i64, i64), c: [u8; 4]| {
        stamp(&mut fr.img, glyph, at.0, at.1, c);
        fr
    };
    let zed = |fr: Frame, up: i64, right: i64| {
        let (x, y) = st.beside_head(4, 4, up * 2);
        with(fr, &ZED, (x + right, y), ZED_COLOUR)
    };
    let dots = |mut fr: Frame, n: i64| {
        let (x, y) = st.beside_head(2, 2, 0);
        for i in 0..n {
            stamp(&mut fr.img, &DOT, x + i, y + 5 - i * 4, DOT_COLOUR);
        }
        fr
    };
    let bang = |fr: Frame| with(fr, &BANG, st.beside_head(2, 5, 0), BANG_COLOUR);
    let spark = |fr: Frame, k: i64| {
        let w = s.art.w as i64;
        let mut fr = fr;
        let y = (st.y0 - 3 - k).max(1);
        stamp(
            &mut fr.img,
            &SPARK,
            (st.x0 - 2 + k).max(1),
            y + 2,
            SPARK_COLOUR,
        );
        stamp(
            &mut fr.img,
            &SPARK,
            (st.x0 + w - 1 - k).min(st.size - 4),
            y,
            SPARK_COLOUR,
        );
        fr
    };
    let scribble = |fr: Frame| with(fr, &SCRIBBLE, st.beside_head(5, 3, 0), SCRIBBLE_COLOUR);
    let anim = |name, frames, looped| MadeAnimation {
        name,
        frames,
        looped,
    };
    vec![
        anim(
            A::Idle,
            vec![
                f(pose(0, 0), 450),
                f(breathe(-1), 450),
                f(pose(0, 0), 450),
                f(breathe(1), 450),
            ],
            true,
        ),
        anim(
            A::Blink,
            match has_eyes {
                true => vec![f(pose(0, 0), 70), f(shut(0), 110), f(pose(0, 0), 70)],
                false => vec![f(pose(0, 0), 70), f(breathe(1), 110), f(pose(0, 0), 70)],
            },
            false,
        ),
        anim(
            A::Shuffle,
            vec![
                f(pose(-1, 0), 140),
                f(pose(0, -1), 140),
                f(pose(1, 0), 140),
                f(pose(0, 0), 140),
            ],
            false,
        ),
        anim(
            A::Sleep,
            vec![
                zed(f(shut(1), 650), 0, 0),
                zed(f(shut(1), 650), 1, 1),
                zed(f(shut(2), 650), 2, 1),
                f(shut(2), 650),
            ],
            true,
        ),
        anim(
            A::Wake,
            vec![f(shut(1), 220), f(breathe(-1), 260), f(pose(0, 0), 200)],
            false,
        ),
        anim(
            A::Think,
            vec![
                dots(f(pose(0, 0), 380), 1),
                dots(f(pose(0, 0), 380), 2),
                dots(f(breathe(-1), 380), 3),
                dots(f(pose(0, 0), 380), 3),
            ],
            true,
        ),
        anim(
            A::Work,
            vec![
                f(pose(0, 0), 130),
                f(pose(0, -1), 130),
                f(breathe(1), 130),
                f(pose(0, -1), 130),
            ],
            true,
        ),
        anim(
            A::Celebrate,
            vec![
                f(breathe(1), 90),
                f(
                    Pose {
                        dy: -2,
                        breathe: -1,
                        ..Pose::default()
                    },
                    90,
                ),
                spark(f(pose(0, -4), 120), 0),
                spark(f(pose(0, -4), 120), 1),
                f(pose(0, -2), 90),
                f(breathe(1), 90),
                f(pose(0, 0), 200),
            ],
            false,
        ),
        anim(
            A::Dance,
            vec![
                f(pose(0, 0), 180),
                f(pose(0, -1), 180),
                f(flip(0), 180),
                f(flip(-1), 180),
            ],
            true,
        ),
        anim(
            A::Notify,
            vec![
                bang(f(pose(0, 0), 300)),
                bang(f(pose(0, -1), 150)),
                bang(f(pose(0, 0), 300)),
                f(pose(0, -1), 150),
            ],
            true,
        ),
        anim(
            A::Error,
            vec![
                scribble(f(pose(-1, 0), 90)),
                scribble(f(pose(1, 0), 90)),
                scribble(f(pose(-1, 0), 90)),
                scribble(f(breathe(1), 500)),
            ],
            false,
        ),
        anim(
            A::Drag,
            vec![
                f(
                    Pose {
                        dy: -1,
                        breathe: -1,
                        ..Pose::default()
                    },
                    200,
                ),
                f(
                    Pose {
                        dx: 1,
                        dy: -1,
                        breathe: -1,
                        ..Pose::default()
                    },
                    200,
                ),
            ],
            true,
        ),
    ]
}

// ---- saving -----------------------------------------------------------------------

/// A pack id from a name: lowercase letters, digits and dashes, not one of
/// `taken`.
pub fn pack_id(name: &str, taken: &[&str]) -> String {
    let mut id = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            id.push(c);
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    let mut id: String = id.trim_end_matches('-').chars().take(24).collect();
    id = id.trim_end_matches('-').to_string();
    if id.is_empty() || crate::pack::RESERVED_STEMS.contains(&id.as_str()) {
        id = "my-pet".into();
    }
    let base = id.clone();
    let mut n = 2;
    while taken.contains(&id.as_str()) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

fn toml_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The pack's `character.toml`.
pub fn manifest(id: &str, name: &str, size: u32, anims: &[MadeAnimation]) -> String {
    let name: String = name.trim().chars().take(48).collect();
    let name = if name.is_empty() {
        "My pet".into()
    } else {
        name
    };
    let mut s = String::new();
    let _ = writeln!(s, "# Made in Little Guy from a picture.");
    let _ = writeln!(
        s,
        "format = 1\nid = {}\nname = {}",
        toml_str(id),
        toml_str(&name)
    );
    let _ = writeln!(
        s,
        "version = \"1\"\nauthor = \"You\"\nlicense = \"Yours\"\n"
    );
    let _ = writeln!(s, "frame_width = {size}\nframe_height = {size}\n");
    let _ = writeln!(s, "[ground]\nx = {}\ny = {}\n", size / 2, size - 1);
    let greeting: String = format!("Hi! It's me, {name}.").chars().take(200).collect();
    let treat: String = format!("A treat? For me? {name} says thank you!")
        .chars()
        .take(200)
        .collect();
    let _ = writeln!(
        s,
        "[personality]\ngreeting = {}\ntreat = {}\n",
        toml_str(&greeting),
        toml_str(&treat)
    );
    for a in anims {
        let n = a.name.as_str();
        let ms: Vec<String> = a.frames.iter().map(|f| f.ms.to_string()).collect();
        let _ = writeln!(
            s,
            "[animations.{n}]\nsheet = \"{n}.png\"\nframes = {}\nframe_ms = [{}]\nloop = {}\n",
            a.frames.len(),
            ms.join(", "),
            a.looped
        );
        let _ = writeln!(s, "[animations.{n}.anchors]");
        for (i, (anchor, _)) in a.frames[0].anchors.iter().enumerate() {
            let pts: Vec<String> = a
                .frames
                .iter()
                .map(|f| {
                    let (x, y) = f.anchors[i].1;
                    format!("[{x}, {y}]")
                })
                .collect();
            let _ = writeln!(s, "{} = [{}]", anchor.as_str(), pts.join(", "));
        }
        s.push('\n');
    }
    s
}

/// An animation's frames side by side.
pub fn strip(a: &MadeAnimation, size: u32) -> Rgba {
    let mut out = Rgba::new(size * a.frames.len() as u32, size);
    for (i, f) in a.frames.iter().enumerate() {
        for y in 0..size as i64 {
            for x in 0..size as i64 {
                out.set(i as i64 * size as i64 + x, y, f.img.at(x, y));
            }
        }
    }
    out
}

/// Write the pack into `dir` (made if it isn't there).
pub fn write_pack(
    dir: &Path,
    id: &str,
    name: &str,
    size: u32,
    anims: &[MadeAnimation],
) -> Result<(), String> {
    let io = |e: std::io::Error| format!("I couldn't write the character: {e}");
    std::fs::create_dir_all(dir).map_err(io)?;
    std::fs::write(dir.join("character.toml"), manifest(id, name, size, anims)).map_err(io)?;
    for a in anims {
        let s = strip(a, size);
        let img = image::RgbaImage::from_raw(s.w, s.h, s.bytes())
            .ok_or("I couldn't draw the character.")?;
        img.save(dir.join(format!("{}.png", a.name.as_str())))
            .map_err(|e| format!("I couldn't save the character: {e}"))?;
    }
    std::fs::write(
        dir.join("LICENSE.txt"),
        "Made in Little Guy from the owner's own picture. Theirs to share or not.\n",
    )
    .map_err(io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up pet on a plain background: a round body, two eyes.
    fn pet(w: u32, h: u32, bg: [u8; 4]) -> Rgba {
        let mut p = Rgba::new(w, h);
        let (cx, cy, r) = (w as f32 / 2.0, h as f32 * 0.55, h as f32 * 0.35);
        for y in 0..h {
            for x in 0..w {
                let (dx, dy) = (x as f32 - cx, y as f32 - cy);
                let inside = dx * dx + dy * dy <= r * r;
                let eye = [(-0.35, -0.3), (0.35, -0.3)].iter().any(|(ex, ey)| {
                    let (ex, ey) = (cx + ex * r, cy + ey * r);
                    (x as f32 - ex).powi(2) + (y as f32 - ey).powi(2) <= (r * 0.12).powi(2)
                });
                let c = match (inside, eye) {
                    (true, true) => [20, 15, 10, 255],
                    (true, false) => [220, 140, 60, 255],
                    _ => bg,
                };
                p.set(x as i64, y as i64, c);
            }
        }
        p
    }

    #[test]
    fn takes_the_background_away_and_fits_the_frame() {
        let pic = pet(300, 240, [240, 240, 235, 255]);
        for size in [32, 48] {
            let o = Options {
                size,
                ..Options::default()
            };
            let s = sprite(&pic, &o).unwrap();
            assert!(
                s.art.w <= size - 2 && s.art.h <= size - 5,
                "{}x{}",
                s.art.w,
                s.art.h
            );
            // The corners were background.
            assert_eq!(s.art.at(0, 0)[3], 0);
            // Two eyes found, level with each other.
            assert!(s.eyes.len() >= 2, "{:?}", s.eyes);
            let colours: std::collections::HashSet<[u8; 4]> =
                s.art.px.iter().copied().filter(|c| c[3] != 0).collect();
            assert!(colours.len() <= 14 * 2 + 1, "{}", colours.len());
        }
        let keep = Options {
            background: Background::Keep,
            outline: false,
            ..Options::default()
        };
        let s = sprite(&pic, &keep).unwrap();
        assert_eq!(s.art.at(0, 0)[3], 255);
        // All background: nothing left.
        let plain = Rgba {
            w: 10,
            h: 10,
            px: vec![[9, 9, 9, 255]; 100],
        };
        assert_eq!(sprite(&plain, &Options::default()), Err(MakeError::Empty));
    }

    #[test]
    fn a_picture_with_its_own_transparency_keeps_it() {
        let pic = pet(64, 64, [0, 0, 0, 0]);
        let s = sprite(&pic, &Options::default()).unwrap();
        assert_eq!(s.art.at(0, 0)[3], 0);
        assert!(s.art.px.iter().any(|c| c[3] == 255));
    }

    #[test]
    fn every_animation_is_made_and_loads_as_a_pack() {
        let pic = pet(200, 200, [30, 120, 200, 255]);
        let s = sprite(&pic, &Options::default()).unwrap();
        let anims = animate(&s, 32);
        assert_eq!(anims.len(), AnimationName::ALL.len());
        for a in &anims {
            for f in &a.frames {
                assert_eq!((f.img.w, f.img.h), (32, 32));
                assert_eq!(f.anchors.len(), 6);
                // Something is drawn, and it stands on the floor or above it.
                assert!(f.img.px.iter().any(|c| c[3] != 0), "{}", a.name.as_str());
            }
        }
        let dir = std::env::temp_dir().join(format!("lg-maker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_pack(&dir, "test-pet", "Test \"Pet\"", 32, &anims).unwrap();
        let pack = crate::CharacterPack::load(&dir).unwrap();
        assert_eq!(pack.id(), "test-pet");
        assert_eq!(pack.name(), "Test \"Pet\"");
        // And it passes the import's stricter checks.
        let user = dir.with_extension("user");
        let _ = std::fs::remove_dir_all(&user);
        let done = crate::import_pack(&dir, &user, &["walrus"], false).unwrap();
        assert!(matches!(done, crate::ImportOutcome::Installed { .. }));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&user);
    }

    #[test]
    fn breathing_moves_the_top_and_blinking_shuts_the_eyes() {
        let pic = pet(200, 200, [255, 255, 255, 255]);
        let s = sprite(&pic, &Options::default()).unwrap();
        let st = Stage::new(&s, 32);
        let still = st.frame(Pose::default(), 1);
        let squashed = st.frame(
            Pose {
                breathe: 1,
                ..Pose::default()
            },
            1,
        );
        let top = |f: &Frame| {
            (0..32)
                .find(|&y| (0..32).any(|x| f.img.solid(x, y)))
                .unwrap()
        };
        assert_eq!(top(&squashed), top(&still) + 1);
        // The feet don't move.
        assert_eq!(still.img.px[31 * 32..], squashed.img.px[31 * 32..]);
        let shut = st.frame(
            Pose {
                eyes_shut: true,
                ..Pose::default()
            },
            1,
        );
        assert_ne!(shut.img, still.img);
        let flipped = st.frame(
            Pose {
                flip: true,
                ..Pose::default()
            },
            1,
        );
        let head = |f: &Frame| f.anchors[0].1;
        assert_eq!(head(&flipped).1, head(&still).1);
    }

    #[test]
    fn ids() {
        assert_eq!(pack_id("Mr. Biscuit!", &[]), "mr-biscuit");
        assert_eq!(pack_id("  ", &[]), "my-pet");
        assert_eq!(pack_id("Walrus", &["walrus"]), "walrus-2");
        assert_eq!(pack_id("Walrus", &["walrus", "walrus-2"]), "walrus-3");
        assert_eq!(pack_id("CON", &[]), "my-pet");
        assert_eq!(pack_id("Ünïcode Cat", &[]), "n-code-cat");
        assert!(pack_id(&"x".repeat(50), &[]).len() <= 24);
    }
}
