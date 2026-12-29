// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Diagnostic log: every signaling frame, and audio summed up by the second.

use std::fs::File;
use std::io::{self, LineWriter, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use asld_core::{describe, ulaw};

/// The optional diagnostic log of signalling, with summaries of audio.
pub struct Log {
    file: Option<LineWriter<File>>,
    start: Instant,
    /// Received audio since the last summary: frames, loudest sample, first seen.
    audio: Option<(u32, i16, Instant)>,
    last_audio: Instant,
    /// Which node the lines that follow belong to.
    tag: String,
}

impl Log {
    /// Start a log at `path`, or one that records nothing.
    pub fn open(path: Option<&Path>) -> io::Result<Self> {
        let file = path.map(File::create).transpose()?.map(LineWriter::new);
        let now = Instant::now();
        Ok(Log { file, start: now, audio: None, last_audio: now, tag: String::new() })
    }

    /// Name the node that following lines belong to.
    pub fn set_tag(&mut self, tag: &str) {
        if self.file.is_some() && self.tag != tag {
            self.tag = tag.to_string();
        }
    }

    /// Add a line.
    pub fn note(&mut self, text: &str) {
        let t = self.start.elapsed().as_secs_f32();
        if let Some(f) = &mut self.file {
            // A full disk must not interrupt the call.
            let gap = if self.tag.is_empty() { "" } else { " " };
            let _ = writeln!(f, "{t:9.3}  {}{gap}{text}", self.tag);
        }
    }

    /// Record a datagram received.
    pub fn received(&mut self, datagram: &[u8]) {
        if self.file.is_none() {
            return;
        }
        if let Some(bytes) = describe::audio(datagram) {
            let peak = bytes.iter().map(|&b| ulaw::decode(b).saturating_abs()).max().unwrap_or(0);
            let now = Instant::now();
            if self.audio.is_none() && now.duration_since(self.last_audio) > Duration::from_millis(300) {
                self.note("<- audio starts");
            }
            let (frames, loudest, _) = self.audio.get_or_insert((0, 0, now));
            *frames += 1;
            *loudest = (*loudest).max(peak);
            self.last_audio = now;
        }
        if let Some(line) = describe::describe(datagram) {
            self.note(&format!("<- {line}"));
        }
    }

    /// Record a datagram sent.
    pub fn sent(&mut self, datagram: &[u8]) {
        if self.file.is_none() {
            return;
        }
        if let Some(line) = describe::describe(datagram) {
            self.note(&format!("-> {line}"));
        }
    }

    /// Write the audio summary once a second, and when audio stops.
    pub fn tick(&mut self) {
        let Some((frames, peak, since)) = self.audio else { return };
        let stopped = self.last_audio.elapsed() > Duration::from_millis(300);
        if stopped || since.elapsed() >= Duration::from_secs(1) {
            self.audio = None;
            // The summary may cover more than one node.
            self.set_tag("");
            self.note(&format!("<- audio {frames} frames, peak {peak} of 32767"));
            if stopped {
                self.note("<- audio stops");
            }
        }
    }
}
