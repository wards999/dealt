//! Mail logic with no user interface.
//!
//! Message content only ever lives in memory here: nothing in this crate
//! writes to disk.

pub mod address;
pub mod auth;
mod budget;
pub mod client;
pub mod compose;
pub mod error;
pub mod files;
pub mod html;
pub mod images;
pub mod message;
pub mod mock;
pub mod outbox;
pub mod outlook;
pub mod transport;
pub mod triage;
pub mod update;

pub use error::{Error, Result};
