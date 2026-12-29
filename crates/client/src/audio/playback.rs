// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Per-source jitter buffering, and a windowed-sinc low-pass that converts
//! 8 kHz audio to the speaker's rate.

use std::collections::VecDeque;
#[cfg(any(feature = "audio", test))]
use std::f64::consts::PI;

#[cfg(any(feature = "audio", test))]
const TAPS: usize = 32;
#[cfg(any(feature = "audio", test))]
/// Just under half of 8 kHz, as a fraction of the input rate.
const CUTOFF: f64 = 0.45;
/// 60 ms must be queued before playback starts, or restarts after running dry.
const PREFILL: usize = 480;

/// One source of received audio, holding a little back to ride out jitter.
#[derive(Default)]
pub struct Jitter {
    queue: VecDeque<i16>,
    playing: bool,
    waited: u32,
    /// Set for a source whose holding back grows: samples held now.
    target: Option<usize>,
    /// Samples of silence since running dry part way through a sound.
    dry_for: Option<usize>,
}

impl Jitter {
    /// Add received samples.
    pub fn push(&mut self, samples: &[i16]) {
        // It ran dry and more of the same sound turned up: too little in hand.
        if let (Some(target), Some(dry)) = (self.target, self.dry_for.take()) {
            if dry < 8000 {
                self.target = Some((target + 320).min(3200));
            }
        }
        self.queue.extend(samples);
        // Cap latency at half a second, or 0.8 s for a bursty source.
        let most = if self.target.is_some() { 6400 } else { 4000 };
        while self.queue.len() > most {
            self.queue.pop_front();
        }
    }

    /// Start by holding 120 ms, and more after each shortfall.
    pub fn adapt(&mut self) {
        self.target = Some(960);
    }

    /// Drop everything held.
    pub fn clear(&mut self) {
        self.queue.clear();
        self.playing = false;
        self.waited = 0;
    }

    /// The next sample to play, or silence while filling.
    pub fn next(&mut self) -> i16 {
        let held = self.target.unwrap_or(PREFILL);
        if !self.playing {
            if let Some(dry) = &mut self.dry_for {
                *dry += 1;
            }
            // Short bursts, such as a courtesy tone, must still play.
            if !self.queue.is_empty() {
                self.waited += 1;
            }
            self.playing = self.queue.len() >= held || self.waited as usize >= held;
            if !self.playing {
                return 0;
            }
            self.waited = 0;
        }
        self.queue.pop_front().unwrap_or_else(|| {
            self.playing = false;
            self.dry_for = Some(0);
            0
        })
    }
}

/// Only real speakers need this.
#[cfg(any(feature = "audio", test))]
pub struct Resampler {
    rate: u32,
    acc: u32,
    history: [f32; TAPS],
}

#[cfg(any(feature = "audio", test))]
impl Resampler {
    /// A converter from 8 kHz to the speaker's rate.
    pub fn new(rate: u32) -> Self {
        Resampler { rate, acc: 0, history: [0.0; TAPS] }
    }

    /// The next output sample, taking 8 kHz input from `input` as needed.
    pub fn next(&mut self, mut input: impl FnMut() -> i16) -> i16 {
        self.acc += 8000;
        while self.acc >= self.rate {
            self.acc -= self.rate;
            let sample = f32::from(input());
            self.history.copy_within(1.., 0);
            self.history[TAPS - 1] = sample;
        }
        // How far this output falls between two input samples.
        let frac = self.acc as f64 / self.rate as f64;
        let (mut sum, mut weight) = (0.0, 0.0);
        for (i, &h) in self.history.iter().enumerate() {
            let x = i as f64 - (TAPS / 2 - 1) as f64 - frac;
            let sinc = if x.abs() < 1e-9 { 1.0 } else { (2.0 * PI * CUTOFF * x).sin() / (2.0 * PI * CUTOFF * x) };
            let window = 0.54 + 0.46 * (2.0 * PI * x / TAPS as f64).cos();
            sum += h as f64 * sinc * window;
            weight += sinc * window;
        }
        (sum / weight).round().clamp(-32768.0, 32767.0) as i16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strength of one frequency in a 48 kHz signal.
    fn level(samples: &[i16], hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &s) in samples.iter().enumerate() {
            let a = 2.0 * PI * hz * n as f64 / 48000.0;
            re += s as f64 * a.cos();
            im += s as f64 * a.sin();
        }
        2.0 * (re * re + im * im).sqrt() / samples.len() as f64
    }

    #[test]
    fn tone_passes_and_its_images_do_not() {
        let mut n = 0;
        let mut r = Resampler::new(48000);
        let out: Vec<i16> = (0..24000)
            .map(|_| {
                r.next(|| {
                    n += 1;
                    ((2.0 * PI * 1000.0 * n as f64 / 8000.0).sin() * 8000.0) as i16
                })
            })
            .collect();
        let steady = &out[4800..];
        assert!((level(steady, 1000.0) - 8000.0).abs() < 400.0);
        assert!(level(steady, 7000.0) < 80.0, "image at 7 kHz");
        assert!(level(steady, 9000.0) < 80.0, "image at 9 kHz");
    }

    #[test]
    fn a_burst_shorter_than_the_prefill_still_plays() {
        let mut j = Jitter::default();
        j.push(&[8000; 160]);
        assert_eq!((0..960).map(|_| j.next()).max(), Some(8000));
    }
}
