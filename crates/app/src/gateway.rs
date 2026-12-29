// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Gateway mode: sign in to a gateway and take the servers, nodes and zones
//! from it. The direct settings are set aside untouched meanwhile.

use std::sync::mpsc::Receiver;

use asld_client::link::{self, Event, Gateway, RemoteNode};
use asld_client::{Command, Start};
use eframe::egui::{self, RichText};

use crate::config::{node_key, Config, Mode, Node, NodePrefs, Server, Zone};
use crate::theme::{semibold, Condition};
use crate::{configure, keychain, App};

/// The direct settings, while the gateway's stand in their place.
pub struct Direct {
    servers: Vec<Server>,
    zones: Vec<Zone>,
    zone: usize,
    transmit: Option<String>,
}

/// What the app keeps about its gateway while it runs.
#[derive(Default)]
pub struct State {
    pub events: Option<Receiver<Event>>,
    direct: Option<Direct>,
    /// What is typed in the sign-in form.
    address: String,
    user: String,
    password: String,
    /// A certificate waiting to be trusted, and whether it replaces another.
    untrusted: Option<(String, bool)>,
    /// How signing in is going.
    pub status: String,
    /// The gateway's own name for itself.
    pub brand: String,
    /// The sound devices the link was started with.
    pub devices: (Option<String>, Option<String>),
    /// Asking for a new password before the gateway will let this user in.
    must_change: bool,
    new_password: String,
    again: String,
}

/// "host", "host:port" or an address copied from a browser.
fn parse(address: &str) -> Option<(String, u16)> {
    let text = address.trim();
    let (secure, text) = match text.split_once("://") {
        Some((scheme, rest)) => (scheme.eq_ignore_ascii_case("https"), rest),
        None => (false, text),
    };
    let text = text.split('/').next()?;
    if let Some(rest) = text.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(port) => port.parse().ok()?,
            None => unstated_port(host, secure),
        };
        return Some((host.to_string(), port));
    }
    match text.split_once(':') {
        Some((host, port)) if !port.contains(':') => Some((host.to_string(), port.parse().ok()?)),
        _ => Some((text.to_string(), unstated_port(text, secure))),
    }
    .filter(|(host, _)| !host.is_empty())
}

/// A public name, or an https address, is taken to be on the web's usual port,
/// behind a proxy. A number or a local name is a gateway reached directly.
fn unstated_port(host: &str, secure: bool) -> u16 {
    let lower = host.to_ascii_lowercase();
    let local = [".local", ".lan", ".home", ".internal", ".home.arpa"].iter().any(|end| lower.ends_with(end));
    let public = lower.contains('.') && !local && lower.parse::<std::net::IpAddr>().is_err();
    if secure || public {
        443
    } else {
        link::PORT
    }
}

/// The keychain entry for one user on one gateway.
fn account(user: &str, host: &str, port: u16) -> String {
    format!("gateway:{user}@{host}:{port}")
}

impl App {
    /// Whether the app is working through a gateway rather than calling nodes itself.
    pub fn gateway_mode(&self) -> bool {
        self.config.mode == Mode::Gateway
    }

    /// The settings as they should be written: the direct ones in their place.
    pub fn settings_to_save(&mut self) -> Config {
        let Some(direct) = &self.gateway.direct else { return self.config.clone() };
        for server in &self.config.servers {
            for node in &server.nodes {
                let prefs = NodePrefs { scan: node.scan, muted: node.muted };
                self.config.gateway.nodes.insert(node_key(server, node), prefs);
            }
        }
        if !self.config.servers.is_empty() {
            self.config.gateway.zone = self.config.zone;
            self.config.gateway.transmit = self.config.transmit.clone();
        }
        let mut config = self.config.clone();
        config.servers = direct.servers.clone();
        config.zones = direct.zones.clone();
        config.zone = direct.zone;
        config.transmit = direct.transmit.clone();
        config
    }

    /// Set the direct settings aside and, if signed in before, sign in again.
    pub fn enter_gateway(&mut self, ctx: &egui::Context) {
        self.gateway.direct = Some(Direct {
            servers: std::mem::take(&mut self.config.servers),
            zones: std::mem::take(&mut self.config.zones),
            zone: self.config.zone,
            transmit: self.config.transmit.take(),
        });
        self.clear_nodes();
        let g = &self.config.gateway;
        (self.gateway.address, self.gateway.user) = (g.address.clone(), g.user.clone());
        if !g.signed_in {
            return;
        }
        let Some((host, port)) = parse(&g.address) else { return };
        match keychain(&account(&g.user, &host, port)).and_then(|e| e.get_password()) {
            Ok(password) => {
                self.gateway.password = password;
                self.sign_in(ctx);
            }
            Err(_) => {
                self.config.gateway.signed_in = false;
                self.gateway.status = "Enter your password to sign in again.".into();
            }
        }
    }

    /// Drop the gateway and put the direct settings back.
    fn leave_gateway(&mut self) {
        self.drop_link();
        let _ = self.settings_to_save();
        if let Some(direct) = self.gateway.direct.take() {
            self.clear_nodes();
            (self.config.servers, self.config.zones) = (direct.servers, direct.zones);
            (self.config.zone, self.config.transmit) = (direct.zone, direct.transmit);
        }
        self.gateway = State::default();
    }

    /// Switch between direct and gateway modes. Refused while talking.
    pub fn set_mode(&mut self, ctx: &egui::Context, mode: Mode) {
        if mode == self.config.mode || self.holding.is_some() || self.transmitting.is_some() {
            return;
        }
        self.disconnect_all();
        self.end_engine();
        self.message.clear();
        match mode {
            Mode::Gateway => {
                self.config.mode = mode;
                self.enter_gateway(ctx);
            }
            Mode::Direct => {
                self.leave_gateway();
                self.config.mode = mode;
                self.rebuild();
            }
        }
        self.dirty = true;
    }

    /// Forget every node on screen and its state.
    fn clear_nodes(&mut self) {
        self.ids.clear();
        self.live.clear();
        self.cards.clear();
        (self.selected, self.offer, self.scan_on) = (None, None, None);
    }

    /// Close the link to the gateway, if there is one.
    fn drop_link(&mut self) {
        self.end_engine();
        self.gateway.events = None;
    }

    /// Start a link with what the form holds. The password stays in the form
    /// until the gateway has accepted it.
    pub fn sign_in(&mut self, ctx: &egui::Context) {
        self.gateway.must_change = false;
        let Some((host, port)) = parse(&self.gateway.address) else {
            self.gateway.status = "Enter the gateway's name or address.".into();
            return;
        };
        let user = self.gateway.user.trim().to_string();
        if user.is_empty() || self.gateway.password.is_empty() {
            self.gateway.status = "Enter your user name and password.".into();
            return;
        }
        self.drop_link();
        // A certificate is trusted for the place it was seen at.
        let same = parse(&self.config.gateway.address) == Some((host.clone(), port));
        let pin = self.config.gateway.pin.clone().filter(|_| same);
        self.config.gateway.address = self.gateway.address.trim().to_string();
        self.config.gateway.user = user.clone();
        self.config.gateway.pin = pin.clone();
        self.dirty = true;
        self.gateway.untrusted = None;
        self.gateway.status = "Signing in…".into();
        self.gateway.devices = (self.config.mic.clone(), self.config.speaker.clone());
        let start = Start {
            mic: self.config.mic.clone(),
            speaker: self.config.speaker.clone(),
            tone: false,
            log: None,
            options: self.options(),
            reconnect: true,
        };
        let password = self.gateway.password.clone();
        let new_password = Some(self.gateway.new_password.clone()).filter(|p| !p.is_empty());
        let gateway = Gateway { host, port, user, password, pin, new_password };
        let wake = ctx.clone();
        let (engine, events) = link::start(gateway, start, move || wake.request_repaint());
        self.devices.attach(Some(engine.sender()));
        self.engine = Some(engine);
        self.gateway.events = Some(events);
    }

    /// Forget the password and the gateway's nodes.
    pub fn sign_out(&mut self) {
        if let Some((host, port)) = parse(&self.config.gateway.address) {
            let account = account(&self.config.gateway.user, &host, port);
            let _ = keychain(&account).and_then(|e| e.delete_credential());
        }
        self.disconnect_all();
        self.drop_link();
        let _ = self.settings_to_save();
        self.config.servers.clear();
        self.config.zones.clear();
        self.clear_nodes();
        self.gateway.brand.clear();
        self.config.gateway.signed_in = false;
        self.gateway.password.clear();
        self.gateway.status = "Signed out.".into();
        self.dirty = true;
    }

    /// Act on whatever the gateway link has reported since last frame.
    pub fn drain_link(&mut self, ctx: &egui::Context) {
        while let Some(event) = self.gateway.events.as_ref().and_then(|e| e.try_recv().ok()) {
            match event {
                Event::SignedIn { brand, nodes, zones } => self.listed(ctx, brand, nodes, zones),
                Event::Untrusted { fingerprint, changed } => {
                    self.drop_link();
                    self.gateway.status.clear();
                    self.gateway.untrusted = Some((fingerprint, changed));
                    // Show the question even if nodes are on screen.
                    self.hide_nodes();
                }
                Event::MustChange(why) => {
                    self.drop_link();
                    self.gateway.new_password.clear();
                    self.gateway.again.clear();
                    self.gateway.status = why.unwrap_or_default();
                    self.gateway.must_change = true;
                    self.config.gateway.signed_in = false;
                    self.hide_nodes();
                }
                Event::Refused(why) => {
                    self.drop_link();
                    self.gateway.password.clear();
                    self.gateway.status = why.clone();
                    self.record(format!("Gateway: {why}"));
                    self.config.gateway.signed_in = false;
                    self.hide_nodes();
                }
                Event::Lost(why) => {
                    self.gateway.status = format!("Cannot reach the gateway: {why}. Trying again.");
                    self.message = self.gateway.status.clone();
                    self.record(self.message.clone());
                }
            }
        }
    }

    /// Clear the gateway's nodes so that the sign-in screen shows.
    fn hide_nodes(&mut self) {
        let _ = self.settings_to_save();
        self.config.servers.clear();
        self.config.zones.clear();
        self.clear_nodes();
    }

    /// The gateway's node list replaces whatever was shown.
    fn listed(&mut self, ctx: &egui::Context, brand: String, nodes: Vec<RemoteNode>, zones: Vec<(String, Vec<u32>)>) {
        // Keep what was chosen since the last list.
        let _ = self.settings_to_save();
        self.clear_nodes();
        self.config.servers.clear();
        let mut keys = Vec::new();
        for node in nodes {
            let at = match self.config.servers.iter().position(|s| s.host == node.server) {
                Some(at) => at,
                None => {
                    self.config.servers.push(Server {
                        name: node.server.clone(),
                        // Only tells the servers apart; the gateway places the calls.
                        host: node.server.clone(),
                        port: 0,
                        timeout_s: node.timeout_s,
                        ..Server::default()
                    });
                    self.config.servers.len() - 1
                }
            };
            let server = &mut self.config.servers[at];
            let mut card = Node { number: node.number, name: node.name, scan: node.scan, muted: false };
            let key = node_key(server, &card);
            if let Some(prefs) = self.config.gateway.nodes.get(&key) {
                (card.scan, card.muted) = (prefs.scan, prefs.muted);
            }
            server.nodes.push(card);
            self.ids.insert(key.clone(), node.id);
            keys.push((node.id, key));
        }
        self.config.zones = zones
            .into_iter()
            .map(|(name, members)| {
                let nodes = members.iter().filter_map(|id| keys.iter().find(|k| k.0 == *id).map(|k| k.1.clone()));
                Zone { name, nodes: nodes.collect() }
            })
            .collect();
        self.config.zone = self.config.gateway.zone;
        self.config.transmit = self.config.gateway.transmit.clone();
        self.rebuild();
        self.gateway.brand = brand;
        self.gateway.status.clear();
        self.message.clear();
        if self.cards.is_empty() {
            self.message = "No nodes have been assigned to you yet.".into();
        }

        if !self.config.gateway.signed_in {
            self.record(format!("Signed in to {}", self.config.gateway.address));
        }
        self.config.gateway.signed_in = true;
        // Signed in with the new password, so that is the one to keep.
        if !self.gateway.new_password.is_empty() {
            self.gateway.password = std::mem::take(&mut self.gateway.new_password);
            self.gateway.again.clear();
        }
        if let Some((host, port)) = parse(&self.config.gateway.address) {
            let account = account(&self.config.gateway.user, &host, port);
            if let Err(e) = keychain(&account).and_then(|x| x.set_password(&self.gateway.password)) {
                self.message = format!("Password not saved to the keychain: {e}");
                self.record(self.message.clone());
            }
        }
        if let Some(id) = self.selected {
            self.send(Command::Select(id));
        }
        if !self.cards.is_empty() {
            self.connect_all(ctx);
        }
        self.dirty = true;
    }
}

/// The sign-in screen: gateway, user name and password.
pub fn sign_in_form(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    ui.label(RichText::new("Sign in to a gateway").font(semibold(20.0)).color(p.text));
    ui.add_space(8.0);
    if let Some((fingerprint, changed)) = app.gateway.untrusted.clone() {
        let warning = if changed {
            "This gateway's certificate has CHANGED. Do not continue unless you know why."
        } else {
            "This gateway uses its own certificate. Check that this fingerprint matches the one the gateway \
             printed when it started."
        };
        ui.label(RichText::new(warning).color(p.tint(Condition::Waiting).text));
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(&fingerprint).monospace().size(12.0)).wrap().selectable(true));
        ui.add_space(8.0);
        if ui.button("Trust this certificate and sign in").clicked() {
            app.config.gateway.pin = Some(fingerprint);
            let ctx = ui.ctx().clone();
            app.sign_in(&ctx);
        }
        if ui.button("Cancel").clicked() {
            app.gateway.untrusted = None;
            app.gateway.password.clear();
        }
        return;
    }
    if app.gateway.must_change {
        new_password_form(app, ui);
        return;
    }
    let width = ui.available_width().min(300.0);
    let mut enter = false;
    let mut field = |ui: &mut egui::Ui, label: &str, text: &mut String, hint: &str, secret: bool| {
        ui.label(RichText::new(label).size(12.0).color(p.muted));
        let edit = egui::TextEdit::singleline(text).hint_text(hint).password(secret).desired_width(width);
        let response = ui.add(edit);
        configure::paste_menu(&response);
        enter |= response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    };
    field(ui, "Gateway", &mut app.gateway.address, "such as dispatch.example.org", false);
    field(ui, "User name", &mut app.gateway.user, "", false);
    field(ui, "Password", &mut app.gateway.password, "", true);
    ui.add_space(8.0);
    let button = egui::Button::new(RichText::new("Sign in").font(semibold(14.0))).min_size(egui::vec2(width, 34.0));
    if ui.add(button).clicked() || enter {
        let ctx = ui.ctx().clone();
        app.sign_in(&ctx);
    }
    if !app.gateway.status.is_empty() {
        ui.add_space(8.0);
        ui.label(RichText::new(&app.gateway.status).color(p.tint(Condition::Waiting).text));
    }
    ui.add_space(16.0);
    if ui.link("Connect directly to the repeater servers instead").clicked() {
        let ctx = ui.ctx().clone();
        app.set_mode(&ctx, Mode::Direct);
    }
}

/// A temporary password has to be replaced before the gateway lets anyone in.
fn new_password_form(app: &mut App, ui: &mut egui::Ui) {
    let p = app.palette();
    ui.label(RichText::new("Choose a new password, of 8 characters or more.").color(p.text));
    ui.add_space(6.0);
    let width = ui.available_width().min(300.0);
    let mut enter = false;
    for (label, text) in
        [("New password", &mut app.gateway.new_password), ("New password again", &mut app.gateway.again)]
    {
        ui.label(RichText::new(label).size(12.0).color(p.muted));
        let response = ui.add(egui::TextEdit::singleline(text).password(true).desired_width(width));
        configure::paste_menu(&response);
        enter |= response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    }
    ui.add_space(8.0);
    let button =
        egui::Button::new(RichText::new("Save and sign in").font(semibold(14.0))).min_size(egui::vec2(width, 34.0));
    if ui.add(button).clicked() || enter {
        if app.gateway.new_password.chars().count() < 8 {
            app.gateway.status = "Use at least 8 characters.".into();
        } else if app.gateway.new_password != app.gateway.again {
            app.gateway.status = "The two do not match.".into();
        } else {
            let ctx = ui.ctx().clone();
            app.sign_in(&ctx);
        }
    }
    if ui.button("Cancel").clicked() {
        app.gateway.must_change = false;
        app.gateway.password.clear();
        app.gateway.new_password.clear();
        app.gateway.status.clear();
    }
    if !app.gateway.status.is_empty() {
        ui.add_space(8.0);
        ui.label(RichText::new(&app.gateway.status).color(p.tint(Condition::Waiting).text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let at = |a| parse(a);
        assert_eq!(at("shack.local"), Some(("shack.local".into(), 8073)));
        assert_eq!(at("radiopc"), Some(("radiopc".into(), 8073)));
        assert_eq!(at("dispatch.example.org"), Some(("dispatch.example.org".into(), 443)));
        assert_eq!(at("dispatch.example.org:8073"), Some(("dispatch.example.org".into(), 8073)));
        assert_eq!(at("https://radiopc"), Some(("radiopc".into(), 443)));
        assert_eq!(at(" https://192.168.1.5:9000/ "), Some(("192.168.1.5".into(), 9000)));
        assert_eq!(at("[fe80::1]:8000"), Some(("fe80::1".into(), 8000)));
        assert_eq!(at("fe80::1"), Some(("fe80::1".into(), 8073)));
        assert_eq!(at(""), None);
        assert_eq!(at("host:abc"), None);
    }
}
