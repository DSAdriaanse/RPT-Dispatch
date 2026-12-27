//! What goes out while keyed, one 20 ms frame at a time: an optional MDC ID,
//! the talk-permit pause, the microphone, and an optional closing ID.

use std::collections::VecDeque;

use crate::mdc;

pub type Frame = [i16; 160];
const SILENCE: Frame = [0; 160];
/// Silence after a closing ID, so it is not clipped.
const TAIL_FRAMES: usize = 5;
/// Frames held silent while the permit tone plays locally (160 ms).
const PERMIT_FRAMES: usize = 8;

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

#[derive(Debug, Default)]
pub struct Transmission {
    mdc: Mdc,
    script: VecDeque<Frame>,
    /// Play the permit tone once the script has run.
    permit: bool,
    silent: usize,
    closing: bool,
}

fn frames(samples: &[i16]) -> impl Iterator<Item = Frame> + '_ {
    samples.chunks(160).map(|c| {
        let mut f = SILENCE;
        f[..c.len()].copy_from_slice(c);
        f
    })
}

impl Transmission {
    pub fn start(mdc_settings: Mdc, permit: bool) -> Self {
        let mut script = VecDeque::new();
        if mdc_settings.begin {
            script.extend(std::iter::repeat_n(SILENCE, mdc_settings.pre_delay_ms.min(2000) as usize / 20));
            script.extend(frames(&mdc::burst(mdc::PTT_ID, mdc::ARG_BEGIN, mdc_settings.unit)));
        }
        Transmission { mdc: mdc_settings, script, permit, silent: 0, closing: false }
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
    pub fn next(&mut self) -> (Step, bool) {
        if let Some(frame) = self.script.pop_front() {
            return (Step::Send(Some(frame)), false);
        }
        if self.closing {
            return (Step::Done, false);
        }
        let tone = std::mem::take(&mut self.permit);
        if tone {
            self.silent = PERMIT_FRAMES;
        }
        if self.silent > 0 {
            self.silent -= 1;
            return (Step::Send(Some(SILENCE)), tone);
        }
        (Step::Send(None), false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &mut Transmission) -> (usize, bool) {
        let (mut scripted, mut tone) = (0, false);
        loop {
            match t.next() {
                (Step::Send(Some(_)), due) => {
                    scripted += 1;
                    tone |= due;
                }
                _ => return (scripted, tone),
            }
        }
    }

    #[test]
    fn mic_opens_after_the_opening_id_and_permit_tone() {
        let mdc = Mdc { begin: true, end: true, unit: 7, pre_delay_ms: 300 };
        let mut t = Transmission::start(mdc, true);
        // 15 frames of pre-delay, 9 of MDC, 8 of permit tone.
        assert_eq!(run(&mut t), (32, true));
        assert!(t.release());
        let (closing, _) = run(&mut t);
        assert_eq!(closing, 1 + 9 + TAIL_FRAMES);
        assert_eq!(t.next(), (Step::Done, false));
    }

    #[test]
    fn without_mdc_release_unkeys_at_once() {
        let mut t = Transmission::start(Mdc::default(), false);
        assert_eq!(t.next(), (Step::Send(None), false));
        assert!(!t.release());
    }
}
