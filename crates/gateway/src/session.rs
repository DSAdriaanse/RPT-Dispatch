// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! One signed-in page: an engine of its own, with the browser as its
//! microphone, speaker and controls.
//!
//! Binary messages are 8 kHz mu-law audio; text messages are JSON.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use asld_client::{
    Command, Engine, Follow, Link, Mdc, Meters, NodeSpec, Options, Resume, Start, TrunkSpec, Update, PTT_LOST,
};
use asld_core::ulaw;
use axum::extract::ws::{Message, WebSocket};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::store::{node_key, Access, Data, User};
use crate::web::{trunk_spec, App};

/// Messages from a page.
#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Request {
    Connect {
        id: u32,
    },
    Disconnect {
        id: u32,
    },
    Select {
        id: u32,
    },
    /// Repeated while held; the gateway unkeys if it stops.
    Ptt {
        down: bool,
    },
    Dtmf {
        digits: String,
    },
    /// Take the gateway's own call to these nodes down or bring it back.
    /// Administrators only.
    Link {
        ids: Vec<u32>,
        on: bool,
    },
    Set {
        id: u32,
        scan: bool,
        muted: bool,
    },
    Options(Settings),
    /// How a stretch of received sound played on the page, for the log.
    Heard {
        seconds: f32,
        wait: u32,
        dry: u32,
        buffer: u32,
        rate: u32,
        mic: bool,
    },
}

/// A page's listening and transmitting choices.
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    scan: bool,
    solo: bool,
    /// "carrier", "time" or "seek".
    scan_mode: String,
    dwell: u64,
    stay: u64,
    full_duplex: bool,
    mute_all: bool,
    follow: String,
    /// Sent by the desktop app; a web page leaves them at their defaults.
    talk_permit: Option<bool>,
    talk_deny: Option<bool>,
    courtesy: Option<bool>,
    courtesy_active_only: Option<bool>,
    duck_db: Option<f32>,
}

impl Settings {
    /// Those choices in the engine's terms.
    fn options(&self) -> Options {
        let usual = Options::default();
        Options {
            talk_permit: self.talk_permit.unwrap_or(usual.talk_permit),
            talk_deny: self.talk_deny.unwrap_or(usual.talk_deny),
            courtesy: self.courtesy.unwrap_or(usual.courtesy),
            courtesy_active_only: self.courtesy_active_only.unwrap_or(usual.courtesy_active_only),
            duck_db: self.duck_db.map_or(usual.duck_db, |d| d.clamp(-30.0, 0.0)),
            scan: self.scan,
            solo: self.solo,
            scan_resume: match self.scan_mode.as_str() {
                "seek" => Resume::Never,
                "time" => Resume::Timed(Duration::from_secs(self.stay.clamp(1, 300))),
                _ => Resume::After(Duration::from_secs(self.dwell.clamp(1, 60))),
            },
            full_duplex: self.full_duplex,
            mute_all: self.mute_all,
            follow: match self.follow.as_str() {
                "ask" => Follow::Ask,
                "last" => Follow::Last,
                _ => Follow::Manual,
            },
            ..Options::default()
        }
    }
}

/// The nodes this user may see, with how to reach each.
struct View {
    specs: BTreeMap<u32, NodeSpec>,
    keys: BTreeMap<u32, String>,
    hello: Value,
}

/// The nodes and zones one user is allowed, numbered for the page.
fn view(data: &Data, user: &User) -> View {
    let mut specs = BTreeMap::new();
    let mut nodes = Vec::new();
    let mut keys = BTreeMap::new();
    let mut zones: Vec<(String, Vec<u32>)> = data.zones.iter().map(|z| (z.name.clone(), Vec::new())).collect();
    for server in &data.servers {
        for node in &server.nodes {
            let Some(access) = user.access_to(&node_key(server, node)) else { continue };
            let id = specs.len() as u32 + 1;
            let label = if node.name.trim().is_empty() { node.number.clone() } else { node.name.clone() };
            let spec = NodeSpec {
                id,
                label: label.clone(),
                host: server.host.clone(),
                port: server.port,
                config: trunk_spec(server, node).config,
                timeout: Duration::from_secs(server.timeout_s),
                accurate_busy: server.accurate_busy,
                courtesy_delay: Duration::from_millis(server.courtesy_delay_ms),
                busy_lockout: server.busy_lockout,
                listen_only: access == Access::Listen,
                dtmf: user.dtmf && access == Access::Talk,
                mdc: Mdc::default(),
                scan: node.scan,
                muted: false,
                meters: Arc::new(Meters::default()),
            };
            nodes.push(json!({
                "id": id, "number": node.number, "name": label, "server": server.name,
                "talk": access == Access::Talk, "dtmf": spec.dtmf, "timeout": server.timeout_s, "scan": node.scan,
            }));
            for (zone, members) in data.zones.iter().zip(&mut zones) {
                if Data::in_zone(zone, server, node) {
                    members.1.push(id);
                }
            }
            specs.insert(id, spec);
            keys.insert(id, node_key(server, node));
        }
    }
    let zones: Vec<Value> = zones
        .into_iter()
        .filter(|(_, members)| !members.is_empty())
        .map(|(name, members)| json!({ "name": name, "nodes": members }))
        .collect();
    let hello = json!({ "t": "hello", "nodes": nodes, "zones": zones, "name": user.name });
    View { specs, keys, hello }
}

/// A call's state as sent to the page.
fn link(link: &Link) -> Value {
    match link {
        Link::Connecting => json!({ "state": "connecting" }),
        Link::Connected => json!({ "state": "connected" }),
        Link::Reconnecting(after) => json!({ "state": "reconnecting", "after": after }),
        Link::Ended(why) => json!({ "state": "ended", "why": why }),
    }
}

/// An engine update as sent to the page.
fn message(update: &Update) -> Value {
    match update {
        Update::Node(id, state) => json!({ "t": "link", "id": id, "link": link(state) }),
        Update::Busy(id, on) => json!({ "t": "busy", "id": id, "on": on }),
        Update::Scanning(id) => json!({ "t": "scanning", "id": id }),
        Update::Selected(id) => json!({ "t": "selected", "id": id }),
        Update::Offer(id) => json!({ "t": "offer", "id": id }),
        Update::Transmit(id) => json!({ "t": "tx", "id": id }),
        Update::TimedOut => json!({ "t": "timeout" }),
        Update::Denied(why) => json!({ "t": "denied", "why": why }),
        Update::Notice(text) => json!({ "t": "notice", "text": text }),
        Update::Text(..) | Update::Dtmf(..) => Value::Null,
    }
}

/// Send one message; false if the page has gone.
async fn send(socket: &mut WebSocket, value: &Value) -> bool {
    socket.send(Message::Text(value.to_string().into())).await.is_ok()
}

/// Which of the page's nodes an administrator has disconnected.
fn off(data: &Data, keys: &BTreeMap<u32, String>) -> Vec<u32> {
    let down: Vec<String> =
        data.servers.iter().flat_map(|s| s.nodes.iter().filter(|n| n.off).map(move |n| node_key(s, n))).collect();
    keys.iter().filter(|(_, key)| down.contains(key)).map(|(&id, _)| id).collect()
}

/// Counts a user's open pages for as long as it lives.
struct Online(Arc<App>, String);

impl Online {
    /// Count a user's console as open until this is dropped.
    fn new(app: Arc<App>, name: String) -> Online {
        *app.live.lock().unwrap().entry(name.clone()).or_default() += 1;
        Online(app, name)
    }
}

impl Drop for Online {
    fn drop(&mut self) {
        if let Some(n) = self.0.live.lock().unwrap().get_mut(&self.1) {
            *n -= 1;
        }
    }
}

/// Serve one open console until it closes or the settings change.
pub async fn run(app: Arc<App>, user: User, mut socket: WebSocket) {
    let _online = Online::new(app.clone(), user.name.clone());
    let revision = app.revision.load(Ordering::SeqCst);
    let View { mut specs, keys, hello } = app.store.read(|d| view(d, &user));
    if !send(&mut socket, &hello).await {
        return;
    }
    let start =
        Start { mic: None, speaker: None, tone: false, log: None, options: Options::default(), reconnect: true };
    let (engine, audio) = Engine::start_remote(start, app.trunks.clone(), user.name.clone());
    let mut ticker = tokio::time::interval(Duration::from_millis(20));
    let mut ticks = 0u32;
    let mut quiet = true;
    // What was last sent to this page to play, and how long it has been quiet.
    let (mut heard, mut quiet_for) = (Vec::new(), 0u32);
    let (mut selected, mut sending) = (None, None);
    let mut since = Instant::now();
    let mut held = None;
    // What the browser's microphone delivered for the transmission in hand.
    let (mut down, mut mic, mut arrived, mut longest_wait) = (false, Vec::new(), None::<Instant>, Duration::ZERO);
    app.store.log(&user.name, "opened the console");
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                ticks += 1;
                // Rights can be taken away while a page is open.
                if ticks.is_multiple_of(50) {
                    let now = app.current(&user.name, &user.hash);
                    let same = now.is_some_and(|u| {
                        u.admin == user.admin && u.dtmf == user.dtmf && u.access == user.access
                    });
                    if !same || app.revision.load(Ordering::SeqCst) != revision {
                        send(&mut socket, &json!({ "t": "reload" })).await;
                        break;
                    }
                }
                let mut gone = false;
                if ticks.is_multiple_of(10) {
                    let now = app.store.read(|d| off(d, &keys));
                    if held.as_ref() != Some(&now) {
                        gone |= !send(&mut socket, &json!({ "t": "off", "ids": now })).await;
                        held = Some(now);
                    }
                }
                while let Ok(update) = engine.updates.try_recv() {
                    match &update {
                        Update::Selected(id) => selected = Some(*id),
                        // Worth a line: it says whose network is stalling.
                        Update::Notice(text) if text == PTT_LOST => app.store.log(&user.name, text),
                        Update::Transmit(id) => {
                            let node = id.or(sending).and_then(|id| specs.get(&id));
                            if let Some(node) = node {
                                let what = match id {
                                    Some(_) => {
                                        audio.take_dry();
                                        since = Instant::now();
                                        "transmit start".to_string()
                                    }
                                    None => {
                                        let seconds = since.elapsed().as_secs_f32().round();
                                        // Tells choppy audio from the user's end apart.
                                        let (sent, gap) = app.trunks.last_sent(&TrunkSpec {
                                            host: node.host.clone(),
                                            port: node.port,
                                            config: node.config.clone(),
                                        });
                                        let sent: Vec<i16> = sent.iter().map(|&b| ulaw::decode(b)).collect();
                                        app.store.save_audio("last-mic.wav", &mic);
                                        app.store.save_audio("last-sent.wav", &sent);
                                        format!(
                                            "transmit end ({seconds} s; mic {:.1} s, longest wait {} ms; \
                                             sent {:.1} s, longest gap {} ms; ran short {})",
                                            mic.len() as f32 / 8000.0,
                                            longest_wait.as_millis(),
                                            sent.len() as f32 / 8000.0,
                                            gap.as_millis(),
                                            audio.take_dry(),
                                        )
                                    }
                                };
                                app.store.log(&user.name, &format!("{what} on {} {}", node.config.node, node.label));
                                // A resumed transmission is measured by itself.
                                if id.is_none() {
                                    mic.clear();
                                    longest_wait = Duration::ZERO;
                                }
                            }
                            sending = *id;
                        }
                        _ => {}
                    }
                    let value = message(&update);
                    gone |= !value.is_null() && !send(&mut socket, &value).await;
                }
                // Send sound while there is some, and one silent frame after.
                let frame = audio.pull();
                let silent = frame.iter().all(|&s| s == 0);
                quiet_for = if silent { quiet_for.saturating_add(1) } else { 0 };
                if quiet_for < 50 && (!silent || !heard.is_empty()) && heard.len() < 8000 * 60 {
                    heard.extend_from_slice(&frame);
                } else if quiet_for == 50 && !heard.is_empty() {
                    app.store.save_audio("last-received.wav", &heard);
                    heard.clear();
                }
                if !silent || !quiet {
                    let bytes: Vec<u8> = frame.iter().map(|&s| ulaw::encode(s)).collect();
                    gone |= socket.send(Message::Binary(bytes.into())).await.is_err();
                }
                quiet = silent;
                if ticks.is_multiple_of(5) {
                    let levels: BTreeMap<u32, u16> = specs
                        .iter()
                        .map(|(&id, s)| (id, s.meters.take_peaks().0))
                        .filter(|&(_, peak)| peak > 0)
                        .collect();
                    gone |= !send(&mut socket, &json!({ "t": "levels", "v": levels })).await;
                }
                if gone {
                    break;
                }
            }
            incoming = socket.recv() => {
                let request = match incoming {
                    Some(Ok(Message::Binary(bytes))) => {
                        let samples: Vec<i16> = bytes.iter().take(1600).map(|&b| ulaw::decode(b)).collect();
                        audio.push_mic(&samples);
                        let now = Instant::now();
                        if let Some(last) = arrived.replace(now) {
                            longest_wait = longest_wait.max(now - last);
                        }
                        if mic.len() < 8000 * 60 {
                            mic.extend_from_slice(&samples);
                        }
                        continue;
                    }
                    Some(Ok(Message::Text(text))) => serde_json::from_str::<Request>(&text).ok(),
                    Some(Ok(_)) => continue,
                    _ => break,
                };
                match request {
                    Some(Request::Connect { id }) => {
                        if let Some(spec) = specs.get(&id) {
                            engine.send(Command::Connect(spec.clone()));
                        }
                    }
                    Some(Request::Disconnect { id }) => engine.send(Command::Disconnect(id)),
                    Some(Request::Select { id }) if specs.contains_key(&id) => engine.send(Command::Select(id)),
                    Some(Request::Ptt { down: now }) => {
                        if now && !down {
                            (mic, arrived, longest_wait) = (Vec::new(), None, Duration::ZERO);
                        }
                        down = now;
                        engine.send(Command::Hardware(now));
                    }
                    Some(Request::Dtmf { digits }) => {
                        let digits: String = digits.chars().take(32).collect();
                        if let Some(node) = selected.and_then(|id| specs.get(&id)).filter(|s| s.dtmf) {
                            app.store.log(&user.name, &format!("DTMF {digits} to {}", node.config.node));
                        }
                        engine.send(Command::Dtmf(digits));
                    }
                    Some(Request::Link { ids, on }) if user.admin => {
                        let wanted: Vec<&String> = ids.iter().filter_map(|id| keys.get(id)).collect();
                        let changed = app.store.change(|d| {
                            let mut changed = Vec::new();
                            for server in &mut d.servers {
                                for i in 0..server.nodes.len() {
                                    let key = node_key(server, &server.nodes[i]);
                                    if wanted.contains(&&key) && server.nodes[i].off == on {
                                        server.nodes[i].off = !on;
                                        changed.push(server.nodes[i].number.clone());
                                    }
                                }
                            }
                            Ok(changed)
                        });
                        match changed {
                            Ok(changed) if !changed.is_empty() => {
                                app.connect_nodes();
                                let what = if on { "reconnected" } else { "disconnected" };
                                app.store.log(&user.name, &format!("{what} {} for everyone", changed.join(", ")));
                            }
                            Ok(_) => {}
                            Err(why) => {
                                send(&mut socket, &json!({ "t": "notice", "text": why })).await;
                            }
                        }
                    }
                    Some(Request::Set { id, scan, muted }) => {
                        if let Some(spec) = specs.get_mut(&id) {
                            (spec.scan, spec.muted) = (scan, muted);
                            engine.send(Command::Change(spec.clone()));
                        }
                    }
                    Some(Request::Heard { seconds, wait, dry, buffer, rate, mic }) => {
                        let mic = if mic { "mic open" } else { "mic closed" };
                        app.store.log(&user.name, &format!(
                            "played {seconds:.1} s: longest wait {wait} ms, ran dry {dry}, buffer {buffer} ms, {rate} Hz, {mic}"
                        ));
                    }
                    Some(Request::Options(settings)) => engine.send(Command::Options(settings.options())),
                    _ => {}
                }
            }
        }
    }
    if sending.is_some() {
        if let Some(node) = sending.and_then(|id| specs.get(&id)) {
            app.store.log(&user.name, &format!("transmit cut off on {} {}", node.config.node, node.label));
        }
    }
    app.store.log(&user.name, "closed the console");
    // Hanging up waits for the calls, so do it off the async threads.
    let _ = tokio::task::spawn_blocking(move || drop(engine)).await;
}
