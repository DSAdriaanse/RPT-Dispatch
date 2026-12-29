// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! What goes out while keyed, one 20 ms frame at a time: an optional MDC ID,
//! the talk-permit pause, the microphone, and an optional closing ID.

use std::collections::VecDeque;

use crate::mdc;

pub type Frame = [i16; 160];
const SILENCE: Frame = [0; 160];
/// Silence after a closing ID, so it is not clipped.
const TAIL_FRAMES: usize = 5;
/// The mic stays shut while the permit tone plays, and this much longer (80 ms)
/// for the speaker and microphone buffers to clear.
const GUARD_FRAMES: usize = 4;
/// Give up waiting for the tone after this long, if the speaker has stalled.
const TONE_LIMIT: usize = 20;
/// What MDC1200 to send with a transmission.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mdc {
    pub begin: bool,
    pub end: bool,
    pub unit: u16,
    /// Silence between keying and the opening ID, for far receivers to open.
    pub pre_delay_ms: u32,
}

#[derive(Debug, PartialEq)]
// Returned by value fifty times a second; not worth boxing.
#[allow(clippy::large_enum_variant)]
pub enum Step {
    /// Send this frame; `None` means take it from the microphone.
    Send(Option<Frame>),
    /// The closing ID has gone: unkey now.
    Done,
}

/// The audio sent around one transmission: MDC, permit tone and tail.
#[derive(Debug, Default)]
pub struct Transmission {
    mdc: Mdc,
    script: VecDeque<Frame>,
    /// Play the permit tone once the script has run.
    permit: bool,
    /// While the tone is being waited for: frames waited so far.
    waiting: Option<usize>,
    guard: usize,
    closing: bool,
}

/// Cut samples into 20 ms frames.
fn frames(samples: &[i16]) -> impl Iterator<Item = Frame> + '_ {
    samples.chunks(160).map(|c| {
        let mut f = SILENCE;
        f[..c.len()].copy_from_slice(c);
        f
    })
}

impl Transmission {
    /// Plan the opening of a transmission.
    pub fn start(mdc_settings: Mdc, permit: bool) -> Self {
        let mut script = VecDeque::new();
        if mdc_settings.begin {
            script.extend(std::iter::repeat_n(SILENCE, mdc_settings.pre_delay_ms.min(2000) as usize / 20));
            script.extend(frames(&mdc::burst(mdc::PTT_ID, mdc::ARG_BEGIN, mdc_settings.unit)));
        }
        Transmission { mdc: mdc_settings, script, permit, waiting: None, guard: 0, closing: false }
    }

    /// The input was released. Returns `false` if there is nothing left to send.
    pub fn release(&mut self) -> bool {
        if !self.closing {
            self.closing = true;
            self.script.clear();
            if self.mdc.end {
                self.script.push_back(SILENCE);
                self.script.extend(frames(&mdc::burst(mdc::PTT_ID, mdc::ARG_END, self.mdc.unit)));
                self.script.extend(std::iter::repeat_n(SILENCE, TAIL_FRAMES));
            }
        }
        !self.script.is_empty()
    }

    /// Pressed again before the closing ID finished.
    pub fn resume(&mut self) {
        if self.closing {
            self.closing = false;
            self.script.clear();
        }
    }

    /// The next frame. The second value is `true` when the permit tone is due.
    /// `tone_playing` says whether the speaker is still sounding it.
    pub fn next(&mut self, tone_playing: bool) -> (Step, bool) {
        if let Some(frame) = self.script.pop_front() {
            return (Step::Send(Some(frame)), false);
        }
        if self.closing {
            return (Step::Done, false);
        }
        if std::mem::take(&mut self.permit) {
            self.waiting = Some(0);
            return (Step::Send(Some(SILENCE)), true);
        }
        if let Some(waited) = self.waiting {
            if tone_playing && waited < TONE_LIMIT {
                self.waiting = Some(waited + 1);
                return (Step::Send(Some(SILENCE)), false);
            }
            (self.waiting, self.guard) = (None, GUARD_FRAMES);
        }
        if self.guard > 0 {
            self.guard -= 1;
            return (Step::Send(Some(SILENCE)), false);
        }
        (Step::Send(None), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Silent and data frames before the mic opens, with a tone that sounds for
    /// `tone` frames.
    fn run(t: &mut Transmission, tone: usize) -> (usize, bool) {
        let (mut scripted, mut left, mut due) = (0, 0, false);
        loop {
            match t.next(left > 0) {
                (Step::Send(Some(_)), start) => {
                    scripted += 1;
                    left = if start { tone } else { left.saturating_sub(1) };
                    due |= start;
                }
                _ => return (scripted, due),
            }
        }
    }

    #[test]
    fn mic_opens_after_the_opening_id_and_permit_tone() {
        let mdc = Mdc { begin: true, end: true, unit: 7, pre_delay_ms: 300 };
        let mut t = Transmission::start(mdc, true);
        // 15 frames of pre-delay, 9 of MDC, the tone's start and 8 frames, the guard.
        assert_eq!(run(&mut t, 8), (15 + 9 + 1 + 8 + GUARD_FRAMES, true));
        assert!(t.release());
        let (closing, _) = run(&mut t, 0);
        assert_eq!(closing, 1 + 9 + TAIL_FRAMES);
        assert_eq!(t.next(false), (Step::Done, false));
    }

    #[test]
    fn a_late_tone_keeps_the_mic_shut_but_not_for_ever() {
        let mut t = Transmission::start(Mdc::default(), true);
        assert_eq!(run(&mut t, 12).0, 1 + 12 + GUARD_FRAMES);
        let mut t = Transmission::start(Mdc::default(), true);
        assert_eq!(run(&mut t, 1000).0, 1 + TONE_LIMIT + GUARD_FRAMES);
    }

    #[test]
    fn without_mdc_release_unkeys_at_once() {
        let mut t = Transmission::start(Mdc::default(), false);
        assert_eq!(t.next(false), (Step::Send(None), false));
        assert!(!t.release());
    }
}
