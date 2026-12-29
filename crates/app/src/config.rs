// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Saved settings: servers, the nodes on each, and app-wide choices. Passwords
//! are never written here; they go to the system keychain.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use asld_client::{Follow, Mdc};
use serde::{Deserialize, Serialize};

/// Everything the app remembers between runs, saved as JSON. No passwords.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub servers: Vec<Server>,
    /// Groups of nodes, like a radio's zones. With none, every node is shown.
    pub zones: Vec<Zone>,
    /// The active zone.
    pub zone: usize,
    pub mic: Option<String>,
    pub speaker: Option<String>,
    pub volume: f32,
    pub high_contrast: bool,
    pub always_on_top: bool,
    pub diagnostic_log: bool,
    pub only_active: bool,
    /// Connect the last zone used as the app opens.
    pub connect_on_start: bool,
    pub keep_keypad_open: bool,
    pub talk_permit: bool,
    pub talk_deny: bool,
    pub courtesy_tone: bool,
    pub courtesy_active_only: bool,
    pub follow: FollowMode,
    pub scanning: bool,
    /// Stay on the node the scan lands on, instead of moving on.
    pub scan_stop: bool,
    /// Time operated: move on after `scan_time_s`, busy or not.
    pub scan_timed: bool,
    pub scan_time_s: u64,
    /// Seconds of quiet before the scan moves on.
    pub scan_dwell_s: u64,
    /// How far nodes other than the transmit node are turned down, in dB.
    pub duck_db: f32,
    /// Simplex: silence every node while transmitting, not only the keyed one.
    pub mute_all_on_transmit: bool,
    /// Hear everything while talking. Overrides the above.
    pub full_duplex: bool,
    pub hardware: Hardware,
    /// The transmit node, as [`node_key`].
    pub transmit: Option<String>,
    pub mode: Mode,
    pub gateway: GatewaySettings,
}

/// How the app reaches the repeaters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Calls of our own to the repeater servers.
    #[default]
    Direct,
    /// Everything comes through a gateway, after signing in.
    Gateway,
}

/// What is remembered about gateway mode. The password is in the keychain.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewaySettings {
    pub address: String,
    pub user: String,
    /// The fingerprint of the gateway's own certificate, once trusted.
    pub pin: Option<String>,
    pub signed_in: bool,
    pub zone: usize,
    pub transmit: Option<String>,
    /// Scan and mute choices, by [`node_key`].
    pub nodes: BTreeMap<String, NodePrefs>,
}

/// What the user chose for one of a gateway's nodes.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct NodePrefs {
    pub scan: bool,
    pub muted: bool,
}

/// What scanning does with the transmit node when another one has traffic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FollowMode {
    #[default]
    Manual,
    Ask,
    Last,
}

impl From<FollowMode> for Follow {
    fn from(mode: FollowMode) -> Follow {
        match mode {
            FollowMode::Manual => Follow::Manual,
            FollowMode::Ask => Follow::Ask,
            FollowMode::Last => Follow::Last,
        }
    }
}

/// A named set of nodes, like one position of a radio's zone knob.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Zone {
    pub name: String,
    /// Members, as [`node_key`].
    pub nodes: Vec<String>,
}

/// Which hardware drives the app. One at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Input {
    Off,
    Rc28,
    Controller,
    Keyboard,
}

impl Input {
    pub const ALL: [Input; 4] = [Input::Off, Input::Rc28, Input::Controller, Input::Keyboard];

    /// The name shown in the input picker.
    pub fn name(self) -> &'static str {
        match self {
            Input::Off => "None",
            Input::Rc28 => "Icom RC-28",
            Input::Controller => "Game controller",
            Input::Keyboard => "Keyboard shortcut",
        }
    }
}

/// A controller button and what it does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub device: String,
    pub button: u32,
    pub action: Action,
}

/// What an F button or controller button does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    #[default]
    None,
    ChannelUp,
    ChannelDown,
    ZoneUp,
    ZoneDown,
    Mute,
    /// Move transmit to the node being received, or last heard.
    SetTransmit,
    /// The Multi / Single switch.
    ToggleView,
    /// Push to talk while held. Controller buttons only.
    Talk,
}

impl Action {
    pub const CONTROLLER: [Action; 9] = [
        Action::Talk,
        Action::ChannelUp,
        Action::ChannelDown,
        Action::ZoneUp,
        Action::ZoneDown,
        Action::Mute,
        Action::SetTransmit,
        Action::ToggleView,
        Action::None,
    ];

    pub const ALL: [Action; 8] = [
        Action::None,
        Action::ChannelUp,
        Action::ChannelDown,
        Action::ZoneUp,
        Action::ZoneDown,
        Action::Mute,
        Action::SetTransmit,
        Action::ToggleView,
    ];

    /// The name shown where a button's function is chosen.
    pub fn name(self) -> &'static str {
        match self {
            Action::None => "Nothing",
            Action::ChannelUp => "Channel up",
            Action::ChannelDown => "Channel down",
            Action::ZoneUp => "Zone up",
            Action::ZoneDown => "Zone down",
            Action::Mute => "Mute transmit node",
            Action::SetTransmit => "Set TX to received",
            Action::ToggleView => "Multi / Single view",
            Action::Talk => "Transmit (hold)",
        }
    }
}

/// What turning the RC-28 dial does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dial {
    #[default]
    Channel,
    Volume,
    Off,
}

/// The RC-28 and the keyboard. Local to this computer: not in node files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Hardware {
    /// `None` in settings from before the choice; see [`Hardware::input`].
    pub input: Option<Input>,
    /// Only read for those earlier settings.
    pub rc28: bool,
    /// Keep other programs off the RC-28 where the system allows it.
    pub sole_use: bool,
    pub dial: Dial,
    /// Dial movement needed for each channel step.
    pub dial_travel: u32,
    pub f1_press: Action,
    pub f1_hold: Action,
    pub f2_press: Action,
    pub f2_hold: Action,
    /// PTT key combination, such as "control+alt+F12".
    pub hotkey: Option<String>,
    pub controller: Vec<Binding>,
}

impl Hardware {
    /// The chosen input, or for settings saved before there was a choice, a guess at it.
    pub fn input(&self) -> Input {
        self.input.unwrap_or(match (self.rc28, &self.hotkey) {
            (true, _) => Input::Rc28,
            (false, Some(_)) => Input::Keyboard,
            (false, None) => Input::Off,
        })
    }
}

impl Default for Hardware {
    fn default() -> Self {
        Hardware {
            input: None,
            rc28: true,
            sole_use: true,
            dial: Dial::Off,
            dial_travel: 25,
            f1_press: Action::ChannelDown,
            f1_hold: Action::ZoneUp,
            f2_press: Action::ChannelUp,
            f2_hold: Action::ZoneDown,
            hotkey: None,
            controller: Vec::new(),
        }
    }
}

/// One repeater system. Everything here applies to all of its nodes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub remember_password: bool,
    pub timeout_s: u64,
    /// The repeater has `guilinkdefault = 0`, so busy follows real traffic and
    /// the app plays the courtesy tone.
    pub accurate_busy: bool,
    /// Extra wait before the courtesy tone, to match the repeater's own.
    pub courtesy_delay_ms: u64,
    pub busy_lockout: bool,
    pub mdc: MdcSettings,
    pub nodes: Vec<Node>,
}

/// When an MDC1200 unit ID is sent: never, at start, at end, or both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MdcMode {
    #[default]
    Off,
    Bot,
    Eot,
    Both,
}

/// One server's MDC1200 settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MdcSettings {
    pub mode: MdcMode,
    /// Four hex digits.
    pub unit: String,
    pub pre_delay_ms: u32,
}

/// One node on a server, and its scan and mute choices.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    pub number: String,
    pub name: String,
    pub scan: bool,
    pub muted: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            servers: Vec::new(),
            zones: Vec::new(),
            zone: 0,
            mode: Mode::Direct,
            gateway: GatewaySettings::default(),
            mic: None,
            speaker: None,
            volume: 1.0,
            high_contrast: false,
            always_on_top: false,
            diagnostic_log: false,
            only_active: false,
            connect_on_start: true,
            keep_keypad_open: false,
            talk_permit: true,
            talk_deny: true,
            courtesy_tone: true,
            courtesy_active_only: true,
            follow: FollowMode::Manual,
            scanning: false,
            scan_stop: false,
            scan_timed: false,
            scan_time_s: 5,
            scan_dwell_s: 3,
            duck_db: -6.0,
            mute_all_on_transmit: true,
            full_duplex: false,
            hardware: Hardware::default(),
            transmit: None,
        }
    }
}

impl Default for Server {
    fn default() -> Self {
        Server {
            name: String::new(),
            host: String::new(),
            port: 4569,
            user: String::new(),
            remember_password: true,
            timeout_s: 180,
            accurate_busy: false,
            courtesy_delay_ms: 0,
            busy_lockout: true,
            mdc: MdcSettings::default(),
            nodes: Vec::new(),
        }
    }
}

impl Default for MdcSettings {
    fn default() -> Self {
        MdcSettings { mode: MdcMode::Off, unit: String::new(), pre_delay_ms: 300 }
    }
}

impl Default for Node {
    fn default() -> Self {
        Node { number: String::new(), name: String::new(), scan: true, muted: false }
    }
}

impl MdcSettings {
    /// The unit ID as a number, if four hex digits have been entered.
    pub fn unit_id(&self) -> Option<u16> {
        let text = self.unit.trim();
        (text.len() == 4 && text.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| u16::from_str_radix(text, 16).ok())
            .flatten()
    }

    /// Nothing is sent without a valid unit ID.
    pub fn for_engine(&self) -> Mdc {
        let Some(unit) = self.unit_id() else { return Mdc::default() };
        Mdc {
            begin: matches!(self.mode, MdcMode::Bot | MdcMode::Both),
            end: matches!(self.mode, MdcMode::Eot | MdcMode::Both),
            unit,
            pre_delay_ms: self.pre_delay_ms,
        }
    }
}

impl Server {
    /// The transmit time limit, held to a sensible range.
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_s.clamp(10, 600))
    }

    /// The keychain account: one password per user per server.
    pub fn account(&self) -> String {
        format!("{}@{}:{}", self.user.trim(), self.host.trim(), self.port)
    }

    /// Whether there is enough to try signing in.
    pub fn has_login(&self) -> bool {
        !self.host.trim().is_empty() && !self.user.trim().is_empty()
    }

    /// What to call the server on screen.
    pub fn title(&self) -> &str {
        match self.name.trim() {
            "" if self.host.is_empty() => "New server",
            "" => &self.host,
            name => name,
        }
    }

    /// Whether two entries are the same server, so an import updates rather than adds.
    fn same_place(&self, other: &Server) -> bool {
        self.host.trim().eq_ignore_ascii_case(other.host.trim()) && self.port == other.port
    }
}

impl Node {
    /// What to call the node on screen.
    pub fn title(&self) -> String {
        match self.name.trim() {
            "" => format!("Node {}", self.number),
            name => name.to_string(),
        }
    }
}

/// Identifies a node across edits and restarts.
pub fn node_key(server: &Server, node: &Node) -> String {
    format!("{}:{}/{}", server.host.trim().to_ascii_lowercase(), server.port, node.number.trim())
}

/// A file of servers and nodes to load, such as one a club hands out. It holds
/// no usernames or passwords.
#[derive(Deserialize)]
struct Shared {
    version: u32,
    servers: Vec<Server>,
    /// Members are node numbers, or "host:port/number" where a number is on
    /// more than one server.
    #[serde(default)]
    zones: Vec<Zone>,
}

impl Config {
    /// The servers and nodes as a file to hand out: no usernames, passwords,
    /// unit IDs or personal mute choices.
    pub fn export(&self) -> String {
        let servers: Vec<_> = self
            .servers
            .iter()
            .filter(|s| !s.host.trim().is_empty() && !s.nodes.is_empty())
            .map(|s| {
                let nodes: Vec<_> = s
                    .nodes
                    .iter()
                    .map(|n| serde_json::json!({ "number": n.number, "name": n.name, "scan": n.scan }))
                    .collect();
                serde_json::json!({
                    "name": s.name,
                    "host": s.host.trim(),
                    "port": s.port,
                    "timeout_s": s.timeout_s,
                    "accurate_busy": s.accurate_busy,
                    "courtesy_delay_ms": s.courtesy_delay_ms,
                    "busy_lockout": s.busy_lockout,
                    "mdc": { "mode": s.mdc.mode, "pre_delay_ms": s.mdc.pre_delay_ms },
                    "nodes": nodes,
                })
            })
            .collect();
        let numbers: Vec<(String, String)> = self
            .servers
            .iter()
            .flat_map(|s| s.nodes.iter().map(move |n| (node_key(s, n), n.number.trim().to_string())))
            .collect();
        let zones: Vec<_> = self
            .zones
            .iter()
            .map(|z| {
                let members: Vec<&String> = z
                    .nodes
                    .iter()
                    .filter_map(|key| {
                        let (_, number) = numbers.iter().find(|(k, _)| k == key)?;
                        let unique = numbers.iter().filter(|(_, n)| n == number).count() == 1;
                        Some(if unique { number } else { key })
                    })
                    .collect();
                serde_json::json!({ "name": z.name, "nodes": members })
            })
            .collect();
        format!("{:#}\n", serde_json::json!({ "version": 1, "servers": servers, "zones": zones }))
    }

    /// Add or update servers from a shared file. Returns what was loaded.
    pub fn import(&mut self, text: &str) -> Result<String, String> {
        let text = text.trim_start_matches('\u{feff}');
        let shared: Shared = serde_json::from_str(text).map_err(|e| format!("not a node file ({e})"))?;
        if shared.version != 1 {
            return Err(format!("file version {} is not supported", shared.version));
        }
        if shared.servers.is_empty() {
            return Err("the file lists no servers".into());
        }
        if shared.servers.iter().any(|s| s.host.trim().is_empty() || s.nodes.is_empty()) {
            return Err("every server needs a host and at least one node".into());
        }
        let mut zones = shared.zones;
        for member in zones.iter_mut().flat_map(|z| &mut z.nodes) {
            let number = member.trim();
            *member = match number.split_once('/') {
                Some((place, n)) => format!("{}/{}", place.to_ascii_lowercase(), n.trim()),
                // A bare number means the first server in the file that has it.
                None => shared
                    .servers
                    .iter()
                    .flat_map(|s| s.nodes.iter().map(move |n| (s, n)))
                    .find(|(_, n)| n.number.trim() == number)
                    .map_or_else(|| number.to_string(), |(s, n)| node_key(s, n)),
            };
        }
        let mut loaded = Vec::new();
        for mut new in shared.servers {
            new.host = new.host.trim().to_string();
            new.nodes.retain(|n| !n.number.trim().is_empty());
            let mut seen = BTreeMap::new();
            new.nodes.retain(|n| seen.insert(n.number.trim().to_string(), ()).is_none());
            new.timeout_s = new.timeout_s.clamp(10, 600);
            // A shared file never says who you are.
            new.user.clear();
            loaded.push(format!("{} ({} nodes)", new.title(), new.nodes.len()));

            let found = self
                .servers
                .iter()
                .position(|s| s.same_place(&new))
                .or_else(|| self.servers.iter().position(|s| !new.name.is_empty() && s.name == new.name));
            match found {
                Some(i) => {
                    // Keep what is personal: login, unit ID and scan choices.
                    let old = &self.servers[i];
                    new.user = old.user.clone();
                    new.remember_password = old.remember_password;
                    if new.mdc.unit.is_empty() {
                        new.mdc.unit = old.mdc.unit.clone();
                    }
                    for node in &mut new.nodes {
                        if let Some(before) = old.nodes.iter().find(|n| n.number == node.number) {
                            node.scan = before.scan;
                            node.muted = before.muted;
                        }
                    }
                    self.servers[i] = new;
                }
                None => self.servers.push(new),
            }
        }
        for zone in zones.into_iter().filter(|z| !z.name.trim().is_empty()) {
            match self.zones.iter_mut().find(|z| z.name == zone.name) {
                Some(existing) => *existing = zone,
                None => self.zones.push(zone),
            }
        }
        Ok(format!("Loaded {}", loaded.join(", ")))
    }

    /// The nodes of the active zone, as (server, node) positions.
    pub fn visible(&self) -> Vec<(usize, usize)> {
        let zone = self.zones.get(self.zone.min(self.zones.len().saturating_sub(1)));
        self.servers
            .iter()
            .enumerate()
            .flat_map(|(s, server)| server.nodes.iter().enumerate().map(move |(n, node)| (s, n, server, node)))
            .filter(|(.., server, node)| zone.is_none_or(|z| z.nodes.contains(&node_key(server, node))))
            .map(|(s, n, ..)| (s, n))
            .collect()
    }

    /// A node's address or number was edited: keep it in its zones.
    pub fn renamed(&mut self, from: &str, to: &str) {
        for member in self.zones.iter_mut().flat_map(|z| &mut z.nodes) {
            if member == from {
                *member = to.to_string();
            }
        }
    }

    /// Read saved settings, including those of the single-node version.
    fn parse(text: &str) -> Result<Config, serde_json::Error> {
        let value: serde_json::Value = serde_json::from_str(text)?;
        let single = value.get("servers").is_none() && value.get("host").is_some();
        let mut config: Config = serde_json::from_value(value.clone())?;
        if single {
            let old: Single = serde_json::from_value(value)?;
            config.servers.extend(old.server());
        }
        Ok(config)
    }

    /// The settings, and a warning if a file exists but cannot be used.
    pub fn load() -> (Config, Option<String>) {
        let Some(path) = folder().map(|f| f.join("settings.json")) else {
            return (Config::default(), None);
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => match Self::parse(&text) {
                Ok(config) => (config, None),
                Err(e) => {
                    // Keep the unreadable file rather than saving over it.
                    let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                    (Config::default(), Some(format!("Settings were unreadable and set aside: {e}")))
                }
            },
            Err(_) => (Config::default(), None),
        }
    }

    /// Write the settings file, creating its folder if need be.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(folder) = folder() else { return Ok(()) };
        std::fs::create_dir_all(&folder)?;
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(folder.join("settings.json"), text)
    }
}

/// Settings as the single-node version saved them.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Single {
    host: String,
    port: u16,
    user: String,
    node: String,
    remember_password: bool,
    nodes: BTreeMap<String, SingleNode>,
}

/// The settings of the first versions, which held a single node.
#[derive(Deserialize, Default)]
#[serde(default)]
struct SingleNode {
    name: String,
    timeout_s: u64,
    accurate_busy: bool,
}

impl Single {
    /// Turn old single-node settings into today's server and node list.
    fn server(mut self) -> Option<Server> {
        if self.host.trim().is_empty() {
            return None;
        }
        if !self.node.trim().is_empty() {
            self.nodes.entry(self.node.trim().to_string()).or_default();
        }
        // The node in use speaks for the server.
        let current = self.nodes.get(self.node.trim());
        Some(Server {
            host: self.host.trim().to_string(),
            port: if self.port == 0 { 4569 } else { self.port },
            user: self.user,
            remember_password: self.remember_password,
            timeout_s: current.map_or(180, |n| if n.timeout_s == 0 { 180 } else { n.timeout_s }),
            accurate_busy: self.nodes.values().any(|n| n.accurate_busy),
            nodes: self.nodes.into_iter().map(|(number, n)| Node { number, name: n.name, ..Node::default() }).collect(),
            ..Server::default()
        })
    }
}

/// The folder for settings and logs.
pub fn folder() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "ASL Dispatch").map(|d| d.config_dir().to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{"version":1,"servers":[{"name":"Club","host":"pbx.example.org","port":4569,
        "timeout_s":90,"accurate_busy":true,"courtesy_delay_ms":250,"busy_lockout":true,
        "mdc":{"mode":"off","pre_delay_ms":300},
        "nodes":[{"number":"401","name":"Pinal","scan":true},{"number":"408","name":"Tucson"}]}]}"#;

    #[test]
    fn single_node_settings_carry_over() {
        let old = r#"{"host":"pbx.example.org","port":4569,"user":"kx","node":"408","volume":1.5,
            "remember_password":true,"nodes":{"408":{"name":"Tucson 600","timeout_s":90,"accurate_busy":true}}}"#;
        let c = Config::parse(old).unwrap();
        assert_eq!(c.volume, 1.5);
        let s = &c.servers[0];
        assert_eq!((s.user.as_str(), s.timeout_s, s.accurate_busy), ("kx", 90, true));
        assert_eq!(s.account(), "kx@pbx.example.org:4569");
        assert_eq!(s.nodes[0].name, "Tucson 600");
    }

    #[test]
    fn import_updates_a_server_and_keeps_the_login() {
        let mut c = Config::default();
        c.import(FILE).unwrap();
        c.servers[0].user = "kx".into();
        c.servers[0].mdc.unit = "1A2B".into();
        c.servers[0].nodes[0].scan = false;
        c.import(FILE).unwrap();
        assert_eq!(c.servers.len(), 1);
        let s = &c.servers[0];
        assert_eq!((s.user.as_str(), s.mdc.unit.as_str(), s.nodes[0].scan), ("kx", "1A2B", false));
        assert_eq!((s.timeout_s, s.courtesy_delay_ms, s.nodes.len()), (90, 250, 2));
    }

    #[test]
    fn import_rejects_what_it_cannot_use() {
        let mut c = Config::default();
        assert!(c.import("{}").is_err());
        assert!(c.import(r#"{"version":2,"servers":[]}"#).is_err());
        assert!(c.import(r#"{"version":1,"servers":[{"host":""}]}"#).is_err());
        assert!(c.servers.is_empty());
    }

    #[test]
    fn export_leaves_out_personal_values_and_reads_back() {
        let mut c = Config::default();
        c.import(FILE).unwrap();
        c.servers[0].user = "kx9abc".into();
        c.servers[0].mdc.unit = "1A2B".into();
        let text = c.export();
        for private in ["kx9abc", "1A2B", "user", "unit", "remember", "muted", "password"] {
            assert!(!text.contains(private), "{private}");
        }
        let mut other = Config::default();
        other.import(&text).unwrap();
        assert_eq!(other.servers[0].nodes.len(), 2);
        assert_eq!(other.servers[0].courtesy_delay_ms, 250);
    }

    #[test]
    fn zones_choose_the_nodes_and_survive_export() {
        let mut c = Config::default();
        c.import(FILE).unwrap();
        assert_eq!(c.visible().len(), 2);
        let with_zones = FILE.replacen(
            r#""version":1,"#,
            r#""version":1,"zones":[{"name":"Main","nodes":["401"]},{"name":"South","nodes":["408"]}],"#,
            1,
        );
        c.import(&with_zones).unwrap();
        assert_eq!(c.visible(), [(0, 0)]);
        c.zone = 1;
        assert_eq!(c.visible(), [(0, 1)]);
        c.renamed("pbx.example.org:4569/408", "pbx.example.org:4569/409");
        c.servers[0].nodes[1].number = "409".into();
        assert_eq!(c.visible(), [(0, 1)]);
        let mut other = Config::default();
        other.import(&c.export()).unwrap();
        assert_eq!(other.zones[1].nodes, ["pbx.example.org:4569/409"]);
    }

    #[test]
    fn mdc_needs_four_hex_digits() {
        let mut m = MdcSettings { mode: MdcMode::Both, unit: "12".into(), pre_delay_ms: 0 };
        assert_eq!(m.for_engine(), Mdc::default());
        m.unit = "bEEF".into();
        assert!(m.for_engine().begin && m.for_engine().unit == 0xBEEF);
    }
}
