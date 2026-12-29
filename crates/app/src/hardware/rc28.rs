// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Icom RC-28's reports, and the rules for its controls and for hardware PTT.
//! Nothing here touches a device, so all of it can be tested.
//!
//! The layout was reverse-engineered by others (FlexRC-28, GPL-3.0); this is our
//! own code. An input report is 32 bytes: 1, dial speed, 0, dial direction, 0,
//! buttons (a clear bit is a pressed button).

use std::time::{Duration, Instant};

pub const VENDOR: u16 = 0x0C26;
pub const PRODUCT: u16 = 0x001E;

/// How long an F button is down before it counts as held.
pub const LONG_PRESS: Duration = Duration::from_secs(1);

/// What one RC-28 report says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    /// Positive clockwise; 0 when the dial is still.
    pub dial: i32,
    pub ptt: bool,
    pub f: [bool; 2],
}

/// Read an RC-28 input report.
pub fn parse(data: &[u8]) -> Option<Report> {
    let [1, speed, _, direction, _, buttons, ..] = *data else { return None };
    let sign = match direction {
        1 => 1,
        2 => -1,
        _ => 0,
    };
    let down = |bit: u8| buttons & (1 << bit) == 0;
    Some(Report { dial: sign * i32::from(speed), ptt: down(0), f: [down(1), down(2)] })
}

/// Which lights are on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Leds {
    pub transmit: bool,
    pub f: [bool; 2],
    pub link: bool,
}

/// An output report, led by the report number (none) as the systems expect.
pub fn led_report(leds: Leds) -> [u8; 33] {
    let lit = [leds.transmit, leds.f[0], leds.f[1], leds.link];
    let mask = lit.iter().enumerate().fold(0x0F_u8, |m, (bit, &on)| if on { m & !(1 << bit) } else { m });
    let mut report = [0; 33];
    report[1] = 1;
    report[2] = mask;
    report
}

/// A short press or a one second hold of F1 or F2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Short(usize),
    Long(usize),
}

/// F1 and F2, each with a short press and a one second hold.
#[derive(Debug, Default)]
pub struct Buttons {
    down: [Option<(Instant, bool)>; 2],
}

impl Buttons {
    /// Call with the buttons as they are, at least every few tens of
    /// milliseconds. A button with no hold action acts on release however long
    /// it was down.
    pub fn update(&mut self, now: Instant, f: [bool; 2], has_hold: [bool; 2]) -> Vec<Press> {
        let mut out = Vec::new();
        for i in 0..2 {
            match (&mut self.down[i], f[i]) {
                (None, true) => self.down[i] = Some((now, false)),
                (Some((since, fired)), true) => {
                    if !*fired && has_hold[i] && now.duration_since(*since) >= LONG_PRESS {
                        *fired = true;
                        out.push(Press::Long(i));
                    }
                }
                (Some((_, fired)), false) => {
                    if !*fired {
                        out.push(Press::Short(i));
                    }
                    self.down[i] = None;
                }
                (None, false) => {}
            }
        }
        out
    }
}

/// Turns dial movement into single channel steps, deliberately stiffly: a step
/// needs `needed` of movement, is followed by a dead time, and movement is
/// forgotten if the dial pauses or turns back.
#[derive(Debug, Default)]
pub struct Detent {
    travel: i32,
    moved: Option<Instant>,
    stepped: Option<Instant>,
}

const PAUSE: Duration = Duration::from_millis(500);
const DEAD_TIME: Duration = Duration::from_millis(300);

impl Detent {
    /// -1, 0 or 1 channels.
    pub fn turn(&mut self, now: Instant, dial: i32, needed: u32) -> i32 {
        if dial == 0 || self.stepped.is_some_and(|t| now.duration_since(t) < DEAD_TIME) {
            return 0;
        }
        if self.moved.is_some_and(|t| now.duration_since(t) >= PAUSE) || self.travel.signum() * dial.signum() < 0 {
            self.travel = 0;
        }
        self.moved = Some(now);
        self.travel += dial;
        if self.travel.unsigned_abs() < needed.max(1) {
            return 0;
        }
        let step = self.travel.signum();
        self.travel = 0;
        self.stepped = Some(now);
        step
    }
}

/// The two hardware PTT inputs, behind the Hardware Control switch. An input keys only if it
/// is pressed while armed: arming, or waking, with it already down does nothing.
#[derive(Debug, Default)]
pub struct Arbiter {
    was: [bool; 2],
    live: [bool; 2],
    ticked: Option<Instant>,
}

/// A gap this long between updates means the computer slept or stalled.
const STALL: Duration = Duration::from_secs(1);

impl Arbiter {
    /// Whether to transmit. `inputs` are the RC-28 or controller button, and the
    /// hotkey.
    pub fn update(&mut self, now: Instant, armed: bool, inputs: [bool; 2]) -> bool {
        let stalled = self.ticked.is_some_and(|t| now.duration_since(t) >= STALL);
        self.ticked = Some(now);
        for i in 0..2 {
            if !inputs[i] || !armed || stalled {
                self.live[i] = false;
            } else if !self.was[i] {
                self.live[i] = true;
            }
            self.was[i] = inputs[i];
        }
        self.live[0] || self.live[1]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(t: Instant, n: u64) -> Instant {
        t + Duration::from_millis(n)
    }

    #[test]
    fn reports_and_lights() {
        let mut data = [0; 32];
        data[..6].copy_from_slice(&[1, 3, 0, 2, 0, 0x06]);
        assert_eq!(parse(&data), Some(Report { dial: -3, ptt: true, f: [false, false] }));
        data[..6].copy_from_slice(&[1, 0, 0, 0, 0, 0x03]);
        assert_eq!(parse(&data), Some(Report { dial: 0, ptt: false, f: [false, true] }));
        assert_eq!(parse(&[2, 0, 0, 0, 0, 7]), None);
        assert_eq!(parse(&[1, 0]), None);
        assert_eq!(led_report(Leds::default())[..3], [0, 1, 0x0F]);
        assert_eq!(led_report(Leds { transmit: true, link: true, ..Leds::default() })[2], 0x06);
    }

    #[test]
    fn short_press_on_release_long_press_after_a_second() {
        let (t, mut b) = (Instant::now(), Buttons::default());
        assert!(b.update(t, [true, false], [true, true]).is_empty());
        assert_eq!(b.update(ms(t, 200), [false, false], [true, true]), [Press::Short(0)]);
        b.update(ms(t, 300), [false, true], [true, true]);
        assert!(b.update(ms(t, 1200), [false, true], [true, true]).is_empty());
        assert_eq!(b.update(ms(t, 1300), [false, true], [true, true]), [Press::Long(1)]);
        assert!(b.update(ms(t, 2500), [false, true], [true, true]).is_empty());
        assert!(b.update(ms(t, 2600), [false, false], [true, true]).is_empty());
        // Nothing to do on a hold: the press still counts.
        b.update(ms(t, 3000), [true, false], [false, false]);
        assert!(b.update(ms(t, 5000), [true, false], [false, false]).is_empty());
        assert_eq!(b.update(ms(t, 5100), [false, false], [false, false]), [Press::Short(0)]);
    }

    #[test]
    fn dial_needs_a_real_turn_for_each_channel() {
        let (t, mut d) = (Instant::now(), Detent::default());
        assert_eq!(d.turn(t, 10, 25), 0);
        assert_eq!(d.turn(ms(t, 50), 10, 25), 0);
        assert_eq!(d.turn(ms(t, 100), 10, 25), 1);
        // Spinning on does nothing for a moment.
        assert_eq!(d.turn(ms(t, 200), 40, 25), 0);
        assert_eq!(d.turn(ms(t, 500), -20, 25), 0);
        // A pause forgets what had built up.
        assert_eq!(d.turn(ms(t, 1500), -20, 25), 0);
        assert_eq!(d.turn(ms(t, 1550), -20, 25), -1);
    }

    #[test]
    fn hardware_ptt_needs_arming_and_a_fresh_press() {
        let (t, mut a) = (Instant::now(), Arbiter::default());
        assert!(!a.update(t, false, [true, false]));
        // Armed with the button already down.
        assert!(!a.update(ms(t, 30), true, [true, false]));
        assert!(!a.update(ms(t, 60), true, [false, false]));
        assert!(a.update(ms(t, 90), true, [true, false]));
        assert!(a.update(ms(t, 120), true, [true, true]));
        assert!(a.update(ms(t, 150), true, [false, true]));
        assert!(!a.update(ms(t, 180), false, [false, true]));
        assert!(!a.update(ms(t, 210), true, [false, true]));
        assert!(!a.update(ms(t, 240), true, [false, false]));
        assert!(a.update(ms(t, 270), true, [false, true]));
        // The computer slept with the key down.
        assert!(!a.update(ms(t, 9000), true, [false, true]));
        assert!(!a.update(ms(t, 9030), true, [false, true]));
    }
}
