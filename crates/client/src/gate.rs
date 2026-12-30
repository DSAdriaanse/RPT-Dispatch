// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! The one path from a push-to-talk input to the transmitter.
//!
//! Any doubt (lost connection, a hold that stops being confirmed, the time-out)
//! unkeys. It stays unkeyed until the input is released and pressed again,
//! except that a hold confirmed across a network may resume (see
//! `resume_after_gaps`).

use std::time::{Duration, Instant};

/// Whether to be keyed right now.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct State {
    pub keyed: bool,
    /// Set once, on the poll where the time-out timer unkeys.
    pub timed_out: bool,
}

/// The push to talk safety: confirmation and time-out. It locks until released.
#[derive(Debug)]
pub struct Gate {
    timeout: Duration,
    pressed: bool,
    confirm_by: Option<Instant>,
    keyed_since: Option<Instant>,
    locked: bool,
    /// Whether an unconfirmed hold may come back without a fresh press.
    resumes: bool,
    /// Unkeyed for want of confirmation, and able to come back.
    waiting: bool,
    /// The hold has just been dropped and nobody has been told.
    dropped: bool,
}

impl Gate {
    /// A gate with this time-out.
    pub fn new(timeout: Duration) -> Self {
        Gate {
            timeout,
            pressed: false,
            confirm_by: None,
            keyed_since: None,
            locked: false,
            resumes: false,
            waiting: false,
            dropped: false,
        }
    }

    /// For a button on the far side of a network. A gap in its confirmations
    /// still unkeys, but keys up again if they return before it is let go.
    /// The time-out keeps counting from the first key-up.
    pub fn resume_after_gaps(&mut self) {
        self.resumes = true;
    }

    /// Whether a gap has unkeyed a hold that may yet come back.
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }

    /// True once for each time a gap unkeys a hold that may come back.
    pub fn take_drop(&mut self) -> bool {
        std::mem::take(&mut self.dropped)
    }

    /// The limit for the next transmission.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// The input is down. With `confirm_within`, this must be called again
    /// within that time or the transmitter unkeys.
    pub fn press(&mut self, now: Instant, confirm_within: Option<Duration>) {
        self.expire(now);
        if !self.locked {
            self.pressed = true;
            self.waiting = false;
            self.confirm_by = confirm_within.map(|d| now + d);
        }
    }

    /// Let go. This also clears a lock.
    pub fn release(&mut self) {
        self.pressed = false;
        self.locked = false;
        self.confirm_by = None;
        self.keyed_since = None;
        self.waiting = false;
    }

    /// Whether push to talk is held.
    pub fn is_pressed(&self) -> bool {
        self.pressed
    }

    /// Decide whether the transmitter should be keyed now.
    pub fn poll(&mut self, now: Instant, connected: bool) -> State {
        self.expire(now);
        if !self.pressed {
            return State::default();
        }
        if !connected {
            self.lock();
            return State::default();
        }
        let since = *self.keyed_since.get_or_insert(now);
        if now.duration_since(since) >= self.timeout {
            self.lock();
            return State { keyed: false, timed_out: true };
        }
        State { keyed: true, timed_out: false }
    }

    /// Unkey if a hold that needs confirming has gone unconfirmed.
    pub fn expire(&mut self, now: Instant) {
        if self.pressed && self.confirm_by.is_some_and(|t| now > t) {
            if self.resumes {
                (self.pressed, self.confirm_by) = (false, None);
                (self.waiting, self.dropped) = (true, true);
            } else {
                self.lock();
            }
        }
    }

    /// Stop transmitting until push to talk is released.
    fn lock(&mut self) {
        self.pressed = false;
        self.locked = true;
        self.keyed_since = None;
        self.waiting = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOLD: Option<Duration> = Some(Duration::from_millis(750));

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn keys_while_held_and_unkeys_on_release() {
        let (mut g, t) = (Gate::new(ms(10_000)), Instant::now());
        g.press(t, HOLD);
        assert!(g.poll(t, true).keyed);
        g.release();
        assert!(!g.poll(t, true).keyed);
    }

    #[test]
    fn time_out_unkeys_and_needs_a_fresh_press() {
        let (mut g, t) = (Gate::new(ms(1000)), Instant::now());
        g.press(t, None);
        assert!(g.poll(t, true).keyed);
        assert_eq!(g.poll(t + ms(1000), true), State { keyed: false, timed_out: true });
        g.press(t + ms(1100), None);
        assert_eq!(g.poll(t + ms(1100), true), State::default());
        g.release();
        g.press(t + ms(1200), None);
        assert!(g.poll(t + ms(1200), true).keyed);
    }

    #[test]
    fn a_hold_that_is_not_confirmed_unkeys_and_stays_unkeyed() {
        let (mut g, t) = (Gate::new(ms(10_000)), Instant::now());
        g.press(t, HOLD);
        assert!(g.poll(t, true).keyed);
        assert!(!g.poll(t + ms(800), true).keyed);
        g.press(t + ms(900), HOLD);
        assert!(!g.poll(t + ms(900), true).keyed);
    }

    #[test]
    fn a_late_confirmation_does_not_revive_the_hold() {
        let (mut g, t) = (Gate::new(ms(10_000)), Instant::now());
        g.press(t, HOLD);
        g.press(t + ms(2000), HOLD);
        assert!(!g.poll(t + ms(2000), true).keyed);
    }

    #[test]
    fn a_networked_hold_resumes_after_a_gap_but_keeps_its_time_out() {
        let (mut g, t) = (Gate::new(ms(3000)), Instant::now());
        g.resume_after_gaps();
        g.press(t, HOLD);
        assert!(g.poll(t, true).keyed);
        assert!(!g.poll(t + ms(800), true).keyed);
        assert!(g.is_waiting() && g.take_drop() && !g.take_drop());
        g.press(t + ms(900), HOLD);
        assert!(g.poll(t + ms(900), true).keyed);
        g.press(t + ms(2900), HOLD);
        g.press(t + ms(3000), HOLD);
        assert!(g.poll(t + ms(3000), true).timed_out, "counted from the first key-up");
        g.press(t + ms(3100), HOLD);
        assert!(!g.poll(t + ms(3100), true).keyed);
    }

    #[test]
    fn a_lost_connection_unkeys_until_pressed_again() {
        let (mut g, t) = (Gate::new(ms(10_000)), Instant::now());
        g.press(t, None);
        assert!(g.poll(t, true).keyed);
        assert!(!g.poll(t, false).keyed);
        assert!(!g.poll(t, true).keyed);
    }
}
