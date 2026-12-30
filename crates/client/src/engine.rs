// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! All node connections, on one thread: one microphone, one speaker and one
//! transmit path shared between them. A front end sends [`Command`]s and reads
//! [`Update`]s.

use std::collections::{BTreeMap, VecDeque};
use std::io::ErrorKind;
use std::net::{ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use asld_core::{ulaw, Call, Config, Event};

use crate::audio::{Audio, Remote};
use crate::gate::Gate;
use crate::log::Log;
use crate::meters::Meters;
use crate::scan::{Resume, Scan};
use crate::tones;
use crate::trunk::{LineEvent, Member, TrunkSpec, Trunks};
use crate::tx::{Mdc, Step, Transmission};

/// One node to connect to, with its server's settings applied.
#[derive(Debug, Clone)]
pub struct NodeSpec {
    pub id: u32,
    /// For messages, such as "Lemmon 650".
    pub label: String,
    pub host: String,
    pub port: u16,
    pub config: Config,
    pub timeout: Duration,
    /// The repeater signals real traffic, so a courtesy tone can follow it.
    pub accurate_busy: bool,
    pub courtesy_delay: Duration,
    /// Refuse to key while the node is receiving.
    pub busy_lockout: bool,
    /// Refuse to key: this user may only listen.
    pub listen_only: bool,
    /// DTMF, which can command the node, is allowed.
    pub dtmf: bool,
    pub mdc: Mdc,
    pub scan: bool,
    pub muted: bool,
    pub meters: Arc<Meters>,
}

/// What scanning does with transmit when another node has traffic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Follow {
    /// Transmit stays where the user put it.
    #[default]
    Manual,
    /// Offer to move it to the node just heard.
    Ask,
    /// Move it to the node just heard.
    Last,
}

/// How the user wants to listen and transmit.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub talk_permit: bool,
    pub talk_deny: bool,
    pub courtesy: bool,
    /// Play it for the active node only: the one scan is on, else the transmit node.
    pub courtesy_active_only: bool,
    pub follow: Follow,
    pub scan: bool,
    /// Only one node is on screen: hear the transmit node alone. Scan overrides.
    pub solo: bool,
    pub scan_resume: Resume,
    /// Without scan, how far other nodes sit below the transmit node, in dB
    /// (zero or negative).
    pub duck_db: f32,
    pub volume: f32,
    /// While transmitting, silence every node (simplex) rather than only the
    /// one being sent to.
    pub mute_all: bool,
    /// Silence nothing while transmitting. For headsets.
    pub full_duplex: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            talk_permit: true,
            talk_deny: true,
            courtesy: true,
            courtesy_active_only: true,
            follow: Follow::Manual,
            scan: false,
            solo: false,
            scan_resume: Resume::After(Duration::from_secs(3)),
            duck_db: -6.0,
            volume: 1.0,
            mute_all: true,
            full_duplex: false,
        }
    }
}

/// What the engine is started with.
#[derive(Debug, Clone)]
pub struct Start {
    pub mic: Option<String>,
    pub speaker: Option<String>,
    /// Transmit a 1 kHz test tone instead of the microphone.
    pub tone: bool,
    pub log: Option<PathBuf>,
    pub options: Options,
    /// Call again if an established connection is lost.
    pub reconnect: bool,
}

/// Requests from the interface to the engine.
#[derive(Debug, Clone)]
pub enum Command {
    Connect(NodeSpec),
    /// New settings for a connected node; the call carries on.
    Change(NodeSpec),
    Disconnect(u32),
    /// Choose the transmit node. Ignored while push-to-talk is down.
    Select(u32),
    /// Push-to-talk is down; see [`Gate::press`].
    Press(Option<Duration>),
    Release,
    /// Key if unkeyed, unkey if keyed.
    Toggle,
    /// PTT from a device or hotkey: down, confirmed again while held, or up.
    /// The transmitter stays keyed while either this or the screen holds it.
    Hardware(bool),
    /// Digits for the transmit node.
    Dtmf(String),
    Options(Options),
    /// Add a line to the diagnostic log.
    Note(String),
    Quit,
}

/// The state of the call to one node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Connected,
    /// The connection was lost; calling again after this many seconds.
    Reconnecting(u64),
    Ended(String),
}

/// News from the engine to the interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    Node(u32, Link),
    Busy(u32, bool),
    /// The node heard while scanning.
    Scanning(Option<u32>),
    /// The transmit node.
    Selected(u32),
    /// Traffic on another node; the user may move transmit there.
    Offer(u32),
    Transmit(Option<u32>),
    TimedOut,
    /// Push-to-talk was refused, and why.
    Denied(String),
    Text(u32, String),
    Dtmf(u32, char),
    Notice(String),
}

/// The handle on a running engine. Dropping it ends the calls.
pub struct Engine {
    commands: Sender<Command>,
    pub updates: Receiver<Update>,
    done: Receiver<()>,
}

impl Engine {
    /// `wake` is called after each update, so a front end can redraw.
    pub fn start(start: Start, wake: impl Fn() + Send + 'static) -> Engine {
        Engine::spawn(start, None, None, wake)
    }

    /// An engine whose microphone and speaker are elsewhere.
    /// Its connections are seats on `trunks`, held in `name`.
    pub fn start_remote(start: Start, trunks: Trunks, name: String) -> (Engine, Remote) {
        let remote = Remote::default();
        (Engine::spawn(start, Some(remote.clone()), Some((trunks, name)), || {}), remote)
    }

    /// Start the engine's thread, with local sound devices or a remote page's.
    fn spawn(
        start: Start,
        remote: Option<Remote>,
        shared: Option<(Trunks, String)>,
        wake: impl Fn() + Send + 'static,
    ) -> Engine {
        let (commands, command_rx) = mpsc::channel();
        let (update_tx, updates) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        std::thread::spawn(move || {
            let report: Report = Box::new(move |u| {
                let _ = update_tx.send(u);
                wake();
            });
            let audio = match &remote {
                Some(remote) => Audio::remote(remote),
                None => Audio::open(start.tone, start.mic.as_deref(), start.speaker.as_deref()),
            };
            let mut worker = Worker::new(start, audio, command_rx, report);
            // Far-away buttons are confirmed over a network, which can stall.
            if remote.is_some() {
                worker.gate.resume_after_gaps();
            }
            worker.shared = shared;
            worker.run();
            let _ = done_tx.send(());
        });
        Engine { commands, updates, done }
    }

    /// An engine whose work is done by another thread, such as a gateway link.
    #[cfg(feature = "gateway")]
    pub(crate) fn from_parts(commands: Sender<Command>, updates: Receiver<Update>, done: Receiver<()>) -> Engine {
        Engine { commands, updates, done }
    }

    /// Give the engine a command.
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Another way in, for a thread that drives PTT.
    pub fn sender(&self) -> Sender<Command> {
        self.commands.clone()
    }
}

impl Drop for Engine {
    /// Give the calls a moment to hang up.
    fn drop(&mut self) {
        self.send(Command::Quit);
        let _ = self.done.recv_timeout(Duration::from_millis(600));
    }
}

/// Endings that mean the network failed, not that the server refused us.
fn is_lost(reason: &str) -> bool {
    matches!(reason, "no response from server" | "server stopped acknowledging")
}

/// `keyed` is the node being transmitted to, if any.
fn muted_by_transmit(keyed: Option<u32>, id: u32, mute_all: bool) -> bool {
    keyed.is_some_and(|k| mute_all || k == id)
}

/// A node's gain when it is heard. Scan plays one node at a time, at full
/// level; otherwise nodes other than the transmit node are ducked.
fn level(options: &Options, selected: Option<u32>, id: u32) -> f32 {
    if options.scan || selected == Some(id) {
        1.0
    } else {
        10f32.powf(options.duck_db.min(0.0) / 20.0)
    }
}

/// Whether a node that has just cleared gets its courtesy tone.
fn wants_courtesy(options: &Options, active: Option<u32>, id: u32) -> bool {
    options.courtesy && (!options.courtesy_active_only || active == Some(id))
}

/// Whether a node's audio gets through: in scan, only the one scan is on; with
/// one node on screen, only that one.
fn passes(options: &Options, selected: Option<u32>, scanning: Option<u32>, id: u32) -> bool {
    if options.scan {
        scanning == Some(id)
    } else {
        !options.solo || selected == Some(id)
    }
}

/// The notice given when a remote push to talk goes quiet and is unkeyed.
pub const PTT_LOST: &str = "Signal lost: unkeyed until it returns";

/// Hardware PTT unkeys unless confirmed this often.
const HARDWARE_HOLD: Duration = Duration::from_millis(500);

type Report = Box<dyn Fn(Update)>;

/// How a node is reached: a call of our own, or a seat on a shared one.
enum Wire {
    Own { call: Box<Call>, socket: UdpSocket },
    Shared(Member),
}

impl Wire {
    /// Whether the call, own or shared, is up.
    fn is_up(&self) -> bool {
        match self {
            Wire::Own { call, .. } => call.is_up(),
            Wire::Shared(member) => member.is_up(),
        }
    }

    /// Key or unkey the node.
    fn set_keyed(&mut self, keyed: bool, now: Instant) {
        match self {
            Wire::Own { call, .. } => call.set_keyed(keyed, now),
            Wire::Shared(member) => member.set_keyed(keyed),
        }
    }

    /// Send one frame of audio.
    fn send_voice(&mut self, ulaw: &[u8], now: Instant) {
        match self {
            Wire::Own { call, .. } => call.send_voice(ulaw, now),
            Wire::Shared(member) => member.send_voice(ulaw),
        }
    }

    /// Send one DTMF digit.
    fn send_dtmf(&mut self, digit: char, now: Instant) -> Result<(), String> {
        match self {
            Wire::Own { call, .. } => {
                call.send_dtmf(digit, now).then_some(()).ok_or_else(|| format!("\"{digit}\" is not a DTMF digit"))
            }
            Wire::Shared(member) => member.send_dtmf(digit).map_err(String::from),
        }
    }

    /// End an own call, or leave a shared one.
    fn hangup(&mut self, now: Instant, log: &mut Log) {
        // Leaving a shared call is done by dropping the seat.
        if let Wire::Own { call, socket } = self {
            call.hangup(now);
            while let Some(datagram) = call.poll_transmit() {
                log.sent(&datagram);
                let _ = socket.send(&datagram);
            }
        }
    }
}

/// A call being worked, and when the next DTMF digit may go.
struct Active {
    wire: Wire,
    answered: bool,
    next_digit: Instant,
}

/// Where one node stands: in a call, waiting to retry, or finished.
enum State {
    Active(Box<Active>),
    Waiting(Instant),
    Ended,
}

impl Node {
    /// Someone else on the gateway who has this node's floor.
    fn other_talker(&self) -> Option<String> {
        let State::Active(active) = &self.state else { return None };
        match &active.wire {
            Wire::Shared(member) => member.other_talker(),
            Wire::Own { .. } => None,
        }
    }
}

/// The engine's record of a node.
struct Node {
    spec: NodeSpec,
    state: State,
    was_up: bool,
    delay: u64,
    busy: bool,
    /// When to play the courtesy tone.
    courtesy_at: Option<Instant>,
    digits: VecDeque<char>,
}

/// The transmission under way.
struct Sending {
    node: u32,
    transmission: Transmission,
    next_frame: Instant,
}

/// The engine's thread and everything it owns.
struct Worker {
    start: Start,
    commands: Receiver<Command>,
    report: Report,
    audio: Audio,
    log: Log,
    nodes: BTreeMap<u32, Node>,
    selected: Option<u32>,
    gate: Gate,
    /// The push-to-talk input is down, whether or not it was allowed.
    input: bool,
    /// Which of the two ways in are holding PTT.
    screen: bool,
    hardware: bool,
    denied: bool,
    sending: Option<Sending>,
    scan: Scan,
    scanning: Option<u32>,
    next_call: u16,
    /// Shared calls and our name on them, on the gateway.
    shared: Option<(Trunks, String)>,
}

impl Worker {
    /// Set up the thread's state and open the diagnostic log.
    fn new(start: Start, audio: Audio, commands: Receiver<Command>, report: Report) -> Self {
        let log = match Log::open(start.log.as_deref()) {
            Ok(log) => log,
            Err(e) => {
                report(Update::Notice(format!("Cannot write the diagnostic log: {e}")));
                Log::open(None).expect("no file to open")
            }
        };
        audio.set_volume(start.options.volume);
        if let Some(note) = audio.note() {
            report(Update::Notice(note.to_string()));
        }
        Worker {
            start,
            commands,
            report,
            audio,
            log,
            nodes: BTreeMap::new(),
            selected: None,
            gate: Gate::new(Duration::from_secs(180)),
            input: false,
            screen: false,
            hardware: false,
            denied: false,
            sending: None,
            scan: Scan::default(),
            scanning: None,
            next_call: (std::process::id() % 0x3FFE) as u16 + 1,
            shared: None,
        }
    }

    /// The main loop: commands, network, timers and audio, until told to quit.
    fn run(mut self) {
        loop {
            let now = Instant::now();
            loop {
                match self.commands.try_recv() {
                    Ok(Command::Quit) | Err(TryRecvError::Disconnected) => return self.quit(now),
                    Ok(command) => self.command(command, now),
                    Err(TryRecvError::Empty) => break,
                }
            }
            let ids: Vec<u32> = self.nodes.keys().copied().collect();
            for id in ids {
                self.service(id, now);
            }
            self.transmit(now);
            self.listen(now);
            self.log.tick();
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    /// Act on one command.
    fn command(&mut self, command: Command, now: Instant) {
        match command {
            Command::Connect(spec) => {
                let id = spec.id;
                self.disconnect(id, now);
                self.audio.set_gain(id, 1.0);
                let node = Node {
                    spec,
                    state: State::Waiting(now),
                    was_up: false,
                    delay: 2,
                    busy: false,
                    courtesy_at: None,
                    digits: VecDeque::new(),
                };
                self.nodes.insert(id, node);
                if self.selected.is_none() {
                    self.select(id);
                }
            }
            Command::Change(spec) => {
                if let Some(node) = self.nodes.get_mut(&spec.id) {
                    node.spec = spec;
                }
            }
            Command::Disconnect(id) => self.disconnect(id, now),
            Command::Select(id) => {
                if !self.input {
                    // Do not let a closing ID hold up, or redirect, the next press.
                    if self.sending.as_ref().is_some_and(|s| s.node != id) {
                        self.unkey(now);
                    }
                    self.select(id);
                }
            }
            Command::Press(confirm) => {
                self.screen = true;
                self.press(now, confirm);
            }
            Command::Release => {
                self.screen = false;
                if !self.hardware {
                    self.release();
                }
            }
            Command::Hardware(down) => {
                self.hardware = down;
                if down {
                    self.press(now, Some(HARDWARE_HOLD));
                } else if !self.screen {
                    self.release();
                }
            }
            Command::Toggle => {
                if self.input {
                    self.release();
                } else {
                    self.press(now, None);
                }
            }
            Command::Dtmf(digits) => match self.selected.and_then(|id| self.nodes.get_mut(&id)) {
                Some(node) if node.spec.dtmf => node.digits.extend(digits.chars()),
                Some(_) => (self.report)(Update::Notice("DTMF is not allowed here".into())),
                None => (self.report)(Update::Notice("No node selected for DTMF".into())),
            },
            Command::Options(options) => {
                if !options.scan {
                    self.scan.reset();
                }
                self.audio.set_volume(options.volume);
                self.start.options = options;
            }
            Command::Note(text) => self.log.note(&format!("** NOTE {text}")),
            Command::Quit => {}
        }
    }

    /// Make a node the transmit node.
    fn select(&mut self, id: u32) {
        // Any node can be chosen; keying one that is not connected is refused.
        if self.selected != Some(id) {
            self.selected = Some(id);
            (self.report)(Update::Selected(id));
        }
    }

    /// Push to talk pressed: decide once whether it is allowed.
    fn press(&mut self, now: Instant, confirm: Option<Duration>) {
        let fresh = !self.input;
        self.input = true;
        if fresh {
            // Allow or refuse once, at the moment of the press.
            let refusal = match self.selected.and_then(|id| self.nodes.get(&id)) {
                None if self.selected.is_none() => Some("No transmit node".to_string()),
                None => Some("Not connected".to_string()),
                Some(n) if !matches!(&n.state, State::Active(a) if a.wire.is_up()) => {
                    Some(format!("{} is not connected", n.spec.label))
                }
                Some(n) if n.spec.listen_only => Some(format!("{} is listen only", n.spec.label)),
                // Named before the node being busy, which it is while they talk.
                Some(n) if n.other_talker().is_some() => {
                    n.other_talker().map(|who| format!("{} is in use by {who}", n.spec.label))
                }
                // Our own transmission can leave the node busy for a moment.
                Some(n) if n.busy && n.spec.busy_lockout && self.sending.is_none() => {
                    Some(format!("{} is busy", n.spec.label))
                }
                Some(n) => {
                    self.gate.set_timeout(n.spec.timeout);
                    match &n.state {
                        State::Active(a) => match &a.wire {
                            Wire::Shared(member) => {
                                member.claim().err().map(|who| format!("{} is in use by {who}", n.spec.label))
                            }
                            Wire::Own { .. } => None,
                        },
                        _ => None,
                    }
                }
            };
            if let Some(why) = refusal {
                self.denied = true;
                self.audio.set_deny(self.start.options.talk_deny);
                self.log.note(&format!("** talk denied: {why}"));
                (self.report)(Update::Denied(why));
            }
        }
        // Back after a gap: someone else may have started talking meanwhile.
        self.gate.expire(now);
        if !fresh && !self.denied && self.gate.is_waiting() {
            let taken = self.selected.and_then(|id| self.nodes.get(&id)).and_then(|n| match &n.state {
                State::Active(a) => match &a.wire {
                    Wire::Shared(member) => {
                        member.claim().err().map(|who| format!("{} is in use by {who}", n.spec.label))
                    }
                    Wire::Own { .. } => None,
                },
                _ => None,
            });
            if let Some(why) = taken {
                self.denied = true;
                self.audio.set_deny(self.start.options.talk_deny);
                (self.report)(Update::Denied(why));
            }
        }
        if !self.denied {
            self.gate.press(now, confirm);
        }
    }

    /// Push to talk released.
    fn release(&mut self) {
        self.input = false;
        self.denied = false;
        self.audio.set_deny(false);
        self.gate.release();
        // A floor claimed for a press that never keyed.
        if self.sending.is_none() {
            self.unclaim();
        }
    }

    /// Give up any claim to talk on shared calls.
    fn unclaim(&self) {
        for node in self.nodes.values() {
            if let State::Active(a) = &node.state {
                if let Wire::Shared(member) = &a.wire {
                    member.unclaim();
                }
            }
        }
    }

    /// The call of a node that has one.
    fn wire_of(node: &mut Node) -> Option<&mut Wire> {
        match &mut node.state {
            State::Active(a) => Some(&mut a.wire),
            _ => None,
        }
    }

    /// Drive the one transmission from the gate.
    fn transmit(&mut self, now: Instant) {
        let up =
            self.selected.and_then(|id| self.nodes.get_mut(&id)).and_then(Self::wire_of).is_some_and(|c| c.is_up());
        if let Some(s) = &self.sending {
            if let Some(State::Active(a)) = self.nodes.get(&s.node).map(|n| &n.state) {
                if let Wire::Shared(member) = &a.wire {
                    member.alive();
                }
            }
        }
        let gate = self.gate.poll(now, up);
        if self.gate.take_drop() {
            self.log.note("** push to talk went quiet");
            (self.report)(Update::Notice(PTT_LOST.into()));
        }
        if gate.timed_out {
            self.log.note("** time-out");
            (self.report)(Update::TimedOut);
        }

        // The node being sent to may have gone.
        let lost = self.sending.as_ref().is_some_and(|s| {
            !self.nodes.get(&s.node).is_some_and(|n| matches!(&n.state, State::Active(a) if a.wire.is_up()))
        });
        if lost {
            self.sending = None;
            (self.report)(Update::Transmit(None));
        }

        match (&mut self.sending, gate.keyed) {
            (None, true) => {
                let Some(node) = self.selected.and_then(|id| self.nodes.get_mut(&id)) else { return };
                let (id, mdc) = (node.spec.id, node.spec.mdc);
                node.courtesy_at = None;
                let Some(call) = Self::wire_of(node) else { return };
                call.set_keyed(true, now);
                self.log.note(&format!("** PTT on, node id {id}"));
                self.audio.discard_mic();
                let transmission = Transmission::start(mdc, self.start.options.talk_permit);
                self.sending = Some(Sending { node: id, transmission, next_frame: now });
                (self.report)(Update::Transmit(Some(id)));
            }
            (Some(s), true) => s.transmission.resume(),
            (Some(s), false) => {
                if !s.transmission.release() {
                    self.unkey(now);
                }
            }
            (None, false) => {}
        }

        while let Some(s) = self.sending.as_mut().filter(|s| now >= s.next_frame) {
            s.next_frame += Duration::from_millis(20);
            let (step, permit) = s.transmission.next(self.audio.tone_playing());
            if permit {
                self.audio.beep(tones::talk_permit());
                self.audio.discard_mic();
            }
            let frame = match step {
                Step::Done => {
                    self.unkey(now);
                    continue;
                }
                Step::Send(Some(frame)) => {
                    // Keep the microphone from building up behind the script.
                    self.audio.discard_mic();
                    Some(frame)
                }
                Step::Send(None) => self.audio.mic_frame(),
            };
            let Some(node) = self.nodes.get_mut(&s.node) else { break };
            if let Some(frame) = frame {
                node.spec.meters.mic(&frame);
                let encoded: Vec<u8> = frame.iter().map(|&v| ulaw::encode(v)).collect();
                if let Some(call) = Self::wire_of(node) {
                    call.send_voice(&encoded, now);
                }
            }
        }
    }

    /// Unkey whatever is keyed.
    fn unkey(&mut self, now: Instant) {
        if let Some(s) = self.sending.take() {
            if let Some(call) = self.nodes.get_mut(&s.node).and_then(Self::wire_of) {
                call.set_keyed(false, now);
            }
            self.log.note("** PTT off");
            (self.report)(Update::Transmit(None));
            self.unclaim();
        }
    }

    /// Scan, decide what is audible and play due courtesy tones.
    fn listen(&mut self, now: Instant) {
        if self.start.options.scan {
            let group = || {
                self.nodes
                    .values()
                    .filter(|n| matches!(&n.state, State::Active(a) if a.wire.is_up()))
                    .filter(|n| n.spec.scan && !n.spec.muted)
            };
            let eligible: Vec<u32> = group().map(|n| n.spec.id).collect();
            let busy: Vec<u32> = group().filter(|n| n.busy).map(|n| n.spec.id).collect();
            let resume = self.start.options.scan_resume;
            let held = self.scan.step(now, &eligible, &busy, self.selected, resume);
            if held != self.scanning {
                self.scanning = held;
                (self.report)(Update::Scanning(held));
                if let Some(id) = held {
                    self.heard(id);
                }
            }
        } else if self.scanning.take().is_some() {
            (self.report)(Update::Scanning(None));
        }
        let ids: Vec<u32> = self.nodes.keys().copied().collect();
        for id in ids {
            let audible = self.audible(id);
            let level = level(&self.start.options, self.selected, id);
            let Some(node) = self.nodes.get_mut(&id) else { continue };
            self.audio.set_gain(id, if audible { level } else { 0.0 });
            if node.courtesy_at.is_some_and(|t| now >= t) {
                node.courtesy_at = None;
                let keyed_here = self.sending.as_ref().is_some_and(|s| s.node == id);
                let active = self.scanning.or(self.selected);
                let wanted = wants_courtesy(&self.start.options, active, id);
                if audible && !node.busy && !keyed_here && wanted {
                    let tone = tones::courtesy();
                    self.audio.beep(tone.into_iter().map(|s| (f32::from(s) * level) as i16).collect());
                }
            }
        }
    }

    /// Whether a node's audio should be heard now.
    fn audible(&self, id: u32) -> bool {
        let muted = self.nodes.get(&id).is_none_or(|n| n.spec.muted);
        let keyed = self.sending.as_ref().map(|s| s.node);
        !muted
            && (self.start.options.full_duplex || !muted_by_transmit(keyed, id, self.start.options.mute_all))
            && passes(&self.start.options, self.selected, self.scanning, id)
    }

    /// New traffic is being heard on `id`.
    fn heard(&mut self, id: u32) {
        if self.selected == Some(id) || self.input || self.sending.is_some() {
            return;
        }
        match self.start.options.follow {
            Follow::Manual => {}
            Follow::Ask => (self.report)(Update::Offer(id)),
            Follow::Last => self.select(id),
        }
    }

    /// Place a call to a node, or take a seat on a shared one.
    fn open(&self, spec: &NodeSpec, call_number: u16, now: Instant) -> Result<Active, String> {
        if let Some((trunks, name)) = &self.shared {
            let spec = TrunkSpec { host: spec.host.clone(), port: spec.port, config: spec.config.clone() };
            let member = trunks.join(spec, name);
            return Ok(Active { wire: Wire::Shared(member), answered: false, next_digit: now });
        }
        let server = (spec.host.as_str(), spec.port)
            .to_socket_addrs()
            .map_err(|e| format!("cannot find the server: {e}"))?
            .next()
            .ok_or("host not found")?;
        let socket = UdpSocket::bind(if server.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })
            .and_then(|s| s.connect(server).map(|_| s))
            .and_then(|s| s.set_nonblocking(true).map(|_| s))
            .map_err(|e| format!("network error: {e}"))?;
        let call = Box::new(Call::new(spec.config.clone(), call_number, now));
        Ok(Active { wire: Wire::Own { call, socket }, answered: false, next_digit: now })
    }

    /// Move one node's connection forward.
    fn service(&mut self, id: u32, now: Instant) {
        let Some(mut node) = self.nodes.remove(&id) else { return };
        if let State::Waiting(until) = node.state {
            // One login at a time per server: Asterisk can limit how many it
            // will have waiting for one user.
            let queued = self.nodes.values().any(|other| {
                other.spec.host == node.spec.host
                    && other.spec.port == node.spec.port
                    && matches!(&other.state, State::Active(a) if !a.answered)
            });
            if now >= until && (!queued || self.shared.is_some()) {
                self.next_call = self.next_call % 0x7FFE + 1;
                (self.report)(Update::Node(id, Link::Connecting));
                self.log.note(&format!(
                    "asl-dispatch {} node {} (id {id}) at {}:{}",
                    env!("CARGO_PKG_VERSION"),
                    node.spec.config.node,
                    node.spec.host,
                    node.spec.port
                ));
                node.spec.meters.reset_link();
                match self.open(&node.spec, self.next_call, now) {
                    Ok(active) => node.state = State::Active(Box::new(active)),
                    Err(e) => {
                        (self.report)(Update::Notice(e));
                        self.ended(&mut node, "no response from server".into(), false, now);
                    }
                }
            }
        }
        let mut finished = None;
        self.log.set_tag(&format!("[{}]", node.spec.config.node));
        let mut lost = None;
        if let State::Active(a) = &mut node.state {
            let mut events = Vec::new();
            if let Wire::Own { call, socket } = &mut a.wire {
                let mut buf = [0u8; 2048];
                // Bounded, so one busy node cannot starve the others.
                for _ in 0..50 {
                    match socket.recv(&mut buf) {
                        Ok(n) => {
                            node.spec.meters.heard();
                            self.log.received(&buf[..n]);
                            call.handle_datagram(&buf[..n], now);
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        // An unreachable port or network; let the call time out.
                        Err(_) => break,
                    }
                }
            }
            // Space the digits out so the node hears each one.
            if a.wire.is_up() && now >= a.next_digit {
                if let Some(d) = node.digits.pop_front() {
                    a.next_digit = now + Duration::from_millis(150);
                    if let Err(why) = a.wire.send_dtmf(d, now) {
                        node.digits.clear();
                        (self.report)(Update::Notice(why));
                    }
                }
            }
            match &mut a.wire {
                Wire::Own { call, .. } => {
                    call.tick(now);
                    while let Some(event) = call.poll_event() {
                        events.push(LineEvent::Call(event));
                    }
                }
                Wire::Shared(member) => {
                    while let Some(event) = member.poll_event() {
                        events.push(event);
                    }
                }
            }
            let mut newly_busy = false;
            for event in events {
                let event = match event {
                    LineEvent::Call(event) => event,
                    LineEvent::Relay(bytes) => {
                        let samples: Vec<i16> = bytes.iter().map(|&b| ulaw::decode(b)).collect();
                        node.spec.meters.rx(&samples);
                        self.audio.play_relay(id, &samples);
                        continue;
                    }
                    LineEvent::Down(why, after) => {
                        lost = Some((why, after));
                        continue;
                    }
                };
                match event {
                    Event::Answered => {
                        a.answered = true;
                        node.was_up = true;
                        node.delay = 2;
                        (self.report)(Update::Node(id, Link::Connected));
                    }
                    Event::Voice(bytes) => {
                        let samples: Vec<i16> = bytes.iter().map(|&b| ulaw::decode(b)).collect();
                        node.spec.meters.rx(&samples);
                        self.audio.play(id, &samples);
                    }
                    Event::RemoteKeyed(on) => {
                        let text = if on { "busy" } else { "clear" };
                        self.log.note(&format!("node {} {text}", node.spec.config.node));
                        node.courtesy_at =
                            (node.busy && !on && node.spec.accurate_busy).then(|| now + node.spec.courtesy_delay);
                        newly_busy |= on && !node.busy;
                        node.busy = on;
                        (self.report)(Update::Busy(id, on));
                    }
                    // "L ..." is app_rpt's list of linked nodes, sent repeatedly.
                    Event::Text(t) if t == "L" || t.starts_with("L ") || t.starts_with("!NEWKEY") => {}
                    Event::Text(t) => (self.report)(Update::Text(id, t)),
                    Event::Dtmf(d) => (self.report)(Update::Dtmf(id, d)),
                    Event::RoundTrip(time) => node.spec.meters.set_round_trip(time.as_millis() as u32),
                    Event::Ended(why) => {
                        self.log.note(&format!("Call to node {} ended: {why}", node.spec.config.node));
                        finished = Some((why, a.answered));
                    }
                }
            }
            if let Wire::Own { call, socket } = &mut a.wire {
                while let Some(datagram) = call.poll_transmit() {
                    self.log.sent(&datagram);
                    // Send errors are transient on UDP; retransmission covers them.
                    let _ = socket.send(&datagram);
                }
            }
            if newly_busy && !self.start.options.scan {
                // Keep the node in the map while deciding.
                self.nodes.insert(id, node);
                self.heard(id);
                let Some(n) = self.nodes.remove(&id) else { return };
                node = n;
            }
        }
        if let Some((why, after)) = lost {
            self.dropped(&mut node, &why, after);
        }
        if let Some((why, answered)) = finished {
            self.ended(&mut node, why, answered, now);
        }
        self.nodes.insert(id, node);
    }

    /// A shared call dropped. The seat stays for when it is made again.
    fn dropped(&mut self, node: &mut Node, why: &str, after: u64) {
        let id = node.spec.id;
        if node.busy {
            node.busy = false;
            (self.report)(Update::Busy(id, false));
        }
        node.courtesy_at = None;
        node.digits.clear();
        self.log.note(&format!("Call to node {} ended: {why}", node.spec.config.node));
        (self.report)(Update::Node(id, Link::Reconnecting(after)));
    }

    /// Tidy up after a call ends, and plan the retry.
    fn ended(&mut self, node: &mut Node, why: String, answered: bool, now: Instant) {
        let id = node.spec.id;
        if node.busy {
            node.busy = false;
            (self.report)(Update::Busy(id, false));
        }
        node.courtesy_at = None;
        node.digits.clear();
        // Stays unkeyed until the input is released and pressed again.
        if self.selected == Some(id) {
            self.gate.poll(now, false);
            if self.input && !self.denied {
                self.denied = true;
                self.audio.set_deny(self.start.options.talk_deny);
            }
        }
        // Call again if an answered call drops for any reason but our own, or
        // the network is still down. A refusal on a later attempt ends it.
        let dropped = (answered && why != "disconnected") || (node.was_up && is_lost(&why));
        // Too many logins at once, perhaps from another app: that passes.
        let dropped = dropped || why.ends_with("limit reached");
        if self.start.reconnect && dropped {
            node.state = State::Waiting(now + Duration::from_secs(node.delay));
            (self.report)(Update::Node(id, Link::Reconnecting(node.delay)));
            node.delay = (node.delay * 2).min(30);
        } else {
            node.state = State::Ended;
            (self.report)(Update::Node(id, Link::Ended(why)));
        }
    }

    /// End one node's call.
    fn disconnect(&mut self, id: u32, now: Instant) {
        if self.sending.as_ref().is_some_and(|s| s.node == id) {
            self.gate.poll(now, false);
            self.unkey(now);
        }
        if let Some(mut node) = self.nodes.remove(&id) {
            if let State::Active(a) = &mut node.state {
                a.wire.hangup(now, &mut self.log);
            }
            self.audio.remove(id);
            if node.busy {
                (self.report)(Update::Busy(id, false));
            }
        }
    }

    /// Unkey, end every call and stop.
    fn quit(&mut self, now: Instant) {
        self.release();
        let ids: Vec<u32> = self.nodes.keys().copied().collect();
        for id in ids {
            self.disconnect(id, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_nodes_are_ducked_except_while_scanning() {
        let mut o = Options::default();
        assert_eq!(level(&o, Some(1), 1), 1.0);
        assert!((level(&o, Some(1), 2) - 0.501).abs() < 0.001);
        o.scan = true;
        assert_eq!(level(&o, Some(1), 2), 1.0);
        (o.scan, o.duck_db) = (false, 0.0);
        assert_eq!(level(&o, Some(1), 2), 1.0);
    }

    #[test]
    fn transmit_mutes_all_by_default_or_only_the_keyed_node() {
        assert!(Options::default().mute_all);
        assert!(!muted_by_transmit(None, 1, true));
        assert!(muted_by_transmit(Some(1), 1, true) && muted_by_transmit(Some(1), 2, true));
        assert!(muted_by_transmit(Some(1), 1, false) && !muted_by_transmit(Some(1), 2, false));
    }

    #[test]
    fn one_node_on_screen_means_one_node_heard() {
        let mut options = Options::default();
        assert!(passes(&options, Some(1), None, 2));
        options.solo = true;
        assert!(passes(&options, Some(1), None, 1));
        assert!(!passes(&options, Some(1), None, 2));
        options.scan = true;
        assert!(passes(&options, Some(1), Some(2), 2));
        assert!(!passes(&options, Some(1), Some(2), 1));
    }

    #[test]
    fn courtesy_tone_is_for_the_active_node_unless_asked_otherwise() {
        let mut options = Options::default();
        assert!(wants_courtesy(&options, Some(1), 1));
        assert!(!wants_courtesy(&options, Some(1), 2));
        options.courtesy_active_only = false;
        assert!(wants_courtesy(&options, Some(1), 2));
        options.courtesy = false;
        assert!(!wants_courtesy(&options, Some(1), 1));
    }
}
