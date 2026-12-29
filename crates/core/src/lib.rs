// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! ASL Dispatch core: a small sans-io IAX2 client for one call to one node.
//!
//! No sockets, threads or audio devices live here, so the same code can sit
//! under a command line, a desktop app or a mobile app. The caller feeds in
//! datagrams and the clock, then drains `poll_transmit` and `poll_event`.

pub mod describe;
pub mod ulaw;
pub mod wire;

/// This release, such as 0.9.0-beta.1.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Who wrote this, as shown in every interface.
pub const COPYRIGHT: &str = "Copyright © 2026 David Adriaanse, K6DSA";
/// How it was written.
pub const VIBE: &str = "Vibe coded with Claude";
/// The notice the GNU GPL asks interactive programs to show.
pub const LICENSE_NOTE: &str = "Free software under the GNU GPL, version 3 or later, with no warranty.";
/// Where the source code and the full licence are.
pub const SOURCE: &str = "https://github.com/DSAdriaanse/RPT-Dispatch";

/// The credit, licence and source lines, for start-up and help text.
pub fn about() -> String {
    format!("{COPYRIGHT}. {VIBE}.\n{LICENSE_NOTE}\nSource and licence: {SOURCE}")
}

/// Version, build date and source commit, for showing to people.
pub fn build() -> String {
    let commit = env!("ASLD_BUILD_COMMIT");
    let from = if commit.is_empty() { String::new() } else { format!(", commit {commit}") };
    format!("{VERSION}, built {} UTC{from}", env!("ASLD_BUILD_DATE"))
}

mod call;
pub use call::{Call, Config, Event};
