//! ASL Dispatch: the single-node desktop app.

// No console window behind the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod display;
mod settings;
mod theme;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use asld_client::{audio, Command, Config, Params, Session, Update};
use display::Reading;
use eframe::egui::{self, Align2, Color32, CornerRadius, RichText, Sense, Stroke, StrokeKind};
use settings::{NodeSettings, Settings};
use theme::{semibold, Condition, Palette};

/// The transmitter unkeys if the window stops confirming the button for this long.
const HOLD: Duration = Duration::from_millis(750);
const KEYCHAIN_SERVICE: &str = "asl-dispatch";

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ASL Dispatch")
            .with_inner_size([440.0, 780.0])
            .with_min_inner_size([380.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native("asl-dispatch", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))))
}

/// The lower part of the window. Switching it moves nothing above.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Connection,
    Dtmf,
    Audio,
    Node,
    Log,
}

struct App {
    tab: Tab,
    settings: Settings,
    password: String,
    session: Option<Session>,
    status: Condition,
    busy: bool,
    keyed: bool,
    /// The talk button was pressed while usable and has not been let go since.
    holding: bool,
    /// When the current transmission began, and when the node became busy.
    keyed_since: Option<Instant>,
    busy_since: Option<Instant>,
    /// When the last received transmission ended: clock time and instant.
    last_heard: Option<(String, Instant)>,
    /// The time-out of the current connection.
    timeout: Duration,
    /// Level shown on the meter, 0 to 1, falling gently.
    level: f32,
    /// Why there is no connection, or what to watch out for.
    message: String,
    dtmf: String,
    events: VecDeque<String>,
    mics: Vec<String>,
    speakers: Vec<String>,
}

fn keychain(settings: &Settings) -> Result<keyring::Entry, keyring::Error> {
    // One password per user per server covers all of that server's nodes.
    keyring::Entry::new(KEYCHAIN_SERVICE, &format!("{}@{}:{}", settings.user, settings.host, settings.port))
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        let (settings, warning) = Settings::load();
        theme::fonts(ctx);
        theme::apply(ctx, settings.high_contrast);
        set_on_top(ctx, settings.always_on_top);
        let (mics, speakers) = audio::devices();
        let password = match settings.remember_password && !settings.host.is_empty() {
            true => keychain(&settings).and_then(|e| e.get_password()).unwrap_or_default(),
            false => String::new(),
        };
        App {
            tab: Tab::Connection,
            settings,
            password,
            session: None,
            status: Condition::Disconnected,
            busy: false,
            keyed: false,
            holding: false,
            keyed_since: None,
            busy_since: None,
            last_heard: None,
            timeout: Duration::from_secs(180),
            level: 0.0,
            message: warning.unwrap_or_default(),
            dtmf: String::new(),
            events: VecDeque::new(),
            mics,
            speakers,
        }
    }

    fn node(&mut self) -> &mut NodeSettings {
        self.settings.nodes.entry(self.settings.node.clone()).or_default()
    }

    fn record(&mut self, text: impl Into<String>) {
        let line = format!("{}  {}", chrono::Local::now().format("%H:%M:%S"), text.into());
        self.events.push_back(line);
        while self.events.len() > 200 {
            self.events.pop_front();
        }
    }

    fn save(&mut self) {
        if let Err(e) = self.settings.save() {
            self.message = format!("Settings not saved: {e}");
        }
    }

    fn connect(&mut self, ctx: &egui::Context) {
        self.settings.host = self.settings.host.trim().to_string();
        self.settings.user = self.settings.user.trim().to_string();
        self.settings.node = self.settings.node.trim().to_string();
        let s = &self.settings;
        if s.host.is_empty() || s.user.is_empty() || s.node.is_empty() || self.password.is_empty() {
            self.message = "Server, username, password and node are all needed.".into();
            return;
        }
        self.message.clear();
        let node = self.node().clone();
        self.save();
        let log = self.settings.diagnostic_log.then(settings::folder).flatten().map(|f| {
            f.join(format!("{}-node{}.log", chrono::Local::now().format("%Y%m%d-%H%M%S"), self.settings.node))
        });
        if let Some(path) = &log {
            self.record(format!("Diagnostic log: {}", path.display()));
        }
        self.timeout = Duration::from_secs(node.timeout_s);
        self.last_heard = None;
        let wake = ctx.clone();
        self.session = Some(Session::start(
            Params {
                host: self.settings.host.clone(),
                port: self.settings.port,
                config: Config {
                    username: self.settings.user.clone(),
                    secret: self.password.clone(),
                    node: self.settings.node.clone(),
                    context: None,
                    explicit_key: true,
                },
                mic: self.settings.mic.clone(),
                speaker: self.settings.speaker.clone(),
                volume: self.settings.volume,
                tone: false,
                log,
                timeout: Duration::from_secs(node.timeout_s),
                courtesy: node.accurate_busy,
                reconnect: true,
            },
            move || wake.request_repaint(),
        ));
        self.status = Condition::Waiting;
    }

    fn disconnect(&mut self) {
        self.session = None;
        self.status = Condition::Disconnected;
        (self.busy, self.keyed, self.holding) = (false, false, false);
        self.record("Disconnected");
    }

    /// Store the password only once the server has accepted it.
    fn remember(&mut self) {
        if !self.settings.remember_password {
            return;
        }
        if let Err(e) = keychain(&self.settings).and_then(|entry| entry.set_password(&self.password)) {
            self.message = format!("Password not saved to the keychain: {e}");
            self.record(self.message.clone());
        }
    }

    fn drain_updates(&mut self) {
        while let Some(update) = self.session.as_ref().and_then(|s| s.updates.try_recv().ok()) {
            match update {
                Update::Connecting => self.status = Condition::Waiting,
                Update::Connected => {
                    self.status = Condition::Clear;
                    self.record(format!("Connected to node {}", self.settings.node));
                    self.remember();
                }
                Update::Reconnecting(secs) => {
                    self.status = Condition::Waiting;
                    (self.busy, self.keyed, self.holding) = (false, false, false);
                    self.record(format!("Connection lost. Trying again in {secs} s"));
                }
                Update::Transmit(on) => {
                    if on != self.keyed {
                        self.record(if on { "Transmit" } else { "Transmit ended" });
                    }
                    self.keyed = on;
                    self.keyed_since = if on { self.keyed_since.or_else(|| Some(Instant::now())) } else { None };
                }
                Update::TimedOut => {
                    self.message = "Time-out: unkeyed. Release and press again.".into();
                    self.record("Time-out timer unkeyed the transmitter");
                }
                Update::Busy(on) => {
                    if self.busy && !on {
                        let clock = chrono::Local::now().format("%H:%M:%S").to_string();
                        self.last_heard = Some((clock, Instant::now()));
                    }
                    self.busy_since = on.then(Instant::now);
                    self.busy = on;
                    self.record(if on { "Receiving" } else { "Clear" });
                }
                Update::Text(t) => self.record(format!("Text from node: {t}")),
                Update::Dtmf(d) => self.record(format!("DTMF from node: {d}")),
                Update::Notice(n) => {
                    self.record(n.clone());
                    self.message = n;
                }
                Update::Ended(reason) => {
                    self.record(format!("Call ended: {reason}"));
                    if reason != "disconnected" {
                        self.message = reason;
                    }
                    self.session = None;
                    self.status = Condition::Disconnected;
                    (self.busy, self.keyed, self.holding) = (false, false, false);
                }
            }
        }
    }

    fn connected(&self) -> bool {
        self.session.is_some() && self.status == Condition::Clear
    }

    fn condition(&self) -> Condition {
        match self.status {
            Condition::Clear if self.keyed => Condition::Transmitting,
            Condition::Clear if self.busy => Condition::Receiving,
            other => other,
        }
    }

    fn palette(&self) -> Palette {
        Palette::new(self.settings.high_contrast)
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        ui.horizontal(|ui| {
            ui.set_height(40.0);
            icon(ui, &p);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new("ASL Dispatch").font(semibold(16.0)).color(p.text));
                ui.label(RichText::new("NODE CONSOLE").size(11.0).color(p.muted));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // One button, one place, for both connecting and disconnecting.
                let connected = self.session.is_some();
                let label = if connected { "Disconnect" } else { "Connect" };
                let mut text = RichText::new(label).font(semibold(14.0));
                if !connected {
                    text = text.color(Color32::WHITE);
                }
                let mut button = egui::Button::new(text).min_size(egui::vec2(100.0, 34.0));
                if !connected {
                    button = button.fill(p.accent);
                }
                if ui.add(button).clicked() {
                    if connected {
                        self.disconnect();
                    } else {
                        let ctx = ui.ctx().clone();
                        self.connect(&ctx);
                    }
                }
                if ui.checkbox(&mut self.settings.high_contrast, "High contrast").changed() {
                    theme::apply(ui.ctx(), self.settings.high_contrast);
                    self.save();
                }
            });
        });
    }

    /// Gather what the node display shows this frame.
    fn reading(&mut self, ui: &egui::Ui) -> Reading {
        let condition = self.condition();
        let meters = self.session.as_ref().map(|s| s.meters.clone());
        let (rx, mic) = meters.as_ref().map(|m| m.take_peaks()).unwrap_or_default();
        let peak = if self.keyed { mic } else { rx };
        let fall = ui.input(|i| i.stable_dt).min(0.1) * 1.5;
        self.level = display::level(peak).max(self.level - fall);
        if self.session.is_some() {
            // The meter and timers move on their own.
            ui.ctx().request_repaint_after(Duration::from_millis(66));
        } else {
            self.level = 0.0;
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        let node = self.settings.nodes.get(&self.settings.node).cloned().unwrap_or_default();
        let since = match condition {
            Condition::Transmitting => self.keyed_since,
            Condition::Receiving => self.busy_since,
            _ => None,
        };
        let connected = meters.filter(|_| self.status == Condition::Clear);
        Reading {
            condition,
            number: self.settings.node.clone(),
            name: node.name,
            elapsed: since.map(|t| t.elapsed()),
            transmitted: self.keyed_since.map(|t| t.elapsed()),
            timeout: if self.session.is_some() { self.timeout } else { Duration::from_secs(node.timeout_s) },
            level: self.level,
            round_trip_ms: connected.as_ref().and_then(|m| m.round_trip_ms()),
            stalled: connected.as_ref().and_then(|m| m.silent_ms()).is_some_and(|ms| ms > 3000),
            connected: connected.is_some(),
            accurate_busy: node.accurate_busy,
            volume: self.settings.volume,
            logging: self.settings.diagnostic_log,
            last_heard: self.last_heard.as_ref().map(|(clock, at)| (clock.clone(), at.elapsed())),
        }
    }

    /// Room for two lines is always kept.
    fn notice(&self, ui: &mut egui::Ui) {
        let p = self.palette();
        let size = egui::vec2(ui.available_width(), 36.0);
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(size);
            if !self.message.is_empty() {
                let text = RichText::new(&self.message).size(13.0).color(p.tint(Condition::Waiting).text);
                let mut job = egui::WidgetText::from(text).into_layout_job(
                    ui.style(),
                    egui::FontSelection::Default,
                    egui::Align::Min,
                );
                std::sync::Arc::make_mut(&mut job).wrap.max_rows = 2;
                ui.add(egui::Label::new(job).wrap()).on_hover_text(&self.message);
            }
        });
    }

    /// Hold to talk, with the pointer only: no key can reach this button.
    fn talk(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let enabled = self.connected();
        let tint = p.tint(Condition::Transmitting);
        let size = egui::vec2(ui.available_width(), 84.0);
        let sense = if enabled { Sense::CLICK | Sense::DRAG } else { Sense::hover() };
        let (rect, response) = ui.allocate_exact_size(size, sense);

        // Only a new press starts a transmission. If the button is disabled or
        // the window loses focus, holding on does not resume it.
        let (pressed, down) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down() && i.focused));
        let on_button = enabled && down && response.is_pointer_button_down_on();
        self.holding = on_button && (self.holding || pressed);
        if let Some(session) = &self.session {
            session.send(if self.holding { Command::Press(Some(HOLD)) } else { Command::Release });
        }
        if self.holding {
            // Keep confirming the hold even when nothing else changes.
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }

        let (fill, border, color, text) = if self.keyed {
            let banner = format!("TRANSMITTING ON {}", self.settings.node);
            (p.transmit, p.transmit, Color32::WHITE, banner)
        } else if enabled {
            let fill = if response.hovered() { tint.fill } else { p.card };
            (fill, tint.border, p.text, "HOLD TO TALK".to_string())
        } else {
            (p.page, p.line, p.muted, "HOLD TO TALK".to_string())
        };
        let painter = ui.painter();
        let stroke = Stroke::new(if enabled { 2.0 } else { 1.0 }, border);
        painter.rect(rect, CornerRadius::same(12), fill, stroke, StrokeKind::Inside);
        painter.text(rect.center(), Align2::CENTER_CENTER, text, semibold(22.0), color);
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        let width = (ui.available_width() - 4.0 * ui.spacing().item_spacing.x) / 5.0;
        ui.horizontal(|ui| {
            for (tab, name) in [
                (Tab::Connection, "Login"),
                (Tab::Dtmf, "DTMF"),
                (Tab::Audio, "Setup"),
                (Tab::Node, "Node"),
                (Tab::Log, "Log"),
            ] {
                let chosen = self.tab == tab;
                let mut text = RichText::new(name).font(semibold(14.0)).color(if chosen { p.text } else { p.muted });
                if chosen && self.settings.high_contrast {
                    text = text.underline();
                }
                let fill = if chosen { ui.visuals().widgets.inactive.bg_fill } else { p.page };
                if ui.add_sized([width, 32.0], egui::Button::new(text).fill(fill)).clicked() {
                    self.tab = tab;
                }
            }
        });
    }

    /// The card under the tabs fills the rest of the window.
    fn tab_body(&mut self, ui: &mut egui::Ui) {
        let p = self.palette();
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(p.border_width, p.line))
            .corner_radius(12.0)
            .inner_margin(14.0)
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                egui::ScrollArea::vertical().id_salt(self.tab as u8).auto_shrink(false).show(ui, |ui| {
                    match self.tab {
                        Tab::Connection => self.connection(ui),
                        Tab::Dtmf => self.dtmf(ui),
                        Tab::Audio => self.audio(ui),
                        Tab::Node => self.node_settings(ui),
                        Tab::Log => self.log(ui),
                    }
                });
            });
    }

    /// Greyed out, not hidden, while connected.
    fn connection(&mut self, ui: &mut egui::Ui) {
        let idle = self.session.is_none();
        let mut submit = false;
        let mut left_identity = false;
        let identity = (self.settings.user.clone(), self.settings.host.clone(), self.settings.port);
        ui.add_enabled_ui(idle, |ui| {
            egui::Grid::new("login").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                let wide = 240.0;
                let field = |text| egui::TextEdit::singleline(text).desired_width(wide);
                ui.label("Server");
                let box_ = ui.add(field(&mut self.settings.host));
                paste_menu(&box_);
                left_identity |= box_.lost_focus();
                ui.end_row();
                ui.label("Port");
                let port = ui.add(egui::DragValue::new(&mut self.settings.port).range(1..=65535));
                left_identity |= port.lost_focus() || port.drag_stopped();
                ui.end_row();
                ui.label("Username");
                let box_ = ui.add(field(&mut self.settings.user));
                paste_menu(&box_);
                left_identity |= box_.lost_focus();
                ui.end_row();
                ui.label("Password");
                let password = ui.add(field(&mut self.password).password(true));
                paste_menu(&password);
                submit = password.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.end_row();
                ui.label("Node number");
                ui.add(field(&mut self.settings.node));
                ui.end_row();
            });
        });
        // Never carry one server's password over to another.
        if identity != (self.settings.user.clone(), self.settings.host.clone(), self.settings.port) {
            self.password.clear();
        }
        if left_identity && self.password.is_empty() && self.settings.remember_password {
            self.password = keychain(&self.settings).and_then(|e| e.get_password()).unwrap_or_default();
        }
        if ui.checkbox(&mut self.settings.remember_password, "Remember password").changed()
            && !self.settings.remember_password
        {
            // Unticking forgets what was stored.
            let _ = keychain(&self.settings).and_then(|e| e.delete_credential());
            self.save();
        }
        if submit && idle {
            let ctx = ui.ctx().clone();
            self.connect(&ctx);
        }
    }

    fn dtmf(&mut self, ui: &mut egui::Ui) {
        let enabled = self.connected();
        let mut send = String::new();
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                let field = ui.add(egui::TextEdit::singleline(&mut self.dtmf).hint_text("Digits").desired_width(200.0));
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui.button("Send").clicked() || entered {
                    send = std::mem::take(&mut self.dtmf);
                }
            });
            egui::Grid::new("keypad").show(ui, |ui| {
                for row in ["123A", "456B", "789C", "*0#D"] {
                    for key in row.chars() {
                        let text = RichText::new(key).font(semibold(17.0));
                        if ui.add_sized([62.0, 38.0], egui::Button::new(text)).clicked() {
                            send.push(key);
                        }
                    }
                    ui.end_row();
                }
            });
        });
        send.retain(|c| !c.is_whitespace());
        if !send.is_empty() {
            self.record(format!("DTMF sent: {send}"));
            if let Some(session) = &self.session {
                session.send(Command::Dtmf(send));
            }
        }
    }

    fn audio(&mut self, ui: &mut egui::Ui) {
        let idle = self.session.is_none();
        let mut dirty = false;
        if ui.checkbox(&mut self.settings.always_on_top, "Always on top").changed() {
            set_on_top(ui.ctx(), self.settings.always_on_top);
            dirty = true;
        }
        ui.separator();
        ui.add_enabled_ui(idle, |ui| {
            dirty |= device_box(ui, "Microphone", &mut self.settings.mic, &self.mics);
            dirty |= device_box(ui, "Speaker", &mut self.settings.speaker, &self.speakers);
            if ui.button("Look for devices again").clicked() {
                (self.mics, self.speakers) = audio::devices();
            }
        });
        ui.label(RichText::new("Disconnect to change devices.").size(12.0).color(self.palette().muted));
        ui.label("Receive volume");
        let response = ui.add(egui::Slider::new(&mut self.settings.volume, 0.0..=2.0));
        if response.changed() {
            if let Some(session) = &self.session {
                session.send(Command::Volume(self.settings.volume));
            }
        }
        if dirty || response.drag_stopped() {
            self.save();
        }
    }

    fn node_settings(&mut self, ui: &mut egui::Ui) {
        if self.settings.node.trim().is_empty() {
            ui.label("Enter a node number on the Login tab first.");
            return;
        }
        let p = self.palette();
        let idle = self.session.is_none();
        let mut dirty = false;
        let mut node = self.settings.nodes.get(&self.settings.node).cloned().unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label("Name");
            dirty |= ui.text_edit_singleline(&mut node.name).changed();
        });
        ui.horizontal(|ui| {
            ui.label("Time-out");
            let value = egui::DragValue::new(&mut node.timeout_s).range(10..=600).suffix(" s");
            dirty |= ui.add_enabled(idle, value).changed();
        });
        if ui.checkbox(&mut node.accurate_busy, "Accurate busy detection").changed() {
            dirty = true;
            if let Some(session) = &self.session {
                session.send(Command::Courtesy(node.accurate_busy));
            }
        }
        let note = "Needs a change on the repeater. Ask its administrator to add guilinkdefault = 0 \
                    to this node in rpt.conf and reload app_rpt. Busy then follows real traffic and this \
                    app plays the courtesy tone. IAXRPT, SIP and VoIP users of the node stop getting its \
                    IDs and courtesy tones.";
        ui.label(RichText::new(note).size(12.0).color(p.muted));
        if dirty {
            *self.node() = node;
            self.save();
        }
    }

    fn log(&mut self, ui: &mut egui::Ui) {
        let idle = self.session.is_none();
        let saved = ui.add_enabled(
            idle,
            egui::Checkbox::new(&mut self.settings.diagnostic_log, "Write a diagnostic log file"),
        );
        if saved.changed() {
            self.save();
        }
        egui::ScrollArea::vertical().id_salt("events").auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            for line in &self.events {
                ui.label(RichText::new(line).monospace().size(12.0));
            }
        });
    }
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

/// Not every desktop honors this; Linux under Wayland does not.
fn set_on_top(ctx: &egui::Context, on: bool) {
    let level = if on { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
    ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
}

/// Right-click to paste, as well as Ctrl+V (Cmd+V on a Mac).
fn paste_menu(field: &egui::Response) {
    field.context_menu(|ui| {
        if ui.button("Paste").clicked() {
            field.request_focus();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            ui.close();
        }
    });
}

/// Returns `true` when the choice changes.
fn device_box(ui: &mut egui::Ui, label: &str, chosen: &mut Option<String>, devices: &[String]) -> bool {
    let before = chosen.clone();
    ui.label(label);
    egui::ComboBox::from_id_salt(label)
        .width(ui.available_width().min(340.0))
        .truncate()
        .selected_text(chosen.as_deref().unwrap_or("System default"))
        .show_ui(ui, |ui| {
            ui.selectable_value(chosen, None, "System default");
            for name in devices {
                ui.selectable_value(chosen, Some(name.clone()), name);
            }
        });
    *chosen != before
}

impl eframe::App for App {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_updates();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let p = self.palette();
        let header = egui::Frame::new().fill(p.header).inner_margin(egui::Margin::symmetric(16, 10));
        egui::Panel::top("header").frame(header).show(ui, |ui| self.header(ui));
        let page = egui::Frame::new().fill(p.page).inner_margin(16.0);
        egui::CentralPanel::default().frame(page).show(ui, |ui| {
            let reading = self.reading(ui);
            display::show(ui, &self.palette(), &reading);
            self.notice(ui);
            self.talk(ui);
            ui.add_space(6.0);
            self.tabs(ui);
            self.tab_body(ui);
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Hang up cleanly and keep the latest settings.
        self.session = None;
        let _ = self.settings.save();
    }
}
