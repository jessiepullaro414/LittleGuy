//! Pure screen geometry: sprite placement, snapping, chat bubble anchoring and pixel
//! scale. No Win32 calls here, so all of it is unit-tested.

/// A rectangle in physical screen pixels; `right`/`bottom` are exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn new(left: i32, top: i32, width: i32, height: i32) -> Self {
        Self {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub fn as_str(self) -> &'static str {
        match self {
            Corner::TopLeft => "top_left",
            Corner::TopRight => "top_right",
            Corner::BottomLeft => "bottom_left",
            Corner::BottomRight => "bottom_right",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "top_left" => Corner::TopLeft,
            "top_right" => Corner::TopRight,
            "bottom_left" => Corner::BottomLeft,
            "bottom_right" => Corner::BottomRight,
            _ => return None,
        })
    }
}

/// Whole-number pixel scale for pixel art: about 3x at 96 DPI (100 %), growing with DPI.
/// `configured` > 0 wins.
pub fn pixel_scale(dpi: u32, configured: u32) -> u32 {
    if configured > 0 {
        return configured.min(16);
    }
    ((3 * dpi.max(48) + 48) / 96).clamp(1, 16)
}

/// Keep a window of `w` x `h` fully inside `area` (it may be larger than the area,
/// in which case the top-left wins).
pub fn clamp_into(x: i32, y: i32, w: i32, h: i32, area: Rect) -> (i32, i32) {
    let x = x.min(area.right - w).max(area.left);
    let y = y.min(area.bottom - h).max(area.top);
    (x, y)
}

/// Snap a window to the nearest edges of the work area when it was dropped
/// within `threshold` px of them. Returns the new position and the corner, if
/// both axes snapped.
pub fn snap(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    area: Rect,
    threshold: i32,
) -> (i32, i32, Option<Corner>) {
    let (mut x, mut y) = clamp_into(x, y, w, h, area);
    let mut left = None;
    let mut top = None;
    if x - area.left <= threshold {
        x = area.left;
        left = Some(true);
    } else if area.right - (x + w) <= threshold {
        x = area.right - w;
        left = Some(false);
    }
    if y - area.top <= threshold {
        y = area.top;
        top = Some(true);
    } else if area.bottom - (y + h) <= threshold {
        y = area.bottom - h;
        top = Some(false);
    }
    let corner = match (left, top) {
        (Some(true), Some(true)) => Some(Corner::TopLeft),
        (Some(false), Some(true)) => Some(Corner::TopRight),
        (Some(true), Some(false)) => Some(Corner::BottomLeft),
        (Some(false), Some(false)) => Some(Corner::BottomRight),
        _ => None,
    };
    (x, y, corner)
}

/// Position of a window of `w` x `h` placed exactly in `corner` of `area`.
pub fn corner_position(corner: Corner, w: i32, h: i32, area: Rect) -> (i32, i32) {
    match corner {
        Corner::TopLeft => (area.left, area.top),
        Corner::TopRight => (area.right - w, area.top),
        Corner::BottomLeft => (area.left, area.bottom - h),
        Corner::BottomRight => (area.right - w, area.bottom - h),
    }
}

/// Which edge of the chat bubble carries the tail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailEdge {
    /// The bubble is below the sprite; the tail points up at it.
    Top,
    /// The bubble is above the sprite; the tail points down at it.
    Bottom,
}

/// The tail's size in pixels. The tail leans: its tip sits `lean` px beyond
/// the far end of its base, on the side it leans towards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TailSize {
    pub base_w: i32,
    pub height: i32,
    pub lean: i32,
    /// Keep the base this far from the panel's left and right sides, so it
    /// joins the straight edge and not a rounded corner.
    pub corner: i32,
}

/// Where the chat bubble goes and where its tail points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BubblePlacement {
    pub x: i32,
    pub y: i32,
    /// The panel height: the wanted one, or less if neither side has room.
    pub h: i32,
    pub tail_edge: TailEdge,
    /// The tail tip's x, in px from the panel's left edge.
    pub tail_offset_from_left: i32,
    /// The tail leans towards the panel's right end (else its left end).
    pub tail_leans_right: bool,
}

/// Anchor the chat bubble (`w` x `h`, never shorter than `min_h`) to the sprite:
/// above it with the tail on the bottom edge if there is room, else below it
/// with the tail on the top edge; if neither side fits, the roomier side with a
/// shorter panel. `gap` is the space between the tail's tip and the sprite. The
/// tail points at the sprite's horizontal centre, clamped to the panel's
/// straight edge.
pub fn anchor_bubble(
    sprite: Rect,
    w: i32,
    h: i32,
    min_h: i32,
    area: Rect,
    gap: i32,
    tail: TailSize,
) -> BubblePlacement {
    let need = gap + tail.height;
    let room_above = sprite.top - need - area.top;
    let room_below = area.bottom - (sprite.bottom + need);
    let (edge, ph) = if room_above >= h {
        (TailEdge::Bottom, h)
    } else if room_below >= h {
        (TailEdge::Top, h)
    } else if room_above >= room_below {
        (TailEdge::Bottom, room_above.clamp(min_h.min(h), h))
    } else {
        (TailEdge::Top, room_below.clamp(min_h.min(h), h))
    };
    let y = match edge {
        TailEdge::Bottom => sprite.top - need - ph,
        TailEdge::Top => sprite.bottom + need,
    };
    // Line the panel up with the sprite's side that faces the screen centre.
    let cx = (sprite.left + sprite.right) / 2;
    let x = if grows_left(sprite, area) {
        sprite.right - w
    } else {
        sprite.left
    };
    let (x, y) = clamp_into(x, y, w, ph, area);
    let rel = cx - x;
    let leans_right = 2 * rel >= w;
    // The tip's range that keeps the whole base on the straight edge.
    let (lo, hi) = if leans_right {
        (
            tail.corner + tail.base_w + tail.lean,
            w - tail.corner + tail.lean,
        )
    } else {
        (
            tail.corner - tail.lean,
            w - tail.corner - tail.base_w - tail.lean,
        )
    };
    BubblePlacement {
        x,
        y,
        h: ph,
        tail_edge: edge,
        tail_offset_from_left: rel.clamp(lo, hi.max(lo)),
        tail_leans_right: leans_right,
    }
}

/// Whether the chat bubble lines up with the sprite's right side, so a wider
/// one reaches further left.
pub fn grows_left(sprite: Rect, area: Rect) -> bool {
    (sprite.left + sprite.right) / 2 >= (area.left + area.right) / 2
}

/// When the scale changes, keep the sprite's ground point (feet) where it was.
pub fn keep_ground(
    x: i32,
    y: i32,
    ground: (u32, u32),
    old_scale: u32,
    new_scale: u32,
) -> (i32, i32) {
    let (gx, gy) = (ground.0 as i32, ground.1 as i32);
    let (o, n) = (old_scale as i32, new_scale as i32);
    (x + gx * o - gx * n, y + gy * o - gy * n)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };

    #[test]
    fn scale_follows_dpi() {
        assert_eq!(pixel_scale(96, 0), 3);
        assert_eq!(pixel_scale(120, 0), 4);
        assert_eq!(pixel_scale(144, 0), 5);
        assert_eq!(pixel_scale(192, 0), 6);
        assert_eq!(pixel_scale(288, 0), 9);
        assert_eq!(pixel_scale(96, 2), 2);
        assert_eq!(pixel_scale(96, 99), 16);
    }

    #[test]
    fn clamps_inside() {
        assert_eq!(clamp_into(-50, -50, 100, 100, AREA), (0, 0));
        assert_eq!(clamp_into(1900, 1000, 100, 100, AREA), (1820, 940));
        assert_eq!(clamp_into(500, 500, 100, 100, AREA), (500, 500));
    }

    #[test]
    fn snaps_to_corner_within_threshold() {
        let (x, y, c) = snap(1810, 925, 100, 100, AREA, 24);
        assert_eq!((x, y, c), (1820, 940, Some(Corner::BottomRight)));
        let (x, y, c) = snap(10, 5, 100, 100, AREA, 24);
        assert_eq!((x, y, c), (0, 0, Some(Corner::TopLeft)));
    }

    #[test]
    fn snaps_one_edge_without_corner() {
        let (x, y, c) = snap(10, 500, 100, 100, AREA, 24);
        assert_eq!((x, y, c), (0, 500, None));
    }

    #[test]
    fn no_snap_in_the_middle() {
        assert_eq!(snap(800, 500, 100, 100, AREA, 24), (800, 500, None));
    }

    #[test]
    fn snap_works_on_a_secondary_monitor_left_of_primary() {
        let area = Rect {
            left: -2560,
            top: 0,
            right: 0,
            bottom: 1400,
        };
        let (x, y, c) = snap(-2550, 1290, 100, 100, area, 24);
        assert_eq!((x, y, c), (-2560, 1300, Some(Corner::BottomLeft)));
    }

    #[test]
    fn corner_positions() {
        assert_eq!(
            corner_position(Corner::BottomRight, 96, 96, AREA),
            (1824, 944)
        );
        assert_eq!(corner_position(Corner::TopLeft, 96, 96, AREA), (0, 0));
    }

    #[test]
    fn corner_names_round_trip() {
        for c in [
            Corner::TopLeft,
            Corner::TopRight,
            Corner::BottomLeft,
            Corner::BottomRight,
        ] {
            assert_eq!(Corner::parse(c.as_str()), Some(c));
        }
        assert_eq!(Corner::parse("middle"), None);
    }

    const TAIL: TailSize = TailSize {
        base_w: 18,
        height: 12,
        lean: 3,
        corner: 14,
    };

    /// The tail's base, as (left, right) px from the panel's left edge.
    fn base(p: &BubblePlacement) -> (i32, i32) {
        if p.tail_leans_right {
            let right = p.tail_offset_from_left - TAIL.lean;
            (right - TAIL.base_w, right)
        } else {
            let left = p.tail_offset_from_left + TAIL.lean;
            (left, left + TAIL.base_w)
        }
    }

    #[test]
    fn bubble_above_sprite_in_bottom_right_corner_points_down_at_it() {
        let sprite = Rect::new(1824, 944, 96, 96);
        let p = anchor_bubble(sprite, 420, 548, 200, AREA, 6, TAIL);
        assert_eq!(p.tail_edge, TailEdge::Bottom);
        assert_eq!((p.x, p.h), (1920 - 420, 548));
        // Panel bottom + tail + gap = sprite top.
        assert_eq!(p.y + 548 + 12 + 6, sprite.top);
        // The tip is over the sprite's centre and the tail leans right.
        assert_eq!(p.x + p.tail_offset_from_left, 1824 + 48);
        assert!(p.tail_leans_right);
    }

    #[test]
    fn bubble_below_sprite_in_top_left_corner_points_up_at_it() {
        let sprite = Rect::new(0, 0, 96, 96);
        let p = anchor_bubble(sprite, 420, 548, 200, AREA, 6, TAIL);
        assert_eq!(p.tail_edge, TailEdge::Top);
        assert_eq!((p.x, p.y), (0, 96 + 6 + 12));
        assert!(!p.tail_leans_right);
        // The sprite's centre (48) is inside the allowed range, so the tip is exact.
        assert_eq!(p.tail_offset_from_left, 48);
    }

    #[test]
    fn tail_stays_off_the_rounded_corners() {
        // Sprite hard against the left edge with a narrow frame: its centre is
        // only 8 px in, closer than the corner allows.
        let sprite = Rect::new(0, 900, 16, 96);
        let p = anchor_bubble(sprite, 420, 548, 200, AREA, 6, TAIL);
        assert!(!p.tail_leans_right);
        assert_eq!(base(&p).0, TAIL.corner);
        // And at the right edge.
        let sprite = Rect::new(1904, 900, 16, 96);
        let p = anchor_bubble(sprite, 420, 548, 200, AREA, 6, TAIL);
        assert!(p.tail_leans_right);
        assert_eq!(base(&p).1, 420 - TAIL.corner);
    }

    #[test]
    fn tail_base_is_always_on_the_straight_edge() {
        let area = Rect {
            left: -1280,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        for x in (-1280..1920 - 96).step_by(37) {
            for y in (0..1040 - 96).step_by(41) {
                let sprite = Rect::new(x, y, 96, 96);
                let p = anchor_bubble(sprite, 420, 548, 200, area, 6, TAIL);
                let (l, r) = base(&p);
                assert!(l >= TAIL.corner && r <= 420 - TAIL.corner, "{p:?}");
                assert!(p.x >= area.left && p.x + 420 <= area.right, "{p:?}");
                assert!(p.y >= area.top && p.y + p.h <= area.bottom, "{p:?}");
                // The panel never covers the sprite when it fits on a side.
                if p.h == 548 {
                    match p.tail_edge {
                        TailEdge::Bottom => assert!(p.y + p.h + 12 <= sprite.top),
                        TailEdge::Top => assert!(p.y >= sprite.bottom + 12),
                    }
                }
            }
        }
    }

    #[test]
    fn bubble_shrinks_on_the_roomier_side_when_neither_fits() {
        // 150 % on a 1080p screen: 693 DIP of work area, sprite mid-height.
        let area = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let sprite = Rect::new(1700, 380, 144, 144);
        let p = anchor_bubble(sprite, 630, 822, 300, area, 9, TAIL);
        assert_eq!(p.tail_edge, TailEdge::Top); // 495 px below vs 359 above
        assert_eq!(p.y, sprite.bottom + 9 + 12);
        assert_eq!(p.y + p.h, 1040);
        // Too little room either way: keep the minimum height, inside the area.
        let small = Rect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 500,
        };
        let p = anchor_bubble(
            Rect::new(1700, 200, 144, 144),
            630,
            822,
            300,
            small,
            9,
            TAIL,
        );
        assert_eq!(p.h, 300);
        assert!(p.y >= 0 && p.y + p.h <= 500);
    }

    #[test]
    fn ground_stays_put_when_scale_changes() {
        // Ground at (16, 31) of a 32 px frame. At scale 3 the feet are at (x+48, y+93).
        let (x, y) = keep_ground(1000, 900, (16, 31), 3, 5);
        assert_eq!((x + 16 * 5, y + 31 * 5), (1000 + 48, 900 + 93));
    }
}
