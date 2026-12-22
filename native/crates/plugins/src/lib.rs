//! Runs plugins written in TypeScript or JavaScript inside Ruck.
//!
//! Each plugin is one sandboxed PsychoScript VM on the UI thread. It registers functions and rules
//! through the `taut` module and the app asks [`Plugins`] at the points where a plugin may have a
//! say. The app caches the answers per message, so a plugin runs once for each change and not
//! once for each frame.

mod host;
mod manager;
pub mod rules;

pub use host::{
    Action, Choice, Field, Hook, Item, Modal, Open, Outgoing, Owner, Place, Shared, Shortcut,
    Storage, field_key, huddle_json,
};
pub use manager::{
    Badge, Blur, Bundled, Decoration, Entry, Meta, Opt, OptKind, Origin, Outcome, Plugin, Plugins,
    Settings, Tag, Target,
};
