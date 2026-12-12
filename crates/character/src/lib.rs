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
//! * [`Item`] is a wardrobe item (`packs/items/<id>/`, see [`load_items`]);
//!   an [`Outfit`] draws the worn items over each frame at that frame's
//!   anchors ([`Outfit::compose_into`]).
//! * [`maker`] makes a pack from one picture of a pet.
//! * [`import_pack`] installs a user pack from a folder or `.zip` after the
//!   loader's safety checks.
//!
//! Nothing in this crate reads the network or uses `unsafe`; only
//! [`import_pack`] reads the clock (to name its staging folder).

mod behavior;
mod compose;
mod import;
mod item;
pub mod maker;
mod pack;
mod par;
mod player;

pub use behavior::{Behavior, BehaviorConfig, Input, Output};
pub use compose::{Margins, Outfit};
pub use import::{import_pack, ImportError, ImportOutcome, STAGING_DIR};
pub use item::{load_items, Fit, Item, ItemArt, ItemError, Slot, MAX_ITEM_SIDE};
pub use pack::{
    discover, AnchorName, Animation, AnimationName, CharacterPack, Frame, Manifest, PackError,
    UnknownName,
};
pub use player::{AnimationPlayer, PlayerStep};
