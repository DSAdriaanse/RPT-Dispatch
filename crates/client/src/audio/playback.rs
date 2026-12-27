//! Converts received 8 kHz audio to the speaker's rate with a windowed-sinc
//! low-pass, and holds back a little audio to ride out network jitter.

use std::collections::VecDeque;
use std::f64::consts::PI;

const TAPS: usize = 32;
/// Just under half of 8 kHz, as a fraction of the input rate.
const CUTOFF: f64 = 0.45;
/// 60 ms must be queued before playback starts, or restarts after running dry.
const PREFILL: usize = 480;

pub struct Playback {
    rate: u32,
    acc: u32,
    history: [f32; TAPS],
    playing: bool,
    waited: u32,
}

impl Playback {
    pub fn new(rate: u32) -> Self {
        Playback { rate, acc: 0, history: [0.0; TAPS], playing: false, waited: 0 }
    }

    /// The next output sample, taking input from `queue` as needed.
    pub fn next(&mut self, queue: &mut VecDeque<i16>) -> i16 {
        self.acc += 8000;
        while self.acc >= self.rate {
            self.acc -= self.rate;
            let sample = self.input(queue);
            self.history.copy_within(1.., 0);
            self.history[TAPS - 1] = sample;
        }
        // How far this output falls between two input samples.
        let frac = self.acc as f64 / self.rate as f64;
        let (mut sum, mut weight) = (0.0, 0.0);
        for (i, &h) in self.history.iter().enumerate() {
            let x = i as f64 - (TAPS / 2 - 1) as f64 - frac;
            let sinc = if x.abs() < 1e-9 { 1.0 } else { (2.0 * PI * CUTOFF * x).sin() / (2.0 * PI * CUTOFF * x) };
            let window = 0.54 + 0.46 * (2.0 * PI * x / TAPS as f64).cos();
            sum += h as f64 * sinc * window;
            weight += sinc * window;
        }
        (sum / weight).round().clamp(-32768.0, 32767.0) as i16
    }

    fn input(&mut self, queue: &mut VecDeque<i16>) -> f32 {
        if !self.playing {
            // Short bursts, such as a courtesy tone, must still play.
            if !queue.is_empty() {
                self.waited += 1;
            }
            self.playing = queue.len() >= PREFILL || self.waited as usize >= PREFILL;
            if !self.playing {
                return 0.0;
            }
            self.waited = 0;
        }
        match queue.pop_front() {
            Some(s) => s as f32,
            None => {
                self.playing = false;
                0.0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strength of one frequency in a 48 kHz signal.
    fn level(samples: &[i16], hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &s) in samples.iter().enumerate() {
            let a = 2.0 * PI * hz * n as f64 / 48000.0;
            re += s as f64 * a.cos();
            im += s as f64 * a.sin();
        }
        2.0 * (re * re + im * im).sqrt() / samples.len() as f64
    }

    #[test]
    fn tone_passes_and_its_images_do_not() {
        let mut queue: VecDeque<i16> =
            (0..8000).map(|n| ((2.0 * PI * 1000.0 * n as f64 / 8000.0).sin() * 8000.0) as i16).collect();
        let mut p = Playback::new(48000);
        let out: Vec<i16> = (0..24000).map(|_| p.next(&mut queue)).collect();
        let steady = &out[4800..];
        assert!((level(steady, 1000.0) - 8000.0).abs() < 400.0);
        assert!(level(steady, 7000.0) < 80.0, "image at 7 kHz");
        assert!(level(steady, 9000.0) < 80.0, "image at 9 kHz");
    }

    #[test]
    fn a_burst_shorter_than_the_prefill_still_plays() {
        let mut queue: VecDeque<i16> = std::iter::repeat_n(8000, 160).collect();
        let mut p = Playback::new(48000);
        let loudest = (0..9600).map(|_| p.next(&mut queue)).max().unwrap();
        assert!(loudest > 7000);
    }
}
