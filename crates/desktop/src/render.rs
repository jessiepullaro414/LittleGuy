//! Pixel conversion for the layered sprite window: nearest-neighbour upscale of
//! straight RGBA8 into the premultiplied BGRA that `UpdateLayeredWindow` wants.

/// Scale `src` (straight RGBA8, `w` x `h`) by `scale` into `dst`, a top-down
/// premultiplied BGRA buffer of `(w*scale) x (h*scale)` pixels (`u32` per pixel,
/// little-endian 0xAARRGGBB). `mirror` flips horizontally (walking left).
pub fn blit_scaled(src: &[u8], w: u32, h: u32, scale: u32, mirror: bool, dst: &mut [u32]) {
    let (w, h, s) = (w as usize, h as usize, scale as usize);
    let dw = w * s;
    assert_eq!(src.len(), w * h * 4, "source size");
    assert_eq!(dst.len(), dw * h * s, "destination size");
    for sy in 0..h {
        let row = &mut dst[sy * s * dw..(sy * s + 1) * dw];
        for sx in 0..w {
            let px = if mirror { w - 1 - sx } else { sx };
            let i = (sy * w + px) * 4;
            let v = premultiply(src[i], src[i + 1], src[i + 2], src[i + 3]);
            row[sx * s..(sx + 1) * s].fill(v);
        }
        // Duplicate the first scaled row into the remaining s-1 rows.
        let (first, rest) = dst[sy * s * dw..(sy + 1) * s * dw].split_at_mut(dw);
        for r in rest.chunks_exact_mut(dw) {
            r.copy_from_slice(first);
        }
    }
}

#[inline]
pub fn premultiply(r: u8, g: u8, b: u8, a: u8) -> u32 {
    let m = |c: u8| ((c as u32 * a as u32 + 127) / 255) & 0xff;
    ((a as u32) << 24) | (m(r) << 16) | (m(g) << 8) | m(b)
}

/// Box-free nearest-neighbour resample of straight RGBA8 to `size` x `size`
/// (for the tray icon), returning straight BGRA as u32 0xAARRGGBB.
pub fn resample_square(src: &[u8], w: u32, h: u32, size: u32) -> Vec<u32> {
    let side = w.max(h);
    let (ox, oy) = ((side - w) / 2, (side - h) / 2);
    let mut out = vec![0u32; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            let sx = (x * side / size) as i64 - ox as i64;
            let sy = (y * side / size) as i64 - oy as i64;
            if sx < 0 || sy < 0 || sx >= w as i64 || sy >= h as i64 {
                continue;
            }
            let i = ((sy as u32 * w + sx as u32) * 4) as usize;
            let (r, g, b, a) = (
                src[i] as u32,
                src[i + 1] as u32,
                src[i + 2] as u32,
                src[i + 3] as u32,
            );
            out[(y * size + x) as usize] = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiplies() {
        assert_eq!(premultiply(255, 0, 0, 255), 0xffff0000);
        assert_eq!(premultiply(255, 255, 255, 0), 0);
        assert_eq!(premultiply(255, 128, 0, 128), 0x80804000);
    }

    #[test]
    fn scales_2x2_by_3() {
        // red, green / blue, transparent
        let src = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 9, 9, 9, 0];
        let mut dst = vec![0u32; 6 * 6];
        blit_scaled(&src, 2, 2, 3, false, &mut dst);
        for y in 0..6 {
            for x in 0..6 {
                let want = match (x / 3, y / 3) {
                    (0, 0) => 0xffff0000,
                    (1, 0) => 0xff00ff00,
                    (0, 1) => 0xff0000ff,
                    _ => 0,
                };
                assert_eq!(dst[y * 6 + x], want, "pixel {x},{y}");
            }
        }
    }

    #[test]
    fn mirrors() {
        let src = [255, 0, 0, 255, 0, 0, 255, 255];
        let mut dst = vec![0u32; 2];
        blit_scaled(&src, 2, 1, 1, true, &mut dst);
        assert_eq!(dst, vec![0xff0000ff, 0xffff0000]);
    }

    #[test]
    fn resamples_down() {
        let mut src = vec![0u8; 4 * 4 * 4];
        for p in src.as_chunks_mut::<4>().0 {
            *p = [10, 20, 30, 255];
        }
        let out = resample_square(&src, 4, 4, 2);
        assert_eq!(out, vec![0xff0a141e; 4]);
    }
}
