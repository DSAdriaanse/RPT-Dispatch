// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! One call to each node, shared by everyone on the gateway.
//!
//! The node sees a single caller. Members come and go, hear what it sends, and
//! take turns talking. It will not send a talker's audio back down the same
//! call, so the other members are given it here.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::net::{ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use asld_core::{Call, Config, Event};

/// A talker who goes this long without a sign of life is unkeyed.
const TALKER_SILENT: Duration = Duration::from_secs(2);
/// One person's DTMF keeps others' digits out of it for this long.
const DIGITS_HELD: Duration = Duration::from_secs(3);

/// The node to call.
#[derive(Debug, Clone)]
pub struct TrunkSpec {
    pub host: String,
    pub port: u16,
    pub config: Config,
}

type Key = (String, u16, String, String, String);

impl TrunkSpec {
    /// What makes two calls the same: server, login and node.
    fn key(&self) -> Key {
        let c = &self.config;
        (self.host.clone(), self.port, c.username.clone(), c.secret.clone(), c.node.clone())
    }
}

/// What a member is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineEvent {
    Call(Event),
    /// Another member's voice. It is not part of what the node sends, so it
    /// is queued apart and mixed with it.
    Relay(Vec<u8>),
    /// The call dropped; it is made again after this many seconds.
    Down(String, u64),
}

/// A shared call and its socket.
struct Active {
    call: Call,
    socket: UdpSocket,
    answered: bool,
}

/// One user's place on a shared call.
struct Seat {
    name: String,
    events: Sender<LineEvent>,
}

/// One shared call and everyone on it.
struct Trunk {
    spec: TrunkSpec,
    /// Stays up with nobody on it.
    kept: bool,
    call: Option<Active>,
    retry_at: Instant,
    delay: u64,
    /// The node is sending someone's audio.
    busy: bool,
    seats: BTreeMap<u64, Seat>,
    /// Who may transmit, and when they last showed they were there.
    talker: Option<(u64, Instant)>,
    keyed: bool,
    digits: Option<(u64, Instant)>,
    /// The talker's audio as sent, for finding faults; a minute at most.
    sent: Vec<u8>,
    /// When a voice frame last left, and the longest wait between two.
    last_voice: Option<Instant>,
    longest_gap: Duration,
}

impl Trunk {
    /// A trunk with no call yet.
    fn new(spec: TrunkSpec, now: Instant) -> Trunk {
        Trunk {
            spec,
            kept: false,
            call: None,
            retry_at: now,
            delay: 2,
            busy: false,
            seats: BTreeMap::new(),
            talker: None,
            keyed: false,
            digits: None,
            sent: Vec::new(),
            last_voice: None,
            longest_gap: Duration::ZERO,
        }
    }

    /// Whether the call is up.
    fn up(&self) -> bool {
        self.call.as_ref().is_some_and(|a| a.call.is_up())
    }

    /// Tell every seat, except perhaps one.
    fn tell(&self, event: &LineEvent, except: Option<u64>) {
        for (_, seat) in self.seats.iter().filter(|(&id, _)| Some(id) != except) {
            let _ = seat.events.send(event.clone());
        }
    }

    /// Key the call, if this seat has the floor.
    fn set_keyed(&mut self, id: u64, keyed: bool, now: Instant) {
        if self.talker.is_none_or(|(holder, _)| holder != id) || self.keyed == keyed {
            return;
        }
        let Some(active) = self.call.as_mut().filter(|a| a.call.is_up()) else { return };
        active.call.set_keyed(keyed, now);
        if keyed {
            (self.sent, self.last_voice, self.longest_gap) = (Vec::new(), None, Duration::ZERO);
        }
        self.keyed = keyed;
        // The others hear the talker as traffic on the node.
        self.tell(&LineEvent::Call(Event::RemoteKeyed(keyed || self.busy)), Some(id));
    }

    /// Release the floor if this seat holds it.
    fn give_up_floor(&mut self, id: u64, now: Instant) {
        if self.talker.is_some_and(|(holder, _)| holder == id) {
            self.set_keyed(id, false, now);
            self.talker = None;
        }
    }

    /// End the call.
    fn hangup(&mut self, now: Instant) {
        if let Some(mut active) = self.call.take() {
            active.call.hangup(now);
            flush(&mut active);
        }
        (self.keyed, self.busy) = (false, false);
    }

    /// The call ended without our asking.
    fn lost(&mut self, why: String, now: Instant) {
        self.call = None;
        (self.keyed, self.busy, self.talker) = (false, false, None);
        self.retry_at = now + Duration::from_secs(self.delay);
        self.tell(&LineEvent::Down(why, self.delay), None);
        self.delay = (self.delay * 2).min(60);
    }
}

/// Send what is waiting; `true` if any of it was voice.
fn flush(active: &mut Active) -> bool {
    let mut voice = false;
    while let Some(datagram) = active.call.poll_transmit() {
        // A short header without the top bit, then 20 ms of mu-law.
        voice |= datagram.len() == 164 && datagram[0] & 0x80 == 0;
        // Send errors are transient on UDP; retransmission covers them.
        let _ = active.socket.send(&datagram);
    }
    voice
}

/// Place the call to the node.
fn dial(spec: &TrunkSpec, number: u16, now: Instant) -> Result<Active, String> {
    let server = (spec.host.as_str(), spec.port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot find the server: {e}"))?
        .next()
        .ok_or("host not found")?;
    let socket = UdpSocket::bind(if server.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })
        .and_then(|s| s.connect(server).map(|_| s))
        .and_then(|s| s.set_nonblocking(true).map(|_| s))
        .map_err(|e| format!("network error: {e}"))?;
    Ok(Active { call: Call::new(spec.config.clone(), number, now), socket, answered: false })
}

/// Every shared call.
#[derive(Default)]
struct State {
    trunks: BTreeMap<Key, Trunk>,
    /// Nodes not to be called, whoever is waiting.
    held: BTreeSet<Key>,
    next_seat: u64,
    next_call: u16,
}

impl State {
    /// Dial, retry, read and time out the calls.
    fn service(&mut self, now: Instant) {
        // One login at a time per server: Asterisk can limit how many it will
        // have waiting for one user.
        let mut waiting: Vec<(String, u16)> = self
            .trunks
            .values()
            .filter(|t| t.call.as_ref().is_some_and(|a| !a.answered))
            .map(|t| (t.spec.host.clone(), t.spec.port))
            .collect();
        self.trunks.retain(|_, t| {
            let wanted = t.kept || !t.seats.is_empty();
            if !wanted {
                t.hangup(now);
            }
            wanted
        });
        for (key, trunk) in self.trunks.iter_mut() {
            let place = (trunk.spec.host.clone(), trunk.spec.port);
            if trunk.call.is_none() && now >= trunk.retry_at && !waiting.contains(&place) && !self.held.contains(key) {
                self.next_call = self.next_call % 0x7FFE + 1;
                match dial(&trunk.spec, self.next_call, now) {
                    Ok(active) => {
                        trunk.call = Some(active);
                        waiting.push(place);
                    }
                    Err(why) => trunk.lost(why, now),
                }
            }
            if trunk.talker.is_some_and(|(_, seen)| now.duration_since(seen) > TALKER_SILENT) {
                let id = trunk.talker.map(|(id, _)| id).unwrap_or_default();
                trunk.give_up_floor(id, now);
            }
            let Some(active) = trunk.call.as_mut() else { continue };
            let mut buffer = [0u8; 2048];
            // Bounded, so one busy node cannot starve the others.
            for _ in 0..50 {
                match active.socket.recv(&mut buffer) {
                    Ok(n) => active.call.handle_datagram(&buffer[..n], now),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    // An unreachable port or network; let the call time out.
                    Err(_) => break,
                }
            }
            active.call.tick(now);
            let mut events = Vec::new();
            while let Some(event) = active.call.poll_event() {
                events.push(event);
            }
            if flush(active) {
                if let Some(last) = trunk.last_voice.filter(|_| trunk.keyed) {
                    trunk.longest_gap = trunk.longest_gap.max(now.duration_since(last));
                }
                trunk.last_voice = Some(now);
            }
            for event in events {
                match event {
                    Event::Ended(why) => trunk.lost(why, now),
                    Event::Answered => {
                        if let Some(active) = trunk.call.as_mut() {
                            active.answered = true;
                        }
                        trunk.delay = 2;
                        trunk.tell(&LineEvent::Call(Event::Answered), None);
                    }
                    Event::RemoteKeyed(on) => {
                        trunk.busy = on;
                        let talker = trunk.talker.filter(|_| trunk.keyed).map(|(id, _)| id);
                        // While a member talks, the others stay busy.
                        for (&id, seat) in &trunk.seats {
                            let other_talking = talker.is_some_and(|t| t != id);
                            let _ = seat.events.send(LineEvent::Call(Event::RemoteKeyed(on || other_talking)));
                        }
                    }
                    other => trunk.tell(&LineEvent::Call(other), None),
                }
            }
        }
    }
}

/// Every shared call. Clones share them; they end when the last is dropped.
#[derive(Clone)]
pub struct Trunks(Arc<Mutex<State>>);

impl Default for Trunks {
    fn default() -> Self {
        let state = Arc::new(Mutex::new(State { next_call: 1, ..State::default() }));
        let weak = Arc::downgrade(&state);
        std::thread::spawn(move || run(weak));
        Trunks(state)
    }
}

/// The thread that runs the calls while anything still wants them.
fn run(state: Weak<Mutex<State>>) {
    while let Some(state) = state.upgrade() {
        state.lock().unwrap().service(Instant::now());
        drop(state);
        std::thread::sleep(Duration::from_millis(4));
    }
}

impl Trunks {
    /// The nodes to stay connected to whether or not anyone is listening.
    pub fn keep(&self, specs: Vec<TrunkSpec>) {
        let now = Instant::now();
        let mut state = self.0.lock().unwrap();
        state.trunks.values_mut().for_each(|t| t.kept = false);
        for spec in specs {
            state.trunks.entry(spec.key()).or_insert_with(|| Trunk::new(spec, now)).kept = true;
        }
    }

    /// Hang up these nodes and do not call them until they are left out.
    pub fn hold(&self, specs: Vec<TrunkSpec>) {
        let now = Instant::now();
        let mut state = self.0.lock().unwrap();
        state.held = specs.iter().map(TrunkSpec::key).collect();
        let held = state.held.clone();
        for (_, trunk) in state.trunks.iter_mut().filter(|(key, _)| held.contains(key)) {
            if trunk.call.is_some() {
                trunk.hangup(now);
                trunk.talker = None;
                trunk.tell(&LineEvent::Down("disconnected by an administrator".into(), 0), None);
            }
            (trunk.retry_at, trunk.delay) = (now, 2);
        }
    }

    /// Hang up every call, before the program ends.
    pub fn shutdown(&self) {
        let now = Instant::now();
        let mut state = self.0.lock().unwrap();
        state.trunks.values_mut().for_each(|t| t.hangup(now));
        state.trunks.clear();
    }

    /// What the last transmission on a node sent, and the longest wait between
    /// its frames.
    pub fn last_sent(&self, spec: &TrunkSpec) -> (Vec<u8>, Duration) {
        let state = self.0.lock().unwrap();
        state.trunks.get(&spec.key()).map(|t| (t.sent.clone(), t.longest_gap)).unwrap_or_default()
    }

    /// Take a seat on the call to a node, making the call if need be.
    pub fn join(&self, spec: TrunkSpec, name: &str) -> Member {
        let (events, receiver) = mpsc::channel();
        let mut state = self.0.lock().unwrap();
        state.next_seat += 1;
        let id = state.next_seat;
        let key = spec.key();
        let trunk = state.trunks.entry(key.clone()).or_insert_with(|| Trunk::new(spec, Instant::now()));
        if trunk.up() {
            let _ = events.send(LineEvent::Call(Event::Answered));
            let _ = events.send(LineEvent::Call(Event::RemoteKeyed(trunk.busy || trunk.keyed)));
        }
        trunk.seats.insert(id, Seat { name: name.to_string(), events });
        Member { state: self.0.clone(), key, id, events: receiver }
    }

    /// Each call's node, whether it is up, and how many are on it.
    pub fn status(&self) -> Vec<(String, bool, usize)> {
        let state = self.0.lock().unwrap();
        state.trunks.values().map(|t| (t.spec.config.node.clone(), t.up(), t.seats.len())).collect()
    }
}

/// One person's place on a shared call. Dropping it leaves.
pub struct Member {
    state: Arc<Mutex<State>>,
    key: Key,
    id: u64,
    events: Receiver<LineEvent>,
}

impl Member {
    /// Run something against this seat's trunk.
    fn with<T: Default>(&self, run: impl FnOnce(&mut Trunk, u64) -> T) -> T {
        let mut state = self.state.lock().unwrap();
        state.trunks.get_mut(&self.key).map(|t| run(t, self.id)).unwrap_or_default()
    }

    /// The next piece of news for this seat.
    pub fn poll_event(&self) -> Option<LineEvent> {
        self.events.try_recv().ok()
    }

    /// Whether the shared call is up.
    pub fn is_up(&self) -> bool {
        self.with(|t, _| t.up())
    }

    /// Who else is talking or about to.
    pub fn other_talker(&self) -> Option<String> {
        let state = self.state.lock().unwrap();
        let trunk = state.trunks.get(&self.key)?;
        let (holder, _) = trunk.talker.filter(|&(holder, _)| holder != self.id)?;
        trunk.seats.get(&holder).map(|s| s.name.clone())
    }

    /// Ask to be the one who talks. The error is who has it.
    pub fn claim(&self) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let Some(trunk) = state.trunks.get_mut(&self.key) else { return Ok(()) };
        match trunk.talker {
            Some((holder, _)) if holder != self.id => {
                Err(trunk.seats.get(&holder).map(|s| s.name.clone()).unwrap_or_default())
            }
            _ => {
                trunk.talker = Some((self.id, Instant::now()));
                Ok(())
            }
        }
    }

    /// Unkey and let someone else talk.
    pub fn unclaim(&self) {
        self.with(|t, id| t.give_up_floor(id, Instant::now()));
    }

    /// Say the talker is still there.
    pub fn alive(&self) {
        self.with(|t, id| {
            if let Some((_, seen)) = t.talker.as_mut().filter(|(holder, _)| *holder == id) {
                *seen = Instant::now();
            }
        });
    }

    /// Key or unkey, if this seat may.
    pub fn set_keyed(&self, keyed: bool) {
        self.with(|t, id| t.set_keyed(id, keyed, Instant::now()));
    }

    /// Send audio, if this seat is the one keyed.
    pub fn send_voice(&self, ulaw: &[u8]) {
        self.with(|t, id| {
            if !t.keyed || t.talker.is_none_or(|(holder, _)| holder != id) {
                return;
            }
            if let Some(active) = t.call.as_mut() {
                active.call.send_voice(ulaw, Instant::now());
            }
            if t.sent.len() < 8000 * 60 {
                t.sent.extend_from_slice(ulaw);
            }
            t.tell(&LineEvent::Relay(ulaw.to_vec()), Some(id));
        });
    }

    /// Send a digit, unless someone else is part way through theirs.
    pub fn send_dtmf(&self, digit: char) -> Result<(), &'static str> {
        let mut state = self.state.lock().unwrap();
        let Some(trunk) = state.trunks.get_mut(&self.key) else { return Ok(()) };
        let now = Instant::now();
        if trunk.digits.is_some_and(|(who, at)| who != self.id && now.duration_since(at) < DIGITS_HELD) {
            return Err("Someone else is sending DTMF; try again");
        }
        let Some(active) = trunk.call.as_mut() else { return Ok(()) };
        if !active.call.send_dtmf(digit, now) {
            return Err("Not a DTMF digit");
        }
        trunk.digits = Some((self.id, now));
        Ok(())
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        self.with(|t, id| {
            t.give_up_floor(id, Instant::now());
            t.seats.remove(&id);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> TrunkSpec {
        let config = Config {
            username: "gw".into(),
            secret: "test".into(),
            node: "401".into(),
            context: None,
            explicit_key: true,
        };
        TrunkSpec { host: "127.0.0.1".into(), port: 9, config }
    }

    #[test]
    fn one_call_per_node_and_one_talker() {
        let trunks = Trunks::default();
        let (a, b) = (trunks.join(spec(), "alice"), trunks.join(spec(), "bob"));
        assert_eq!(trunks.status(), [("401".to_string(), false, 2)]);
        assert_eq!(a.claim(), Ok(()));
        assert_eq!(b.claim(), Err("alice".to_string()));
        assert_eq!(b.other_talker(), Some("alice".to_string()));
        assert_eq!(a.other_talker(), None);
        a.unclaim();
        assert_eq!(b.claim(), Ok(()));
        // A held node is not called.
        trunks.hold(vec![spec()]);
        assert_eq!(trunks.status(), [("401".to_string(), false, 2)]);
        // Leaving gives up the floor.
        drop(b);
        assert_eq!(a.claim(), Ok(()));
    }
}
