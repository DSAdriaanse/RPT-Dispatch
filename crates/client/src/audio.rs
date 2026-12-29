// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Microphone and speaker at 8 kHz, plus a test tone and courtesy tone.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use crate::tones;
use playback::Jitter;

type Queue = Arc<Mutex<VecDeque<i16>>>;

/// Everything heard from the speaker, summed at 8 kHz.
#[derive(Default)]
struct Mixer {
    /// Audio per node, with its gain: what the node sends, and another user of
    /// the same gateway talking on it. Two streams cannot share one queue.
    sources: BTreeMap<u32, ([Jitter; 2], f32)>,
    /// Locally generated tones, played one after another.
    tones: VecDeque<i16>,
    /// The talk-deny tone sounds for as long as this is set.
    deny: bool,
    deny_phase: u32,
    volume: f32,
}

impl Mixer {
    /// The next sample: every source mixed at its own level, with tones on top.
    fn next(&mut self) -> i16 {
        let mut sum = 0.0;
        for (streams, gain) in self.sources.values_mut() {
            for jitter in streams {
                sum += f32::from(jitter.next()) * *gain;
            }
        }
        sum += f32::from(self.tones.pop_front().unwrap_or(0));
        if self.deny {
            sum += f32::from(tones::deny_sample(self.deny_phase));
            self.deny_phase = self.deny_phase.wrapping_add(1);
        }
        (sum * self.volume).clamp(-32768.0, 32767.0) as i16
    }
}

/// The far end of audio that is not this computer's: a front end elsewhere
/// supplies the microphone and takes what would be played.
#[derive(Clone)]
pub struct Remote {
    mic: Queue,
    /// Times the microphone audio ran out part way through a transmission.
    dry: Arc<AtomicU32>,
    mixer: Arc<Mutex<Mixer>>,
}

impl Default for Remote {
    fn default() -> Self {
        let mixer = Arc::new(Mutex::new(Mixer { volume: 1.0, ..Mixer::default() }));
        Remote { mic: Queue::default(), dry: Arc::default(), mixer }
    }
}

impl Remote {
    /// Microphone audio at 8 kHz. No more than 300 ms is held.
    pub fn push_mic(&self, samples: &[i16]) {
        let mut queue = self.mic.lock().unwrap();
        queue.extend(samples);
        while queue.len() > MIC_LIMIT {
            queue.pop_front();
        }
    }

    /// How many times the microphone ran dry since this was last asked.
    pub fn take_dry(&self) -> u32 {
        self.dry.swap(0, Ordering::Relaxed)
    }

    /// The next 20 ms of speaker audio. Call this every 20 ms.
    pub fn pull(&self) -> [i16; 160] {
        let mut mixer = self.mixer.lock().unwrap();
        std::array::from_fn(|_| mixer.next())
    }
}

/// Held back from a remote microphone, whose audio arrives unevenly.
const CUSHION: usize = 640;
const MIC_LIMIT: usize = 2400;

/// The sound devices, or a stand-in for them, as the engine sees them.
pub struct Audio {
    mic: Queue,
    /// Set for a remote microphone.
    remote: Option<(std::cell::Cell<bool>, Arc<AtomicU32>)>,
    mixer: Arc<Mutex<Mixer>>,
    tone: bool,
    phase: std::cell::Cell<u32>,
    note: Option<String>,
    #[cfg(feature = "audio")]
    _streams: Vec<cpal::Stream>,
}

impl Audio {
    /// `mic_name` and `speaker_name` of `None` mean the system default.
    pub fn open(tone: bool, mic_name: Option<&str>, speaker_name: Option<&str>) -> Self {
        #[allow(unused_mut)]
        let mut audio = Audio {
            mic: Queue::default(),
            remote: None,
            mixer: Arc::new(Mutex::new(Mixer { volume: 1.0, ..Mixer::default() })),
            tone,
            phase: Default::default(),
            note: None,
            #[cfg(feature = "audio")]
            _streams: Vec::new(),
        };
        #[cfg(feature = "audio")]
        {
            let (streams, problems) =
                device::open(audio.mic.clone(), audio.mixer.clone(), !tone, mic_name, speaker_name);
            audio._streams = streams;
            if !problems.is_empty() {
                audio.note = Some(problems.join(" "));
            }
        }
        #[cfg(not(feature = "audio"))]
        {
            let _ = (mic_name, speaker_name);
            audio.note = Some("Built without audio: use --tone to transmit.".into());
        }
        audio
    }

    /// No sound devices: audio goes to and from `remote`.
    pub fn remote(remote: &Remote) -> Self {
        Audio {
            mic: remote.mic.clone(),
            remote: Some((Default::default(), remote.dry.clone())),
            mixer: remote.mixer.clone(),
            tone: false,
            phase: Default::default(),
            note: None,
            #[cfg(feature = "audio")]
            _streams: Vec::new(),
        }
    }

    /// A warning about the devices, such as a missing microphone.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// Throw away sound captured before now.
    pub fn discard_mic(&self) {
        self.mic.lock().unwrap().clear();
        if let Some((running, _)) = &self.remote {
            running.set(false);
        }
    }

    /// The next 20 ms to transmit, if available.
    pub fn mic_frame(&self) -> Option<[i16; 160]> {
        let mut frame = [0i16; 160];
        if self.tone {
            let start = self.phase.get();
            for (i, s) in frame.iter_mut().enumerate() {
                let t = (start + i as u32) as f32 / 8000.0;
                *s = ((t * 1000.0 * std::f32::consts::TAU).sin() * 8000.0) as i16;
            }
            self.phase.set((start + 160) % 8000);
        } else {
            let mut mic = self.mic.lock().unwrap();
            match &self.remote {
                // Silence while the cushion fills keeps the frames evenly timed.
                Some((running, _)) if !running.get() && mic.len() < CUSHION => return Some(frame),
                Some((running, dry)) if mic.len() < 160 => {
                    running.set(false);
                    dry.fetch_add(1, Ordering::Relaxed);
                    return Some(frame);
                }
                Some((running, _)) => running.set(true),
                None if mic.len() < 160 => return None,
                None => {}
            }
            for s in frame.iter_mut() {
                *s = mic.pop_front().unwrap_or(0);
            }
        }
        Some(frame)
    }

    /// The microphone is the test tone, which never runs out.
    pub fn is_tone(&self) -> bool {
        self.tone
    }

    /// Hold back more of `source` each time it runs dry, for audio that has
    /// crossed a network in bursts.
    pub fn adaptive(&self, source: u32) {
        let mut mixer = self.mixer.lock().unwrap();
        let (streams, gain) = mixer.sources.entry(source).or_default();
        *gain = 1.0;
        streams[0].adapt();
    }

    /// Set the receive volume.
    pub fn set_volume(&self, volume: f32) {
        self.mixer.lock().unwrap().volume = volume.clamp(0.0, 2.0);
    }

    /// Set one source's gain; 0 silences it.
    pub fn set_gain(&self, source: u32, gain: f32) {
        let mut mixer = self.mixer.lock().unwrap();
        let entry = mixer.sources.entry(source).or_default();
        if entry.1 == 0.0 && gain > 0.0 {
            // Do not play what arrived while it was silent.
            entry.0.iter_mut().for_each(Jitter::clear);
        }
        entry.1 = gain;
    }

    /// What the node sends.
    pub fn play(&self, source: u32, samples: &[i16]) {
        self.queue(source, 0, samples);
    }

    /// Another gateway user talking on the node.
    pub fn play_relay(&self, source: u32, samples: &[i16]) {
        self.queue(source, 1, samples);
    }

    /// Add received samples to one source's buffer.
    fn queue(&self, source: u32, stream: usize, samples: &[i16]) {
        if let Some((streams, _)) = self.mixer.lock().unwrap().sources.get_mut(&source) {
            streams[stream].push(samples);
        }
    }

    /// Forget a source.
    pub fn remove(&self, source: u32) {
        self.mixer.lock().unwrap().sources.remove(&source);
    }

    /// Play a local tone. It is never transmitted.
    pub fn beep(&self, samples: Vec<i16>) {
        let mut mixer = self.mixer.lock().unwrap();
        mixer.tones.clear();
        mixer.tones.extend(samples);
    }

    /// A local tone is still being played.
    pub fn tone_playing(&self) -> bool {
        !self.mixer.lock().unwrap().tones.is_empty()
    }

    /// Start or stop the talk deny tone.
    pub fn set_deny(&self, on: bool) {
        self.mixer.lock().unwrap().deny = on;
    }
}

/// Names of the available microphones and speakers.
pub fn devices() -> (Vec<String>, Vec<String>) {
    #[cfg(feature = "audio")]
    {
        device::names()
    }
    #[cfg(not(feature = "audio"))]
    {
        Default::default()
    }
}

mod playback;

#[cfg(feature = "audio")]
mod device {
    use super::playback::Resampler;
    use super::{Mixer, Queue};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample};
    use std::sync::{Arc, Mutex};

    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    /// The names of the microphones and speakers present.
    pub fn names() -> (Vec<String>, Vec<String>) {
        let host = cpal::default_host();
        let inputs = host.input_devices().ok().into_iter().flatten().filter_map(|d| d.name().ok()).collect();
        let outputs = host.output_devices().ok().into_iter().flatten().filter_map(|d| d.name().ok()).collect();
        (inputs, outputs)
    }

    /// Opens what it can; the speaker still works if the microphone does not.
    pub fn open(
        mic: Queue,
        mixer: Arc<Mutex<Mixer>>,
        use_mic: bool,
        mic_name: Option<&str>,
        speaker_name: Option<&str>,
    ) -> (Vec<cpal::Stream>, Vec<String>) {
        let mut streams = Vec::new();
        let mut problems = Vec::new();
        match speaker(mixer, speaker_name, &mut problems) {
            Ok(s) => streams.push(s),
            Err(e) => problems.push(format!("No speaker ({e}).")),
        }
        if use_mic {
            match microphone(mic, mic_name, &mut problems) {
                Ok(s) => streams.push(s),
                Err(e) => problems.push(format!("No microphone ({e}).")),
            }
        }
        (streams, problems)
    }

    /// The device with this name, or else the default, noting why.
    fn pick(
        named: Option<&str>,
        mut all: impl Iterator<Item = cpal::Device>,
        default: Option<cpal::Device>,
        problems: &mut Vec<String>,
    ) -> Result<cpal::Device> {
        if let Some(name) = named {
            if let Some(device) = all.find(|d| d.name().is_ok_and(|n| n == name)) {
                return Ok(device);
            }
            problems.push(format!("\"{name}\" not found; using the default."));
        }
        Ok(default.ok_or("none found")?)
    }

    /// Open the speaker and have it play the mixer.
    fn speaker(mixer: Arc<Mutex<Mixer>>, name: Option<&str>, problems: &mut Vec<String>) -> Result<cpal::Stream> {
        let host = cpal::default_host();
        let out = pick(name, host.output_devices()?, host.default_output_device(), problems)?;
        let config = out.default_output_config()?;
        let stream = match config.sample_format() {
            SampleFormat::F32 => output::<f32>(&out, &config.into(), mixer)?,
            SampleFormat::I16 => output::<i16>(&out, &config.into(), mixer)?,
            SampleFormat::U16 => output::<u16>(&out, &config.into(), mixer)?,
            f => return Err(format!("unsupported speaker format {f}").into()),
        };
        stream.play()?;
        Ok(stream)
    }

    /// Open the microphone and have it fill the queue with 8 kHz audio.
    fn microphone(mic: Queue, name: Option<&str>, problems: &mut Vec<String>) -> Result<cpal::Stream> {
        let host = cpal::default_host();
        let device = pick(name, host.input_devices()?, host.default_input_device(), problems)?;
        let config = device.default_input_config()?;
        let stream = match config.sample_format() {
            SampleFormat::F32 => input::<f32>(&device, &config.into(), mic)?,
            SampleFormat::I16 => input::<i16>(&device, &config.into(), mic)?,
            SampleFormat::U16 => input::<u16>(&device, &config.into(), mic)?,
            f => return Err(format!("unsupported microphone format {f}").into()),
        };
        stream.play()?;
        Ok(stream)
    }

    /// Build the output stream for the device's sample type.
    fn output<T>(device: &cpal::Device, config: &cpal::StreamConfig, mixer: Arc<Mutex<Mixer>>) -> Result<cpal::Stream>
    where
        T: SizedSample + FromSample<i16>,
    {
        let channels = config.channels as usize;
        let rate = config.sample_rate.0;
        let mut resampler = Resampler::new(rate);
        Ok(device.build_output_stream(
            config,
            move |data: &mut [T], _| {
                let mut mixer = mixer.lock().unwrap();
                for frame in data.chunks_mut(channels) {
                    frame.fill(T::from_sample(resampler.next(|| mixer.next())));
                }
            },
            |e| eprintln!("speaker error: {e}"),
            None,
        )?)
    }

    /// Build the input stream for the device's sample type.
    fn input<T>(device: &cpal::Device, config: &cpal::StreamConfig, queue: Queue) -> Result<cpal::Stream>
    where
        T: SizedSample,
        i16: FromSample<T>,
    {
        let channels = config.channels as usize;
        let rate = config.sample_rate.0;
        let (mut acc, mut sum, mut count) = (0u32, 0i32, 0i32);
        Ok(device.build_input_stream(
            config,
            move |data: &[T], _| {
                let mut queue = queue.lock().unwrap();
                for frame in data.chunks(channels) {
                    // Average the device samples that fall in each 8 kHz step.
                    sum += <i16 as FromSample<T>>::from_sample_(frame[0]) as i32;
                    count += 1;
                    acc += 8000;
                    if acc >= rate {
                        acc -= rate;
                        queue.push_back((sum / count) as i16);
                        (sum, count) = (0, 0);
                    }
                }
                while queue.len() > 1600 {
                    queue.pop_front();
                }
            },
            |e| eprintln!("microphone error: {e}"),
            None,
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Queued as one, the two would alternate, 20 ms of each, with holes in both.
    #[test]
    fn another_user_is_mixed_with_the_node_not_queued_behind_it() {
        let mut mixer = Mixer { volume: 1.0, ..Mixer::default() };
        let (streams, gain) = mixer.sources.entry(1).or_default();
        *gain = 1.0;
        for _ in 0..3 {
            streams[0].push(&[100; 160]);
            streams[1].push(&[1000; 160]);
        }
        assert!((0..480).all(|_| mixer.next() == 1100));
    }

    #[test]
    fn a_remote_microphone_keeps_a_cushion() {
        let remote = Remote::default();
        let audio = Audio::remote(&remote);
        remote.push_mic(&[1; 480]);
        assert_eq!(audio.mic_frame(), Some([0; 160]), "silence until 80 ms are in hand");
        remote.push_mic(&[1; 160]);
        for _ in 0..4 {
            assert_eq!(audio.mic_frame(), Some([1; 160]));
        }
        // Dry: silence keeps the timing until the cushion is back.
        assert_eq!(audio.mic_frame(), Some([0; 160]));
        remote.push_mic(&[1; 160]);
        assert_eq!(audio.mic_frame(), Some([0; 160]));
        remote.push_mic(&[1; 480]);
        assert_eq!(audio.mic_frame(), Some([1; 160]));
        assert_eq!((remote.take_dry(), remote.take_dry()), (1, 0));
    }
}
