//! Default microphone and speaker at 8 kHz, plus a test tone.
//! Resampling is deliberately simple; the app will use a proper resampler.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

type Queue = Arc<Mutex<VecDeque<i16>>>;

pub struct Audio {
    mic: Queue,
    speaker: Queue,
    tone: bool,
    phase: std::cell::Cell<u32>,
    note: Option<String>,
    #[cfg(feature = "audio")]
    _streams: Vec<cpal::Stream>,
}

impl Audio {
    pub fn open(tone: bool) -> Self {
        #[allow(unused_mut)]
        let mut audio = Audio {
            mic: Queue::default(),
            speaker: Queue::default(),
            tone,
            phase: Default::default(),
            note: None,
            #[cfg(feature = "audio")]
            _streams: Vec::new(),
        };
        #[cfg(feature = "audio")]
        match device::open(audio.mic.clone(), audio.speaker.clone(), !tone) {
            Ok(streams) => audio._streams = streams,
            Err(e) => audio.note = Some(format!("No audio device ({e}).")),
        }
        #[cfg(not(feature = "audio"))]
        {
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

    pub fn play(&self, samples: &[i16]) {
        let mut queue = self.speaker.lock().unwrap();
        queue.extend(samples);
        // Cap latency at half a second.
        while queue.len() > 4000 {
            queue.pop_front();
        }
    }
}

#[cfg(feature = "audio")]
mod device {
    use super::Queue;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, SampleFormat, SizedSample};

    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    pub fn open(mic: Queue, speaker: Queue, use_mic: bool) -> Result<Vec<cpal::Stream>> {
        let host = cpal::default_host();
        let out = host.default_output_device().ok_or("no speaker")?;
        let config = out.default_output_config()?;
        let mut streams = vec![match config.sample_format() {
            SampleFormat::F32 => output::<f32>(&out, &config.into(), speaker)?,
            SampleFormat::I16 => output::<i16>(&out, &config.into(), speaker)?,
            SampleFormat::U16 => output::<u16>(&out, &config.into(), speaker)?,
            f => return Err(format!("unsupported speaker format {f}").into()),
        }];
        if use_mic {
            let input_device = host.default_input_device().ok_or("no microphone")?;
            let config = input_device.default_input_config()?;
            streams.push(match config.sample_format() {
                SampleFormat::F32 => input::<f32>(&input_device, &config.into(), mic)?,
                SampleFormat::I16 => input::<i16>(&input_device, &config.into(), mic)?,
                SampleFormat::U16 => input::<u16>(&input_device, &config.into(), mic)?,
                f => return Err(format!("unsupported microphone format {f}").into()),
            });
        }
        for s in &streams {
            s.play()?;
        }
        Ok(streams)
    }

    fn output<T>(device: &cpal::Device, config: &cpal::StreamConfig, queue: Queue) -> Result<cpal::Stream>
    where
        T: SizedSample + FromSample<i16>,
    {
        let channels = config.channels as usize;
        let rate = config.sample_rate.0;
        let (mut acc, mut current) = (0u32, 0i16);
        Ok(device.build_output_stream(
            config,
            move |data: &mut [T], _| {
                let mut queue = queue.lock().unwrap();
                for frame in data.chunks_mut(channels) {
                    acc += 8000;
                    if acc >= rate {
                        acc -= rate;
                        current = queue.pop_front().unwrap_or(0);
                    }
                    frame.fill(T::from_sample(current));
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
