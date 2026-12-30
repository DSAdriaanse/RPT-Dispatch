// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Everything a front end needs: connections, audio, keying, scan and log.

#![cfg_attr(not(feature = "audio"), allow(dead_code, unused_imports))]

pub mod audio;
mod engine;
pub mod gate;
#[cfg(feature = "gateway")]
pub mod link;
pub mod log;
pub mod mdc;
mod meters;
mod scan;
mod tones;
mod trunk;
mod tx;

pub use asld_core::Config;
pub use audio::Remote;
pub use engine::{Command, Engine, Follow, Link, NodeSpec, Options, Start, Update, PTT_LOST};
pub use meters::Meters;
pub use scan::Resume;
pub use trunk::{TrunkSpec, Trunks};
pub use tx::Mdc;
