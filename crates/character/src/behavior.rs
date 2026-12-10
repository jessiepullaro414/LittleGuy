//! Behaviour state machine: decides which animation plays.
//!
//! Pure and deterministic: time is injected (`now_ms`, ms since app start),
//! randomness comes from a seeded SplitMix64, there are no clock reads and no
//! model calls.
//!
//! Layers, highest priority first:
//! Drag > Error > Notify > Celebrate/Dance (one-shot) > Think > Work >
//! Wake (one-shot) > idle family (Sleep, Blink, Shuffle, Idle).
//!
//! One-shots are Blink, Shuffle, Wake, Celebrate and Dance. The pack must
//! define them as non-looping so the caller's player can report
//! `finished_now`, which the caller forwards as [`Input::AnimationFinished`].
//! `AnimationFinished` is ignored whenever the current animation is not a
//! one-shot (so looping animations never "finish"). One-shots the pack does
//! not define must be hidden with [`Behavior::set_available`]; they then never
//! start. A requested Dance falls back to Celebrate when the pack has no
//! Dance (Dance is optional in the pack format).
//!
//! Error is a reaction, not a state: it plays once and clears itself when the
//! error animation finishes, or after [`ERROR_HOLD_MS`] at the latest.
//!
//! Error is a reaction, not a state: it plays once and clears itself when the
//! error animation finishes, or after [`ERROR_HOLD_MS`] at the latest.

use std::collections::{BTreeSet, VecDeque};

use crate::pack::AnimationName;

const SEEN_CAPACITY: usize = 256;
/// The longest the Error reaction shows. It normally ends sooner, when the
/// pack's (non-looping) error animation finishes; this catches packs whose
/// error animation loops, so the character never stays upset.
pub const ERROR_HOLD_MS: u64 = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BehaviorConfig {
    pub sleep_after_ms: u64,
    pub idle_variation_min_ms: u64,
    pub idle_variation_max_ms: u64,
    pub shuffle_step_px: i32,
    pub shuffle_max_px: i32,
    pub reduced_motion: bool,
    pub quiet: bool,
}

impl Default for BehaviorConfig {
    fn default() -> Self {
        BehaviorConfig {
            sleep_after_ms: 10 * 60 * 1000,
            idle_variation_min_ms: 4_000,
            idle_variation_max_ms: 12_000,
            shuffle_step_px: 4,
            shuffle_max_px: 16,
            reduced_motion: false,
            quiet: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Tick,
    Clicked,
    DragStarted,
    DragEnded,
    ThinkingStarted,
    ThinkingEnded,
    WorkStarted,
    WorkEnded,
    Celebrate { event_id: u64 },
    Dance { event_id: u64 },
    Notify,
    NotifyCleared,
    Error,
    ErrorCleared,
    AnimationFinished,
    SetQuiet(bool),
    SetReducedMotion(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Output {
    /// Animation that should be playing now.
    pub animation: AnimationName,
    /// Restart it from frame 0 (state changed, or a one-shot re-triggered).
    pub restart: bool,
    /// Window nudge in px (non-zero only on the output that starts a shuffle).
    pub nudge_px: i32,
    /// Next time the behaviour needs a `Tick`; `None` when nothing is scheduled.
    pub wake_at_ms: Option<u64>,
}

/// SplitMix64: tiny, fast, good enough for idle variation.
#[derive(Debug, Clone)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform-ish value in `0..n` (`n > 0`).
    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdleState {
    Idle,
    Blink,
    Shuffle,
}

#[derive(Debug, Clone)]
pub struct Behavior {
    cfg: BehaviorConfig,
    rng: SplitMix64,
    available: BTreeSet<AnimationName>,

    drag: bool,
    error: bool,
    /// When the current error reaction ends at the latest.
    error_until_ms: u64,
    notify: bool,
    thinking: bool,
    work: u32,

    oneshot: Option<AnimationName>,
    pending: Option<AnimationName>,
    seen: VecDeque<u64>,
    seen_set: BTreeSet<u64>,

    idle_state: IdleState,
    asleep: bool,
    waking: bool,
    last_activity_ms: u64,
    next_variation_ms: Option<u64>,
    offset_px: i32,

    pending_nudge: i32,
    force_restart: bool,
    current: AnimationName,
}

impl Behavior {
    pub fn new(config: BehaviorConfig, seed: u64, now_ms: u64) -> Self {
        let mut b = Behavior {
            cfg: config,
            rng: SplitMix64(seed),
            available: AnimationName::ALL.into_iter().collect(),
            drag: false,
            error: false,
            error_until_ms: 0,
            notify: false,
            thinking: false,
            work: 0,
            oneshot: None,
            pending: None,
            seen: VecDeque::new(),
            seen_set: BTreeSet::new(),
            idle_state: IdleState::Idle,
            asleep: false,
            waking: false,
            last_activity_ms: now_ms,
            next_variation_ms: None,
            offset_px: 0,
            pending_nudge: 0,
            force_restart: false,
            current: AnimationName::Idle,
        };
        b.settle(now_ms);
        b.current = b.layer();
        b
    }

    /// Declares which animations the pack defines itself. One-shots that are
    /// not available never start. Default: all available.
    pub fn set_available(&mut self, names: &BTreeSet<AnimationName>) {
        self.available = names.clone();
        // Drop state that depends on animations that vanished.
        if let Some(o) = self.oneshot {
            if !self.available.contains(&o) {
                self.oneshot = None;
            }
        }
        if let Some(p) = self.pending {
            if !self.available.contains(&p) {
                self.pending = None;
            }
        }
        if !self.available.contains(&AnimationName::Wake) {
            self.waking = false;
        }
        self.idle_state = IdleState::Idle;
        self.next_variation_ms = None;
        self.current = self.layer();
    }

    /// The animation currently selected.
    pub fn current(&self) -> AnimationName {
        self.current
    }

    /// Next time `handle(.., Input::Tick)` is needed, if any.
    pub fn wake_at_ms(&self) -> Option<u64> {
        if self.error {
            return Some(self.error_until_ms);
        }
        if self.above_wake() {
            return None;
        }
        let mut t: Option<u64> = None;
        let mut take = |v: u64| t = Some(t.map_or(v, |c| c.min(v)));
        if !self.asleep {
            take(
                self.last_activity_ms
                    .saturating_add(self.cfg.sleep_after_ms),
            );
        }
        if !self.asleep && !self.waking && self.idle_state == IdleState::Idle {
            if let Some(v) = self.next_variation_ms {
                take(v);
            }
        }
        t
    }

    pub fn handle(&mut self, now_ms: u64, input: Input) -> Output {
        let before = self.current;
        self.force_restart = false;
        self.pending_nudge = 0;

        let activity = !matches!(
            input,
            Input::Tick
                | Input::AnimationFinished
                | Input::SetQuiet(_)
                | Input::SetReducedMotion(_)
        );

        match input {
            Input::Tick => {}
            Input::Clicked => {}
            Input::DragStarted => self.drag = true,
            Input::DragEnded => {
                self.drag = false;
                self.offset_px = 0;
            }
            Input::ThinkingStarted => self.thinking = true,
            Input::ThinkingEnded => self.thinking = false,
            Input::WorkStarted => self.work = self.work.saturating_add(1),
            Input::WorkEnded => self.work = self.work.saturating_sub(1),
            Input::Celebrate { event_id } => self.request_oneshot(event_id, false),
            Input::Dance { event_id } => self.request_oneshot(event_id, true),
            Input::Notify => {
                if self.notify && self.layer() == AnimationName::Notify {
                    self.force_restart = true;
                }
                self.notify = true;
            }
            Input::NotifyCleared => self.notify = false,
            Input::Error => {
                if self.error {
                    self.force_restart = true;
                }
                self.error = true;
                self.error_until_ms = now_ms.saturating_add(ERROR_HOLD_MS);
            }
            Input::ErrorCleared => self.error = false,
            Input::AnimationFinished => self.on_finished(),
            Input::SetQuiet(q) => self.cfg.quiet = q,
            Input::SetReducedMotion(r) => self.cfg.reduced_motion = r,
        }

        if activity {
            self.last_activity_ms = now_ms;
            if self.asleep {
                self.asleep = false;
                self.idle_state = IdleState::Idle;
                self.next_variation_ms = None;
                if !self.above_wake() && self.available.contains(&AnimationName::Wake) {
                    self.waking = true;
                }
            }
        }

        self.settle(now_ms);
        let after = self.layer();
        self.current = after;
        Output {
            animation: after,
            restart: after != before || self.force_restart,
            nudge_px: self.pending_nudge,
            wake_at_ms: self.wake_at_ms(),
        }
    }

    // -- layers ------------------------------------------------------------

    fn notify_visible(&self) -> bool {
        self.notify && !self.cfg.quiet
    }

    /// True while a layer above Wake (and so above the idle family) is active.
    fn above_wake(&self) -> bool {
        self.drag
            || self.error
            || self.notify_visible()
            || self.oneshot.is_some()
            || self.thinking
            || self.work > 0
    }

    fn layer(&self) -> AnimationName {
        if self.drag {
            AnimationName::Drag
        } else if self.error {
            AnimationName::Error
        } else if self.notify_visible() {
            AnimationName::Notify
        } else if let Some(o) = self.oneshot {
            o
        } else if self.thinking {
            AnimationName::Think
        } else if self.work > 0 {
            AnimationName::Work
        } else if self.waking {
            AnimationName::Wake
        } else if self.asleep {
            AnimationName::Sleep
        } else {
            match self.idle_state {
                IdleState::Idle => AnimationName::Idle,
                IdleState::Blink => AnimationName::Blink,
                IdleState::Shuffle => AnimationName::Shuffle,
            }
        }
    }

    // -- one-shots ---------------------------------------------------------

    fn request_oneshot(&mut self, event_id: u64, dance: bool) {
        if self.seen_set.contains(&event_id) {
            return;
        }
        self.seen.push_back(event_id);
        self.seen_set.insert(event_id);
        if self.seen.len() > SEEN_CAPACITY {
            if let Some(old) = self.seen.pop_front() {
                self.seen_set.remove(&old);
            }
        }
        let has = |n: AnimationName| self.available.contains(&n);
        let kind = if dance && !self.cfg.reduced_motion && has(AnimationName::Dance) {
            AnimationName::Dance
        } else if has(AnimationName::Celebrate) {
            AnimationName::Celebrate
        } else {
            return;
        };
        if self.oneshot.is_none() {
            self.oneshot = Some(kind);
            self.force_restart = true;
        } else if self.pending.is_none() {
            self.pending = Some(kind);
        }
    }

    fn on_finished(&mut self) {
        match self.current {
            AnimationName::Celebrate | AnimationName::Dance if self.oneshot.is_some() => {
                self.oneshot = self.pending.take();
                if self.oneshot.is_some() {
                    self.force_restart = true;
                }
            }
            AnimationName::Wake if self.waking => self.waking = false,
            AnimationName::Error if self.error => self.error = false,
            AnimationName::Blink | AnimationName::Shuffle if self.idle_state != IdleState::Idle => {
                self.idle_state = IdleState::Idle;
            }
            _ => {}
        }
    }

    // -- time-driven transitions ------------------------------------------

    fn shuffle_allowed(&self) -> bool {
        !self.cfg.quiet
            && !self.cfg.reduced_motion
            && self.available.contains(&AnimationName::Shuffle)
            && self.cfg.shuffle_step_px > 0
            && self.cfg.shuffle_max_px >= self.cfg.shuffle_step_px
    }

    fn variation_possible(&self) -> bool {
        self.available.contains(&AnimationName::Blink) || self.shuffle_allowed()
    }

    fn variation_delay(&mut self) -> u64 {
        let min = self.cfg.idle_variation_min_ms;
        let max = self.cfg.idle_variation_max_ms.max(min);
        min + self.rng.below(max - min + 1)
    }

    fn settle(&mut self, now_ms: u64) {
        if self.error && now_ms >= self.error_until_ms {
            self.error = false;
        }
        let above = self.above_wake();
        if above {
            self.idle_state = IdleState::Idle;
            self.waking = false;
            self.next_variation_ms = None;
        }
        if !above
            && !self.asleep
            && now_ms
                >= self
                    .last_activity_ms
                    .saturating_add(self.cfg.sleep_after_ms)
        {
            self.asleep = true;
            self.idle_state = IdleState::Idle;
            self.waking = false;
            self.next_variation_ms = None;
        }
        if above || self.asleep || self.waking || self.idle_state != IdleState::Idle {
            return;
        }
        if !self.variation_possible() {
            self.next_variation_ms = None;
            return;
        }
        if self.next_variation_ms.is_none() {
            let d = self.variation_delay();
            self.next_variation_ms = Some(now_ms.saturating_add(d));
        }
        if let Some(t) = self.next_variation_ms {
            if now_ms >= t {
                self.next_variation_ms = None;
                if !self.start_variation() {
                    let d = self.variation_delay();
                    self.next_variation_ms = Some(now_ms.saturating_add(d));
                }
            }
        }
    }

    /// Starts a Blink or Shuffle. Returns false if neither is possible.
    fn start_variation(&mut self) -> bool {
        let blink = self.available.contains(&AnimationName::Blink);
        let shuffle = self.shuffle_allowed();
        let want_shuffle = match (blink, shuffle) {
            (true, true) => self.rng.below(10) >= 7,
            (false, true) => true,
            _ => false,
        };
        if want_shuffle {
            if let Some(nudge) = self.pick_nudge() {
                self.offset_px += nudge;
                self.pending_nudge = nudge;
                self.idle_state = IdleState::Shuffle;
                return true;
            }
        }
        if blink {
            self.idle_state = IdleState::Blink;
            return true;
        }
        false
    }

    /// A step of +/- `shuffle_step_px` that keeps the offset within bounds.
    fn pick_nudge(&mut self) -> Option<i32> {
        let step = self.cfg.shuffle_step_px;
        let max = self.cfg.shuffle_max_px;
        let right = self.offset_px + step <= max;
        let left = self.offset_px - step >= -max;
        match (left, right) {
            (true, true) => Some(if self.rng.below(2) == 0 { -step } else { step }),
            (true, false) => Some(-step),
            (false, true) => Some(step),
            (false, false) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AnimationName as A;

    fn cfg() -> BehaviorConfig {
        BehaviorConfig {
            sleep_after_ms: 100_000,
            idle_variation_min_ms: 1_000,
            idle_variation_max_ms: 1_000,
            ..BehaviorConfig::default()
        }
    }

    /// Behaviour with no idle variations, to test layering in isolation.
    fn quiet_idle() -> Behavior {
        let mut b = Behavior::new(cfg(), 1, 0);
        let set: BTreeSet<_> = [A::Idle, A::Celebrate, A::Dance, A::Wake, A::Sleep]
            .into_iter()
            .collect();
        b.set_available(&set);
        b
    }

    #[test]
    fn an_error_plays_once_then_clears_itself() {
        let mut b = quiet_idle();
        assert_eq!(b.handle(10, Input::Error).animation, A::Error);
        // Its (non-looping) animation finishing ends it.
        assert_eq!(b.handle(900, Input::AnimationFinished).animation, A::Idle);
        // A pack whose error animation loops: it ends after the hold anyway,
        // and the caller is told when to tick.
        assert_eq!(b.handle(1_000, Input::Error).animation, A::Error);
        assert_eq!(b.wake_at_ms(), Some(1_000 + ERROR_HOLD_MS));
        assert_eq!(
            b.handle(1_000 + ERROR_HOLD_MS - 1, Input::Tick).animation,
            A::Error
        );
        assert_eq!(
            b.handle(1_000 + ERROR_HOLD_MS, Input::Tick).animation,
            A::Idle
        );
        // An error during a drag ends on its own too, without showing later.
        b.handle(10_000, Input::DragStarted);
        b.handle(10_001, Input::Error);
        b.handle(10_001 + ERROR_HOLD_MS, Input::Tick);
        assert_eq!(
            b.handle(10_002 + ERROR_HOLD_MS, Input::DragEnded).animation,
            A::Idle
        );
    }

    #[test]
    fn starts_idle() {
        let b = Behavior::new(cfg(), 1, 0);
        assert_eq!(b.current(), A::Idle);
    }

    #[test]
    fn priority_ordering() {
        let mut b = quiet_idle();
        let t = 10;
        assert_eq!(b.handle(t, Input::WorkStarted).animation, A::Work);
        assert_eq!(b.handle(t, Input::ThinkingStarted).animation, A::Think);
        assert_eq!(
            b.handle(t, Input::Celebrate { event_id: 1 }).animation,
            A::Celebrate
        );
        assert_eq!(b.handle(t, Input::Notify).animation, A::Notify);
        assert_eq!(b.handle(t, Input::Error).animation, A::Error);
        assert_eq!(b.handle(t, Input::DragStarted).animation, A::Drag);
        // Unwind in reverse.
        assert_eq!(b.handle(t, Input::DragEnded).animation, A::Error);
        assert_eq!(b.handle(t, Input::ErrorCleared).animation, A::Notify);
        assert_eq!(b.handle(t, Input::NotifyCleared).animation, A::Celebrate);
        assert_eq!(b.handle(t, Input::AnimationFinished).animation, A::Think);
        assert_eq!(b.handle(t, Input::ThinkingEnded).animation, A::Work);
        assert_eq!(b.handle(t, Input::WorkEnded).animation, A::Idle);
    }

    #[test]
    fn work_is_a_counter_and_never_underflows() {
        let mut b = quiet_idle();
        b.handle(1, Input::WorkStarted);
        b.handle(1, Input::WorkStarted);
        assert_eq!(b.handle(1, Input::WorkEnded).animation, A::Work);
        assert_eq!(b.handle(1, Input::WorkEnded).animation, A::Idle);
        assert_eq!(b.handle(1, Input::WorkEnded).animation, A::Idle);
        assert_eq!(b.handle(1, Input::WorkStarted).animation, A::Work);
        assert_eq!(b.handle(1, Input::WorkEnded).animation, A::Idle);
    }

    #[test]
    fn celebrate_dedups_by_event_id() {
        let mut b = quiet_idle();
        let o = b.handle(1, Input::Celebrate { event_id: 7 });
        assert!(o.restart);
        assert_eq!(o.animation, A::Celebrate);
        b.handle(2, Input::AnimationFinished);
        assert_eq!(b.current(), A::Idle);
        assert_eq!(
            b.handle(3, Input::Celebrate { event_id: 7 }).animation,
            A::Idle
        );
        assert_eq!(b.handle(3, Input::Dance { event_id: 7 }).animation, A::Idle);
        assert_eq!(
            b.handle(4, Input::Celebrate { event_id: 8 }).animation,
            A::Celebrate
        );
    }

    #[test]
    fn dedup_window_is_bounded_but_covers_recent_ids() {
        let mut b = quiet_idle();
        for id in 0..300u64 {
            b.handle(1, Input::Celebrate { event_id: id });
            b.handle(1, Input::AnimationFinished);
        }
        // Recent id still remembered.
        assert_eq!(
            b.handle(1, Input::Celebrate { event_id: 299 }).animation,
            A::Idle
        );
        // Very old id has been forgotten.
        assert_eq!(
            b.handle(1, Input::Celebrate { event_id: 0 }).animation,
            A::Celebrate
        );
    }

    #[test]
    fn one_shot_queues_at_most_one() {
        let mut b = quiet_idle();
        b.handle(1, Input::Celebrate { event_id: 1 });
        b.handle(1, Input::Dance { event_id: 2 });
        b.handle(1, Input::Celebrate { event_id: 3 }); // dropped: queue full
        assert_eq!(b.current(), A::Celebrate);
        let o = b.handle(2, Input::AnimationFinished);
        assert_eq!(o.animation, A::Dance);
        assert!(o.restart);
        let o = b.handle(3, Input::AnimationFinished);
        assert_eq!(o.animation, A::Idle);
    }

    #[test]
    fn same_one_shot_retriggered_restarts() {
        let mut b = quiet_idle();
        b.handle(1, Input::Celebrate { event_id: 1 });
        b.handle(1, Input::Celebrate { event_id: 2 });
        let o = b.handle(2, Input::AnimationFinished);
        assert_eq!(o.animation, A::Celebrate);
        assert!(o.restart);
    }

    #[test]
    fn finished_ignored_for_looping_layers() {
        let mut b = quiet_idle();
        b.handle(1, Input::ThinkingStarted);
        assert_eq!(b.handle(2, Input::AnimationFinished).animation, A::Think);
        b.handle(3, Input::ThinkingEnded);
        assert_eq!(b.handle(4, Input::AnimationFinished).animation, A::Idle);
    }

    #[test]
    fn one_shot_finish_returns_to_right_layer() {
        let mut b = quiet_idle();
        b.handle(1, Input::WorkStarted);
        b.handle(1, Input::Celebrate { event_id: 1 });
        assert_eq!(b.current(), A::Celebrate);
        assert_eq!(b.handle(2, Input::AnimationFinished).animation, A::Work);
    }

    #[test]
    fn sleeps_after_inactivity_and_wakes_on_click() {
        let mut b = quiet_idle();
        let o = b.handle(0, Input::Tick);
        assert_eq!(o.wake_at_ms, Some(100_000));
        assert_eq!(b.handle(99_999, Input::Tick).animation, A::Idle);
        let o = b.handle(100_000, Input::Tick);
        assert_eq!(o.animation, A::Sleep);
        assert_eq!(o.wake_at_ms, None);
        let o = b.handle(120_000, Input::Clicked);
        assert_eq!(o.animation, A::Wake);
        assert!(o.restart);
        let o = b.handle(120_500, Input::AnimationFinished);
        assert_eq!(o.animation, A::Idle);
        assert_eq!(o.wake_at_ms, Some(220_000));
    }

    #[test]
    fn activity_postpones_sleep_but_finished_does_not() {
        let mut b = quiet_idle();
        b.handle(50_000, Input::Clicked);
        assert_eq!(b.handle(100_000, Input::Tick).animation, A::Idle);
        assert_eq!(b.handle(150_000, Input::Tick).animation, A::Sleep);
    }

    #[test]
    fn drag_wakes_without_wake_animation() {
        let mut b = quiet_idle();
        b.handle(100_000, Input::Tick);
        assert_eq!(b.current(), A::Sleep);
        assert_eq!(b.handle(100_001, Input::DragStarted).animation, A::Drag);
        assert_eq!(b.handle(100_002, Input::DragEnded).animation, A::Idle);
    }

    #[test]
    fn wake_without_wake_art_goes_straight_to_idle() {
        let mut b = Behavior::new(cfg(), 1, 0);
        let set: BTreeSet<_> = [A::Idle, A::Sleep].into_iter().collect();
        b.set_available(&set);
        b.handle(100_000, Input::Tick);
        assert_eq!(b.current(), A::Sleep);
        assert_eq!(b.handle(100_001, Input::Clicked).animation, A::Idle);
    }

    #[test]
    fn wake_at_is_exact_for_variation_and_sleep() {
        let mut b = Behavior::new(cfg(), 5, 0);
        let o = b.handle(0, Input::Tick);
        assert_eq!(o.wake_at_ms, Some(1_000)); // min == max == 1000
        assert_eq!(b.handle(999, Input::Tick).animation, A::Idle);
        let o = b.handle(1_000, Input::Tick);
        assert!(matches!(o.animation, A::Blink | A::Shuffle));
        // While a one-shot plays, only the sleep deadline is pending.
        assert_eq!(o.wake_at_ms, Some(100_000));
        let o = b.handle(1_200, Input::AnimationFinished);
        assert_eq!(o.animation, A::Idle);
        assert_eq!(o.wake_at_ms, Some(2_200));
    }

    #[test]
    fn nothing_scheduled_without_variations_or_with_higher_layer() {
        let mut b = Behavior::new(
            BehaviorConfig {
                sleep_after_ms: u64::MAX,
                ..cfg()
            },
            1,
            0,
        );
        b.set_available(&[A::Idle].into_iter().collect());
        assert_eq!(b.handle(0, Input::Tick).wake_at_ms, Some(u64::MAX));
        let o = b.handle(1, Input::ThinkingStarted);
        assert_eq!(o.wake_at_ms, None);
    }

    #[test]
    fn nudge_only_on_shuffle_start_and_stays_in_bounds() {
        for seed in 0..200u64 {
            let mut b = Behavior::new(
                BehaviorConfig {
                    idle_variation_min_ms: 10,
                    idle_variation_max_ms: 10,
                    sleep_after_ms: u64::MAX,
                    ..BehaviorConfig::default()
                },
                seed,
                0,
            );
            let mut now = 0u64;
            let mut offset = 0i32;
            let mut shuffles = 0;
            for _ in 0..300 {
                now += 10;
                let o = b.handle(now, Input::Tick);
                if o.nudge_px != 0 {
                    assert_eq!(o.animation, A::Shuffle);
                    assert_eq!(o.nudge_px.abs(), 4);
                    offset += o.nudge_px;
                    shuffles += 1;
                    assert!(offset.abs() <= 16, "seed {seed} offset {offset}");
                }
                if matches!(o.animation, A::Blink | A::Shuffle) {
                    let o = b.handle(now, Input::AnimationFinished);
                    assert_eq!(o.nudge_px, 0);
                }
            }
            assert!(shuffles > 0, "seed {seed} never shuffled");
        }
    }

    /// Two shuffles with `max == step`: without a reset the second must go
    /// back the other way; after a drag ends (home reset) it may repeat.
    fn two_nudges(seed: u64, reset_between: bool) -> (i32, i32) {
        let mut b = Behavior::new(
            BehaviorConfig {
                idle_variation_min_ms: 10,
                idle_variation_max_ms: 10,
                sleep_after_ms: u64::MAX,
                shuffle_step_px: 4,
                shuffle_max_px: 4,
                ..BehaviorConfig::default()
            },
            seed,
            0,
        );
        let mut now = 0;
        let mut found = Vec::new();
        for _ in 0..5_000 {
            if found.len() == 2 {
                break;
            }
            now += 10;
            let o = b.handle(now, Input::Tick);
            if o.nudge_px != 0 {
                found.push(o.nudge_px);
                if found.len() == 1 && reset_between {
                    b.handle(now, Input::DragStarted);
                    b.handle(now, Input::DragEnded);
                    continue;
                }
            }
            if matches!(o.animation, A::Blink | A::Shuffle) {
                b.handle(now, Input::AnimationFinished);
            }
        }
        assert_eq!(found.len(), 2, "seed {seed}");
        (found[0], found[1])
    }

    #[test]
    fn drag_end_resets_home() {
        let mut repeated_after_reset = false;
        for seed in 0..60 {
            let (a, b) = two_nudges(seed, false);
            assert_eq!(a, -b, "without reset the second step must undo the first");
            let (a, b) = two_nudges(seed, true);
            repeated_after_reset |= a == b;
        }
        assert!(repeated_after_reset);
    }

    #[test]
    fn quiet_hides_notify_and_shuffle_then_shows_notify_again() {
        let mut b = Behavior::new(
            BehaviorConfig {
                quiet: true,
                idle_variation_min_ms: 10,
                idle_variation_max_ms: 10,
                sleep_after_ms: u64::MAX,
                ..BehaviorConfig::default()
            },
            9,
            0,
        );
        assert_eq!(b.handle(5, Input::Notify).animation, A::Idle);
        let mut now = 5;
        for _ in 0..200 {
            now += 10;
            let o = b.handle(now, Input::Tick);
            assert_ne!(o.animation, A::Shuffle);
            assert_eq!(o.nudge_px, 0);
            if o.animation == A::Blink {
                b.handle(now, Input::AnimationFinished);
            }
        }
        let o = b.handle(now, Input::SetQuiet(false));
        assert_eq!(o.animation, A::Notify);
        assert!(o.restart);
        let o = b.handle(now, Input::NotifyCleared);
        assert_eq!(o.animation, A::Idle);
    }

    #[test]
    fn reduced_motion_no_shuffle_and_dance_becomes_celebrate() {
        let mut b = Behavior::new(
            BehaviorConfig {
                reduced_motion: true,
                idle_variation_min_ms: 10,
                idle_variation_max_ms: 10,
                sleep_after_ms: u64::MAX,
                ..BehaviorConfig::default()
            },
            4,
            0,
        );
        let mut now = 0;
        for _ in 0..200 {
            now += 10;
            let o = b.handle(now, Input::Tick);
            assert_ne!(o.animation, A::Shuffle);
            assert_eq!(o.nudge_px, 0);
            if o.animation == A::Blink {
                b.handle(now, Input::AnimationFinished);
            }
        }
        b.handle(now, Input::AnimationFinished);
        let o = b.handle(now, Input::Dance { event_id: 1 });
        assert_eq!(o.animation, A::Celebrate);
    }

    #[test]
    fn dance_falls_back_to_celebrate_without_dance_art() {
        let mut b = Behavior::new(cfg(), 1, 0);
        b.set_available(&[A::Idle, A::Celebrate].into_iter().collect());
        assert_eq!(
            b.handle(1, Input::Dance { event_id: 1 }).animation,
            A::Celebrate
        );
    }

    #[test]
    fn unavailable_animations_are_skipped() {
        let mut b = Behavior::new(cfg(), 1, 0);
        b.set_available(&[A::Idle].into_iter().collect());
        assert_eq!(
            b.handle(1, Input::Celebrate { event_id: 1 }).animation,
            A::Idle
        );
        assert_eq!(b.handle(2, Input::Dance { event_id: 2 }).animation, A::Idle);
        let mut now = 0;
        for _ in 0..100 {
            now += 1_000;
            let o = b.handle(now, Input::Tick);
            assert!(matches!(o.animation, A::Idle | A::Sleep));
            assert_eq!(o.nudge_px, 0);
        }
    }

    #[test]
    fn higher_layer_cancels_in_progress_blink() {
        let mut b = Behavior::new(cfg(), 2, 0);
        b.set_available(&[A::Idle, A::Blink].into_iter().collect());
        b.handle(0, Input::Tick); // schedules the first variation at 1000
        let o = b.handle(1_000, Input::Tick);
        assert_eq!(o.animation, A::Blink);
        assert_eq!(b.handle(1_100, Input::ThinkingStarted).animation, A::Think);
        // Back to idle, not to the stale blink.
        assert_eq!(b.handle(1_200, Input::ThinkingEnded).animation, A::Idle);
    }

    #[test]
    fn deterministic_for_a_fixed_seed() {
        let script = |seed| {
            let mut b = Behavior::new(
                BehaviorConfig {
                    sleep_after_ms: 30_000,
                    ..BehaviorConfig::default()
                },
                seed,
                0,
            );
            let mut out = Vec::new();
            let mut now = 0u64;
            for i in 0..2_000u64 {
                now += 500;
                let input = match i % 37 {
                    0 => Input::Clicked,
                    5 => Input::ThinkingStarted,
                    9 => Input::ThinkingEnded,
                    13 => Input::Celebrate { event_id: i },
                    20 => Input::AnimationFinished,
                    _ => Input::Tick,
                };
                out.push(b.handle(now, input));
            }
            out
        };
        assert_eq!(script(42), script(42));
        assert_ne!(script(42), script(43));
    }

    #[test]
    fn no_shuffle_when_step_exceeds_max() {
        let mut b = Behavior::new(
            BehaviorConfig {
                shuffle_step_px: 8,
                shuffle_max_px: 4,
                idle_variation_min_ms: 10,
                idle_variation_max_ms: 10,
                sleep_after_ms: u64::MAX,
                ..BehaviorConfig::default()
            },
            1,
            0,
        );
        let mut now = 0;
        for _ in 0..100 {
            now += 10;
            let o = b.handle(now, Input::Tick);
            assert_eq!(o.nudge_px, 0);
            if o.animation == A::Blink {
                b.handle(now, Input::AnimationFinished);
            }
        }
    }
}
