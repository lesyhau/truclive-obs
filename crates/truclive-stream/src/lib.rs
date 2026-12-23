//! Reader of the Truc Live stream: the shared-memory protocol in PROTOCOL.md, version 1.
//!
//! Nothing here depends on OBS. The `truclive-obs` crate feeds what [`runner::Runner`] reads into an OBS
//! audio source; `cargo test -p truclive-stream` tests the reader on its own.
//!
//! Copyright (C) 2026 Le Sy Hau. Licensed under the GNU General Public License, version 2 or (at your
//! option) any later version; see LICENSE.

#![cfg(windows)]

pub mod clock;
pub mod layout;
pub mod mapping;
pub mod reader;
pub mod runner;
pub mod shared;
pub(crate) mod sys;
#[doc(hidden)]
pub mod testing;

#[cfg(test)]
mod reader_tests;
