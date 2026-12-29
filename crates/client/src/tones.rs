// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tones generated locally, at 8 kHz. None are ever transmitted.

use std::f32::consts::TAU;

/// Notes of the given frequency and length in ms, with 3 ms fades.
fn notes(notes: &[(f32, usize)], amplitude: f32) -> Vec<i16> {
    let mut out = Vec::new();
    for &(hz, ms) in notes {
        let n = ms * 8;
        out.extend((0..n).map(|i| {
            let edge = (i.min(n - 1 - i) as f32 / 24.0).min(1.0);
            ((i as f32 / 8000.0 * hz * TAU).sin() * amplitude * edge) as i16
        }));
    }
    out
}

/// A MOTOTRBO-style warble, from an unofficial approximation.
pub fn talk_permit() -> Vec<i16> {
    notes(&[(1569.0, 40), (1046.0, 40), (1569.0, 40), (1317.0, 40)], 5000.0)
}

/// The two falling notes that end a transmission.
pub fn courtesy() -> Vec<i16> {
    notes(&[(880.0, 70), (660.0, 70)], 5000.0)
}

/// Sample `n` of the continuous low talk-deny tone.
pub fn deny_sample(n: u32) -> i16 {
    (((n % 8000) as f32 / 8000.0 * 380.0 * TAU).sin() * 5000.0) as i16
}
