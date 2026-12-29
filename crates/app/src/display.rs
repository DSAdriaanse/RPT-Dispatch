// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! The node display, laid out like a handheld radio's screen. It is painted at a
//! fixed size with every item in a fixed place.

use std::time::Duration;

use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind};

use crate::theme::{semibold, Condition, Palette};

pub const HEIGHT: f32 = 232.0;
const SEGMENTS: usize = 20;
/// The time-out bar turns amber this long before the limit.
const WARNING: Duration = Duration::from_secs(30);

/// What the node display shows at one moment.
pub struct Reading {
    pub condition: Condition,
    pub number: String,
    pub name: String,
    /// Length of the transmission in progress, sent or received.
    pub elapsed: Option<Duration>,
    /// How long we have been keyed.
    pub transmitted: Option<Duration>,
    pub timeout: Duration,
    /// Audio level, 0 to 1.
    pub level: f32,
    pub round_trip_ms: Option<u32>,
    /// Connected, but nothing has arrived for a few seconds.
    pub stalled: bool,
    pub connected: bool,
    pub accurate_busy: bool,
    pub volume: f32,
    pub logging: bool,
    pub last_heard: Option<(String, Duration)>,
}

/// Map a peak sample to the meter, 0 to 1, over a 42 dB range.
pub fn level(peak: u16) -> f32 {
    if peak == 0 {
        return 0.0;
    }
    ((20.0 * (peak as f32 / 32767.0).log10() + 42.0) / 42.0).clamp(0.0, 1.0)
}

/// A duration as minutes and seconds.
fn clock(time: Duration) -> String {
    format!("{}:{:02}", time.as_secs() / 60, time.as_secs() % 60)
}

/// How long ago something was, in the largest whole unit.
fn ago(time: Duration) -> String {
    match time.as_secs() {
        s @ 0..60 => format!("{s} s ago"),
        s @ 60..3600 => format!("{} min ago", s / 60),
        s => format!("{} h ago", s / 3600),
    }
}

/// The monospaced font at a given size.
fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// Draw the node display.
pub fn show(ui: &mut egui::Ui, p: &Palette, r: &Reading) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), HEIGHT), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect);
    let tint = p.tint(r.condition);
    let width = if p.high_contrast { 3.0 } else { 2.0 };
    painter.rect(rect, CornerRadius::same(12), p.field, Stroke::new(width, tint.border), StrokeKind::Inside);

    // Status bar: solid when something is happening.
    let bar = Rect::from_min_size(rect.min, egui::vec2(rect.width(), 34.0));
    let (bar_fill, bar_text) = match r.condition {
        Condition::Transmitting => (p.transmit, Color32::WHITE),
        Condition::Receiving if p.high_contrast => (tint.border, Color32::WHITE),
        Condition::Receiving => (tint.text, Color32::BLACK),
        _ => (tint.fill, tint.text),
    };
    let top = CornerRadius { nw: 12, ne: 12, sw: 0, se: 0 };
    painter.rect(bar, top, bar_fill, Stroke::new(width, tint.border), StrokeKind::Inside);
    let y = bar.center().y;
    let (left, right) = (rect.left() + 14.0, rect.right() - 14.0);
    painter.text(egui::pos2(left, y), Align2::LEFT_CENTER, r.condition.word(), semibold(15.0), bar_text);
    let now = chrono::Local::now().format("%H:%M").to_string();
    painter.text(egui::pos2(rect.center().x + 12.0, y), Align2::CENTER_CENTER, now, mono(15.0), bar_text);
    let timer = r.elapsed.map(clock).unwrap_or_default();
    painter.text(egui::pos2(right, y), Align2::RIGHT_CENTER, timer, mono(15.0), bar_text);

    let row = |offset: f32| rect.top() + offset;

    // Identity: what this is, and the node number at the right.
    let chip = Rect::from_min_size(egui::pos2(left, row(43.0)), egui::vec2(34.0, 18.0));
    painter.rect_filled(chip, CornerRadius::same(4), p.accent);
    painter.text(chip.center(), Align2::CENTER_CENTER, "ASL", semibold(11.0), Color32::WHITE);
    painter.text(
        egui::pos2(chip.right() + 8.0, chip.center().y),
        Align2::LEFT_CENTER,
        "IAX2 · µ-law",
        mono(12.0),
        p.muted,
    );
    let node = if r.number.is_empty() { "NODE ---".to_string() } else { format!("NODE {}", r.number) };
    painter.text(egui::pos2(right, chip.center().y), Align2::RIGHT_CENTER, node, semibold(16.0), p.text);

    // The repeater's name, shrunk if it is too long for one line.
    let name = match (r.name.trim(), r.number.is_empty()) {
        ("", true) => "No node".to_string(),
        ("", false) => format!("Node {}", r.number),
        (name, _) => name.to_string(),
    };
    let room = right - left;
    let wide = painter.layout_no_wrap(name.clone(), semibold(38.0), p.text).size().x;
    let size = if wide > room { (38.0 * room / wide).max(18.0) } else { 38.0 };
    painter.text(egui::pos2(left, row(88.0)), Align2::LEFT_CENTER, name, semibold(size), p.text);

    // Four indicator boxes.
    let warn = p.tint(Condition::Waiting).text;
    let good = p.tint(Condition::Receiving).text;
    let link = match (r.connected, r.stalled, r.round_trip_ms) {
        (false, ..) => ("LINK --".to_string(), p.muted),
        (true, true, _) => ("NO DATA".to_string(), warn),
        (true, false, Some(ms)) => (format!("LINK {ms}ms"), if ms > 300 { warn } else { good }),
        (true, false, None) => ("LINK OK".to_string(), good),
    };
    let boxes = [
        link,
        (if r.accurate_busy { "TRUE BUSY" } else { "HANG BUSY" }.to_string(), p.text),
        (format!("VOL {:.0}%", r.volume * 100.0), if r.volume == 0.0 { warn } else { p.text }),
        (if r.logging { "LOG ON" } else { "LOG OFF" }.to_string(), p.muted),
    ];
    let gap = 6.0;
    let each = (room - gap * 3.0) / 4.0;
    for (i, (text, color)) in boxes.into_iter().enumerate() {
        let min = egui::pos2(left + i as f32 * (each + gap), row(116.0));
        let cell = Rect::from_min_size(min, egui::vec2(each, 26.0));
        painter.rect(cell, CornerRadius::same(4), p.field, Stroke::new(1.0, p.line), StrokeKind::Inside);
        painter.text(cell.center(), Align2::CENTER_CENTER, text, mono(12.0), color);
    }

    // Audio level: the microphone while transmitting, otherwise what is received.
    let bars = left + 40.0;
    let label = if r.condition == Condition::Transmitting { "MIC" } else { "RX" };
    painter.text(egui::pos2(left, row(160.0)), Align2::LEFT_CENTER, label, mono(13.0), p.muted);
    let step = (right - bars) / SEGMENTS as f32;
    let lit = (r.level * SEGMENTS as f32).round() as usize;
    let off = if p.high_contrast { Color32::from_gray(215) } else { p.line };
    for i in 0..SEGMENTS {
        let color = match i {
            _ if i >= lit => off,
            18.. => p.transmit,
            16.. => warn,
            _ => good,
        };
        let min = egui::pos2(bars + i as f32 * step, row(153.0));
        painter.rect_filled(Rect::from_min_size(min, egui::vec2(step - 3.0, 14.0)), CornerRadius::same(4), color);
    }

    // Time-out timer.
    painter.text(egui::pos2(left, row(184.0)), Align2::LEFT_CENTER, "TOT", mono(13.0), p.muted);
    let limit = format!("of {}", clock(r.timeout));
    painter.text(egui::pos2(right, row(184.0)), Align2::RIGHT_CENTER, limit, mono(13.0), p.text);
    let track = Rect::from_min_max(egui::pos2(bars, row(179.0)), egui::pos2(right - 66.0, row(189.0)));
    painter.rect_filled(track, CornerRadius::same(5), off);
    if let Some(sent) = r.transmitted {
        let part = (sent.as_secs_f32() / r.timeout.as_secs_f32()).clamp(0.0, 1.0);
        let color = if r.timeout.saturating_sub(sent) <= WARNING { warn } else { good };
        let filled = Rect::from_min_size(track.min, egui::vec2(track.width() * part, track.height()));
        painter.rect_filled(filled, CornerRadius::same(5), color);
    }

    // Footer.
    let footer = match (&r.last_heard, r.transmitted) {
        (_, Some(sent)) if r.timeout.saturating_sub(sent) <= WARNING => {
            format!("Time-out in {} s", r.timeout.saturating_sub(sent).as_secs())
        }
        (Some((at, since)), _) => format!("Last received {at} · {}", ago(*since)),
        (None, _) => "Nothing received yet".to_string(),
    };
    painter.text(egui::pos2(left, row(212.0)), Align2::LEFT_CENTER, footer, mono(12.0), p.muted);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_range_and_times() {
        assert_eq!(level(0), 0.0);
        assert!(level(32767) > 0.99);
        assert!(level(200) < level(5000));
        assert_eq!(clock(Duration::from_secs(125)), "2:05");
        assert_eq!(ago(Duration::from_secs(90)), "1 min ago");
    }
}
