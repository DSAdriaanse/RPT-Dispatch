// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! ASL Dispatch: the desktop app.

// No console window behind the app on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod configure;
mod display;
mod gateway;
mod hardware;
mod theme;
mod view;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use asld_client::{audio, Command, Config as Login, Engine, Link, Meters, NodeSpec, Options, Resume, Start, Update};
use config::{node_key, Action, Binding, Config, Input};
use eframe::egui;
use hardware::Devices;
use theme::{Condition, Palette};

/// The transmitter unkeys if the window stops confirming the button for this long.
const HOLD: Duration = Duration::from_millis(750);
const KEYCHAIN_SERVICE: &str = "asl-dispatch";
const WIDTH: f32 = 440.0;
const FULL_HEIGHT: f32 = 780.0;

/// Open the main window and run until it is closed.
fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ASL Dispatch")
            .with_inner_size([WIDTH, FULL_HEIGHT])
            .with_min_inner_size([380.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native("asl-dispatch", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))))
}

/// A node on screen.
#[derive(Clone)]
pub struct Card {
    pub id: u32,
    pub server: usize,
    pub node: usize,
}

/// What is known about a node right now.
#[derive(Default)]
pub struct Live {
    pub link: Option<Link>,
    pub busy: bool,
    pub busy_since: Option<Instant>,
    /// When the last received transmission ended: clock time and instant.
    pub last_heard: Option<(String, Instant)>,
    /// Level shown on the meter, 0 to 1, falling gently.
    pub level: f32,
    pub meters: Arc<Meters>,
}

impl Live {
    /// A call is up, being set up, or waiting to be retried.
    pub fn active(&self) -> bool {
        matches!(self.link, Some(Link::Connecting | Link::Connected | Link::Reconnecting(_)))
    }

    /// Whether the call to the node is up.
    pub fn connected(&self) -> bool {
        self.link == Some(Link::Connected)
    }
}

/// Which talk button is being held.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Hold {
    pub id: u32,
    pub on_card: bool,
}

/// The whole program's state: settings, nodes, the engine and the windows.
pub struct App {
    pub config: Config,
    /// By keychain account. Held in memory; never written to the settings.
    pub passwords: BTreeMap<String, String>,
    /// Accounts whose password has been stored since the app started.
    stored: BTreeSet<String>,
    engine: Option<Engine>,
    pub cards: Vec<Card>,
    ids: BTreeMap<String, u32>,
    pub live: BTreeMap<u32, Live>,
    pub selected: Option<u32>,
    pub transmitting: Option<u32>,
    pub tx_since: Option<Instant>,
    /// The node being heard while scanning.
    pub scan_on: Option<u32>,
    /// A node with traffic that transmit could move to.
    pub offer: Option<u32>,
    pub holding: Option<Hold>,
    pub devices: Devices,
    /// Waiting for the user to type a new PTT hotkey.
    pub capturing: bool,
    /// Waiting for a controller button to add.
    pub learning: bool,
    /// The held button was drawn and still pressed this frame.
    pub hold_seen: bool,
    pub message: String,
    /// Why the last press was refused, and when. Short-lived, main window only.
    pub denied: Option<(String, Instant)>,
    events: VecDeque<String>,
    pub keypad: bool,
    pub dtmf: String,
    pub configure: Option<configure::Tab>,
    /// The server shown in the configure window.
    pub editing: usize,
    /// The zone being edited there.
    pub editing_zone: usize,
    pub mics: Vec<String>,
    pub speakers: Vec<String>,
    /// Settings changed and need saving.
    pub dirty: bool,
    /// The window height last asked for, so a resize is requested only once.
    height: f32,
    pub gateway: gateway::State,
}

/// The system keychain entry for an account.
fn keychain(account: &str) -> Result<keyring::Entry, keyring::Error> {
    keyring::Entry::new(KEYCHAIN_SERVICE, account)
}

impl App {
    /// Load the settings and set up fonts, theme, hardware and, in gateway mode, sign in.
    fn new(ctx: &egui::Context) -> Self {
        let (config, warning) = Config::load();
        theme::fonts(ctx);
        theme::apply(ctx, config.high_contrast);
        set_on_top(ctx, config.always_on_top);
        let (mics, speakers) = audio::devices();
        let keypad = config.keep_keypad_open;
        let mut app = App {
            config,
            passwords: BTreeMap::new(),
            stored: BTreeSet::new(),
            engine: None,
            cards: Vec::new(),
            ids: BTreeMap::new(),
            live: BTreeMap::new(),
            selected: None,
            transmitting: None,
            tx_since: None,
            scan_on: None,
            offer: None,
            holding: None,
            devices: {
                let wake = ctx.clone();
                Devices::start(move || wake.request_repaint())
            },
            capturing: false,
            learning: false,
            hold_seen: false,
            message: warning.unwrap_or_default(),
            denied: None,
            events: VecDeque::new(),
            keypad,
            dtmf: String::new(),
            configure: None,
            editing: 0,
            editing_zone: 0,
            mics,
            speakers,
            dirty: false,
            height: FULL_HEIGHT,
            gateway: Default::default(),
        };
        app.load_passwords();
        app.rebuild();
        app.apply_hardware();
        if app.gateway_mode() {
            // Its nodes connect once the gateway has listed them.
            app.enter_gateway(ctx);
        } else if app.config.connect_on_start && !app.cards.is_empty() {
            // The settings remember the zone, so this is the last one used.
            app.connect_all(ctx);
        }
        app
    }

    /// Fetch remembered passwords from the keychain.
    pub fn load_passwords(&mut self) {
        for server in &self.config.servers {
            let account = server.account();
            if server.remember_password && server.has_login() && !self.passwords.contains_key(&account) {
                if let Ok(secret) = keychain(&account).and_then(|e| e.get_password()) {
                    self.passwords.insert(account, secret);
                }
            }
        }
    }

    /// Remove a password from the keychain.
    pub fn forget_password(&mut self, account: &str) {
        let _ = keychain(account).and_then(|e| e.delete_credential());
        self.stored.remove(account);
    }

    /// Match the cards to the settings.
    fn rebuild(&mut self) {
        self.cards.clear();
        self.config.zone = self.config.zone.min(self.config.zones.len().saturating_sub(1));
        for (s, n) in self.config.visible() {
            let server = &self.config.servers[s];
            let next = self.ids.len() as u32 + 1;
            let id = *self.ids.entry(node_key(server, &server.nodes[n])).or_insert(next);
            self.cards.push(Card { id, server: s, node: n });
            self.live.entry(id).or_default();
        }
        self.editing = self.editing.min(self.config.servers.len().saturating_sub(1));
        // Keep the transmit node if it still exists.
        if !self.selected.is_some_and(|id| self.card(id).is_some()) {
            let saved = self.config.transmit.as_ref().and_then(|key| self.ids.get(key)).copied();
            self.selected = saved.filter(|&id| self.card(id).is_some()).or(self.cards.first().map(|c| c.id));
        }
    }

    /// The card with this id.
    pub fn card(&self, id: u32) -> Option<&Card> {
        self.cards.iter().find(|c| c.id == id)
    }

    /// A node's number and name.
    pub fn title(&self, id: u32) -> String {
        self.card(id).map_or_else(String::new, |c| {
            let node = &self.config.servers[c.server].nodes[c.node];
            format!("{} {}", node.number, node.name).trim().to_string()
        })
    }

    /// Add a timestamped line to the on-screen log.
    pub fn record(&mut self, text: impl Into<String>) {
        let line = format!("{}  {}", chrono::Local::now().format("%H:%M:%S"), text.into());
        self.events.push_back(line);
        while self.events.len() > 300 {
            self.events.pop_front();
        }
    }

    /// The on-screen log, oldest first.
    pub fn events(&self) -> impl Iterator<Item = &String> {
        self.events.iter()
    }

    /// What the engine needs to know to work one node.
    fn spec(&self, card: &Card) -> NodeSpec {
        let server = &self.config.servers[card.server];
        let node = &server.nodes[card.node];
        NodeSpec {
            id: card.id,
            label: node.title(),
            host: server.host.trim().to_string(),
            port: server.port,
            config: Login {
                username: server.user.trim().to_string(),
                secret: self.passwords.get(&server.account()).cloned().unwrap_or_default(),
                node: node.number.trim().to_string(),
                context: None,
                explicit_key: true,
            },
            timeout: server.timeout(),
            accurate_busy: server.accurate_busy,
            courtesy_delay: Duration::from_millis(server.courtesy_delay_ms.min(10_000)),
            busy_lockout: server.busy_lockout,
            listen_only: false,
            dtmf: true,
            mdc: server.mdc.for_engine(),
            scan: node.scan,
            muted: node.muted,
            meters: self.live.get(&card.id).map(|l| l.meters.clone()).unwrap_or_default(),
        }
    }

    /// The listening and transmitting choices to give the engine.
    fn options(&self) -> Options {
        let c = &self.config;
        Options {
            talk_permit: c.talk_permit,
            talk_deny: c.talk_deny,
            courtesy: c.courtesy_tone,
            solo: c.only_active,
            courtesy_active_only: c.courtesy_active_only,
            follow: c.follow.into(),
            scan: c.scanning,
            volume: c.volume,
            duck_db: c.duck_db.clamp(-30.0, 0.0),
            scan_resume: if c.scan_stop {
                Resume::Never
            } else if c.scan_timed {
                Resume::Timed(Duration::from_secs(c.scan_time_s.clamp(1, 300)))
            } else {
                Resume::After(Duration::from_secs(c.scan_dwell_s.clamp(1, 60)))
            },
            mute_all: c.mute_all_on_transmit,
            full_duplex: c.full_duplex,
        }
    }

    /// The running engine, starting it if there is none.
    fn start_engine(&mut self, ctx: &egui::Context) -> &Engine {
        if self.engine.is_none() {
            let log = self
                .config
                .diagnostic_log
                .then(config::folder)
                .flatten()
                .map(|f| f.join(format!("{}.log", chrono::Local::now().format("%Y%m%d-%H%M%S"))));
            if let Some(path) = &log {
                self.record(format!("Diagnostic log: {}", path.display()));
            }
            let wake = ctx.clone();
            let start = Start {
                mic: self.config.mic.clone(),
                speaker: self.config.speaker.clone(),
                tone: false,
                log,
                options: self.options(),
                reconnect: true,
            };
            let engine = Engine::start(start, move || wake.request_repaint());
            if let Some(id) = self.selected {
                engine.send(Command::Select(id));
            }
            self.devices.attach(Some(engine.sender()));
            self.engine = Some(engine);
        }
        self.engine.as_ref().expect("just started")
    }

    /// A call is running. A gateway link alone does not count.
    pub fn engine_running(&self) -> bool {
        self.engine.is_some() && (self.gateway.events.is_none() || self.any_active())
    }

    /// Stop the engine, which ends any calls.
    fn end_engine(&mut self) {
        self.devices.attach(None);
        self.engine = None;
        self.transmitting = None;
        self.tx_since = None;
        self.scan_on = None;
        self.offer = None;
    }

    /// Pass a command to the engine, if it is running.
    pub fn send(&self, command: Command) {
        if let Some(engine) = &self.engine {
            engine.send(command);
        }
    }

    /// `false` if it could not start for want of a login.
    pub fn connect(&mut self, ctx: &egui::Context, id: u32) -> bool {
        let Some(card) = self.card(id).cloned() else { return false };
        let server = &self.config.servers[card.server];
        let ready = if self.gateway_mode() {
            // Signed in is all it takes.
            self.engine.is_some()
        } else {
            server.has_login() && self.passwords.get(&server.account()).is_some_and(|p| !p.is_empty())
        };
        if !ready {
            self.message = format!("Enter the username and password for {}.", server.title());
            self.editing = card.server;
            self.configure = Some(configure::Tab::Servers);
            return false;
        }
        self.message.clear();
        self.dirty = true;
        let spec = self.spec(&card);
        self.live.entry(id).or_default().link = Some(Link::Connecting);
        self.start_engine(ctx).send(Command::Connect(spec));
        true
    }

    /// End the call to one node.
    pub fn disconnect(&mut self, id: u32) {
        self.send(Command::Disconnect(id));
        if let Some(live) = self.live.get_mut(&id) {
            (live.link, live.busy, live.busy_since) = (None, false, None);
        }
    }

    /// Connect every node shown.
    pub fn connect_all(&mut self, ctx: &egui::Context) {
        if self.cards.is_empty() && !self.gateway_mode() {
            let zoned = !self.config.zones.is_empty();
            self.message = if zoned { "This zone has no nodes." } else { "No nodes yet. Add a server." }.into();
            self.configure = Some(if zoned { configure::Tab::Zones } else { configure::Tab::Servers });
            return;
        }
        let ids: Vec<u32> = self.cards.iter().map(|c| c.id).collect();
        for id in ids {
            if !self.live[&id].active() && !self.connect(ctx, id) {
                break;
            }
        }
    }

    /// End every call.
    pub fn disconnect_all(&mut self) {
        let ids: Vec<u32> = self.live.keys().copied().collect();
        for id in ids {
            self.disconnect(id);
        }
        self.record("Disconnected");
    }

    /// Whether any call is up or being made.
    pub fn any_active(&self) -> bool {
        self.live.values().any(Live::active)
    }

    /// Choose the transmit node.
    pub fn select(&mut self, id: u32) {
        if self.holding.is_some() || self.transmitting.is_some() || self.selected == Some(id) {
            return;
        }
        self.selected = Some(id);
        self.offer = None;
        self.dirty = true;
        self.send(Command::Select(id));
    }

    /// Settings were edited: pass the changes on to the calls in progress.
    pub fn apply(&mut self) {
        let selected = self.selected;
        self.rebuild();
        let gone: Vec<u32> =
            self.live.iter().filter(|(&id, l)| l.active() && self.card(id).is_none()).map(|(&id, _)| id).collect();
        for id in gone {
            self.disconnect(id);
        }
        for card in &self.cards {
            if self.live[&card.id].active() {
                self.send(Command::Change(self.spec(card)));
            }
        }
        let options = self.options();
        self.send(Command::Options(options));
        if let Some(id) = self.selected.filter(|_| selected != self.selected) {
            self.send(Command::Select(id));
        }
        self.dirty = true;
    }

    /// Change zones, as on a radio: the old zone's calls end, and if any were up
    /// the new zone's nodes are connected.
    pub fn set_zone(&mut self, ctx: &egui::Context, zone: usize) {
        if zone == self.config.zone || self.holding.is_some() || self.transmitting.is_some() {
            return;
        }
        let connected = self.any_active();
        self.config.zone = zone;
        self.offer = None;
        self.message.clear();
        self.denied = None;
        self.apply();
        if let Some(name) = self.config.zones.get(self.config.zone).map(|z| z.name.clone()) {
            self.record(format!("Zone: {name}"));
        }
        if (connected || self.gateway_mode()) && !self.cards.is_empty() {
            self.connect_all(ctx);
        }
    }

    /// Hand the controller and hotkey settings to the hardware.
    pub fn apply_hardware(&mut self) {
        self.devices.configure(&self.config.hardware);
        let wanted = self.engaged() && !self.capturing;
        let keyboard = self.config.hardware.input() == Input::Keyboard;
        let hotkey = self.config.hardware.hotkey.clone().filter(|_| wanted && keyboard);
        self.devices.shared.learning.store(self.learning, Ordering::SeqCst);
        if let Err(why) = self.devices.set_hotkey(hotkey.as_deref()) {
            self.record(why.clone());
            self.message = why;
        }
    }

    /// Whether the app has taken the hardware.
    pub fn engaged(&self) -> bool {
        self.devices.shared.engaged.load(Ordering::SeqCst)
    }

    /// Take or release the hardware.
    pub fn set_engaged(&mut self, on: bool) {
        self.devices.shared.engaged.store(on, Ordering::SeqCst);
        self.record(if on { "Hardware control on" } else { "Hardware control released" });
        self.message.clear();
        self.apply_hardware();
    }

    /// Carry out what the knob and F buttons asked for.
    fn hardware(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.devices.events.try_recv() {
            match event {
                hardware::Event::Act(action) => self.act(ctx, action),
                hardware::Event::Learned(button) => {
                    self.learning = false;
                    let list = &mut self.config.hardware.controller;
                    // A button already listed keeps what it does.
                    if !list.iter().any(|b| b.device == button.device && b.button == button.button) {
                        list.push(Binding { device: button.device, button: button.button, action: Action::None });
                        self.dirty = true;
                    }
                    self.apply_hardware();
                }
                hardware::Event::Volume(by) => {
                    self.config.volume = (self.config.volume + by).clamp(0.0, 2.0);
                    self.dirty = true;
                    let options = self.options();
                    self.send(Command::Options(options));
                }
            }
        }
        let shared = &self.devices.shared;
        shared.transmitting.store(self.transmitting.is_some(), Ordering::SeqCst);
        shared.linked.store(self.live.values().any(Live::connected), Ordering::SeqCst);
    }

    /// Carry out a function asked for by a button.
    fn act(&mut self, ctx: &egui::Context, action: Action) {
        let step = |at: usize, count: usize, up: bool| (at + if up { 1 } else { count - 1 }) % count;
        match action {
            // Talk goes straight from the hardware thread to the engine.
            Action::None | Action::Talk => {}
            Action::ToggleView => {
                self.config.only_active = !self.config.only_active;
                self.apply();
            }
            Action::ChannelUp | Action::ChannelDown => {
                let Some(at) = self.cards.iter().position(|c| Some(c.id) == self.selected) else { return };
                let next = step(at, self.cards.len(), action == Action::ChannelUp);
                self.select(self.cards[next].id);
            }
            Action::ZoneUp | Action::ZoneDown => {
                let count = self.config.zones.len();
                if count > 0 {
                    self.set_zone(ctx, step(self.config.zone.min(count - 1), count, action == Action::ZoneUp));
                }
            }
            Action::Mute => {
                let Some(card) = self.selected.and_then(|id| self.card(id)).cloned() else { return };
                let node = &mut self.config.servers[card.server].nodes[card.node];
                node.muted = !node.muted;
                self.apply();
            }
            Action::SetTransmit => {
                let receiving = self.cards.iter().map(|c| c.id).find(|id| self.live[id].busy);
                let heard = self
                    .cards
                    .iter()
                    .filter_map(|c| Some((self.live[&c.id].last_heard.as_ref()?.1, c.id)))
                    .max()
                    .map(|(_, id)| id);
                if let Some(id) = self.scan_on.or(receiving).or(heard) {
                    self.select(id);
                }
            }
        }
    }

    /// Load a node file's text.
    pub fn import(&mut self, text: &str) {
        if self.gateway_mode() {
            self.message = "Node files are for direct connections; the gateway supplies your nodes.".into();
            return;
        }
        match self.config.import(text) {
            Ok(done) => {
                self.message = done.clone();
                self.record(done);
                self.load_passwords();
                self.apply();
            }
            Err(e) => self.message = format!("Import failed: {e}"),
        }
    }

    /// Read a node file from disk and load it.
    pub fn import_file(&mut self, path: &std::path::Path) {
        match std::fs::read_to_string(path) {
            Ok(text) => self.import(&text),
            Err(e) => self.message = format!("Cannot read the file: {e}"),
        }
    }

    /// Store a password only once the server has accepted it.
    fn remember(&mut self, id: u32) {
        let Some(server) = self.card(id).map(|c| &self.config.servers[c.server]) else { return };
        let account = server.account();
        if !server.remember_password || self.stored.contains(&account) {
            return;
        }
        let Some(secret) = self.passwords.get(&account) else { return };
        let result = keychain(&account).and_then(|e| e.set_password(secret));
        // Once per account, whether it works or not: every node would repeat it.
        self.stored.insert(account);
        match result {
            Ok(()) => {}
            Err(e) => {
                self.message = format!("Password not saved to the keychain: {e}");
                self.record(self.message.clone());
            }
        }
    }

    /// Apply what the engine has reported since last frame.
    fn drain_updates(&mut self) {
        while let Some(update) = self.engine.as_ref().and_then(|e| e.updates.try_recv().ok()) {
            match update {
                Update::Node(id, link) => {
                    // A late report about a node we have already dropped.
                    if !self.live.get(&id).is_some_and(|l| l.link.is_some()) {
                        continue;
                    }
                    let title = self.title(id);
                    match &link {
                        Link::Connecting => {}
                        Link::Connected => {
                            self.record(format!("{title}: connected"));
                            self.remember(id);
                        }
                        Link::Reconnecting(secs) => {
                            self.record(format!("{title}: connection lost. Trying again in {secs} s"));
                        }
                        Link::Ended(why) => {
                            self.record(format!("{title}: call ended: {why}"));
                            self.message = format!("{title}: {why}");
                        }
                    }
                    if let Some(live) = self.live.get_mut(&id) {
                        live.link = Some(link);
                    }
                }
                Update::Busy(id, busy) => {
                    let title = self.title(id);
                    let Some(live) = self.live.get_mut(&id) else { continue };
                    if live.busy && !busy {
                        let clock = chrono::Local::now().format("%H:%M:%S").to_string();
                        live.last_heard = Some((clock, Instant::now()));
                    }
                    live.busy_since = busy.then(Instant::now);
                    live.busy = busy;
                    // Whatever was in the way may be gone.
                    if !busy {
                        self.denied = None;
                    }
                    if !busy && self.offer == Some(id) {
                        self.offer = None;
                    }
                    self.record(format!("{title}: {}", if busy { "receiving" } else { "clear" }));
                }
                Update::Scanning(held) => self.scan_on = held,
                Update::Selected(id) => {
                    self.selected = Some(id);
                    self.offer = None;
                    self.dirty = true;
                }
                Update::Offer(id) => self.offer = Some(id),
                Update::Transmit(on) => {
                    let title = on.map(|id| self.title(id));
                    match title {
                        Some(t) => self.record(format!("Transmit on {t}")),
                        None => self.record("Transmit ended"),
                    }
                    if on.is_some() {
                        self.denied = None;
                    }
                    self.transmitting = on;
                    self.tx_since = on.map(|_| Instant::now());
                }
                Update::TimedOut => {
                    self.message = "Time-out: unkeyed. Release and press again.".into();
                    self.record("Time-out timer unkeyed the transmitter");
                }
                Update::Denied(why) => self.denied = Some((format!("Cannot transmit: {why}."), Instant::now())),
                Update::Text(id, t) => self.record(format!("{}: text: {t}", self.title(id))),
                Update::Dtmf(id, d) => self.record(format!("{}: DTMF {d}", self.title(id))),
                Update::Notice(n) => {
                    self.record(n.clone());
                    self.message = n;
                }
            }
        }
    }

    /// Release the audio devices once nothing is connected.
    fn stop_if_idle(&mut self, ctx: &egui::Context) {
        if self.engine.is_none() || self.holding.is_some() {
            return;
        }
        if self.gateway.events.is_some() {
            // The link stays signed in; new sound devices need a new one.
            let devices = (self.config.mic.clone(), self.config.speaker.clone());
            if self.gateway.devices != devices && self.transmitting.is_none() {
                self.disconnect_all();
                self.sign_in(ctx);
            }
            return;
        }
        if self.any_active() {
            return;
        }
        self.drain_updates();
        self.end_engine();
    }

    /// Move the meters.
    fn meters(&mut self, ctx: &egui::Context) {
        let fall = ctx.input(|i| i.stable_dt).min(0.1) * 1.5;
        for (id, live) in &mut self.live {
            let (rx, mic) = live.meters.take_peaks();
            let peak = if self.transmitting == Some(*id) { mic } else { rx };
            live.level = if live.active() { display::level(peak).max(live.level - fall) } else { 0.0 };
        }
        let wait = if self.engine.is_some() { 66 } else { 1000 };
        ctx.request_repaint_after(Duration::from_millis(wait));
    }

    /// How a node's card should be coloured and labelled.
    pub fn condition(&self, id: u32) -> Condition {
        let Some(live) = self.live.get(&id) else { return Condition::Disconnected };
        match live.link {
            Some(Link::Connected) if self.transmitting == Some(id) => Condition::Transmitting,
            Some(Link::Connected) if live.busy => Condition::Receiving,
            Some(Link::Connected) => Condition::Clear,
            Some(Link::Connecting | Link::Reconnecting(_)) => Condition::Waiting,
            _ => Condition::Disconnected,
        }
    }

    /// The colours of the current theme.
    pub fn palette(&self) -> Palette {
        Palette::new(self.config.high_contrast)
    }

    /// The single-node view uses a shorter window.
    fn fit_window(&mut self, ctx: &egui::Context) {
        let wanted = match (self.config.only_active, self.keypad) {
            (false, _) => FULL_HEIGHT,
            (true, false) => 670.0,
            (true, true) => FULL_HEIGHT,
        };
        if wanted != self.height {
            self.height = wanted;
            let width = ctx.input(|i| i.viewport().inner_rect.map_or(WIDTH, |r| r.width()));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(width, wanted)));
        }
    }

    /// Write the settings if anything needs keeping.
    pub fn save(&mut self) {
        let key = self.selected.and_then(|id| self.card(id)).map(|c| {
            let server = &self.config.servers[c.server];
            node_key(server, &server.nodes[c.node])
        });
        if key.is_some() {
            self.config.transmit = key;
        }
        if let Err(e) = self.settings_to_save().save() {
            self.message = format!("Settings not saved: {e}");
        }
        self.dirty = false;
    }
}

/// Not every desktop honors this; Linux under Wayland does not.
pub fn set_on_top(ctx: &egui::Context, on: bool) {
    let level = if on { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
    // The main window, whichever window the setting was changed from.
    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::WindowLevel(level));
}

impl eframe::App for App {
    /// Each frame, before drawing: take in link, engine and hardware events.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_link(ctx);
        self.drain_updates();
        self.hardware(ctx);
    }

    /// Each frame: draw the main window and any other window that is open.
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Node files can be dropped on the window.
        for file in ctx.input(|i| i.raw.dropped_files.clone()) {
            self.import_file(file.path());
        }
        self.meters(&ctx);
        self.fit_window(&ctx);

        self.hold_seen = false;
        view::show(self, ui);
        if !self.hold_seen {
            self.holding = None;
        }
        // Confirm or release the hold every frame.
        self.send(match self.holding {
            Some(_) => Command::Press(Some(HOLD)),
            None => Command::Release,
        });
        if self.holding.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        configure::show(self, &ctx);
        self.stop_if_idle(&ctx);
        if self.dirty && !ctx.input(|i| i.pointer.any_down()) && !ctx.egui_wants_keyboard_input() {
            self.save();
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Hang up cleanly and keep the latest settings.
        self.devices.attach(None);
        self.engine = None;
        self.save();
    }
}
