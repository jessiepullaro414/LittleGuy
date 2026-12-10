//! Little Guy character engine: data-only character packs, the animation
//! player and the deterministic behaviour state machine.
//!
//! * [`CharacterPack`] loads and validates a pack (folder or `.zip`), see
//!   `docs/character-packs.md`. [`discover`] lists the packs in a directory.
//! * [`AnimationPlayer`] turns an [`Animation`] plus an injected clock into a
//!   frame index and the next time a redraw is needed.
//! * [`Behavior`] decides which animation to play from [`Input`] events. It has
//!   no clock and no I/O: the caller passes `now_ms` (ms since app start) and
//!   sleeps until `min(Output::wake_at_ms, PlayerStep::next_change_ms)`.
//!
//! Nothing in this crate reads the clock, the network or uses `unsafe`.

mod behavior;
mod pack;
mod player;

pub use behavior::{Behavior, BehaviorConfig, Input, Output};
pub use pack::{
    discover, AnchorName, Animation, AnimationName, CharacterPack, Frame, Manifest, PackError,
    UnknownName,
};
pub use player::{AnimationPlayer, PlayerStep};
