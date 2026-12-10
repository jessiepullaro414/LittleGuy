//! Animation player: turns an [`Animation`] and an injected clock into a frame.

use crate::pack::{Animation, AnimationName};

/// Result of [`AnimationPlayer::advance`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerStep {
    /// Frame index to draw.
    pub frame: usize,
    /// True exactly once, on the step where a non-looping animation ends.
    pub finished_now: bool,
    /// Absolute time (same clock as `now_ms`) at which the frame changes next,
    /// or `None` when nothing will change (single-frame loop, or finished).
    pub next_change_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct AnimationPlayer {
    name: AnimationName,
    start_ms: u64,
    frame: usize,
    finished: bool,
    reported: bool,
}

impl AnimationPlayer {
    pub fn new(name: AnimationName, now_ms: u64) -> Self {
        AnimationPlayer {
            name,
            start_ms: now_ms,
            frame: 0,
            finished: false,
            reported: false,
        }
    }

    /// Starts `name` from frame 0 at `now_ms` (also restarts the same animation).
    pub fn start(&mut self, name: AnimationName, now_ms: u64) {
        *self = AnimationPlayer::new(name, now_ms);
    }

    pub fn name(&self) -> AnimationName {
        self.name
    }

    /// The frame computed by the last `advance` (0 before the first).
    pub fn frame(&self) -> usize {
        self.frame
    }

    /// True once a non-looping animation has reached its end.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn advance(&mut self, anim: &Animation, now_ms: u64) -> PlayerStep {
        let n = anim.frames.len();
        if n == 0 {
            return PlayerStep {
                frame: 0,
                finished_now: false,
                next_change_ms: None,
            };
        }
        let dur = |i: usize| -> u64 {
            u64::from(
                anim.frame_ms
                    .get(i)
                    .or_else(|| anim.frame_ms.last())
                    .copied()
                    .unwrap_or(100),
            )
            .max(1)
        };
        let total: u64 = (0..n).map(&dur).sum();
        let elapsed = now_ms.saturating_sub(self.start_ms);

        if anim.looping {
            if n == 1 {
                self.frame = 0;
                return PlayerStep {
                    frame: 0,
                    finished_now: false,
                    next_change_ms: None,
                };
            }
            let t = elapsed % total;
            let (frame, end) = locate(n, &dur, t);
            self.frame = frame;
            return PlayerStep {
                frame,
                finished_now: false,
                next_change_ms: Some(now_ms - t + end),
            };
        }

        if elapsed >= total {
            self.frame = n - 1;
            self.finished = true;
            let finished_now = !self.reported;
            self.reported = true;
            return PlayerStep {
                frame: n - 1,
                finished_now,
                next_change_ms: None,
            };
        }
        let (frame, end) = locate(n, &dur, elapsed);
        self.frame = frame;
        PlayerStep {
            frame,
            finished_now: false,
            next_change_ms: Some(self.start_ms + end),
        }
    }
}

/// Frame index containing offset `t` and the offset where that frame ends.
fn locate(n: usize, dur: &impl Fn(usize) -> u64, t: u64) -> (usize, u64) {
    let mut end = 0u64;
    for i in 0..n {
        end += dur(i);
        if t < end {
            return (i, end);
        }
    }
    (n - 1, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::Frame;
    use std::collections::BTreeMap;

    fn anim(ms: &[u32], looping: bool) -> Animation {
        Animation {
            frames: ms
                .iter()
                .map(|_| Frame {
                    width: 1,
                    height: 1,
                    rgba: vec![0; 4],
                })
                .collect(),
            frame_ms: ms.to_vec(),
            looping,
            anchors: BTreeMap::new(),
        }
    }

    #[test]
    fn looping_advances_and_reports_next_change() {
        let a = anim(&[100, 200, 100], true);
        let mut p = AnimationPlayer::new(AnimationName::Idle, 1000);
        let s = p.advance(&a, 1000);
        assert_eq!((s.frame, s.next_change_ms), (0, Some(1100)));
        let s = p.advance(&a, 1100);
        assert_eq!((s.frame, s.next_change_ms), (1, Some(1300)));
        let s = p.advance(&a, 1350);
        assert_eq!((s.frame, s.next_change_ms), (2, Some(1400)));
        let s = p.advance(&a, 1400);
        assert_eq!((s.frame, s.next_change_ms), (0, Some(1500)));
        assert!(!s.finished_now && !p.is_finished());
    }

    #[test]
    fn catch_up_after_long_gap_uses_modulo() {
        let a = anim(&[100, 200, 100], true); // total 400
        let mut p = AnimationPlayer::new(AnimationName::Idle, 0);
        let now = 400 * 1_000_000_000 + 150;
        let s = p.advance(&a, now);
        assert_eq!(s.frame, 1);
        assert_eq!(s.next_change_ms, Some(now + 150));
    }

    #[test]
    fn non_looping_holds_last_and_finishes_once() {
        let a = anim(&[50, 50], false);
        let mut p = AnimationPlayer::new(AnimationName::Blink, 10);
        let s = p.advance(&a, 10);
        assert_eq!(
            (s.frame, s.finished_now, s.next_change_ms),
            (0, false, Some(60))
        );
        let s = p.advance(&a, 60);
        assert_eq!(
            (s.frame, s.finished_now, s.next_change_ms),
            (1, false, Some(110))
        );
        let s = p.advance(&a, 110);
        assert_eq!((s.frame, s.finished_now, s.next_change_ms), (1, true, None));
        assert!(p.is_finished());
        let s = p.advance(&a, 5000);
        assert_eq!(
            (s.frame, s.finished_now, s.next_change_ms),
            (1, false, None)
        );
    }

    #[test]
    fn non_looping_catch_up_finishes_immediately() {
        let a = anim(&[50, 50, 50], false);
        let mut p = AnimationPlayer::new(AnimationName::Wake, 0);
        let s = p.advance(&a, 1_000_000);
        assert_eq!((s.frame, s.finished_now), (2, true));
    }

    #[test]
    fn single_frame_loop_needs_no_redraw() {
        let a = anim(&[200], true);
        let mut p = AnimationPlayer::new(AnimationName::Idle, 0);
        let s = p.advance(&a, 12345);
        assert_eq!(
            (s.frame, s.next_change_ms, s.finished_now),
            (0, None, false)
        );
    }

    #[test]
    fn start_restarts_from_frame_zero() {
        let a = anim(&[100, 100], false);
        let mut p = AnimationPlayer::new(AnimationName::Blink, 0);
        p.advance(&a, 500);
        assert!(p.is_finished());
        p.start(AnimationName::Blink, 600);
        assert!(!p.is_finished());
        assert_eq!(p.name(), AnimationName::Blink);
        let s = p.advance(&a, 600);
        assert_eq!((s.frame, s.finished_now), (0, false));
        assert_eq!(p.frame(), 0);
    }

    #[test]
    fn clock_going_backwards_does_not_panic() {
        let a = anim(&[100, 100], true);
        let mut p = AnimationPlayer::new(AnimationName::Idle, 500);
        let s = p.advance(&a, 100);
        assert_eq!(s.frame, 0);
    }
}
