// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! A front end's connection through a gateway rather than to the nodes itself.
//! It presents the same [`Engine`] the direct connections do, so controls and
//! hardware work unchanged; the gateway keys, scans and mixes, and this carries
//! the microphone, the speaker and the commands over one HTTPS connection.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use asld_core::ulaw;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme, StreamOwned};
use serde_json::{json, Value};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

use crate::audio::Audio;
use crate::engine::{Command, Engine, Follow, Link, NodeSpec, Options, Start, Update};
use crate::scan::Resume;

/// The port a gateway listens on unless told otherwise.
pub const PORT: u16 = 8073;
/// Where received audio is queued: the gateway sends one mixed stream.
const SOURCE: u32 = 0;
const PATIENCE: Duration = Duration::from_secs(8);
/// The gateway reports levels ten times a second, so silence means it is gone.
const QUIET_LIMIT: Duration = Duration::from_secs(8);
/// The gateway unkeys unless it keeps hearing that PTT is down.
const PTT_REPEAT: Duration = Duration::from_millis(100);
/// How long the microphone is still sent after PTT is let go.
const PTT_TAIL: Duration = Duration::from_millis(150);
/// Hardware PTT unkeys unless confirmed this often.
const HARDWARE_HOLD: Duration = Duration::from_millis(500);

/// Where to sign in, and as whom.
#[derive(Debug, Clone)]
pub struct Gateway {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    /// Fingerprint of a certificate the user has agreed to trust.
    pub pin: Option<String>,
    /// The password to change to, where the gateway asks for a new one.
    pub new_password: Option<String>,
}

/// A node this user may use, as the gateway numbers it.
#[derive(Debug, Clone)]
pub struct RemoteNode {
    pub id: u32,
    pub number: String,
    pub name: String,
    pub server: String,
    pub talk: bool,
    pub dtmf: bool,
    pub timeout_s: u64,
    pub scan: bool,
}

/// News from the gateway link.
#[derive(Debug, Clone)]
pub enum Event {
    /// Signed in. Replaces anything said before: connect afresh.
    SignedIn {
        brand: String,
        nodes: Vec<RemoteNode>,
        /// Name and member ids.
        zones: Vec<(String, Vec<u32>)>,
    },
    /// The certificate is not one a public authority vouches for, and not the
    /// one trusted before. Nothing was sent. The link has stopped.
    Untrusted { fingerprint: String, changed: bool },
    /// This user must choose a new password before going on, with why the
    /// last choice would not do. The link has stopped.
    MustChange(Option<String>),
    /// The gateway would not sign this user in. The link has stopped.
    Refused(String),
    /// Cannot reach the gateway; trying again.
    Lost(String),
}

/// Start a link. It signs in at once, and reconnects until it is dropped.
pub fn start(gateway: Gateway, start: Start, wake: impl Fn() + Send + 'static) -> (Engine, Receiver<Event>) {
    let (commands, command_rx) = mpsc::channel();
    let (update_tx, updates) = mpsc::channel();
    let (event_tx, events) = mpsc::channel();
    let (done_tx, done) = mpsc::channel();
    std::thread::spawn(move || {
        let options = start.options;
        let mut worker = Worker {
            gateway,
            start,
            options,
            commands: command_rx,
            updates: update_tx,
            events: event_tx,
            wake: Box::new(wake),
            wanted: Vec::new(),
            audio: None,
            ptt: Ptt::default(),
            selected: None,
            transmitting: None,
        };
        worker.run();
        let _ = done_tx.send(());
    });
    (Engine::from_parts(commands, updates, done), events)
}

/// What is holding push-to-talk.
#[derive(Default)]
struct Ptt {
    /// The screen button: held until this instant, or until released.
    screen: Option<Option<Instant>>,
    hardware: Option<Instant>,
    latched: bool,
}

impl Ptt {
    /// Note what a command says about push to talk.
    fn command(&mut self, command: &Command, now: Instant) {
        match command {
            Command::Press(hold) => self.screen = Some(hold.map(|h| now + h)),
            Command::Release => (self.screen, self.latched) = (None, false),
            Command::Toggle => self.latched = !self.latched,
            Command::Hardware(down) => self.hardware = down.then(|| now + HARDWARE_HOLD),
            _ => {}
        }
    }

    /// Whether anything is holding push to talk now.
    fn down(&mut self, now: Instant) -> bool {
        if self.screen.is_some_and(|until| until.is_some_and(|t| now >= t)) {
            self.screen = None;
        }
        if self.hardware.is_some_and(|t| now >= t) {
            self.hardware = None;
        }
        self.screen.is_some() || self.hardware.is_some() || self.latched
    }
}

/// Why a connection to the gateway could not be made.
enum Failure {
    Untrusted { fingerprint: String, changed: bool },
    MustChange(Option<String>),
    Refused(String),
    Lost(String),
}

/// A failure worth trying again.
fn lost(e: impl std::fmt::Display) -> Failure {
    Failure::Lost(e.to_string())
}

/// Why a connection ended.
enum Ending {
    Quit,
    /// The gateway asked for a fresh start: rights or settings changed.
    Again,
    Failed(Failure),
}

type Socket = WebSocket<StreamOwned<ClientConnection, TcpStream>>;

/// The link's thread: signs in, relays and reconnects.
struct Worker {
    gateway: Gateway,
    start: Start,
    options: Options,
    commands: Receiver<Command>,
    updates: Sender<Update>,
    events: Sender<Event>,
    wake: Box<dyn Fn() + Send>,
    /// Nodes asked for on this connection.
    wanted: Vec<NodeSpec>,
    /// Open only while a node is wanted, so the microphone is not held.
    audio: Option<Audio>,
    ptt: Ptt,
    selected: Option<u32>,
    transmitting: Option<u32>,
}

impl Worker {
    /// Send an update to the interface and wake it.
    fn report(&self, update: Update) {
        let _ = self.updates.send(update);
        (self.wake)();
    }

    /// Send a link event to the interface and wake it.
    fn event(&self, event: Event) {
        let _ = self.events.send(event);
        (self.wake)();
    }

    /// Sign in, serve until the connection ends, wait and repeat.
    fn run(&mut self) {
        let mut delay = 2;
        loop {
            let ending = match self.open() {
                Ok((socket, hello)) => {
                    delay = 2;
                    self.event(hello);
                    self.serve(socket)
                }
                Err(failure) => Ending::Failed(failure),
            };
            // Nothing stays keyed or playing across a lost connection.
            if self.transmitting.take().is_some() {
                self.report(Update::Transmit(None));
            }
            self.ptt = Ptt::default();
            self.audio = None;
            let pause = match ending {
                Ending::Quit => return,
                Ending::Again => Duration::from_millis(500),
                Ending::Failed(Failure::Lost(why)) => {
                    for spec in &self.wanted {
                        self.report(Update::Node(spec.id, Link::Reconnecting(delay)));
                    }
                    self.event(Event::Lost(why));
                    let pause = Duration::from_secs(delay);
                    delay = (delay * 2).min(30);
                    pause
                }
                Ending::Failed(failure) => {
                    self.event(match failure {
                        Failure::Untrusted { fingerprint, changed } => Event::Untrusted { fingerprint, changed },
                        Failure::MustChange(why) => Event::MustChange(why),
                        Failure::Refused(why) => Event::Refused(why),
                        Failure::Lost(why) => Event::Lost(why),
                    });
                    // Trying again with the same details cannot help.
                    while !matches!(self.commands.recv(), Ok(Command::Quit) | Err(_)) {}
                    return;
                }
            };
            self.wanted.clear();
            let until = Instant::now() + pause;
            while Instant::now() < until {
                match self.commands.try_recv() {
                    Ok(Command::Quit) | Err(TryRecvError::Disconnected) => return,
                    Ok(Command::Options(options)) => self.options = options,
                    Ok(_) => {}
                    Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        }
    }

    /// Sign in, open the live connection and read the node list.
    fn open(&mut self) -> Result<(Socket, Event), Failure> {
        let g = self.gateway.clone();
        let authority =
            if g.host.contains(':') { format!("[{}]:{}", g.host, g.port) } else { format!("{}:{}", g.host, g.port) };
        let login = json!({ "name": g.user, "password": g.password }).to_string();
        let answer = self.request(&authority, "POST", "/api/login", None, &login)?;
        if answer.status != 200 {
            let why = String::from_utf8_lossy(&answer.body).trim().to_string();
            return Err(match answer.status {
                400..=499 => Failure::Refused(if why.is_empty() { "Sign-in refused".into() } else { why }),
                status => Failure::Lost(format!("the gateway answered {status}")),
            });
        }
        let cookie = answer.cookie.ok_or_else(|| Failure::Lost("the gateway gave no session".into()))?;
        let must = serde_json::from_slice::<Value>(&answer.body).is_ok_and(|v| v["mustChange"] == true);
        if must {
            let new = g.new_password.as_ref().ok_or(Failure::MustChange(None))?;
            let change = json!({ "old": g.password, "new": new }).to_string();
            let answer = self.request(&authority, "POST", "/api/password", Some(&cookie), &change)?;
            if answer.status != 200 {
                let why = String::from_utf8_lossy(&answer.body).trim().to_string();
                return Err(Failure::MustChange(Some(why)));
            }
            // Later reconnections sign in with the new one.
            self.gateway.password = new.clone();
        }
        self.gateway.new_password = None;
        let brand = self
            .request(&authority, "GET", "/api/brand", Some(&cookie), "")
            .ok()
            .and_then(|a| serde_json::from_slice::<Value>(&a.body).ok())
            .and_then(|v| v["name"].as_str().map(String::from))
            .unwrap_or_default();

        let mut request = format!("wss://{authority}/ws").into_client_request().map_err(lost)?;
        let headers = request.headers_mut();
        headers.insert("cookie", cookie.parse().map_err(lost)?);
        headers.insert("origin", format!("https://{authority}").parse().map_err(lost)?);
        let stream = self.connect()?;
        let (mut socket, _) = tungstenite::client(request, stream).map_err(lost)?;
        let hello = loop {
            if let Message::Text(text) = socket.read().map_err(lost)? {
                let value: Value = serde_json::from_str(&text).map_err(lost)?;
                if value["t"] == "hello" {
                    break value;
                }
            }
        };
        socket.get_ref().sock.set_nonblocking(true).map_err(lost)?;
        Ok((socket, signed_in(brand, &hello)))
    }

    /// A TLS connection whose certificate has been checked.
    fn connect(&self) -> Result<StreamOwned<ClientConnection, TcpStream>, Failure> {
        let g = &self.gateway;
        let addresses = (g.host.as_str(), g.port).to_socket_addrs().map_err(|e| lost(format!("{}: {e}", g.host)))?;
        let mut tcp = Err(lost(format!("{}: host not found", g.host)));
        for address in addresses {
            tcp = TcpStream::connect_timeout(&address, PATIENCE).map_err(lost);
            if tcp.is_ok() {
                break;
            }
        }
        let mut tcp = tcp?;
        tcp.set_read_timeout(Some(PATIENCE)).map_err(lost)?;
        tcp.set_write_timeout(Some(PATIENCE)).map_err(lost)?;
        tcp.set_nodelay(true).map_err(lost)?;
        // The other provider needs a C toolchain to build on Windows.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let seen = Arc::new(Mutex::new(None));
        let verifier = Arc::new(Pinned::new(&provider, g.pin.clone(), seen.clone()).map_err(lost)?);
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(lost)?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        let name = ServerName::try_from(g.host.clone()).map_err(lost)?;
        let mut tls = ClientConnection::new(Arc::new(config), name).map_err(lost)?;
        // Finish the handshake now: nothing is sent to a stranger.
        while tls.is_handshaking() {
            if let Err(e) = tls.complete_io(&mut tcp) {
                let refused = seen.lock().unwrap().take();
                return Err(match refused {
                    Some(fingerprint) => Failure::Untrusted { fingerprint, changed: g.pin.is_some() },
                    None => lost(e),
                });
            }
        }
        Ok(StreamOwned::new(tls, tcp))
    }

    /// One plain HTTPS request.
    fn request(
        &self,
        authority: &str,
        method: &str,
        path: &str,
        cookie: Option<&str>,
        body: &str,
    ) -> Result<Answer, Failure> {
        let mut stream = self.connect()?;
        let cookie = cookie.map_or_else(String::new, |c| format!("Cookie: {c}\r\n"));
        let text = format!(
            "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nOrigin: https://{authority}\r\n{cookie}\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(text.as_bytes()).map_err(lost)?;
        let mut reply = Vec::new();
        // A server may close without saying goodbye; what arrived still counts.
        let result = stream.take(65536).read_to_end(&mut reply);
        Answer::parse(&reply).ok_or_else(|| match result {
            Err(e) => lost(e),
            Ok(_) => lost("not a gateway"),
        })
    }

    /// Relay commands, audio and news while connected.
    fn serve(&mut self, mut socket: Socket) -> Ending {
        let mut heard = Instant::now();
        let mut said_down = None::<Instant>;
        let mut tail = None::<Instant>;
        send(&mut socket, options_message(&self.options));
        loop {
            let now = Instant::now();
            loop {
                match self.commands.try_recv() {
                    Ok(Command::Quit) | Err(TryRecvError::Disconnected) => {
                        let _ = socket.close(None);
                        let _ = socket.flush();
                        return Ending::Quit;
                    }
                    Ok(command) => self.command(command, &mut socket, now),
                    Err(TryRecvError::Empty) => break,
                }
            }

            // Push-to-talk, and the microphone while it is held.
            let down = self.ptt.down(now) && self.audio.is_some();
            if down {
                if said_down.is_none() && tail.is_none() {
                    if let Some(audio) = &self.audio {
                        audio.discard_mic();
                    }
                }
                tail = None;
                if said_down.is_none_or(|t| now - t >= PTT_REPEAT) {
                    send(&mut socket, json!({ "t": "ptt", "down": true }));
                    said_down = Some(now);
                }
            } else if said_down.take().is_some() {
                tail = Some(now + PTT_TAIL);
            }
            if let Some(audio) = &self.audio {
                while let Some(frame) = audio.mic_frame() {
                    if down || tail.is_some() {
                        let meters = self.wanted.iter().find(|s| Some(s.id) == self.transmitting);
                        if let Some(spec) = meters {
                            spec.meters.mic(&frame);
                        }
                        let bytes: Vec<u8> = frame.iter().map(|&s| ulaw::encode(s)).collect();
                        let _ = socket.write(Message::Binary(bytes.into()));
                    }
                    if audio.is_tone() {
                        break;
                    }
                }
            }
            if tail.is_some_and(|t| now >= t) {
                tail = None;
                send(&mut socket, json!({ "t": "ptt", "down": false }));
            }

            // Bounded, so commands and the microphone are not starved.
            for _ in 0..50 {
                match socket.read() {
                    Ok(Message::Binary(bytes)) => {
                        heard = now;
                        if let Some(audio) = &self.audio {
                            let samples: Vec<i16> = bytes.iter().map(|&b| ulaw::decode(b)).collect();
                            audio.play(SOURCE, &samples);
                        }
                    }
                    Ok(Message::Text(text)) => {
                        heard = now;
                        let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
                        if value["t"] == "reload" {
                            return Ending::Again;
                        }
                        self.message(&value);
                    }
                    Ok(Message::Close(_)) => return Ending::Failed(lost("the gateway closed the connection")),
                    Ok(_) => heard = now,
                    Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => return Ending::Failed(lost(e)),
                }
            }
            match socket.flush() {
                Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Ending::Failed(lost(e)),
                Ok(()) => {}
            }
            if now - heard > QUIET_LIMIT {
                return Ending::Failed(lost("nothing from the gateway"));
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    /// Turn one command into messages for the gateway.
    fn command(&mut self, command: Command, socket: &mut Socket, now: Instant) {
        match command {
            Command::Connect(spec) => {
                self.open_audio();
                send(socket, json!({ "t": "set", "id": spec.id, "scan": spec.scan, "muted": spec.muted }));
                send(socket, json!({ "t": "connect", "id": spec.id }));
                self.wanted.retain(|s| s.id != spec.id);
                self.wanted.push(spec);
                if let Some(id) = self.selected {
                    send(socket, json!({ "t": "select", "id": id }));
                }
            }
            Command::Change(spec) => {
                send(socket, json!({ "t": "set", "id": spec.id, "scan": spec.scan, "muted": spec.muted }));
                if let Some(wanted) = self.wanted.iter_mut().find(|s| s.id == spec.id) {
                    *wanted = spec;
                }
            }
            Command::Disconnect(id) => {
                send(socket, json!({ "t": "disconnect", "id": id }));
                self.wanted.retain(|s| s.id != id);
                if self.wanted.is_empty() {
                    self.ptt = Ptt::default();
                    self.audio = None;
                }
            }
            Command::Select(id) => {
                self.selected = Some(id);
                send(socket, json!({ "t": "select", "id": id }));
            }
            Command::Dtmf(digits) => send(socket, json!({ "t": "dtmf", "digits": digits })),
            Command::Options(options) => {
                self.options = options;
                if let Some(audio) = &self.audio {
                    audio.set_volume(options.volume);
                }
                send(socket, options_message(&options));
            }
            other => self.ptt.command(&other, now),
        }
    }

    /// Open the sound devices if they are not open.
    fn open_audio(&mut self) {
        if self.audio.is_some() {
            return;
        }
        let audio = Audio::open(self.start.tone, self.start.mic.as_deref(), self.start.speaker.as_deref());
        audio.set_volume(self.options.volume);
        audio.adaptive(SOURCE);
        if let Some(note) = audio.note() {
            self.report(Update::Notice(note.to_string()));
        }
        self.audio = Some(audio);
    }

    /// Turn one message from the gateway into updates.
    fn message(&mut self, m: &Value) {
        let id = m["id"].as_u64().map(|id| id as u32);
        let text = |key: &str| m[key].as_str().unwrap_or_default().to_string();
        match m["t"].as_str().unwrap_or_default() {
            "link" => {
                let link = match m["link"]["state"].as_str().unwrap_or_default() {
                    "connecting" => Link::Connecting,
                    "connected" => Link::Connected,
                    "reconnecting" => Link::Reconnecting(m["link"]["after"].as_u64().unwrap_or(2)),
                    _ => Link::Ended(m["link"]["why"].as_str().unwrap_or("ended").to_string()),
                };
                if let Some(id) = id {
                    self.report(Update::Node(id, link));
                }
            }
            "busy" => {
                if let Some(id) = id {
                    self.report(Update::Busy(id, m["on"] == true));
                }
            }
            "selected" => {
                if let Some(id) = id {
                    self.selected = Some(id);
                    self.report(Update::Selected(id));
                }
            }
            "offer" => {
                if let Some(id) = id {
                    self.report(Update::Offer(id));
                }
            }
            "scanning" => self.report(Update::Scanning(id)),
            "tx" => {
                self.transmitting = id;
                self.report(Update::Transmit(id));
            }
            "timeout" => self.report(Update::TimedOut),
            "denied" => self.report(Update::Denied(text("why"))),
            "notice" => self.report(Update::Notice(text("text"))),
            "levels" => {
                for spec in &self.wanted {
                    let level = m["v"][spec.id.to_string()].as_u64().unwrap_or(0);
                    spec.meters.rx(&[level.min(i16::MAX as u64) as i16]);
                    spec.meters.heard();
                }
            }
            _ => {}
        }
    }
}

/// Queue one JSON message.
fn send(socket: &mut Socket, value: Value) {
    // A failure shows up at the next flush or read.
    let _ = socket.write(Message::Text(value.to_string().into()));
}

/// The user's choices in the gateway's terms.
fn options_message(o: &Options) -> Value {
    let (mode, dwell, stay) = match o.scan_resume {
        Resume::Never => ("seek", 3, 5),
        Resume::Timed(t) => ("time", 3, t.as_secs()),
        Resume::After(t) => ("carrier", t.as_secs(), 5),
    };
    let follow = match o.follow {
        Follow::Manual => "manual",
        Follow::Ask => "ask",
        Follow::Last => "last",
    };
    json!({
        "t": "options", "scan": o.scan, "solo": o.solo, "scanMode": mode, "dwell": dwell, "stay": stay,
        "fullDuplex": o.full_duplex, "muteAll": o.mute_all, "follow": follow, "talkPermit": o.talk_permit,
        "talkDeny": o.talk_deny, "courtesy": o.courtesy, "courtesyActiveOnly": o.courtesy_active_only,
        "duckDb": o.duck_db,
    })
}

/// Read the node list the gateway greets us with.
fn signed_in(brand: String, hello: &Value) -> Event {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let nodes = list(&hello["nodes"])
        .iter()
        .map(|n| RemoteNode {
            id: n["id"].as_u64().unwrap_or(0) as u32,
            number: text(&n["number"]),
            name: text(&n["name"]),
            server: text(&n["server"]),
            talk: n["talk"] == true,
            dtmf: n["dtmf"] == true,
            timeout_s: n["timeout"].as_u64().unwrap_or(180),
            scan: n["scan"] == true,
        })
        .collect();
    let zones = list(&hello["zones"])
        .iter()
        .map(|z| (text(&z["name"]), list(&z["nodes"]).iter().filter_map(|i| Some(i.as_u64()? as u32)).collect()))
        .collect();
    Event::SignedIn { brand, nodes, zones }
}

/// The parts of an HTTP reply that are used.
struct Answer {
    status: u16,
    /// The session, as `asld=...`.
    cookie: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    /// Pick those parts out of a reply.
    fn parse(reply: &[u8]) -> Option<Answer> {
        let split = reply.windows(4).position(|w| w == b"\r\n\r\n")?;
        let head = String::from_utf8_lossy(&reply[..split]);
        let status = head.split_whitespace().nth(1)?.parse().ok()?;
        let cookie = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            let session = value.trim().split(';').next()?;
            (name.eq_ignore_ascii_case("set-cookie") && session.starts_with("asld=")).then(|| session.to_string())
        });
        Some(Answer { status, cookie, body: reply[split + 4..].to_vec() })
    }
}

/// SHA-256 of a certificate, as colon-separated hex.
pub fn fingerprint(der: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, der);
    digest.as_ref().iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Accepts a certificate a public authority vouches for, or the one the user
/// agreed to. A gateway's own certificate is the latter.
#[derive(Debug)]
struct Pinned {
    public: Arc<WebPkiServerVerifier>,
    provider: Arc<CryptoProvider>,
    pin: Option<String>,
    refused: Arc<Mutex<Option<String>>>,
}

impl Pinned {
    /// A certificate check that accepts public authorities or the trusted fingerprint.
    fn new(
        provider: &Arc<CryptoProvider>,
        pin: Option<String>,
        refused: Arc<Mutex<Option<String>>>,
    ) -> Result<Pinned, String> {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let public = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Pinned { public, provider: provider.clone(), pin, refused })
    }
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let found = fingerprint(end_entity);
        if self.pin.as_ref() == Some(&found)
            || self.public.verify_server_cert(end_entity, intermediates, server_name, ocsp, now).is_ok()
        {
            return Ok(ServerCertVerified::assertion());
        }
        *self.refused.lock().unwrap() = Some(found);
        Err(rustls::Error::General("certificate not trusted".into()))
    }

    // The signatures prove the server holds the key to what was checked above.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_to_talk_needs_confirming() {
        let (mut ptt, start) = (Ptt::default(), Instant::now());
        let later = |ms| start + Duration::from_millis(ms);
        ptt.command(&Command::Hardware(true), start);
        assert!(ptt.down(later(400)));
        assert!(!ptt.down(later(600)));
        ptt.command(&Command::Press(Some(Duration::from_millis(750))), start);
        assert!(ptt.down(later(700)));
        assert!(!ptt.down(later(800)));
        ptt.command(&Command::Toggle, start);
        assert!(ptt.down(later(60_000)));
        ptt.command(&Command::Release, start);
        assert!(!ptt.down(later(60_000)));
    }

    #[test]
    fn a_reply_gives_up_its_session() {
        let reply = b"HTTP/1.1 200 OK\r\nset-cookie: asld=abc123; Path=/; HttpOnly\r\n\r\n{}";
        let answer = Answer::parse(reply).unwrap();
        assert_eq!(
            (answer.status, answer.cookie.as_deref(), answer.body.as_slice()),
            (200, Some("asld=abc123"), &b"{}"[..])
        );
        assert!(Answer::parse(b"nonsense").is_none());
    }
}
