// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! One outgoing call: setup, reliability, audio, keying and DTMF.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::wire::{self, control, iax, ie, Full, Packet};

const RETRY_FIRST: Duration = Duration::from_millis(500);
const RETRY_LIMIT: u32 = 6;
const PING_EVERY: Duration = Duration::from_secs(5);
const DEAD_AFTER: Duration = Duration::from_secs(30);
/// With explicit keying the node drops us after 10 s without a repeated key.
const KEY_REPEAT: Duration = Duration::from_secs(2);
const NEWKEY: &str = "!NEWKEY!";
/// A gap this long in received audio means the node has stopped sending.
const VOICE_GAP: Duration = Duration::from_millis(300);

/// The login and node for one call.
#[derive(Debug, Clone)]
pub struct Config {
    pub username: String,
    pub secret: String,
    /// Extension to dial, which on AllStarLink is the node number.
    pub node: String,
    /// Dialplan context; `None` lets the server's account setting decide.
    pub context: Option<String>,
    /// Ask app_rpt to signal real traffic with RADIO_KEY, and repeat our own.
    pub explicit_key: bool,
}

/// News from a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The call is up and audio, keying and DTMF may be sent.
    Answered,
    /// Received mu-law audio.
    Voice(Vec<u8>),
    /// The node started (`true`) or stopped sending someone else's audio.
    /// Reported only when it changes.
    RemoteKeyed(bool),
    Text(String),
    Dtmf(char),
    /// Time for a ping to the server and back.
    RoundTrip(Duration),
    Ended(String),
}

/// How far a call has got.
#[derive(PartialEq, Eq, Clone, Copy)]
enum State {
    Setup,
    Up,
    Ended,
}

/// A frame sent and not yet acknowledged.
struct Pending {
    frame: Full,
    due: Instant,
    tries: u32,
}

/// One IAX2 call. It does no I/O: datagrams go in and come out.
pub struct Call {
    cfg: Config,
    local: u16,
    remote: u16,
    state: State,
    started: Instant,
    last_heard: Instant,
    next_ping: Instant,
    oseq: u8,
    iseq: u8,
    unacked: VecDeque<Pending>,
    out: VecDeque<Vec<u8>>,
    events: VecDeque<Event>,
    keyed: bool,
    last_ts: u32,
    /// Timestamp of the last audio frame sent; `None` forces a full frame.
    voice_ts: Option<u32>,
    busy: bool,
    /// Once the node has sent RADIO_KEY, it alone decides `busy`.
    sends_radio_key: bool,
    last_voice: Option<Instant>,
    next_key_repeat: Instant,
}

impl Call {
    /// `local` is our call number (1..=32767).
    pub fn new(cfg: Config, local: u16, now: Instant) -> Self {
        let mut call = Call {
            cfg,
            local: local.clamp(1, 0x7FFF),
            remote: 0,
            state: State::Setup,
            started: now,
            last_heard: now,
            next_ping: now + PING_EVERY,
            oseq: 0,
            iseq: 0,
            unacked: VecDeque::new(),
            out: VecDeque::new(),
            events: VecDeque::new(),
            keyed: false,
            last_ts: 0,
            voice_ts: None,
            busy: false,
            sends_radio_key: false,
            last_voice: None,
            next_key_repeat: now,
        };
        call.send_new(&[], now);
        call
    }

    /// Whether the call has been answered and is still up.
    pub fn is_up(&self) -> bool {
        self.state == State::Up
    }

    /// Whether the call is over.
    pub fn is_ended(&self) -> bool {
        self.state == State::Ended
    }

    /// Whether we are keyed.
    pub fn is_keyed(&self) -> bool {
        self.keyed
    }

    /// The next datagram to send.
    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        self.out.pop_front()
    }

    /// The next event.
    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    /// Key or unkey the node. Does nothing unless the call is up.
    pub fn set_keyed(&mut self, keyed: bool, now: Instant) {
        if !self.is_up() || keyed == self.keyed {
            return;
        }
        self.keyed = keyed;
        self.voice_ts = None;
        self.next_key_repeat = now + KEY_REPEAT;
        let sub = if keyed { control::RADIO_KEY } else { control::RADIO_UNKEY };
        self.send(wire::CONTROL, sub, Vec::new(), now);
    }

    /// Send one DTMF digit. Returns whether it could be sent.
    pub fn send_dtmf(&mut self, digit: char, now: Instant) -> bool {
        let digit = digit.to_ascii_uppercase();
        if !self.is_up() || !"0123456789*#ABCD".contains(digit) {
            return false;
        }
        self.send(wire::DTMF, digit as u8, Vec::new(), now);
        true
    }

    /// Send one 20 ms mu-law frame. Audio is dropped unless keyed, so nothing
    /// reaches the node without a key.
    pub fn send_voice(&mut self, ulaw: &[u8], now: Instant) {
        if !self.keyed || !self.is_up() {
            return;
        }
        let clock = self.elapsed_ms(now);
        match self.voice_ts {
            // Mini frames carry only 16 bits; send a full frame on rollover.
            Some(prev) if (prev + 20) >> 16 == prev >> 16 => {
                let ts = prev + 20;
                self.voice_ts = Some(ts);
                self.last_ts = self.last_ts.max(ts);
                self.out.push_back(wire::encode_mini(self.local, ts as u16, ulaw));
            }
            prev => {
                let ts = clock.max(prev.map_or(0, |p| p + 20)).max(self.last_ts + 1);
                self.voice_ts = Some(ts);
                self.send_at(ts, wire::VOICE, wire::FORMAT_ULAW as u8, ulaw.to_vec(), now);
            }
        }
    }

    /// End the call.
    pub fn hangup(&mut self, now: Instant) {
        if self.is_ended() {
            return;
        }
        self.set_keyed(false, now);
        if self.remote != 0 {
            let mut body = Vec::new();
            wire::push_ie(&mut body, ie::CAUSE, b"Client disconnect");
            self.send(wire::IAX, iax::HANGUP, body, now);
        }
        self.end("disconnected");
    }

    /// Run timers. Call this at least every 100 ms.
    pub fn tick(&mut self, now: Instant) {
        if self.is_ended() {
            return;
        }
        if now.duration_since(self.last_heard) > DEAD_AFTER {
            return self.end("no response from server");
        }
        if !self.sends_radio_key && self.last_voice.is_some_and(|t| now.duration_since(t) > VOICE_GAP) {
            self.last_voice = None;
            self.set_busy(false);
        }
        if self.cfg.explicit_key && self.keyed && self.is_up() && now >= self.next_key_repeat {
            self.next_key_repeat = now + KEY_REPEAT;
            self.send(wire::CONTROL, control::RADIO_KEY, Vec::new(), now);
        }
        let mut lost = false;
        for p in self.unacked.iter_mut().filter(|p| now >= p.due) {
            p.tries += 1;
            if p.tries > RETRY_LIMIT {
                lost = true;
                break;
            }
            p.due = now + RETRY_FIRST * (1 << p.tries.min(3));
            p.frame.retransmit = true;
            p.frame.iseq = self.iseq;
            self.out.push_back(p.frame.encode());
        }
        if lost {
            return self.end("server stopped acknowledging");
        }
        if self.is_up() && now >= self.next_ping {
            self.next_ping = now + PING_EVERY;
            self.send(wire::IAX, iax::PING, Vec::new(), now);
        }
    }

    /// Take in a datagram from the server.
    pub fn handle_datagram(&mut self, datagram: &[u8], now: Instant) {
        if self.is_ended() {
            return;
        }
        match wire::decode(datagram) {
            Some(Packet::Mini { src_call, payload, .. }) => {
                if src_call == self.remote && self.is_up() {
                    self.last_heard = now;
                    self.heard_voice(payload, now);
                }
            }
            Some(Packet::Full(f)) => self.handle_full(f, now),
            None => {}
        }
    }

    /// Act on a full frame for this call.
    fn handle_full(&mut self, f: Full, now: Instant) {
        if f.dst_call != self.local || (self.remote != 0 && f.src_call != self.remote) {
            return;
        }
        self.last_heard = now;

        // The server asks us to prove our address before it keeps any state.
        if f.kind == wire::IAX && f.subclass == iax::CALLTOKEN {
            if self.state == State::Setup && self.remote == 0 {
                if let Some(token) = wire::find_ie(&f.body, ie::CALLTOKEN) {
                    self.oseq = 0;
                    self.iseq = 0;
                    self.unacked.clear();
                    self.send_new(token, now);
                }
            }
            return;
        }
        self.remote = f.src_call;

        // `iseq` is the next frame the server wants: everything before is done.
        let next = f.iseq;
        self.unacked.retain(|p| next.wrapping_sub(p.frame.oseq).wrapping_sub(1) >= 128);

        if f.kind == wire::IAX {
            match f.subclass {
                iax::ACK => return,
                iax::INVAL => return self.end("server says the call is invalid"),
                iax::VNAK => {
                    for p in &mut self.unacked {
                        p.frame.retransmit = true;
                        self.out.push_back(p.frame.encode());
                    }
                    return;
                }
                _ => {}
            }
        }

        if f.oseq != self.iseq {
            if self.iseq.wrapping_sub(f.oseq) < 128 {
                self.ack(f.timestamp); // a repeat: our ACK was lost
            } else {
                self.send_unsequenced(f.timestamp, iax::VNAK); // a gap
            }
            return;
        }
        self.iseq = self.iseq.wrapping_add(1);
        self.ack(f.timestamp);

        match (f.kind, f.subclass) {
            (wire::IAX, iax::AUTHREQ) => self.answer_auth(&f.body, now),
            (wire::IAX, iax::ACCEPT) => {
                let format = wire::find_ie(&f.body, ie::FORMAT).and_then(|d| d.try_into().ok()).map(u32::from_be_bytes);
                if format.is_some_and(|v| v != wire::FORMAT_ULAW) {
                    self.hangup(now);
                }
            }
            (wire::IAX, iax::PING) => self.send_at(f.timestamp, wire::IAX, iax::PONG, Vec::new(), now),
            (wire::IAX, iax::PONG) => {
                // A pong carries the timestamp of our ping.
                let ms = self.elapsed_ms(now).saturating_sub(f.timestamp);
                self.events.push_back(Event::RoundTrip(Duration::from_millis(ms.into())));
            }
            (wire::IAX, iax::LAGRQ) => self.send_at(f.timestamp, wire::IAX, iax::LAGRP, Vec::new(), now),
            (wire::IAX, iax::REJECT) | (wire::IAX, iax::HANGUP) => {
                let cause = wire::find_ie(&f.body, ie::CAUSE)
                    .map(|d| String::from_utf8_lossy(d).into_owned())
                    .unwrap_or_else(|| "server ended the call".into());
                self.end(&cause);
            }
            (wire::CONTROL, control::ANSWER) => {
                if self.state == State::Setup {
                    self.state = State::Up;
                    // Measure the link soon after connecting.
                    self.next_ping = now + Duration::from_secs(1);
                    self.events.push_back(Event::Answered);
                    if self.cfg.explicit_key {
                        // Audio is continuous on such a link, so never infer
                        // traffic from it.
                        self.sends_radio_key = true;
                        // Ask for the state to be repeated. Accepted only in
                        // the first 2 s.
                        let text = format!("{NEWKEY}\0").into_bytes();
                        self.send(wire::TEXT, 0, text, now);
                    }
                }
            }
            (wire::CONTROL, control::HANGUP | control::BUSY | control::CONGESTION) => self.end("node unavailable"),
            (wire::CONTROL, control::RADIO_KEY) => {
                self.sends_radio_key = true;
                self.set_busy(true);
            }
            (wire::CONTROL, control::RADIO_UNKEY) => {
                self.last_voice = None;
                self.set_busy(false);
            }
            (wire::VOICE, _) => self.heard_voice(f.body, now),
            (wire::DTMF, digit) => self.events.push_back(Event::Dtmf(digit as char)),
            // app_rpt offers "!NEWKEY1!" here. Never echo it: that would switch
            // the node to keying on audio and ignoring RADIO_KEY.
            (wire::TEXT, _) => {
                let text = String::from_utf8_lossy(&f.body).trim_end_matches('\0').to_string();
                if self.cfg.explicit_key && text == NEWKEY {
                    self.set_busy(false);
                }
                self.events.push_back(Event::Text(text));
            }
            _ => {}
        }
    }

    /// app_rpt links that key on audio never send RADIO_KEY, only audio while
    /// someone is talking. Two frames close together count, so that the single
    /// frame it sends after unkeying does not.
    fn heard_voice(&mut self, payload: Vec<u8>, now: Instant) {
        if !self.sends_radio_key {
            if self.last_voice.is_some_and(|t| now.duration_since(t) <= VOICE_GAP) {
                self.set_busy(true);
            }
            self.last_voice = Some(now);
        }
        self.events.push_back(Event::Voice(payload));
    }

    /// Note the node's own keying, reporting changes.
    fn set_busy(&mut self, busy: bool) {
        if busy != self.busy {
            self.busy = busy;
            self.events.push_back(Event::RemoteKeyed(busy));
        }
    }

    /// Answer the server's password challenge.
    fn answer_auth(&mut self, body: &[u8], now: Instant) {
        let Some(challenge) = wire::find_ie(body, ie::CHALLENGE) else {
            return self.end("server asked for an unsupported login method");
        };
        let mut input = challenge.to_vec();
        input.extend_from_slice(self.cfg.secret.as_bytes());
        let digest = format!("{:x}", md5::compute(input));
        let mut reply = Vec::new();
        wire::push_ie(&mut reply, ie::MD5_RESULT, digest.as_bytes());
        self.send(wire::IAX, iax::AUTHREP, reply, now);
    }

    /// Ask for the call, with the server's call token if it gave one.
    fn send_new(&mut self, token: &[u8], now: Instant) {
        let mut b = Vec::new();
        wire::push_ie(&mut b, ie::VERSION, &2u16.to_be_bytes());
        wire::push_ie(&mut b, ie::CALLED_NUMBER, self.cfg.node.as_bytes());
        if let Some(context) = &self.cfg.context {
            wire::push_ie(&mut b, ie::CALLED_CONTEXT, context.as_bytes());
        }
        wire::push_ie(&mut b, ie::USERNAME, self.cfg.username.as_bytes());
        let (number, name) = if self.cfg.explicit_key {
            // app_rpt names a caller numbered "0" after its caller ID name (8
            // characters at most). A leading 0 there lets the link use
            // RADIO_KEY; a name starting with a letter is keyed by audio only.
            ("0".to_string(), format!("0{}", self.cfg.username).chars().take(8).collect())
        } else {
            (self.cfg.username.clone(), self.cfg.username.clone())
        };
        wire::push_ie(&mut b, ie::CALLING_NUMBER, number.as_bytes());
        wire::push_ie(&mut b, ie::CALLING_NAME, name.as_bytes());
        wire::push_ie(&mut b, ie::FORMAT, &wire::FORMAT_ULAW.to_be_bytes());
        wire::push_ie(&mut b, ie::CAPABILITY, &wire::FORMAT_ULAW.to_be_bytes());
        wire::push_ie(&mut b, ie::CALLTOKEN, token);
        self.send(wire::IAX, iax::NEW, b, now);
    }

    /// Milliseconds since the call began, as frames are stamped.
    fn elapsed_ms(&self, now: Instant) -> u32 {
        now.duration_since(self.started).as_millis() as u32
    }

    /// Send a frame that must be acknowledged.
    fn send(&mut self, kind: u8, subclass: u8, body: Vec<u8>, now: Instant) {
        let ts = self.elapsed_ms(now).max(self.last_ts + 1);
        self.send_at(ts, kind, subclass, body, now);
    }

    /// Send a frame that the server must acknowledge.
    fn send_at(&mut self, timestamp: u32, kind: u8, subclass: u8, body: Vec<u8>, now: Instant) {
        self.last_ts = self.last_ts.max(timestamp);
        let frame = Full {
            src_call: self.local,
            dst_call: self.remote,
            retransmit: false,
            timestamp,
            oseq: self.oseq,
            iseq: self.iseq,
            kind,
            subclass,
            body,
        };
        self.oseq = self.oseq.wrapping_add(1);
        self.out.push_back(frame.encode());
        self.unacked.push_back(Pending { frame, due: now + RETRY_FIRST, tries: 0 });
    }

    /// Acknowledge a frame.
    fn ack(&mut self, timestamp: u32) {
        self.send_unsequenced(timestamp, iax::ACK);
    }

    /// Send a frame that is not retried.
    fn send_unsequenced(&mut self, timestamp: u32, subclass: u8) {
        let frame = Full {
            src_call: self.local,
            dst_call: self.remote,
            retransmit: false,
            timestamp,
            oseq: self.oseq,
            iseq: self.iseq,
            kind: wire::IAX,
            subclass,
            body: Vec::new(),
        };
        self.out.push_back(frame.encode());
    }

    /// Finish the call, saying why.
    fn end(&mut self, reason: &str) {
        if self.state != State::Ended {
            self.state = State::Ended;
            self.keyed = false;
            self.unacked.clear();
            self.events.push_back(Event::Ended(reason.to_string()));
        }
    }
}
