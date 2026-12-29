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

/// Version, build date and source commit, for showing to people.
pub fn build() -> String {
    let commit = env!("ASLD_BUILD_COMMIT");
    let from = if commit.is_empty() { String::new() } else { format!(", commit {commit}") };
    format!("{VERSION}, built {} UTC{from}", env!("ASLD_BUILD_DATE"))
}

mod call;
pub use call::{Call, Config, Event};
