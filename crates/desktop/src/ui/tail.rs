//! The bubble's tail, rasterised by hand into premultiplied BGRA pixels.
//!
//! The same pixels go to the layered tail window (UpdateLayeredWindow) and into
//! the snapshot, so both look identical. No GPU or WIC is needed for a shape this
//! small: 4x4 supersampled coverage, a 1 px inner border that continues the DWM
//! window border, and a short soft shadow that always falls downwards.
//!
//! The shape is drawn once in a canonical orientation (on the panel's bottom
//! edge, leaning right) and mirrored for the other edge or lean.

use crate::geometry::{TailEdge, TailSize};

/// Tail size in DIP: base width on the panel's edge and height away from it.
pub const BASE_W: f32 = 18.0;
pub const HEIGHT: f32 = 12.0;
/// How far the tip sits beyond the far end of the base (DIP).
pub const LEAN: f32 = 3.0;
/// Keep the base this far from the panel's sides (DWM corner radius + a little).
pub const CORNER: f32 = 14.0;
/// Shadow padding around the shape (DIP).
const PAD: f32 = 4.0;

/// The tail's size in physical pixels for a DPI scale, for `geometry::anchor_bubble`.
pub fn size_px(scale: f32) -> TailSize {
    let px = |v: f32| (v * scale).round() as i32;
    TailSize {
        base_w: px(BASE_W),
        height: px(HEIGHT),
        lean: px(LEAN),
        corner: px(CORNER),
    }
}

pub struct TailBitmap {
    pub width: i32,
    pub height: i32,
    /// Premultiplied BGRA, top-down.
    pub pixels: Vec<u32>,
    /// The tip's x in the bitmap (px). Place the bitmap so this column sits at
    /// the placement's `tail_offset_from_left`.
    pub tip_x: i32,
}

impl TailBitmap {
    /// Screen position of the bitmap's top-left for a panel rect (px) and the tip's
    /// offset from the panel's left edge. The row that touches the panel overlaps
    /// the panel's outermost pixel row, where DWM draws its border, so the tail
    /// joins the bubble without a seam.
    pub fn origin(&self, edge: TailEdge, panel: (i32, i32, i32, i32), tip: i32) -> (i32, i32) {
        let (left, top, _right, bottom) = panel;
        let x = left + tip - self.tip_x;
        let y = match edge {
            TailEdge::Bottom => bottom - 1,
            TailEdge::Top => top - (self.height - 1),
        };
        (x, y)
    }
}

/// Outline in DIP, base-left at (0,0), y away from the panel. The base is open
/// (it joins the panel).
fn outline() -> Vec<(f32, f32)> {
    // Left edge: a concave curve from the base's left end to the tip, right edge
    // nearly straight, so the tail leans towards the right.
    let tip = (BASE_W + LEAN, HEIGHT);
    let mut pts = Vec::new();
    let quad = |p0: (f32, f32), c: (f32, f32), p1: (f32, f32), t: f32| {
        let u = 1.0 - t;
        (
            u * u * p0.0 + 2.0 * u * t * c.0 + t * t * p1.0,
            u * u * p0.1 + 2.0 * u * t * c.1 + t * t * p1.1,
        )
    };
    let n = 24;
    for i in 0..=n {
        pts.push(quad((0.0, 0.0), (10.0, 4.5), tip, i as f32 / n as f32));
    }
    for i in 1..=n {
        pts.push(quad(
            tip,
            (BASE_W + 1.2, 6.0),
            (BASE_W, 0.0),
            i as f32 / n as f32,
        ));
    }
    pts
}

fn inside(poly: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut c = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            c = !c;
        }
        j = i;
    }
    c
}

/// Distance from (x,y) to the open polyline (the curved sides, not the base).
fn edge_dist(poly: &[(f32, f32)], x: f32, y: f32) -> f32 {
    let mut best = f32::MAX;
    for w in poly.windows(2) {
        let (ax, ay) = w[0];
        let (bx, by) = w[1];
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((x - ax) * dx + (y - ay) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (px, py) = (ax + t * dx - x, ay + t * dy - y);
        best = best.min((px * px + py * py).sqrt());
    }
    best
}

fn premul(rgb: u32, a: f32) -> [f32; 4] {
    let r = ((rgb >> 16) & 0xff) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xff) as f32 / 255.0;
    let b = (rgb & 0xff) as f32 / 255.0;
    [b * a, g * a, r * a, a]
}

/// Render the tail at `scale` px per DIP. `fill` is the panel colour, `border`
/// the DWM border colour (0xRRGGBB).
pub fn render(
    scale: f32,
    fill: u32,
    border: u32,
    shadow_alpha: f32,
    edge: TailEdge,
    leans_right: bool,
) -> TailBitmap {
    let poly = outline();
    let pad = (PAD * scale).ceil() as i32;
    let shape_w = ((BASE_W + LEAN) * scale).ceil() as i32 + 1;
    let shape_h = (HEIGHT * scale).ceil() as i32 + 1;
    let width = shape_w + 2 * pad;
    // Canonical row 0 overlaps the panel's outermost pixel row (DWM's border).
    let height = 1 + shape_h + pad;
    let fill_c = premul(fill, 1.0);
    let border_c = premul(border, 1.0);
    let bw = 1.0 / scale; // 1 physical px, in DIP
    let flip_y = edge == TailEdge::Top;
    // The shadow falls down the screen: away from the panel under a bottom tail,
    // towards it (and mostly hidden by the shape) over a top tail.
    let shadow_dy = if flip_y { 1.0 } else { -1.0 };
    let mut pixels = vec![0u32; (width * height) as usize];
    const SS: i32 = 4;
    for py in 0..height {
        for px in 0..width {
            let mut acc = [0f32; 4];
            let mut covered = 0;
            for sy in 0..SS {
                for sx in 0..SS {
                    // DIP coordinates of the subsample; row 0 sits 1 px inside the panel.
                    let x = ((px - pad) as f32 + (sx as f32 + 0.5) / SS as f32) / scale;
                    let y = ((py - 1) as f32 + (sy as f32 + 0.5) / SS as f32) / scale;
                    let in_shape = if y < 0.0 {
                        (0.0..=BASE_W).contains(&x)
                    } else {
                        inside(&poly, x, y)
                    };
                    if in_shape {
                        let c = if y >= 0.0 && edge_dist(&poly, x, y) < bw {
                            border_c
                        } else {
                            fill_c
                        };
                        for k in 0..4 {
                            acc[k] += c[k];
                        }
                        covered += 1;
                    }
                }
            }
            let n = (SS * SS) as f32;
            let mut c = acc.map(|v| v / n);
            if covered < SS * SS && py > 0 {
                // Soft shadow under the uncovered part, offset 1 DIP down the screen.
                let x = ((px - pad) as f32 + 0.5) / scale;
                let y = ((py - 1) as f32 + 0.5) / scale + shadow_dy;
                let d = if y < 0.0 {
                    f32::MAX
                } else if inside(&poly, x, y) {
                    0.0
                } else {
                    edge_dist(&poly, x, y)
                };
                let r = PAD;
                if d < r {
                    let s = shadow_alpha * (1.0 - d / r).powi(2) * (1.0 - c[3]);
                    c[3] += s; // black: colour channels stay, alpha grows
                }
            }
            let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            let (ox, oy) = (
                if leans_right { px } else { width - 1 - px },
                if flip_y { height - 1 - py } else { py },
            );
            pixels[(oy * width + ox) as usize] =
                (to8(c[3]) << 24) | (to8(c[2]) << 16) | (to8(c[1]) << 8) | to8(c[0]);
        }
    }
    let tip = pad + ((BASE_W + LEAN) * scale).round() as i32;
    TailBitmap {
        width,
        height,
        pixels,
        tip_x: if leans_right { tip } else { width - 1 - tip },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(t: &TailBitmap, x: i32, y: i32) -> u32 {
        t.pixels[(y * t.width + x) as usize] >> 24
    }

    /// Column of the middle of the base in a bitmap.
    fn base_mid(t: &TailBitmap, leans_right: bool, scale: f32) -> i32 {
        let back = ((LEAN + BASE_W / 2.0) * scale).round() as i32;
        if leans_right {
            t.tip_x - back
        } else {
            t.tip_x + back
        }
    }

    #[test]
    fn bottom_tail_is_opaque_at_the_base_and_clear_in_the_far_corners() {
        let t = render(1.5, 0xffffff, 0xcccccc, 0.12, TailEdge::Bottom, true);
        assert_eq!(alpha(&t, base_mid(&t, true, 1.5), 0), 255);
        assert_eq!(alpha(&t, 0, t.height - 1), 0);
        assert_eq!(alpha(&t, t.width - 1, 0), 0);
        // Near the tip's row, only the columns just left of tip_x are covered.
        let row = (HEIGHT * 1.5) as i32 - 1;
        assert!((t.tip_x - 4..=t.tip_x).any(|x| alpha(&t, x, row) > 128));
        assert!(alpha(&t, t.tip_x - 12, row) < 128);
    }

    #[test]
    fn top_tail_is_the_vertical_mirror() {
        let up = render(2.0, 0xffffff, 0xcccccc, 0.0, TailEdge::Top, true);
        let down = render(2.0, 0xffffff, 0xcccccc, 0.0, TailEdge::Bottom, true);
        assert_eq!(
            (up.width, up.height, up.tip_x),
            (down.width, down.height, down.tip_x)
        );
        // Without a shadow the two are exact mirrors.
        for y in 0..up.height {
            for x in 0..up.width {
                assert_eq!(
                    up.pixels[(y * up.width + x) as usize],
                    down.pixels[((up.height - 1 - y) * up.width + x) as usize]
                );
            }
        }
        // The base row (touching the panel) is the last one.
        assert_eq!(alpha(&up, base_mid(&up, true, 2.0), up.height - 1), 255);
        assert_eq!(alpha(&up, base_mid(&up, true, 2.0), 0), 0);
    }

    #[test]
    fn left_lean_is_the_horizontal_mirror() {
        let l = render(1.25, 0xffffff, 0xcccccc, 0.1, TailEdge::Bottom, false);
        let r = render(1.25, 0xffffff, 0xcccccc, 0.1, TailEdge::Bottom, true);
        assert_eq!(l.tip_x, l.width - 1 - r.tip_x);
        for y in 0..l.height {
            for x in 0..l.width {
                assert_eq!(
                    l.pixels[(y * l.width + x) as usize],
                    r.pixels[(y * r.width + (r.width - 1 - x)) as usize]
                );
            }
        }
    }

    #[test]
    fn origin_puts_the_tip_at_the_offset_and_overlaps_the_border_row() {
        let t = render(1.0, 0xffffff, 0xcccccc, 0.1, TailEdge::Bottom, true);
        let panel = (100, 50, 520, 598);
        let (x, y) = t.origin(TailEdge::Bottom, panel, 300);
        assert_eq!(x + t.tip_x, 400);
        assert_eq!(y, 597);
        let t = render(1.0, 0xffffff, 0xcccccc, 0.1, TailEdge::Top, false);
        let (x, y) = t.origin(TailEdge::Top, panel, 40);
        assert_eq!(x + t.tip_x, 140);
        assert_eq!(y + t.height - 1, 50);
    }

    #[test]
    fn size_px_scales_with_dpi() {
        assert_eq!(
            size_px(1.0),
            TailSize {
                base_w: 18,
                height: 12,
                lean: 3,
                corner: 14
            }
        );
        assert_eq!(size_px(1.5).height, 18);
    }
}
