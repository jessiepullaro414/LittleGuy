//! Wardrobe compositing: draws worn items over a frame at the frame's own
//! anchors, so items follow the character through every animation.
//!
//! Build an [`Outfit`] once per (pack, worn items) change; then each time
//! the frame changes call [`Outfit::compose_into`] with a buffer the caller
//! keeps. After the buffer has grown once nothing is allocated per frame.

use crate::item::{Item, Slot};
use crate::pack::{AnchorName, Animation, AnimationName, CharacterPack};

/// Extra transparent space around the frame, in frame pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Margins {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Margins {
    pub const ZERO: Margins = Margins {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
}

#[derive(Debug, Clone)]
struct Layer {
    slot: Slot,
    anchor: AnchorName,
    /// Offset from the anchor to the drawing's top-left (nudge - pivot).
    dx: i32,
    dy: i32,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    /// Frame colours that stay in front of this layer.
    in_front: Vec<[u8; 3]>,
}

/// The items one character wears, resolved for one pack and sorted in draw
/// order. Cheap to build (copies a few hundred bytes per item).
#[derive(Debug, Clone, Default)]
pub struct Outfit {
    layers: Vec<Layer>,
}

impl Outfit {
    /// Nothing worn.
    pub fn empty() -> Outfit {
        Outfit::default()
    }

    /// Resolves `items` for the pack `pack_id` (its per-pack drawing and
    /// nudge). If two items share a slot the later one wins.
    pub fn new(pack_id: &str, items: &[&Item]) -> Outfit {
        let mut layers: Vec<Layer> = Vec::with_capacity(items.len());
        for item in items {
            let (art, (ox, oy)) = item.fit_for(pack_id);
            let layer = Layer {
                slot: item.slot,
                anchor: item.anchor,
                dx: ox - art.pivot.0,
                dy: oy - art.pivot.1,
                width: art.width,
                height: art.height,
                rgba: art.rgba.clone(),
                in_front: item.in_front_for(pack_id).to_vec(),
            };
            match layers.iter_mut().find(|l| l.slot == item.slot) {
                Some(l) => *l = layer,
                None => layers.push(layer),
            }
        }
        layers.sort_by_key(|l| l.slot.z());
        Outfit { layers }
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// How far the items reach outside the frame over every frame of every
    /// animation of `pack`. Pass it to [`Outfit::compose_padded_into`] (and
    /// grow the window by it) to show tall hats whole instead of clipped.
    pub fn margins(&self, pack: &CharacterPack) -> Margins {
        let names: Vec<AnimationName> = pack.defined().into_iter().collect();
        self.reach(pack, &names, |_| true)
    }

    /// How far what is worn reaches above the frame at rest, leaving out
    /// what is on the back (a balloon is beside the head, not on it).
    pub fn hat_height(&self, pack: &CharacterPack) -> u32 {
        let reach = self.reach(pack, &[AnimationName::Idle], |s| s != Slot::Back);
        reach.top
    }

    fn reach(
        &self,
        pack: &CharacterPack,
        names: &[AnimationName],
        counts: impl Fn(Slot) -> bool,
    ) -> Margins {
        let (fw, fh) = pack.frame_size();
        let (fw, fh) = (fw as i64, fh as i64);
        let mut m = Margins::ZERO;
        for &name in names {
            let anim = pack.animation(name);
            for l in self.layers.iter().filter(|l| counts(l.slot)) {
                let Some(points) = anim.anchors.get(&l.anchor) else {
                    continue;
                };
                for &(ax, ay) in points {
                    let x0 = ax as i64 + l.dx as i64;
                    let y0 = ay as i64 + l.dy as i64;
                    let (x1, y1) = (x0 + l.width as i64, y0 + l.height as i64);
                    let clamp = |v: i64| u32::try_from(v.max(0)).unwrap_or(u32::MAX);
                    m.left = m.left.max(clamp(-x0));
                    m.top = m.top.max(clamp(-y0));
                    m.right = m.right.max(clamp(x1 - fw));
                    m.bottom = m.bottom.max(clamp(y1 - fh));
                }
            }
        }
        m
    }

    /// Writes frame `index` of `anim` with the outfit drawn on it into
    /// `out` (straight RGBA8, the frame's size; items are clipped to it).
    /// Anchors come from that frame, so items follow sleep, dance and drag.
    /// An anchor the animation does not define means that item is not drawn.
    pub fn compose_into(&self, anim: &Animation, index: usize, out: &mut Vec<u8>) {
        self.compose_padded_into(anim, index, Margins::ZERO, out);
    }

    /// Like [`Outfit::compose_into`] on a larger canvas: the frame is placed
    /// `pad.left`, `pad.top` from the top-left of a
    /// `(w + left + right) x (h + top + bottom)` transparent canvas.
    pub fn compose_padded_into(
        &self,
        anim: &Animation,
        index: usize,
        pad: Margins,
        out: &mut Vec<u8>,
    ) {
        out.clear();
        let Some(frame) = anim.frames.get(index).or_else(|| anim.frames.last()) else {
            return;
        };
        let index = index.min(anim.frames.len() - 1);
        let (fw, fh) = (frame.width as usize, frame.height as usize);
        let cw = fw + pad.left as usize + pad.right as usize;
        let ch = fh + pad.top as usize + pad.bottom as usize;
        let base = Base {
            rgba: &frame.rgba,
            width: fw,
            height: fh,
            left: pad.left as i64,
            top: pad.top as i64,
        };
        let whole = Pixels {
            rgba: &frame.rgba,
            width: fw as i64,
            height: fh as i64,
        };
        let behind = self.layers.iter().filter(|l| l.slot == Slot::Back).count();
        if pad == Margins::ZERO && behind == 0 {
            out.extend_from_slice(&frame.rgba);
        } else {
            out.resize(cw * ch * 4, 0);
            if behind == 0 {
                blend(out, cw, ch, &whole, base.left, base.top, |_, _| false);
            }
        }
        // The layers are in draw order: those behind the character first.
        for (i, l) in self.layers.iter().enumerate() {
            let anchor = anim.anchors.get(&l.anchor).and_then(|p| p.get(index));
            if let Some(&(ax, ay)) = anchor {
                let x0 = ax as i64 + l.dx as i64 + base.left;
                let y0 = ay as i64 + l.dy as i64 + base.top;
                let art = Pixels {
                    rgba: &l.rgba,
                    width: l.width as i64,
                    height: l.height as i64,
                };
                blend(out, cw, ch, &art, x0, y0, |x, y| {
                    base.keeps(x, y, &l.in_front)
                });
            }
            if i + 1 == behind {
                blend(out, cw, ch, &whole, base.left, base.top, |_, _| false);
            }
        }
    }
}

/// The bare frame and where it sits on the canvas, for `in_front` colours.
struct Base<'a> {
    rgba: &'a [u8],
    width: usize,
    height: usize,
    left: i64,
    top: i64,
}

impl Base<'_> {
    /// True if the frame's own pixel at canvas (x, y) is one of `colours`.
    fn keeps(&self, x: i64, y: i64, colours: &[[u8; 3]]) -> bool {
        let (fx, fy) = (x - self.left, y - self.top);
        if colours.is_empty() || fx < 0 || fy < 0 {
            return false;
        }
        let (fx, fy) = (fx as usize, fy as usize);
        if fx >= self.width || fy >= self.height {
            return false;
        }
        let i = (fy * self.width + fx) * 4;
        let p = &self.rgba[i..i + 4];
        p[3] != 0 && colours.iter().any(|c| c[..] == p[..3])
    }
}

/// A straight RGBA8 picture.
struct Pixels<'a> {
    rgba: &'a [u8],
    width: i64,
    height: i64,
}

/// Straight-alpha "over" of `art` at `x0, y0`, clipped to the canvas,
/// leaving alone the canvas pixels that `skip`.
fn blend(
    out: &mut [u8],
    cw: usize,
    ch: usize,
    art: &Pixels<'_>,
    x0: i64,
    y0: i64,
    skip: impl Fn(i64, i64) -> bool,
) {
    let ys = (-y0).max(0);
    let ye = art.height.min(ch as i64 - y0);
    let xs = (-x0).max(0);
    let xe = art.width.min(cw as i64 - x0);
    for sy in ys..ye {
        let dy = (y0 + sy) as usize;
        for sx in xs..xe {
            let s = ((sy * art.width + sx) * 4) as usize;
            let src = &art.rgba[s..s + 4];
            if src[3] == 0 || skip(x0 + sx, y0 + sy) {
                continue;
            }
            let d = (dy * cw + (x0 + sx) as usize) * 4;
            if src[3] == 255 {
                out[d..d + 4].copy_from_slice(src);
                continue;
            }
            let (sa, da) = (src[3] as u32, out[d + 3] as u32);
            let rest = da * (255 - sa) / 255;
            let oa = sa + rest;
            for c in 0..3 {
                let v = (src[c] as u32 * sa + out[d + c] as u32 * rest) / oa;
                out[d + c] = v as u8;
            }
            out[d + 3] = oa as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{Fit, ItemArt};
    use crate::pack::Frame;
    use std::collections::BTreeMap;

    const R: [u8; 4] = [255, 0, 0, 255];
    const G: [u8; 4] = [0, 255, 0, 255];
    const B: [u8; 4] = [0, 0, 255, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];

    fn anim(w: u32, h: u32, head: &[(u32, u32)]) -> Animation {
        let frame = Frame {
            width: w,
            height: h,
            rgba: [9, 9, 9, 255].repeat((w * h) as usize),
        };
        let mut anchors = BTreeMap::new();
        anchors.insert(AnchorName::Head, head.to_vec());
        Animation {
            frames: vec![frame; head.len()],
            frame_ms: vec![100; head.len()],
            looping: true,
            anchors,
        }
    }

    fn item(id: &str, slot: Slot, w: u32, h: u32, px: [u8; 4], pivot: (i32, i32)) -> Item {
        Item {
            id: id.into(),
            name: id.into(),
            slot,
            anchor: AnchorName::Head,
            art: ItemArt {
                width: w,
                height: h,
                rgba: px.repeat((w * h) as usize),
                pivot,
            },
            fits: BTreeMap::new(),
        }
    }

    fn px(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * w + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn item_follows_the_frames_anchor() {
        let a = anim(8, 8, &[(2, 2), (5, 6)]);
        let hat = item("hat", Slot::Head, 2, 1, R, (0, 0));
        let o = Outfit::new("p", &[&hat]);
        let mut out = Vec::new();
        o.compose_into(&a, 0, &mut out);
        assert_eq!(out.len(), 8 * 8 * 4);
        assert_eq!(px(&out, 8, 2, 2), R);
        assert_eq!(px(&out, 8, 3, 2), R);
        assert_eq!(px(&out, 8, 5, 6), [9, 9, 9, 255]);
        o.compose_into(&a, 1, &mut out);
        assert_eq!(px(&out, 8, 5, 6), R);
        assert_eq!(px(&out, 8, 2, 2), [9, 9, 9, 255]);
    }

    #[test]
    fn pivot_and_pack_nudge_and_variant() {
        let a = anim(8, 8, &[(4, 4)]);
        let mut hat = item("hat", Slot::Head, 3, 3, R, (1, 2));
        let mut out = Vec::new();
        Outfit::new("p", &[&hat]).compose_into(&a, 0, &mut out);
        // pivot (1,2) on (4,4): top-left at (3,2).
        assert_eq!(px(&out, 8, 3, 2), R);
        assert_eq!(px(&out, 8, 5, 4), R);
        assert_eq!(px(&out, 8, 2, 2), [9, 9, 9, 255]);
        hat.fits.insert(
            "dog".into(),
            Fit {
                offset: (1, -1),
                art: Some(ItemArt {
                    width: 1,
                    height: 1,
                    rgba: G.to_vec(),
                    pivot: (0, 0),
                }),
                in_front: Vec::new(),
            },
        );
        Outfit::new("dog", &[&hat]).compose_into(&a, 0, &mut out);
        assert_eq!(px(&out, 8, 5, 3), G);
        assert_eq!(px(&out, 8, 3, 2), [9, 9, 9, 255]);
        // Other packs still get the base drawing.
        Outfit::new("cat", &[&hat]).compose_into(&a, 0, &mut out);
        assert_eq!(px(&out, 8, 3, 2), R);
    }

    #[test]
    fn clips_at_every_edge() {
        let a = anim(4, 4, &[(0, 0), (3, 3)]);
        let big = item("big", Slot::Head, 6, 6, R, (3, 3));
        let o = Outfit::new("p", &[&big]);
        let mut out = Vec::new();
        o.compose_into(&a, 0, &mut out);
        assert_eq!(out.len(), 4 * 4 * 4);
        assert_eq!(px(&out, 4, 0, 0), R);
        assert_eq!(px(&out, 4, 2, 2), R);
        assert_eq!(px(&out, 4, 3, 3), [9, 9, 9, 255]);
        o.compose_into(&a, 1, &mut out);
        assert_eq!(px(&out, 4, 0, 0), R);
        assert_eq!(px(&out, 4, 3, 3), R);
    }

    #[test]
    fn z_order_and_one_item_per_slot() {
        let a = anim(4, 4, &[(0, 0)]);
        let hat = item("hat", Slot::Head, 1, 1, R, (0, 0));
        let scarf = item("scarf", Slot::Waist, 1, 1, G, (0, 0));
        let prop = item("prop", Slot::Feet, 1, 1, B, (0, 0));
        let mut out = Vec::new();
        // Head draws over waist whatever the input order.
        Outfit::new("p", &[&hat, &scarf]).compose_into(&a, 0, &mut out);
        assert_eq!(px(&out, 4, 0, 0), R);
        // Feet draws over head.
        Outfit::new("p", &[&prop, &hat]).compose_into(&a, 0, &mut out);
        assert_eq!(px(&out, 4, 0, 0), B);
        // The later item in the same slot replaces the earlier.
        let hat2 = item("hat2", Slot::Head, 1, 1, G, (0, 0));
        let o = Outfit::new("p", &[&hat, &hat2]);
        o.compose_into(&a, 0, &mut out);
        assert_eq!(px(&out, 4, 0, 0), G);
        assert_eq!(o.layers.len(), 1);
    }

    #[test]
    fn a_sweater_goes_under_neckwear() {
        let a = anim(4, 4, &[(0, 0)]);
        let sweater = item("sweater", Slot::Body, 1, 1, B, (0, 0));
        let scarf = item("scarf", Slot::Waist, 1, 1, G, (0, 0));
        let mut out = Vec::new();
        Outfit::new("p", &[&scarf, &sweater]).compose_into(&a, 0, &mut out);
        assert_eq!(px(&out, 4, 0, 0), G);
    }

    #[test]
    fn a_cape_goes_behind_the_character() {
        // A frame with a hole at (0,0).
        let mut a = anim(2, 1, &[(0, 0)]);
        a.frames[0].rgba[..4].copy_from_slice(&CLEAR);
        let cape = item("cape", Slot::Back, 3, 1, R, (0, 0));
        let hat = item("hat", Slot::Head, 1, 1, G, (-1, 0));
        let mut out = Vec::new();
        Outfit::new("p", &[&cape]).compose_into(&a, 0, &mut out);
        assert_eq!(px(&out, 2, 0, 0), R, "through the hole");
        assert_eq!(px(&out, 2, 1, 0), [9, 9, 9, 255], "behind the body");
        // Past the frame's edge, with something else on top.
        let pad = Margins {
            right: 1,
            ..Margins::ZERO
        };
        Outfit::new("p", &[&hat, &cape]).compose_padded_into(&a, 0, pad, &mut out);
        assert_eq!(px(&out, 3, 0, 0), R);
        assert_eq!(px(&out, 3, 1, 0), G);
        assert_eq!(px(&out, 3, 2, 0), R);
    }

    #[test]
    fn in_front_colours_of_the_frame_stay_on_top() {
        // A frame with one outline pixel (1,0) and one laptop pixel (2,0).
        let mut a = anim(4, 1, &[(0, 0)]);
        let f = &mut a.frames[0].rgba;
        f[4..8].copy_from_slice(&[1, 1, 1, 255]);
        f[8..12].copy_from_slice(&[2, 2, 2, 255]);
        let mut sweater = item("sweater", Slot::Body, 4, 1, R, (0, 0));
        sweater.fits.insert(
            "p".into(),
            Fit {
                in_front: vec![[1, 1, 1], [2, 2, 2]],
                ..Fit::default()
            },
        );
        let mut out = Vec::new();
        Outfit::new("p", &[&sweater]).compose_into(&a, 0, &mut out);
        assert_eq!(px(&out, 4, 0, 0), R);
        assert_eq!(px(&out, 4, 1, 0), [1, 1, 1, 255]);
        assert_eq!(px(&out, 4, 2, 0), [2, 2, 2, 255]);
        assert_eq!(px(&out, 4, 3, 0), R);
        // Other packs get no exceptions; padding keeps the frame's own pixels.
        Outfit::new("q", &[&sweater]).compose_into(&a, 0, &mut out);
        assert_eq!(px(&out, 4, 1, 0), R);
        let pad = Margins {
            left: 1,
            top: 1,
            right: 0,
            bottom: 0,
        };
        Outfit::new("p", &[&sweater]).compose_padded_into(&a, 0, pad, &mut out);
        assert_eq!(px(&out, 5, 2, 1), [1, 1, 1, 255]);
        assert_eq!(px(&out, 5, 1, 1), R);
    }

    #[test]
    fn transparent_pixels_keep_the_frame_and_alpha_blends() {
        let a = anim(2, 1, &[(0, 0)]);
        let mut it = item("x", Slot::Head, 2, 1, CLEAR, (0, 0));
        it.art.rgba[0..4].copy_from_slice(&[255, 255, 255, 128]);
        let mut out = Vec::new();
        Outfit::new("p", &[&it]).compose_into(&a, 0, &mut out);
        assert_eq!(px(&out, 2, 1, 0), [9, 9, 9, 255]);
        let p = px(&out, 2, 0, 0);
        assert_eq!(p[3], 255);
        assert!((130..=134).contains(&p[0]), "{p:?}");
    }

    #[test]
    fn missing_anchor_draws_nothing_and_empty_outfit_copies() {
        let mut a = anim(2, 2, &[(0, 0)]);
        a.anchors.clear();
        let hat = item("hat", Slot::Head, 1, 1, R, (0, 0));
        let mut out = vec![1, 2, 3];
        Outfit::new("p", &[&hat]).compose_into(&a, 0, &mut out);
        assert_eq!(out, a.frames[0].rgba);
        Outfit::empty().compose_into(&a, 0, &mut out);
        assert_eq!(out, a.frames[0].rgba);
        // Index past the end uses the last frame, never panics.
        Outfit::new("p", &[&hat]).compose_into(&a, 99, &mut out);
        assert_eq!(out, a.frames[0].rgba);
    }

    #[test]
    fn padded_canvas_places_frame_and_shows_overhang() {
        let a = anim(2, 2, &[(1, 0)]);
        let hat = item("hat", Slot::Head, 1, 2, R, (0, 2));
        let o = Outfit::new("p", &[&hat]);
        let pad = Margins {
            left: 1,
            top: 2,
            right: 0,
            bottom: 0,
        };
        let mut out = Vec::new();
        o.compose_padded_into(&a, 0, pad, &mut out);
        assert_eq!(out.len(), 3 * 4 * 4);
        assert_eq!(px(&out, 3, 0, 0), CLEAR);
        assert_eq!(px(&out, 3, 2, 0), R);
        assert_eq!(px(&out, 3, 2, 1), R);
        assert_eq!(px(&out, 3, 1, 2), [9, 9, 9, 255]);
        assert_eq!(px(&out, 3, 0, 2), CLEAR);
    }

    #[test]
    fn reuses_the_buffer() {
        let a = anim(8, 8, &[(2, 2)]);
        let hat = item("hat", Slot::Head, 2, 2, R, (0, 0));
        let o = Outfit::new("p", &[&hat]);
        let mut out = Vec::new();
        o.compose_into(&a, 0, &mut out);
        let (ptr, cap) = (out.as_ptr(), out.capacity());
        for _ in 0..10 {
            o.compose_into(&a, 0, &mut out);
        }
        assert_eq!((out.as_ptr(), out.capacity()), (ptr, cap));
    }
}
