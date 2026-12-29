// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! The main window: a header with three buttons, the nodes, and the talk button.

use asld_client::{Command, Link};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, StrokeKind, UiBuilder};

use crate::config::{Input, Mode};
use crate::display::{self, Reading};
use crate::hardware::Status;
use crate::theme::{semibold, Condition, Palette};
use crate::{configure, gateway, App, Card, Hold};

const CARD_HEIGHT: f32 = 106.0;

/// Lay out the main window: header, nodes and talk bar.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    let header = egui::Frame::new().fill(p.header).inner_margin(egui::Margin::symmetric(16, 10));
    egui::Panel::top("header").frame(header).show(ui, |ui| top(app, ui));
    let foot = egui::Frame::new().fill(p.header).inner_margin(egui::Margin::symmetric(16, 10));
    egui::Panel::bottom("footer").frame(foot).show(ui, |ui| {
        notice(app, ui);
        if app.keypad {
            keypad(app, ui);
        }
        main_talk(app, ui);
    });
    let page = egui::Frame::new().fill(p.page).inner_margin(egui::Margin::symmetric(16, 12));
    egui::CentralPanel::default().frame(page).show(ui, |ui| {
        // In the single view the node's controls share the panel.
        if (app.cards.is_empty() && !app.gateway_mode()) || (!app.cards.is_empty() && !app.config.only_active) {
            panel(app, ui, view_row);
        }
        if app.cards.is_empty() {
            empty(app, ui);
        } else if app.config.only_active {
            single(app, ui);
        } else {
            all(app, ui);
        }
    });
}

/// Title and connect button on one row, the three main buttons on the next.
fn top(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    ui.horizontal(|ui| {
        ui.set_height(40.0);
        icon(ui, &p);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let brand = app.gateway.brand.trim();
            let name = if app.gateway_mode() && !brand.is_empty() { brand } else { "ASL Dispatch" };
            ui.label(RichText::new(name).font(semibold(16.0)).color(p.text));
            let kind = if app.gateway_mode() { "VIA GATEWAY" } else { "NODE CONSOLE" };
            let kind = format!("{kind} · v{}", asld_core::VERSION);
            ui.label(RichText::new(kind).size(11.0).color(p.muted));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // A gateway's nodes are always connected; its administrators
            // manage that from the web console.
            if app.gateway_mode() {
                return;
            }
            let active = app.any_active();
            let label = if active { "Disconnect all" } else { "Connect all" };
            let mut text = RichText::new(label).font(semibold(14.0));
            let mut button = egui::Button::new(text.clone()).min_size(egui::vec2(120.0, 34.0));
            if !active {
                text = text.color(Color32::WHITE);
                button = egui::Button::new(text).min_size(egui::vec2(120.0, 34.0)).fill(p.accent);
            }
            if ui.add(button).clicked() {
                if active {
                    app.disconnect_all();
                } else {
                    let ctx = ui.ctx().clone();
                    app.connect_all(&ctx);
                }
            }
        });
    });
    let width = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
    ui.horizontal(|ui| {
        if toggle(ui, &p, "DTMF", app.keypad, width).clicked() {
            // A keypad set to stay open cannot be dismissed by accident.
            app.keypad = app.config.keep_keypad_open || !app.keypad;
        }
        if toggle(ui, &p, "SCAN", app.config.scanning, width).clicked() {
            app.config.scanning = !app.config.scanning;
            app.apply();
        }
        if toggle(ui, &p, "CONFIGURE", app.configure.is_some(), width).clicked() {
            if app.configure.is_some() {
                // Already open, perhaps behind another window: bring it up.
                ui.ctx().send_viewport_cmd_to(configure::viewport(), egui::ViewportCommand::Focus);
            } else {
                let first = if app.gateway_mode() { configure::Tab::Connection } else { configure::Tab::Servers };
                app.configure = Some(first);
            }
        }
    });
}

/// A header button that stays lit while on.
fn toggle(ui: &mut egui::Ui, p: &Palette, label: &str, on: bool, width: f32) -> egui::Response {
    let mut text = RichText::new(label).font(semibold(14.0));
    let mut fill = ui.visuals().widgets.inactive.bg_fill;
    if on {
        text = text.color(Color32::WHITE);
        fill = p.accent;
    }
    ui.add(egui::Button::new(text).fill(fill).min_size(egui::vec2(width, 32.0)))
}

/// Room for two lines is always kept, so nothing moves when a message appears.
fn notice(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    let warn = p.tint(Condition::Waiting).text;
    let size = egui::vec2(ui.available_width(), 36.0);
    ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_min_size(size);
        ui.set_max_height(size.y);
        // Traffic elsewhere, when transmit could move to it.
        let elsewhere = app.offer.or_else(|| {
            let other = |id: &u32| app.selected != Some(*id) && app.live[id].busy;
            // Name the node scan is playing, if it is not the one on screen.
            let ids = app.scan_on.into_iter().chain(app.cards.iter().map(|c| c.id));
            app.config.only_active.then(|| ids.filter(|id| app.live.contains_key(id)).find(other)).flatten()
        });
        const DENIAL: std::time::Duration = std::time::Duration::from_secs(4);
        app.denied.take_if(|(_, at)| at.elapsed() >= DENIAL);
        if app.denied.is_some() {
            ui.ctx().request_repaint_after(DENIAL);
        }
        let text = app.denied.as_ref().map_or(&app.message, |(why, _)| why).clone();
        // A refusal matters more than traffic elsewhere.
        if let Some(id) = elsewhere.filter(|_| app.denied.is_none()) {
            ui.horizontal(|ui| {
                if ui.button("Move Here").clicked() {
                    app.select(id);
                }
                let text = format!("{} is receiving", app.title(id));
                ui.add(egui::Label::new(RichText::new(text).color(p.tint(Condition::Receiving).text)).truncate());
            });
        } else if !text.is_empty() {
            let shown = RichText::new(&text).size(13.0).color(warn);
            let mut job = egui::WidgetText::from(shown).into_layout_job(
                ui.style(),
                egui::FontSelection::Default,
                egui::Align::Min,
            );
            std::sync::Arc::make_mut(&mut job).wrap.max_rows = 2;
            ui.add(egui::Label::new(job).wrap()).on_hover_text(&text);
        }
    });
}

/// The DTMF keypad. It sends to the transmit node.
fn keypad(app: &mut App, ui: &mut egui::Ui) {
    let enabled = app.selected.is_some_and(|id| app.live[&id].connected());
    let mut send = String::new();
    ui.add_enabled_ui(enabled, |ui| {
        let gap = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - 3.0 * gap) / 4.0;
        for row in ["123A", "456B", "789C", "*0#D"] {
            ui.horizontal(|ui| {
                for key in row.chars() {
                    let text = RichText::new(key).font(semibold(17.0));
                    if ui.add_sized([width, 32.0], egui::Button::new(text)).clicked() {
                        send.push(key);
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            let field = egui::TextEdit::singleline(&mut app.dtmf).hint_text("Several digits at once");
            let field = ui.add(field.desired_width(ui.available_width() - width - gap - 8.0));
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add_sized([width, 30.0], egui::Button::new("Send")).clicked() || entered {
                send = std::mem::take(&mut app.dtmf);
            }
        });
    });
    send.retain(|c| !c.is_whitespace());
    if let (false, Some(id)) = (send.is_empty(), app.selected) {
        app.record(format!("DTMF sent to {}: {send}", app.title(id)));
        app.send(Command::Dtmf(send));
    }
}

/// Hold to talk, with the pointer only: no key can reach these buttons. Only a
/// new press starts a transmission; if the button goes away, is disabled or the
/// window loses focus, holding on does not resume it.
fn talk_button(app: &mut App, ui: &mut egui::Ui, rect: Rect, hold: Hold, big: bool) {
    let p = app.palette();
    // With a call running, a press on a dead node gives the deny tone.
    let enabled = app.engine_running();
    let sense = if enabled { Sense::CLICK | Sense::DRAG } else { Sense::hover() };
    let response = ui.interact(rect, ui.scope_id().with(("talk", hold.id, hold.on_card)), sense);

    let (pressed, down) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down() && i.focused));
    let on_button = enabled && down && response.is_pointer_button_down_on();
    if on_button && pressed && app.holding.is_none() {
        app.select(hold.id);
        app.holding = Some(hold);
    }
    if app.holding == Some(hold) && on_button {
        app.hold_seen = true;
    }

    let connected = app.live.get(&hold.id).is_some_and(|l| l.connected());
    let keyed = app.transmitting == Some(hold.id);
    let tint = p.tint(Condition::Transmitting);
    let (fill, border, color) = if keyed {
        (p.transmit, p.transmit, Color32::WHITE)
    } else if connected {
        (if response.hovered() { tint.fill } else { p.card }, tint.border, p.text)
    } else {
        (p.page, p.line, p.muted)
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let stroke = Stroke::new(if connected { 2.0 } else { 1.0 }, border);
    painter.rect(rect, CornerRadius::same(if big { 12 } else { 8 }), fill, stroke, StrokeKind::Inside);
    if !big {
        let text = if keyed { "ON AIR" } else { "TALK" };
        painter.text(rect.center(), Align2::CENTER_CENTER, text, semibold(14.0), color);
        return;
    }
    // Two lines, so that a long node name cannot run off the button.
    let above = if keyed { "TRANSMITTING" } else { "TALK" };
    let centre = rect.center();
    painter.text(egui::pos2(centre.x, centre.y - 13.0), Align2::CENTER_CENTER, above, semibold(20.0), color);
    let mut name = LayoutJob::simple_singleline(app.title(hold.id), semibold(15.0), color);
    name.wrap = TextWrapping::truncate_at_width(rect.width() - 16.0);
    let name = painter.layout_job(name);
    painter.galley(egui::pos2(centre.x - name.size().x / 2.0, centre.y + 4.0), name, color);
}

/// The talk button at the bottom keys the transmit node.
/// Lit while the hardware is ours. Off, it is left for other programs.
fn hardware_button(app: &mut App, ui: &mut egui::Ui, rect: Rect) {
    let p = app.palette();
    let on = app.engaged();
    let response = ui.interact(rect, ui.scope_id().with("hardware"), Sense::click());
    let tint = p.tint(Condition::Waiting);
    let (fill, border) = if on { (tint.fill, tint.text) } else { (p.page, p.line) };
    ui.painter().rect(rect, CornerRadius::same(12), fill, Stroke::new(2.0, border), StrokeKind::Inside);
    let color = if on { tint.text } else { p.muted };
    // Sole use was wanted and not had: say so on the button.
    let h = &app.config.hardware;
    let shared = h.input() == Input::Rc28 && h.sole_use && app.devices.status() == Status::Connected { sole: false };
    let lines: &[&str] = if shared { &["HARDWARE", "CONTROL", "(shared)"] } else { &["HARDWARE", "CONTROL"] };
    let top = rect.center().y - (lines.len() as f32 - 1.0) * 8.0;
    for (i, line) in lines.iter().enumerate() {
        let at = egui::pos2(rect.center().x, top + i as f32 * 16.0);
        ui.painter().text(at, Align2::CENTER_CENTER, line, semibold(13.0), color);
    }
    let hint = if on { "Release the hardware" } else { "Take the hardware" };
    if response.on_hover_text(hint).clicked() {
        app.set_engaged(!on);
    }
}

/// The talk bar at the bottom, with Hardware Control beside it.
fn main_talk(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    let (mut rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 72.0), Sense::hover());
    // Only where there is hardware to control.
    if app.config.hardware.input() != Input::Off {
        let side = Rect::from_min_size(rect.min, egui::vec2(100.0, rect.height()));
        rect.min.x = side.max.x + ui.spacing().item_spacing.x;
        hardware_button(app, ui, side);
    }
    match app.selected {
        Some(id) => talk_button(app, ui, rect, Hold { id, on_card: false }, true),
        None => {
            let painter = ui.painter();
            painter.rect(rect, CornerRadius::same(12), p.page, Stroke::new(1.0, p.line), StrokeKind::Inside);
            painter.text(rect.center(), Align2::CENTER_CENTER, "TALK", semibold(20.0), p.muted);
        }
    }
}

/// Controls set on a card of their own, to match the node cards.
fn panel(app: &mut App, ui: &mut egui::Ui, contents: impl FnOnce(&mut App, &mut egui::Ui)) {
    let p = app.palette();
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(p.border_width, p.line))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(app, ui);
        });
}

/// The zone knob, where there are zones, and the switch between the two views.
fn view_row(app: &mut App, ui: &mut egui::Ui) {
    let zones = !app.config.zones.is_empty();
    ui.horizontal(|ui| {
        ui.set_height(30.0);
        const SWITCH: f32 = 120.0;
        let gap = ui.spacing().item_spacing.x;
        if zones {
            zone_picker(app, ui, ui.available_width() - SWITCH - gap);
        } else {
            ui.add_space((ui.available_width() - SWITCH).max(0.0));
        }
        view_switch(app, ui, egui::vec2(SWITCH, 30.0));
    });
}

/// All nodes, or one.
fn view_switch(app: &mut App, ui: &mut egui::Ui, size: egui::Vec2) {
    let p = app.palette();
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let half = egui::vec2(rect.width() / 2.0, rect.height());
    ui.painter().rect(rect, CornerRadius::same(6), p.field, Stroke::new(1.0, p.line), StrokeKind::Inside);
    for (i, (single, name, hint)) in
        [(false, "Multi", "Show all nodes"), (true, "Single", "Show the transmit node only")].into_iter().enumerate()
    {
        let side = Rect::from_min_size(rect.min + egui::vec2(i as f32 * half.x, 0.0), half);
        let response = ui.interact(side, ui.scope_id().with(("view", i)), Sense::click()).on_hover_text(hint);
        let on = app.config.only_active == single;
        if on {
            ui.painter().rect_filled(side.shrink(2.0), CornerRadius::same(5), p.accent);
        }
        let color = if on { Color32::WHITE } else { p.muted };
        ui.painter().text(side.center(), Align2::CENTER_CENTER, name, semibold(13.0), color);
        if response.clicked() && !on {
            app.config.only_active = single;
            app.apply();
        }
    }
}

/// Step through zones, or pick one, in `width`.
fn zone_picker(app: &mut App, ui: &mut egui::Ui, width: f32) {
    let count = app.config.zones.len();
    let mut zone = app.config.zone.min(count - 1);
    let names: Vec<String> = app.config.zones.iter().map(|z| z.name.clone()).collect();
    let step = egui::vec2(36.0, 30.0);
    if ui.add_sized(step, egui::Button::new("◀")).clicked() {
        zone = (zone + count - 1) % count;
    }
    let width = width - 2.0 * (step.x + ui.spacing().item_spacing.x);
    egui::ComboBox::from_id_salt("zone")
        .width(width)
        .truncate()
        .selected_text(RichText::new(&names[zone]).font(semibold(14.0)))
        .show_ui(ui, |ui| {
            for (i, name) in names.iter().enumerate() {
                ui.selectable_value(&mut zone, i, name);
            }
        });
    if ui.add_sized(step, egui::Button::new("▶")).clicked() {
        zone = (zone + 1) % count;
    }
    let ctx = ui.ctx().clone();
    app.set_zone(&ctx, zone);
}

/// The author's line, under the start screens.
pub fn credit_line(app: &App, ui: &mut egui::Ui) {
    let p = app.palette();
    ui.add_space(18.0);
    for line in [asld_core::COPYRIGHT, asld_core::VIBE, "GNU GPL v3 or later, with no warranty"] {
        ui.label(RichText::new(line).size(11.0).color(p.muted));
    }
}

/// What shows when there are no nodes, with the credit line under it.
fn empty(app: &mut App, ui: &mut egui::Ui) {
    start_screen(app, ui);
    ui.vertical_centered(|ui| credit_line(app, ui));
}

/// The sign-in form, or how to get nodes, according to mode.
fn start_screen(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        if app.gateway_mode() {
            if app.config.gateway.signed_in {
                ui.label(RichText::new("No nodes to show").font(semibold(20.0)).color(p.text));
                let status = if app.gateway.status.is_empty() { &app.message } else { &app.gateway.status };
                ui.label(RichText::new(status).color(p.muted));
                ui.add_space(8.0);
                if ui.button("Sign out").clicked() {
                    app.sign_out();
                }
            } else {
                gateway::sign_in_form(app, ui);
            }
            return;
        }
        if !app.config.zones.is_empty() {
            ui.label(RichText::new("No nodes in this zone").font(semibold(20.0)).color(p.text));
            ui.add_space(8.0);
            if ui.button("Edit zones").clicked() {
                app.configure = Some(configure::Tab::Zones);
            }
            return;
        }
        ui.label(RichText::new("No nodes yet").font(semibold(20.0)).color(p.text));
        ui.label(RichText::new("Drop a node file on this window, or open Configure.").color(p.muted));
        ui.add_space(8.0);
        if ui.button("Import node file…").clicked() {
            configure::pick_file(app);
        }
        ui.add_space(8.0);
        if ui.button("Sign in to a gateway instead").clicked() {
            let ctx = ui.ctx().clone();
            app.set_mode(&ctx, Mode::Gateway);
        }
    });
}

/// Settings that apply to a whole server, always in view above its nodes. With
/// several servers it follows the transmit node.
fn server_strip(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    let chosen = app.selected.and_then(|id| app.card(id)).map_or(0, |c| c.server);
    let Some(server) = app.config.servers.get(chosen) else { return };

    let busy = match (server.accurate_busy, server.courtesy_delay_ms) {
        (false, _) => "HANG BUSY".to_string(),
        (true, 0) => "TRUE BUSY".to_string(),
        (true, ms) => format!("TRUE +{}s", ms as f32 / 1000.0),
    };
    let limit = server.timeout().as_secs();
    let mdc = server.mdc.for_engine();
    let signal = match (mdc.begin, mdc.end) {
        (true, true) => "MDC BOTH",
        (true, false) => "MDC START",
        (false, true) => "MDC END",
        (false, false) => "MDC OFF",
    };
    let volume = app.config.volume;
    let warn = p.tint(Condition::Waiting).text;
    // The gateway looks after busy detection and MDC.
    let gateway = app.gateway_mode();
    let busy = if gateway { "GATEWAY".to_string() } else { busy };
    let boxes = [
        (busy, p.text),
        (format!("TOT {}:{:02}", limit / 60, limit % 60), p.text),
        (signal.to_string(), if mdc.begin || mdc.end { p.text } else { p.muted }),
        (format!("VOL {:.0}%", volume * 100.0), if volume == 0.0 { warn } else { p.text }),
        (if app.config.diagnostic_log { "LOG ON" } else { "LOG OFF" }.to_string(), p.muted),
    ];

    ui.label(RichText::new(server.title().to_uppercase()).font(semibold(11.0)).color(p.muted));
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), Sense::hover());
    let gap = 4.0;
    let each = (rect.width() - gap * 4.0) / 5.0;
    for (i, (text, color)) in boxes.into_iter().enumerate() {
        let min = egui::pos2(rect.left() + i as f32 * (each + gap), rect.top());
        let cell = Rect::from_min_size(min, egui::vec2(each, 24.0));
        let painter = ui.painter().with_clip_rect(cell);
        painter.rect(cell, CornerRadius::same(4), p.field, Stroke::new(1.0, p.line), StrokeKind::Inside);
        painter.text(cell.center(), Align2::CENTER_CENTER, text, FontId::monospace(11.0), color);
    }
}

/// The multi view: a card for every node shown.
fn all(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    server_strip(app, ui);
    ui.add_space(2.0);
    egui::ScrollArea::vertical().id_salt("cards").auto_shrink(false).show(ui, |ui| {
        let cards = app.cards.clone();
        // Only several servers need headings between their nodes.
        let headings = app.config.servers.len() > 1;
        let mut server = None;
        for card in &cards {
            if headings && server != Some(card.server) {
                server = Some(card.server);
                let name = app.config.servers[card.server].title().to_uppercase();
                ui.label(RichText::new(name).font(semibold(11.0)).color(p.muted));
            }
            node_card(app, ui, card);
        }
    });
}

/// A small switch drawn as a button.
fn chip(ui: &mut egui::Ui, p: &Palette, rect: Rect, label: &str, on: bool) -> bool {
    let mut text = RichText::new(label).size(12.0);
    let mut fill = ui.visuals().widgets.inactive.bg_fill;
    if on {
        text = text.color(Color32::WHITE);
        fill = p.accent;
    }
    ui.place(rect, egui::Button::new(text).fill(fill).wrap_mode(egui::TextWrapMode::Extend)).clicked()
}

/// One node's card: state, meter and buttons.
fn node_card(app: &mut App, ui: &mut egui::Ui, card: &Card) {
    let p = app.palette();
    let id = card.id;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), CARD_HEIGHT), Sense::hover());
    let condition = app.condition(id);
    let tint = p.tint(condition);
    let chosen = app.selected == Some(id);
    let server = &app.config.servers[card.server];
    let node = server.nodes[card.node].clone();
    let timeout = server.timeout();
    let live = &app.live[&id];
    let (level, connected, active) = (live.level, live.connected(), live.active());
    let elapsed = match condition {
        Condition::Transmitting => app.tx_since,
        Condition::Receiving => live.busy_since,
        _ => None,
    }
    .map(|t| t.elapsed());
    let link = match (live.link.as_ref(), live.meters.round_trip_ms(), live.meters.stalled()) {
        (Some(Link::Connected), _, true) => "NO DATA".to_string(),
        (Some(Link::Connected), Some(ms), _) => format!("{ms} ms"),
        (Some(Link::Ended(why)), ..) if why.chars().count() > 13 => {
            format!("{}…", why.chars().take(12).collect::<String>())
        }
        (Some(Link::Ended(why)), ..) => why.clone(),
        _ => String::new(),
    };
    let heard = live.last_heard.as_ref().map(|(at, _)| at.get(..5).unwrap_or(at).to_string());
    let scan_held = app.config.scanning && app.scan_on == Some(id);

    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let width = if chosen { 3.0 } else { p.border_width };
    let border = if chosen { p.accent } else { tint.border };
    let fill = if condition == Condition::Disconnected { p.card } else { tint.fill };
    painter.rect(rect, CornerRadius::same(12), fill, Stroke::new(width, border), StrokeKind::Inside);

    // Number, name and state.
    let (left, right) = (rect.left() + 12.0, rect.right() - 12.0);
    let y = rect.top() + 19.0;
    painter.text(egui::pos2(left, y), Align2::LEFT_CENTER, &node.number, FontId::monospace(14.0), p.muted);
    let word = match (scan_held, app.config.scan_stop) {
        (false, _) => condition.word(),
        (true, false) => "▶ SCAN",
        (true, true) => "■ STOPPED",
    };
    let state = match elapsed {
        Some(t) => format!("{word} {}:{:02}", t.as_secs() / 60, t.as_secs() % 60),
        None => word.to_string(),
    };
    let state = painter.text(egui::pos2(right, y), Align2::RIGHT_CENTER, state, semibold(12.0), tint.text);
    let name_left = left + 46.0;
    let room = Rect::from_x_y_ranges(name_left..=state.left() - 8.0, rect.top()..=rect.top() + 38.0);
    painter.with_clip_rect(room.intersect(ui.clip_rect())).text(
        egui::pos2(name_left, y),
        Align2::LEFT_CENTER,
        node.title(),
        semibold(18.0),
        p.text,
    );

    // Level meter, or the time-out bar's limit while keyed, and the link.
    let y = rect.top() + 45.0;
    let bars = Rect::from_min_max(egui::pos2(left, y - 5.0), egui::pos2(right - 104.0, y + 5.0));
    let off = if p.high_contrast { Color32::from_gray(215) } else { p.line };
    let lit = (level * 24.0).round() as usize;
    let step = bars.width() / 24.0;
    let good = p.tint(Condition::Receiving).text;
    let warn = p.tint(Condition::Waiting).text;
    for i in 0..24 {
        let color = match i {
            _ if i >= lit => off,
            22.. => p.transmit,
            19.. => warn,
            _ => good,
        };
        let min = egui::pos2(bars.left() + i as f32 * step, bars.top());
        painter.rect_filled(
            Rect::from_min_size(min, egui::vec2(step - 2.0, bars.height())),
            CornerRadius::same(2),
            color,
        );
    }
    if let (Condition::Transmitting, Some(sent)) = (condition, elapsed) {
        let part = (sent.as_secs_f32() / timeout.as_secs_f32()).clamp(0.0, 1.0);
        let track = Rect::from_min_size(egui::pos2(left, y + 8.0), egui::vec2(bars.width(), 3.0));
        painter.rect_filled(track, CornerRadius::ZERO, off);
        let color = if timeout.saturating_sub(sent).as_secs() < 30 { warn } else { p.text };
        let filled = Rect::from_min_size(track.min, egui::vec2(track.width() * part, 3.0));
        painter.rect_filled(filled, CornerRadius::ZERO, color);
    }
    let side = match heard {
        Some(at) if !link.is_empty() && link.len() <= 7 => format!("{at} · {link}"),
        Some(at) if link.is_empty() => format!("last {at}"),
        _ => link,
    };
    let side_room = Rect::from_x_y_ranges(bars.right() + 6.0..=right, y - 9.0..=y + 9.0);
    painter.with_clip_rect(side_room.intersect(ui.clip_rect())).text(
        egui::pos2(right, y),
        Align2::RIGHT_CENTER,
        side,
        FontId::monospace(11.0),
        p.muted,
    );

    // Talk, transmit choice, scan, mute and connect.
    let top = rect.top() + 62.0;
    let gap = 6.0;
    let mut x = left;
    let mut slot = |width: f32| {
        let r = Rect::from_min_size(egui::pos2(x, top), egui::vec2(width, 34.0));
        x += width + gap;
        r
    };
    let gateway = app.gateway_mode();
    let fixed = 36.0 + 48.0 + 48.0 + 3.0 * gap + if gateway { 0.0 } else { 72.0 + gap };
    let talk = slot((right - left - fixed).max(70.0));
    let (tx, scan, mute, link) = (slot(36.0), slot(48.0), slot(48.0), slot(72.0));
    talk_button(app, ui, talk, Hold { id, on_card: true }, false);
    // A child that does not move the parent's cursor: the card already has its space.
    let ui = &mut ui.new_child(UiBuilder::new().id_salt(("card", id)).max_rect(rect));
    {
        ui.spacing_mut().button_padding.x = 4.0;
        if chip(ui, &p, tx, "TX", chosen) {
            app.select(id);
        }
        if chip(ui, &p, scan, "Scan", node.scan) {
            app.config.servers[card.server].nodes[card.node].scan = !node.scan;
            app.apply();
        }
        if chip(ui, &p, mute, "Mute", node.muted) {
            app.config.servers[card.server].nodes[card.node].muted = !node.muted;
            app.apply();
        }
        let label = match (connected, active) {
            (true, _) => "Disconnect",
            (false, true) => "Cancel",
            _ => "Connect",
        };
        if !gateway && chip(ui, &p, link, label, false) {
            if active {
                app.disconnect(id);
            } else {
                let ctx = ui.ctx().clone();
                app.connect(&ctx, id);
            }
        }
    }
}

/// One node on a radio-style screen, chosen from a list.
fn single_controls(app: &mut App, ui: &mut egui::Ui, card: &Card, cards: &[Card], mark: impl Fn(&App, u32) -> String) {
    let p = app.palette();
    let id = card.id;
    view_row(app, ui);
    let mut chosen = id;
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 34.0;
        egui::ComboBox::from_id_salt("node")
            .width(ui.available_width())
            .truncate()
            .height(320.0)
            .selected_text(RichText::new(mark(app, id)).font(semibold(15.0)))
            .show_ui(ui, |ui| {
                for c in cards {
                    ui.selectable_value(&mut chosen, c.id, mark(app, c.id));
                }
            });
    });
    if chosen != id {
        app.select(chosen);
    }

    let node = app.config.servers[card.server].nodes[card.node].clone();
    let live = &app.live[&id];
    let (active, connected) = (live.active(), live.connected());
    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::hover());
    let gap = 6.0;
    let gateway = app.gateway_mode();
    let count: usize = if gateway { 2 } else { 3 };
    let each = (row.width() - (count - 1) as f32 * gap) / count as f32;
    // Slot 0 is connect, which a gateway does not offer.
    let slot = |i: usize| {
        let at = (i + count).saturating_sub(3) as f32;
        Rect::from_min_size(row.min + egui::vec2(at * (each + gap), 0.0), egui::vec2(each, 34.0))
    };
    let ui = &mut ui.new_child(UiBuilder::new().id_salt("single").max_rect(row));
    let label = match (connected, active) {
        (true, _) => "Disconnect",
        (false, true) => "Cancel",
        _ => "Connect",
    };
    if !gateway && chip(ui, &p, slot(0), label, false) {
        if active {
            app.disconnect(id);
        } else {
            let ctx = ui.ctx().clone();
            app.connect(&ctx, id);
        }
    }
    if chip(ui, &p, slot(1), "Scan", node.scan) {
        app.config.servers[card.server].nodes[card.node].scan = !node.scan;
        app.apply();
    }
    if chip(ui, &p, slot(2), "Mute", node.muted) {
        app.config.servers[card.server].nodes[card.node].muted = !node.muted;
        app.apply();
    }
}

/// The single view: the transmit node's display and controls.
fn single(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    let Some(card) = app.selected.and_then(|id| app.card(id)).cloned() else { return };
    let id = card.id;
    let cards = app.cards.clone();
    let mark = |app: &App, id: u32| {
        let state = match app.condition(id) {
            Condition::Disconnected => String::new(),
            other => format!(" · {}", other.word().to_lowercase()),
        };
        format!("{}{state}", app.title(id))
    };
    panel(app, ui, |app, ui| single_controls(app, ui, &card, &cards, mark));
    let server = &app.config.servers[card.server];
    let node = server.nodes[card.node].clone();
    let (timeout, accurate_busy) = (server.timeout(), server.accurate_busy);
    let condition = app.condition(id);

    let live = &app.live[&id];
    let since = match condition {
        Condition::Transmitting => app.tx_since,
        Condition::Receiving => live.busy_since,
        _ => None,
    };
    let meters = live.connected().then(|| live.meters.clone());
    let reading = Reading {
        condition,
        number: node.number.clone(),
        name: node.name.clone(),
        elapsed: since.map(|t| t.elapsed()),
        transmitted: app.tx_since.filter(|_| condition == Condition::Transmitting).map(|t| t.elapsed()),
        timeout,
        level: live.level,
        round_trip_ms: meters.as_ref().and_then(|m| m.round_trip_ms()),
        stalled: meters.as_ref().is_some_and(|m| m.stalled()),
        connected: meters.is_some(),
        accurate_busy,
        volume: app.config.volume,
        logging: app.config.diagnostic_log,
        last_heard: live.last_heard.as_ref().map(|(clock, at)| (clock.clone(), at.elapsed())),
    };
    egui::ScrollArea::vertical().id_salt("single").auto_shrink(false).show(ui, |ui| {
        display::show(ui, &p, &reading);
    });
}

/// The header's badge: a small antenna.
fn icon(ui: &mut egui::Ui, p: &Palette) {
    let tint = p.tint(Condition::Clear);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(38.0, 38.0), Sense::hover());
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(10), tint.fill, Stroke::new(p.border_width, tint.border), StrokeKind::Inside);
    let top = rect.center() - egui::vec2(0.0, 5.0);
    let line = Stroke::new(2.0, tint.text);
    painter.circle_filled(top, 3.0, tint.text);
    painter.line_segment([top, top + egui::vec2(-6.0, 15.0)], line);
    painter.line_segment([top, top + egui::vec2(6.0, 15.0)], line);
    for side in [-1.0f32, 1.0] {
        let x = |d: f32| top + egui::vec2(side * d, 0.0);
        painter.line_segment([x(6.0) - egui::vec2(0.0, 4.0), x(8.0)], line);
        painter.line_segment([x(8.0), x(6.0) + egui::vec2(0.0, 4.0)], line);
    }
}
