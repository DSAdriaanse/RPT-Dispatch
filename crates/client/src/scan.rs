// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which node is heard while scanning: one at a time, with the transmit node
//! taking priority. The three ways of resuming are those of a radio scanner:
//! carrier operated (move on once quiet), time operated (move on after a set
//! time, busy or not) and stop.

use std::time::{Duration, Instant};

/// What to do once the scan has landed on a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    /// Move on once the node has been quiet for this long.
    After(Duration),
    /// Move on this long after landing, whether or not it is still busy.
    Timed(Duration),
    /// Stay on it.
    Never,
}

/// Which node scanning has stopped on, and since when.
#[derive(Debug, Default)]
pub struct Scan {
    held: Option<u32>,
    quiet_since: Option<Instant>,
    /// When the held node was landed on, and the last one left on time.
    since: Option<Instant>,
    last: Option<u32>,
    priority_was_busy: bool,
}

impl Scan {
    /// `eligible` lists the nodes in the scan group, `busy` those of them with
    /// traffic.
    pub fn step(
        &mut self,
        now: Instant,
        eligible: &[u32],
        busy: &[u32],
        priority: Option<u32>,
        resume: Resume,
    ) -> Option<u32> {
        // A node that was dropped or unchecked cannot be held.
        if self.held.is_some_and(|h| !eligible.contains(&h)) {
            self.reset();
        }
        let priority = priority.filter(|p| busy.contains(p));
        // On a time limit the transmit node interrupts only as it comes on, or
        // it would take the scan straight back every time.
        let timed = matches!(resume, Resume::Timed(_));
        let interrupts = priority.filter(|_| !timed || !self.priority_was_busy);
        self.priority_was_busy = priority.is_some();
        match (self.held, resume) {
            (Some(_), Resume::Never) => {}
            _ if interrupts.is_some() => {
                if self.held != interrupts {
                    self.since = Some(now);
                }
                (self.held, self.quiet_since) = (interrupts, None);
            }
            (Some(held), Resume::Timed(limit)) => {
                if self.since.is_some_and(|t| now.duration_since(t) >= limit) {
                    (self.held, self.since, self.last) = (None, None, Some(held));
                }
            }
            (Some(held), Resume::After(dwell)) => {
                if busy.contains(&held) {
                    self.quiet_since = None;
                } else if now.duration_since(*self.quiet_since.get_or_insert(now)) >= dwell {
                    self.release();
                }
            }
            (None, _) => {}
        }
        if self.held.is_none() {
            // Take the busy nodes in turn after the one just left.
            let after = self.last.and_then(|last| {
                let higher = busy.iter().copied().find(|&id| id > last);
                higher.or_else(|| busy.iter().copied().find(|&id| id != last))
            });
            self.held = after.or_else(|| busy.first().copied());
            self.since = self.held.map(|_| now);
        }
        self.held
    }

    /// Start scanning afresh.
    pub fn reset(&mut self) {
        *self = Scan::default();
    }

    /// Move on from the held node.
    fn release(&mut self) {
        (self.held, self.quiet_since, self.since) = (None, None, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DWELL: Duration = Duration::from_secs(5);
    const ALL: [u32; 4] = [1, 2, 3, 7];

    #[test]
    fn holds_through_the_dwell_time_then_moves_on() {
        let (mut s, t, r) = (Scan::default(), Instant::now(), Resume::After(DWELL));
        assert_eq!(s.step(t, &ALL, &[2], None, r), Some(2));
        assert_eq!(s.step(t, &ALL, &[1, 2], None, r), Some(2));
        assert_eq!(s.step(t, &ALL, &[1], None, r), Some(2));
        assert_eq!(s.step(t + DWELL, &ALL, &[1], None, r), Some(1));
        assert_eq!(s.step(t + DWELL * 2, &ALL, &[], None, r), Some(1));
        assert_eq!(s.step(t + DWELL * 3, &ALL, &[], None, r), None);
    }

    #[test]
    fn the_priority_node_interrupts() {
        let (mut s, t, r) = (Scan::default(), Instant::now(), Resume::After(DWELL));
        assert_eq!(s.step(t, &ALL, &[2], Some(7), r), Some(2));
        assert_eq!(s.step(t, &ALL, &[2, 7], Some(7), r), Some(7));
    }

    #[test]
    fn time_operated_takes_busy_nodes_in_turn() {
        let (mut s, t, r) = (Scan::default(), Instant::now(), Resume::Timed(DWELL));
        assert_eq!(s.step(t, &ALL, &[2, 7], Some(7), r), Some(7));
        assert_eq!(s.step(t + DWELL, &ALL, &[2, 7], Some(7), r), Some(2));
        assert_eq!(s.step(t + DWELL * 2, &ALL, &[2, 7], Some(7), r), Some(7));
        // The only busy node is taken again.
        assert_eq!(s.step(t + DWELL * 3, &ALL, &[3], Some(7), r), Some(3));
        assert_eq!(s.step(t + DWELL * 4, &ALL, &[3], Some(7), r), Some(3));
        // The transmit node coming on interrupts at once.
        assert_eq!(s.step(t + DWELL * 4, &ALL, &[3, 7], Some(7), r), Some(7));
        assert_eq!(s.step(t + DWELL * 6, &ALL, &[], Some(7), r), None);
    }

    #[test]
    fn stop_mode_stays_put_until_the_node_leaves_the_group() {
        let (mut s, t) = (Scan::default(), Instant::now());
        assert_eq!(s.step(t, &ALL, &[2], None, Resume::Never), Some(2));
        assert_eq!(s.step(t + DWELL * 9, &ALL, &[7], Some(7), Resume::Never), Some(2));
        assert_eq!(s.step(t, &[1, 3], &[1], None, Resume::Never), Some(1));
    }
}
