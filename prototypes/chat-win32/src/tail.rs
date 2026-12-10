//! The bubble's tail, rasterised by hand into premultiplied BGRA pixels.
//!
//! The same pixels go to the layered tail window (UpdateLayeredWindow) and into
//! the snapshot, so both look identical. No GPU or WIC is needed for a shape this
//! small: 4x4 supersampled coverage, a 1 px inner border that continues the DWM
//! window border, and a short soft shadow.

/// Tail size in DIP: base width on the panel's bottom edge and height below it.
pub const BASE_W: f32 = 18.0;
pub const HEIGHT: f32 = 12.0;
/// Horizontal distance from the panel's right edge to the base centre (DIP).
pub const FROM_RIGHT: f32 = 48.0;
/// Shadow padding around the shape (DIP).
const PAD: f32 = 4.0;

pub struct TailBitmap {
    pub width: i32,
    pub height: i32,
    /// Premultiplied BGRA, top-down.
    pub pixels: Vec<u32>,
    /// Offset in px from the panel's bottom-left of the base (x) and from the
    /// panel's last pixel row (y) to the bitmap's top-left corner.
    pub origin_x: i32,
}

/// Outline in DIP, base-left at (0,0), y down. The base is open (it joins the panel).
fn outline() -> Vec<(f32, f32)> {
    // Left edge: a concave curve from the base's left end to the tip, right edge
    // nearly straight, so the tail leans towards the bottom-right corner.
    let tip = (BASE_W + 3.0, HEIGHT);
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
pub fn render(scale: f32, fill: u32, border: u32, shadow_alpha: f32) -> TailBitmap {
    let poly = outline();
    let pad = (PAD * scale).ceil() as i32;
    let shape_w = ((BASE_W + 3.0) * scale).ceil() as i32 + 1;
    let shape_h = (HEIGHT * scale).ceil() as i32 + 1;
    let width = shape_w + 2 * pad;
    // Row 0 overlaps the panel's last pixel row (where DWM draws its border).
    let height = 1 + shape_h + pad;
    let fill_c = premul(fill, 1.0);
    let border_c = premul(border, 1.0);
    let bw = 1.0 / scale; // 1 physical px, in DIP
    let mut pixels = vec![0u32; (width * height) as usize];
    const SS: i32 = 4;
    for py in 0..height {
        for px in 0..width {
            let mut acc = [0f32; 4];
            let mut covered = 0;
            for sy in 0..SS {
                for sx in 0..SS {
                    // DIP coordinates of the subsample; row 0 sits 1 px above the base.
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
                // Soft shadow under the uncovered part, offset 1 DIP down.
                let x = ((px - pad) as f32 + 0.5) / scale;
                let y = ((py - 1) as f32 + 0.5) / scale - 1.0;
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
            pixels[(py * width + px) as usize] =
                (to8(c[3]) << 24) | (to8(c[2]) << 16) | (to8(c[1]) << 8) | to8(c[0]);
        }
    }
    TailBitmap {
        width,
        height,
        pixels,
        origin_x: -pad,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tail_is_opaque_inside_and_clear_outside() {
        let t = super::render(1.5, 0xffffff, 0xcccccc, 0.12);
        let at = |x: i32, y: i32| t.pixels[(y * t.width + x) as usize] >> 24;
        // Row 0 inside the base is opaque fill; far corners are clear.
        assert_eq!(at(-t.origin_x + 10, 0), 255);
        assert_eq!(at(0, t.height - 1), 0);
        assert_eq!(at(t.width - 1, 0), 0);
    }
}
