//! Microphone and speaker at 8 kHz, plus a test tone and courtesy tone.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

type Queue = Arc<Mutex<VecDeque<i16>>>;

pub struct Audio {
    mic: Queue,
    speaker: Queue,
    /// Locally generated tones, mixed over received audio.
    beeps: Queue,
    volume: std::cell::Cell<f32>,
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
            speaker: Queue::default(),
            beeps: Queue::default(),
            volume: std::cell::Cell::new(1.0),
            tone,
            phase: Default::default(),
            note: None,
            #[cfg(feature = "audio")]
            _streams: Vec::new(),
        };
        #[cfg(feature = "audio")]
        {
            let queues = device::Queues {
                mic: audio.mic.clone(),
                speaker: audio.speaker.clone(),
                beeps: audio.beeps.clone(),
            };
            let (streams, problems) = device::open(queues, !tone, mic_name, speaker_name);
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

    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    pub fn discard_mic(&self) {
        self.mic.lock().unwrap().clear();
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
            if mic.len() < 160 {
                return None;
            }
            for s in frame.iter_mut() {
                *s = mic.pop_front().unwrap_or(0);
            }
        }
        Some(frame)
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume.set(volume.clamp(0.0, 2.0));
    }

    pub fn play(&self, samples: &[i16]) {
        let volume = self.volume.get();
        let mut queue = self.speaker.lock().unwrap();
        queue.extend(samples.iter().map(|&s| (s as f32 * volume) as i16));
        // Cap latency at half a second.
        while queue.len() > 4000 {
            queue.pop_front();
        }
    }

    /// The app's own courtesy tone: two short notes, never transmitted.
    pub fn courtesy_tone(&self) {
        let volume = self.volume.get();
        let mut beeps = self.beeps.lock().unwrap();
        beeps.clear();
        for hz in [880.0f32, 660.0] {
            beeps.extend((0..560).map(|i| {
                // 5 ms fades avoid clicks.
                let edge = (i.min(559 - i) as f32 / 40.0).min(1.0);
                ((i as f32 / 8000.0 * hz * std::f32::consts::TAU).sin() * 5000.0 * edge * volume) as i16
            }));
        }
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

#[cfg(any(feature = "audio", test))]
mod playback;

#[cfg(feature = "audio")]
mod device {
    use super::playback::Playback;
    use super::Queue;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample};

    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    pub struct Queues {
        pub mic: Queue,
        pub speaker: Queue,
        pub beeps: Queue,
    }

    pub fn names() -> (Vec<String>, Vec<String>) {
        let host = cpal::default_host();
        let inputs = host.input_devices().ok().into_iter().flatten().filter_map(|d| d.name().ok()).collect();
        let outputs = host.output_devices().ok().into_iter().flatten().filter_map(|d| d.name().ok()).collect();
        (inputs, outputs)
    }

    /// Opens what it can; the speaker still works if the microphone does not.
    pub fn open(
        queues: Queues,
        use_mic: bool,
        mic_name: Option<&str>,
        speaker_name: Option<&str>,
    ) -> (Vec<cpal::Stream>, Vec<String>) {
        let mut streams = Vec::new();
        let mut problems = Vec::new();
        match speaker(&queues, speaker_name, &mut problems) {
            Ok(s) => streams.push(s),
            Err(e) => problems.push(format!("No speaker ({e}).")),
        }
        if use_mic {
            match microphone(&queues, mic_name, &mut problems) {
                Ok(s) => streams.push(s),
                Err(e) => problems.push(format!("No microphone ({e}).")),
            }
        }
        (streams, problems)
    }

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

    fn speaker(queues: &Queues, name: Option<&str>, problems: &mut Vec<String>) -> Result<cpal::Stream> {
        let host = cpal::default_host();
        let out = pick(name, host.output_devices()?, host.default_output_device(), problems)?;
        let config = out.default_output_config()?;
        let (voice, beeps) = (queues.speaker.clone(), queues.beeps.clone());
        let stream = match config.sample_format() {
            SampleFormat::F32 => output::<f32>(&out, &config.into(), voice, beeps)?,
            SampleFormat::I16 => output::<i16>(&out, &config.into(), voice, beeps)?,
            SampleFormat::U16 => output::<u16>(&out, &config.into(), voice, beeps)?,
            f => return Err(format!("unsupported speaker format {f}").into()),
        };
        stream.play()?;
        Ok(stream)
    }

    fn microphone(queues: &Queues, name: Option<&str>, problems: &mut Vec<String>) -> Result<cpal::Stream> {
        let host = cpal::default_host();
        let device = pick(name, host.input_devices()?, host.default_input_device(), problems)?;
        let config = device.default_input_config()?;
        let mic = queues.mic.clone();
        let stream = match config.sample_format() {
            SampleFormat::F32 => input::<f32>(&device, &config.into(), mic)?,
            SampleFormat::I16 => input::<i16>(&device, &config.into(), mic)?,
            SampleFormat::U16 => input::<u16>(&device, &config.into(), mic)?,
            f => return Err(format!("unsupported microphone format {f}").into()),
        };
        stream.play()?;
        Ok(stream)
    }

    fn output<T>(
        device: &cpal::Device,
        config: &cpal::StreamConfig,
        voice: Queue,
        beeps: Queue,
    ) -> Result<cpal::Stream>
    where
        T: SizedSample + FromSample<i16>,
    {
        let channels = config.channels as usize;
        let rate = config.sample_rate.0;
        let mut playback = Playback::new(rate);
        let mut tones = Playback::new(rate);
        Ok(device.build_output_stream(
            config,
            move |data: &mut [T], _| {
                let mut voice = voice.lock().unwrap();
                let mut beeps = beeps.lock().unwrap();
                for frame in data.chunks_mut(channels) {
                    let sample = playback.next(&mut voice).saturating_add(tones.next(&mut beeps));
                    frame.fill(T::from_sample(sample));
                }
            },
            |e| eprintln!("speaker error: {e}"),
            None,
        )?)
    }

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
