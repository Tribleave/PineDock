#![doc = include_str!("../README.md")]

// pstream must come first so the pmap! macro is available to other modules.
#[macro_use]
pub(crate) mod pstream;

pub mod actions;
pub(crate) mod channel;
pub mod client;
mod delta;
pub(crate) mod error;
pub(crate) mod frame;
pub(crate) mod pool;

pub use channel::TlsMode;
pub use client::Client;
pub use error::{Error, Result};

pub mod diagnostics;
pub mod flow;
pub mod read_session;
pub mod receive_activity;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod pool_integration_tests;
