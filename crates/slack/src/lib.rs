//! Ruck's Slack layer: protocol, sync engine and the local store the UI reads.
//!
//! Network work runs on background threads in [`engine`]. The UI thread owns a [`store::Store`]
//! and applies [`engine::Event`]s to it. This crate does not know about the UI or about plugins.

pub mod body;
pub mod canvas;
pub mod client;
pub mod email;
pub mod emoji;
pub mod engine;
mod guard;
pub mod huddles;
pub mod id;
pub mod lists;
pub mod magic;
pub mod markdown;
pub mod model;
pub mod otel;
pub mod privacy;
pub mod proof;
pub mod report;
pub mod store;
pub mod trace;
pub mod unread_threads;

pub use client::{Client, Error, Session};
pub use engine::{Cmd, Engine, Event, Part};
pub use id::{Id, Ts};
pub use store::Store;
