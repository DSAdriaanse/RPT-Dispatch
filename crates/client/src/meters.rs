// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Live readings a front end polls while drawing: audio levels and link health.

use std::sync::atomic::{AtomicU16, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// Signal levels and link health, shared with the interface without locking.
#[derive(Debug)]
pub struct Meters {
    start: Instant,
    rx_peak: AtomicU16,
    mic_peak: AtomicU16,
    /// Round trip in ms, or `u32::MAX` before the first answer.
    round_trip: AtomicU32,
    /// Ms after `start` when the server was last heard, or `u64::MAX`.
    heard: AtomicU64,
}

impl Default for Meters {
    fn default() -> Self {
        Meters {
            start: Instant::now(),
            rx_peak: AtomicU16::new(0),
            mic_peak: AtomicU16::new(0),
            round_trip: AtomicU32::new(u32::MAX),
            heard: AtomicU64::new(u64::MAX),
        }
    }
}

impl Meters {
    /// Note the level of received audio.
    pub(crate) fn rx(&self, samples: &[i16]) {
        self.rx_peak.fetch_max(peak(samples), Relaxed);
    }

    /// Note the level of microphone audio.
    pub(crate) fn mic(&self, samples: &[i16]) {
        self.mic_peak.fetch_max(peak(samples), Relaxed);
    }

    /// Note that the server has just been heard from.
    pub(crate) fn heard(&self) {
        self.heard.store(self.start.elapsed().as_millis() as u64, Relaxed);
    }

    /// Note how long a ping took.
    pub(crate) fn set_round_trip(&self, ms: u32) {
        self.round_trip.store(ms, Relaxed);
    }

    /// Forget the link figures when a call ends.
    pub(crate) fn reset_link(&self) {
        self.round_trip.store(u32::MAX, Relaxed);
        self.heard.store(u64::MAX, Relaxed);
    }

    /// Loudest received and microphone samples since the last call.
    pub fn take_peaks(&self) -> (u16, u16) {
        (self.rx_peak.swap(0, Relaxed), self.mic_peak.swap(0, Relaxed))
    }

    /// The last measured round trip.
    pub fn round_trip_ms(&self) -> Option<u32> {
        Some(self.round_trip.load(Relaxed)).filter(|&ms| ms != u32::MAX)
    }

    /// The link is silent for longer than pings every 5 s should ever leave it.
    pub fn stalled(&self) -> bool {
        self.silent_ms().is_some_and(|ms| ms > 8000)
    }

    /// Time since anything arrived from the server.
    pub fn silent_ms(&self) -> Option<u64> {
        let heard = Some(self.heard.load(Relaxed)).filter(|&ms| ms != u64::MAX)?;
        Some((self.start.elapsed().as_millis() as u64).saturating_sub(heard))
    }
}

/// The loudest sample, ignoring sign.
fn peak(samples: &[i16]) -> u16 {
    samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
}
