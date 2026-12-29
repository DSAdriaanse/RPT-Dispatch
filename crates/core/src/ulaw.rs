// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! G.711 mu-law.

const BIAS: i32 = 0x84;
const CLIP: i32 = 32635;

/// Compress a 16-bit sample to G.711 mu-law.
pub fn encode(sample: i16) -> u8 {
    let mut s = sample as i32;
    let sign = if s < 0 {
        s = -s;
        0x80
    } else {
        0
    };
    s = s.min(CLIP) + BIAS;
    let exponent = 31 - (s as u32).leading_zeros() as i32 - 7;
    let mantissa = (s >> (exponent + 3)) & 0x0F;
    !(sign | (exponent << 4) | mantissa) as u8
}

/// Expand a mu-law byte to a 16-bit sample.
pub fn decode(byte: u8) -> i16 {
    let b = !byte as i32;
    let exponent = (b >> 4) & 7;
    let magnitude = ((((b & 0x0F) << 3) + BIAS) << exponent) - BIAS;
    if b & 0x80 != 0 {
        -magnitude as i16
    } else {
        magnitude as i16
    }
}
