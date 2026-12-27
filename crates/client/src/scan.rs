//! Which node is heard while scanning: one at a time, with the transmit node
//! taking priority. After a node goes quiet the scan either waits and moves on,
//! or stays there until scan is switched off.

use std::time::{Duration, Instant};

/// What to do once the scan has landed on a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    /// Move on once the node has been quiet for this long.
    After(Duration),
    /// Stay on it.
    Never,
}

#[derive(Debug, Default)]
pub struct Scan {
    held: Option<u32>,
    quiet_since: Option<Instant>,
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
        match (self.held, resume) {
            (Some(_), Resume::Never) => {}
            _ if priority.is_some() => (self.held, self.quiet_since) = (priority, None),
            (Some(held), Resume::After(dwell)) => {
                if busy.contains(&held) {
                    self.quiet_since = None;
                } else if now.duration_since(*self.quiet_since.get_or_insert(now)) >= dwell {
                    self.reset();
                }
            }
            (None, _) => {}
        }
        if self.held.is_none() {
            self.held = busy.first().copied();
        }
        self.held
    }

    pub fn reset(&mut self) {
        *self = Scan::default();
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
    fn stop_mode_stays_put_until_the_node_leaves_the_group() {
        let (mut s, t) = (Scan::default(), Instant::now());
        assert_eq!(s.step(t, &ALL, &[2], None, Resume::Never), Some(2));
        assert_eq!(s.step(t + DWELL * 9, &ALL, &[7], Some(7), Resume::Never), Some(2));
        assert_eq!(s.step(t, &[1, 3], &[1], None, Resume::Never), Some(1));
    }
}
