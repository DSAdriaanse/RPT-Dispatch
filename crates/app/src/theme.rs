// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! A dark slate look matching the Priority Watch console, and a light
//! high-contrast one. Color marks state only, and every state also has a word.

use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle};

/// The states a node can be shown in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Condition {
    Disconnected,
    Waiting,
    Clear,
    Receiving,
    Transmitting,
}

impl Condition {
    /// The word shown for the state.
    pub fn word(self) -> &'static str {
        match self {
            Condition::Disconnected => "DISCONNECTED",
            Condition::Waiting => "CONNECTING",
            Condition::Clear => "CLEAR",
            Condition::Receiving => "RECEIVING",
            Condition::Transmitting => "TRANSMITTING",
        }
    }
}

/// Fill, border and text for a tinted card.
#[derive(Clone, Copy)]
pub struct Tint {
    pub fill: Color32,
    pub border: Color32,
    pub text: Color32,
}

/// Every colour the interface uses.
pub struct Palette {
    pub page: Color32,
    pub header: Color32,
    pub card: Color32,
    pub line: Color32,
    pub field: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub transmit: Color32,
    pub border_width: f32,
    pub high_contrast: bool,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

impl Palette {
    /// The dark theme, or the light high contrast one.
    pub fn new(high_contrast: bool) -> Self {
        if high_contrast {
            Palette {
                page: rgb(0xffffff),
                header: rgb(0xf1f3f5),
                card: rgb(0xffffff),
                line: rgb(0x000000),
                field: rgb(0xffffff),
                text: rgb(0x000000),
                muted: rgb(0x262626),
                accent: rgb(0x0b3d91),
                transmit: rgb(0xb00000),
                border_width: 2.0,
                high_contrast,
            }
        } else {
            Palette {
                page: rgb(0x111827),
                header: rgb(0x1f2937),
                card: rgb(0x1f2937),
                line: rgb(0x374151),
                field: rgb(0x111827),
                text: rgb(0xf3f4f6),
                muted: rgb(0x9ca3af),
                accent: rgb(0x2563eb),
                transmit: rgb(0xdc2626),
                border_width: 1.0,
                high_contrast,
            }
        }
    }

    /// Fill, border and text colours for a node in this state.
    pub fn tint(&self, condition: Condition) -> Tint {
        // Dark: fill, border, text. Light: the same, strong enough for daylight.
        let (dark, light) = match condition {
            Condition::Disconnected => ((0x1f2937, 0x4b5563, 0x9ca3af), (0xf1f3f5, 0x404040, 0x262626)),
            Condition::Waiting => ((0x292524, 0x854d0e, 0xfbbf24), (0xfff3c4, 0x805200, 0x5c3b00)),
            Condition::Clear => ((0x10263c, 0x155e75, 0x38bdf8), (0xe3efff, 0x0b3d91, 0x0b3d91)),
            Condition::Receiving => ((0x10292e, 0x0f766e, 0x34d399), (0xd9f7df, 0x00661c, 0x004d15)),
            Condition::Transmitting => ((0x2a1c29, 0xb91c1c, 0xf87171), (0xffe0e0, 0xb00000, 0x8a0000)),
        };
        let (fill, border, text) = if self.high_contrast { light } else { dark };
        Tint { fill: rgb(fill), border: rgb(border), text: rgb(text) }
    }
}

/// The bolder of the two bundled fonts.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

/// Load the fonts once, at start.
pub fn fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let regular = egui::FontData::from_static(include_bytes!("../assets/Inter-Regular.ttf"));
    let bold = egui::FontData::from_static(include_bytes!("../assets/Inter-SemiBold.ttf"));
    fonts.font_data.insert("inter".into(), Arc::new(regular));
    fonts.font_data.insert("inter-semibold".into(), Arc::new(bold));
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "inter".into());
    let mut heavy = proportional.clone();
    heavy.insert(0, "inter-semibold".into());
    fonts.families.insert(FontFamily::Name("semibold".into()), heavy);
    ctx.set_fonts(fonts);
}

/// Apply a theme to the whole interface.
pub fn apply(ctx: &egui::Context, high_contrast: bool) {
    let p = Palette::new(high_contrast);
    let theme = if high_contrast { egui::Theme::Light } else { egui::Theme::Dark };
    ctx.set_theme(theme);

    let mut v = if high_contrast { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = p.page;
    v.window_fill = p.card;
    v.extreme_bg_color = p.field;
    v.text_edit_bg_color = Some(p.field);
    let line = Stroke::new(p.border_width, p.line);
    let (idle, hover, down) = if high_contrast {
        (rgb(0xffffff), rgb(0xe5e7eb), rgb(0xcbd5e1))
    } else {
        (rgb(0x374151), rgb(0x4b5563), rgb(0x6b7280))
    };
    for (w, fill) in [
        (&mut v.widgets.noninteractive, p.card),
        (&mut v.widgets.inactive, idle),
        (&mut v.widgets.hovered, hover),
        (&mut v.widgets.active, down),
        (&mut v.widgets.open, idle),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = line;
        w.fg_stroke.color = p.text;
        w.corner_radius = CornerRadius::same(8);
    }
    v.widgets.noninteractive.fg_stroke.color = p.text;
    v.selection.bg_fill = if high_contrast { rgb(0xbfdcff) } else { p.accent };
    v.selection.stroke = Stroke::new(p.border_width, if high_contrast { p.line } else { p.text });
    ctx.set_visuals_of(theme, v);

    ctx.all_styles_mut(|style| {
        style.text_styles.insert(TextStyle::Body, FontId::proportional(14.0));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(14.0));
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.interact_size.y = 30.0;
    });
}
