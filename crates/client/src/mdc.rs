// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! MDC1200 signaling bursts, written from the protocol's published behavior:
//! 1200 baud, a bit that differs from the one before it is sent as 1800 Hz and
//! a repeated bit as 1200 Hz.

/// Operation and argument for a push-to-talk ID.
pub const PTT_ID: u8 = 0x01;
pub const ARG_BEGIN: u8 = 0x80;
pub const ARG_END: u8 = 0x00;

const PREAMBLE: [u8; 7] = [0x55, 0x55, 0x55, 0x55, 0x55, 0x55, 0x55];
const SYNC: [u8; 5] = [0x07, 0x09, 0x2a, 0x44, 0x6f];
const AMPLITUDE: f32 = 9000.0;

/// CRC-16 with the reflected CCITT polynomial, starting at zero, inverted.
fn crc(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 };
        }
    }
    !crc
}

/// Four payload bytes, protected by a CRC and a rate 1/2 code, then interleaved.
fn block(payload: [u8; 4]) -> [u8; 14] {
    let mut plain = [0u8; 14];
    plain[..4].copy_from_slice(&payload);
    plain[4..6].copy_from_slice(&crc(&payload).to_le_bytes());

    let mut history = 0u8;
    for i in 0..7 {
        for bit in 0..8 {
            history = (history << 1) | ((plain[i] >> bit) & 1);
            let parity = (history ^ (history >> 2) ^ (history >> 5) ^ (history >> 6)) & 1;
            plain[i + 7] |= parity << bit;
        }
    }

    // Spread neighboring bits 16 apart, so a short fade is correctable.
    let mut out = [0u8; 14];
    for n in 0..112 {
        let bit = (plain[n / 8] >> (n % 8)) & 1;
        let at = (n % 7) * 16 + n / 7;
        out[at / 8] |= bit << (7 - at % 8);
    }
    out
}

/// One single-packet burst as 8 kHz audio.
pub fn burst(op: u8, arg: u8, unit: u16) -> Vec<i16> {
    let [high, low] = unit.to_be_bytes();
    let bytes = PREAMBLE.iter().chain(&SYNC).copied().chain(block([op, arg, high, low]));

    // The tone of each bit. Starting from 1 makes the first preamble bit a
    // change, as radios send it.
    let mut previous = 1u8;
    let tones: Vec<f32> = bytes
        .flat_map(|byte| (0..8).rev().map(move |shift| (byte >> shift) & 1))
        .map(|bit| {
            let hz = if bit != previous { 1800.0 } else { 1200.0 };
            previous = bit;
            hz
        })
        .collect();

    // A bit is 6 2/3 samples. Stepping the phase in thirds of a sample puts
    // every tone change exactly on time.
    let mut phase = 0.0f32;
    (0..tones.len() * 20 / 3)
        .map(|n| {
            for third in 3 * n..3 * n + 3 {
                phase += tones[third / 20] / 24_000.0 * std::f32::consts::TAU;
            }
            phase %= std::f32::consts::TAU;
            (phase.sin() * AMPLITUDE) as i16
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_is_26_bytes_at_1200_baud() {
        assert_eq!(burst(PTT_ID, ARG_BEGIN, 0x1234).len(), 26 * 8 * 8000 / 1200);
    }

    #[test]
    fn coded_block_is_unchanged() {
        // Start ID of unit 1234, as an independent decoder read it back.
        let expected = [0x8e, 0x94, 0x2a, 0x2e, 0x06, 0x99, 0x22, 0x04, 0x00, 0x1c, 0x18, 0xa2, 0x2c, 0x88];
        assert_eq!(block([PTT_ID, ARG_BEGIN, 0x12, 0x34]), expected);
    }
}
