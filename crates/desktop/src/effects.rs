//! What cheat codes do to how the character looks: plain changes to the
//! frame's pixels on their way to the window, so every character and
//! everything worn has them.

use littleguy_rewards::{Effect, CHEATS};

/// How often a moving one changes. Slow enough for disco's lights (every
/// [`DISCO_TICKS`]) to stay well under three flashes a second.
pub const TICK_MS: u64 = 120;
const DISCO_TICKS: u64 = 5;

/// How much bigger a big head is.
const HEAD: usize = 2;

/// The ones that are on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effects(Vec<Effect>);

impl Effects {
    /// From the codes [`Effects::codes`] gave; others are left out.
    pub fn from_codes(codes: &str) -> Self {
        let mut out = Effects::default();
        for c in CHEATS {
            if let (Some(e), true) = (c.effect(), codes.split(',').any(|s| s == c.code)) {
                out.set(e, true);
            }
        }
        out
    }

    /// For the settings: the codes of the ones that are on.
    pub fn codes(&self) -> String {
        let on = CHEATS
            .iter()
            .filter(|c| c.effect().is_some_and(|e| self.has(e)));
        on.map(|c| c.code).collect::<Vec<_>>().join(",")
    }

    pub fn has(&self, e: Effect) -> bool {
        self.0.contains(&e)
    }

    pub fn set(&mut self, e: Effect, on: bool) {
        // Not both at once.
        let other = match e {
            Effect::Giant => Some(Effect::Tiny),
            Effect::Tiny => Some(Effect::Giant),
            _ => None,
        };
        self.0.retain(|x| *x != e && !(on && Some(*x) == other));
        if on {
            self.0.push(e);
        }
    }

    /// Whether the picture changes on its own.
    pub fn moving(&self) -> bool {
        self.has(Effect::Rainbow) || self.has(Effect::Disco)
    }

    /// Whether the frame's pixels change at all.
    pub fn repaints(&self) -> bool {
        self.moving() || self.has(Effect::BigHead) || self.has(Effect::UpsideDown)
    }

    /// The whole-number pixel scale, from the usual one.
    pub fn scale(&self, usual: u32) -> u32 {
        if self.has(Effect::Giant) {
            (usual * 2).min(usual.max(16))
        } else if self.has(Effect::Tiny) {
            (usual / 2).max(1)
        } else {
            usual
        }
    }

    /// How far what stands `hat` pixels above the frame reaches now, with
    /// the neck `neck` pixels from the frame's top.
    pub fn headroom(&self, hat: u32, neck: Option<u32>) -> u32 {
        match neck {
            Some(n) if self.has(Effect::BigHead) => {
                // A head starts a few pixels down its frame.
                ((hat + n) * HEAD as u32).saturating_sub(n + 8)
            }
            _ => hat,
        }
    }

    /// How far a head this wide reaches past each side of a frame `w` wide.
    pub fn overhang(&self, w: u32) -> u32 {
        match self.has(Effect::BigHead) {
            true => w * 3 / 8,
            false => 0,
        }
    }

    /// Change `pic`. `neck` is where the head's middle and bottom are;
    /// `tick` is how many [`TICK_MS`] went by (0 for reduced motion).
    /// Returns the room it added left and above.
    pub fn paint(
        &self,
        pic: &mut Picture,
        neck: Option<(usize, usize)>,
        tick: u64,
        spare: &mut Vec<u8>,
    ) -> (usize, usize) {
        let mut room = (0, 0);
        if let (true, Some(n)) = (self.has(Effect::BigHead), neck) {
            room = pic.big_head(n, spare);
        }
        if self.has(Effect::UpsideDown) {
            pic.flip(spare);
        }
        if self.has(Effect::Disco) {
            // Not the colours' order: neighbours would look alike.
            const LIGHTS: [f32; 6] = [300.0, 180.0, 50.0, 220.0, 120.0, 0.0];
            let hue = LIGHTS[(tick / DISCO_TICKS % 6) as usize];
            let bands = if self.has(Effect::Rainbow) { 1.0 } else { 0.0 };
            pic.tint(hue, bands);
        } else if self.has(Effect::Rainbow) {
            pic.tint((tick % 30) as f32 * 12.0, 1.0);
        }
        room
    }
}

/// Straight RGBA8.
pub struct Picture<'a> {
    pub px: &'a mut Vec<u8>,
    pub w: usize,
    pub h: usize,
}

impl Picture<'_> {
    /// Everything above `neck` (the middle, and the first row below)
    /// [`HEAD`] times bigger, on a larger picture. Returns the room added
    /// left and above.
    fn big_head(&mut self, neck: (usize, usize), spare: &mut Vec<u8>) -> (usize, usize) {
        let (w, h) = (self.w, self.h);
        let (cx, ny) = (neck.0.min(w), neck.1.min(h));
        // The same for every frame, wherever its head is.
        let (left, top) = (w * (HEAD - 1), h * (HEAD - 1));
        let (tw, th) = (w + 2 * left, h + top);
        spare.clear();
        spare.resize(tw * th * 4, 0);
        for y in 0..th {
            for x in 0..tw {
                let from = if y >= top + ny {
                    // The body, as it was.
                    (x >= left && x < left + w).then(|| (x - left, y - top))
                } else {
                    let up = (top + ny - 1 - y) / HEAD;
                    let side = (x as i64 - (left + cx) as i64).div_euclid(HEAD as i64);
                    let sx = cx as i64 + side;
                    (up < ny && (0..w as i64).contains(&sx)).then(|| (sx as usize, ny - 1 - up))
                };
                if let Some((sx, sy)) = from {
                    let (i, o) = ((sy * w + sx) * 4, (y * tw + x) * 4);
                    spare[o..o + 4].copy_from_slice(&self.px[i..i + 4]);
                }
            }
        }
        std::mem::swap(self.px, spare);
        (self.w, self.h) = (tw, th);
        (left, top)
    }

    /// Upside down, standing on what was its top.
    fn flip(&mut self, spare: &mut Vec<u8>) {
        let row = self.w * 4;
        let blank = |r: &&[u8]| r.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
        let top = self.px.chunks_exact(row).take_while(blank).count();
        spare.clear();
        spare.resize(top * row, 0);
        for r in self.px.chunks_exact(row).skip(top).rev() {
            spare.extend_from_slice(r);
        }
        std::mem::swap(self.px, spare);
    }

    /// Every colour turned to `hue` (degrees), and to the next ones going
    /// down, `bands` times round. Light stays light and dark dark.
    fn tint(&mut self, hue: f32, bands: f32) {
        let h = self.h.max(1) as f32;
        for (y, row) in self.px.chunks_exact_mut(self.w * 4).enumerate() {
            let hue = hue + bands * 360.0 * y as f32 / h;
            for p in row.as_chunks_mut::<4>().0 {
                if p[3] == 0 {
                    continue;
                }
                let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
                let l = (f32::from(hi) + f32::from(lo)) / 510.0;
                [p[0], p[1], p[2]] = hsl(hue, 0.75, l.min(0.88));
            }
        }
    }
}

pub fn hsl(hue: f32, s: f32, l: f32) -> [u8; 3] {
    let a = s * l.min(1.0 - l);
    let channel = |n: f32| {
        let k = (n + hue / 30.0).rem_euclid(12.0);
        let v = l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0);
        (v * 255.0).round() as u8
    };
    [channel(0.0), channel(8.0), channel(4.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_on() -> Effects {
        let mut e = Effects::default();
        for c in CHEATS {
            if let Some(x) = c.effect() {
                e.set(x, true);
            }
        }
        e
    }

    #[test]
    fn what_is_on_is_kept_as_codes() {
        let mut e = Effects::default();
        assert_eq!(e.codes(), "");
        e.set(Effect::Disco, true);
        e.set(Effect::Giant, true);
        assert_eq!(Effects::from_codes(&e.codes()).codes(), e.codes());
        assert_eq!(e.codes(), "BIGGUY,DISCO");
        // Codes that give something, and unknown ones, are not effects.
        let odd = Effects::from_codes("ROSEBUD,WHAT,,DISCO");
        assert_eq!(odd.codes(), "DISCO");
    }

    #[test]
    fn giant_and_tiny_take_turns() {
        let mut e = Effects::default();
        assert_eq!(e.scale(3), 3);
        e.set(Effect::Giant, true);
        assert_eq!((e.scale(3), e.scale(16)), (6, 16));
        e.set(Effect::Tiny, true);
        assert!(!e.has(Effect::Giant));
        assert_eq!((e.scale(1), e.scale(3), e.scale(6)), (1, 1, 3));
        e.set(Effect::Tiny, false);
        assert!(!e.has(Effect::Giant));
        assert_eq!(
            all_on().0.len(),
            CHEATS.iter().filter(|c| c.effect().is_some()).count() - 1
        );
    }

    #[test]
    fn upside_down_stands_on_its_head() {
        // One column: blank, red, green.
        let mut px = vec![0, 0, 0, 0, 255, 0, 0, 255, 0, 255, 0, 255];
        let mut pic = Picture {
            px: &mut px,
            w: 1,
            h: 3,
        };
        pic.flip(&mut Vec::new());
        assert_eq!(px, [0, 0, 0, 0, 0, 255, 0, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn a_big_head_doubles_and_the_body_stays() {
        // Two columns, three rows; the neck is below the first row.
        let mut px = Vec::new();
        for v in [1u8, 2, 3, 4, 5, 6] {
            px.extend([v, v, v, 255]);
        }
        let mut pic = Picture {
            px: &mut px,
            w: 2,
            h: 3,
        };
        let room = pic.big_head((1, 1), &mut Vec::new());
        assert_eq!((room, pic.w, pic.h), ((2, 3), 6, 6));
        let at = |x: usize, y: usize| px[(y * 6 + x) * 4];
        let rows: Vec<Vec<u8>> = (0..6).map(|y| (0..6).map(|x| at(x, y)).collect()).collect();
        assert_eq!(rows[1], [0; 6]);
        assert_eq!(rows[2], [0, 1, 1, 2, 2, 0]);
        assert_eq!(rows[3], rows[2]);
        assert_eq!(rows[4], [0, 0, 3, 4, 0, 0]);
        assert_eq!(rows[5], [0, 0, 5, 6, 0, 0]);
    }

    #[test]
    fn tints_keep_what_is_clear_clear_and_outlines_dark() {
        let mut px = vec![9, 9, 9, 0, 30, 27, 36, 255, 200, 200, 200, 255];
        let mut pic = Picture {
            px: &mut px,
            w: 3,
            h: 1,
        };
        pic.tint(0.0, 0.0);
        assert_eq!(px[..4], [9, 9, 9, 0]);
        assert!(px[4] < 60 && px[5] < 40);
        assert!(px[8] > px[9] && px[9] == px[10]);
        assert_eq!(hsl(0.0, 1.0, 0.5), [255, 0, 0]);
        assert_eq!(hsl(120.0, 1.0, 0.5), [0, 255, 0]);
        assert_eq!(hsl(600.0, 1.0, 0.5), [0, 0, 255]);
    }

    #[test]
    fn everything_at_once_keeps_the_picture_whole() {
        let e = all_on();
        let (mut px, mut spare) = (vec![128; 4 * 4 * 4], Vec::new());
        for tick in 0..40 {
            px.resize(4 * 4 * 4, 128);
            let mut pic = Picture {
                px: &mut px,
                w: 4,
                h: 4,
            };
            let room = e.paint(&mut pic, Some((2, 2)), tick, &mut spare);
            assert_eq!((room, pic.w, pic.h), ((4, 4), 12, 8));
            assert_eq!(pic.px.len(), 12 * 8 * 4);
        }
    }
}
