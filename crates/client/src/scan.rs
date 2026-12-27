//! Which node is heard while scanning: one at a time, holding on it briefly
//! after it goes quiet, with the transmit node taking priority.

use std::time::{Duration, Instant};

pub const HANG: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub struct Scan {
    held: Option<u32>,
    quiet_since: Option<Instant>,
}

impl Scan {
    /// `busy` lists the scanned nodes that have traffic.
    pub fn step(&mut self, now: Instant, busy: &[u32], priority: Option<u32>) -> Option<u32> {
        if let Some(p) = priority.filter(|p| busy.contains(p)) {
            (self.held, self.quiet_since) = (Some(p), None);
        } else if let Some(held) = self.held {
            if busy.contains(&held) {
                self.quiet_since = None;
            } else if now.duration_since(*self.quiet_since.get_or_insert(now)) >= HANG {
                (self.held, self.quiet_since) = (None, None);
            }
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

    #[test]
    fn holds_through_the_hang_time_then_moves_on() {
        let (mut s, t) = (Scan::default(), Instant::now());
        assert_eq!(s.step(t, &[2], None), Some(2));
        assert_eq!(s.step(t, &[1, 2], None), Some(2));
        assert_eq!(s.step(t, &[1], None), Some(2));
        assert_eq!(s.step(t + HANG, &[1], None), Some(1));
        assert_eq!(s.step(t + HANG * 2, &[], None), Some(1));
        assert_eq!(s.step(t + HANG * 3, &[], None), None);
    }

    #[test]
    fn the_priority_node_interrupts() {
        let (mut s, t) = (Scan::default(), Instant::now());
        assert_eq!(s.step(t, &[2], Some(7)), Some(2));
        assert_eq!(s.step(t, &[2, 7], Some(7)), Some(7));
    }
}
