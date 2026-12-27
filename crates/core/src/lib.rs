//! ASL Dispatch core: a small sans-io IAX2 client for one call to one node.
//!
//! No sockets, threads or audio devices live here, so the same code can sit
//! under a command line, a desktop app or a mobile app. The caller feeds in
//! datagrams and the clock, then drains `poll_transmit` and `poll_event`.

pub mod describe;
pub mod ulaw;
pub mod wire;

mod call;
pub use call::{Call, Config, Event};
