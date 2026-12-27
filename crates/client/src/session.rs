//! One node connection, run on its own thread. A front end sends [`Command`]s
//! and reads [`Update`]s.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::{ToSocketAddrs, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use asld_core::{ulaw, Call, Config, Event};

use crate::audio::Audio;
use crate::gate::Gate;
use crate::log::Log;
use crate::meters::Meters;

#[derive(Debug, Clone)]
pub struct Params {
    pub host: String,
    pub port: u16,
    pub config: Config,
    pub mic: Option<String>,
    pub speaker: Option<String>,
    pub volume: f32,
    /// Transmit a 1 kHz test tone instead of the microphone.
    pub tone: bool,
    pub log: Option<PathBuf>,
    pub timeout: Duration,
    /// Play a local tone when a received transmission ends.
    pub courtesy: bool,
    /// Call again if an established connection is lost.
    pub reconnect: bool,
}

#[derive(Debug, Clone)]
pub enum Command {
    /// Push-to-talk is down; see [`Gate::press`].
    Press(Option<Duration>),
    Release,
    /// Key if unkeyed, unkey if keyed.
    Toggle,
    Dtmf(String),
    /// Add a line to the diagnostic log.
    Note(String),
    Volume(f32),
    Courtesy(bool),
    Hangup,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    Connecting,
    Connected,
    /// The connection was lost; calling again after this many seconds.
    Reconnecting(u64),
    Transmit(bool),
    TimedOut,
    Busy(bool),
    Text(String),
    Dtmf(char),
    Notice(String),
    /// The session is over.
    Ended(String),
}

pub struct Session {
    commands: Sender<Command>,
    pub updates: Receiver<Update>,
    pub meters: Arc<Meters>,
    done: Receiver<()>,
}

impl Session {
    /// `wake` is called after each update, so a front end can redraw.
    pub fn start(params: Params, wake: impl Fn() + Send + 'static) -> Session {
        let (commands, command_rx) = mpsc::channel();
        let (update_tx, updates) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        let meters = Arc::new(Meters::default());
        let shared = meters.clone();
        std::thread::spawn(move || {
            let report = move |u: Update| {
                let _ = update_tx.send(u);
                wake();
            };
            let reason = run(params, command_rx, &report, shared);
            report(Update::Ended(reason));
            let _ = done_tx.send(());
        });
        Session { commands, updates, meters, done }
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

impl Drop for Session {
    /// Give the call a moment to hang up.
    fn drop(&mut self) {
        self.send(Command::Hangup);
        let _ = self.done.recv_timeout(Duration::from_millis(500));
    }
}

/// Endings that mean the network failed, not that the server refused us.
fn is_lost(reason: &str) -> bool {
    matches!(reason, "no response from server" | "server stopped acknowledging")
}

struct Worker<'a> {
    params: Params,
    commands: Receiver<Command>,
    report: &'a dyn Fn(Update),
    gate: Gate,
    audio: Audio,
    log: Log,
    meters: Arc<Meters>,
    digits: VecDeque<char>,
}

fn run(params: Params, commands: Receiver<Command>, report: &dyn Fn(Update), meters: Arc<Meters>) -> String {
    let log = match Log::open(params.log.as_deref()) {
        Ok(log) => log,
        Err(e) => {
            report(Update::Notice(format!("Cannot write the diagnostic log: {e}")));
            Log::open(None).expect("no file to open")
        }
    };
    let audio = Audio::open(params.tone, params.mic.as_deref(), params.speaker.as_deref());
    audio.set_volume(params.volume);
    if let Some(note) = audio.note() {
        report(Update::Notice(note.to_string()));
    }
    let gate = Gate::new(params.timeout);
    let mut worker = Worker { params, commands, report, gate, audio, log, meters, digits: VecDeque::new() };

    let mut was_up = false;
    let mut delay = 2;
    loop {
        report(Update::Connecting);
        let (reason, answered) = worker.call();
        was_up |= answered;
        if answered {
            delay = 2;
        }
        // Call again if an answered call drops for any reason but our own, or
        // the network is still down. A refusal on a later attempt ends it.
        let dropped = (answered && reason != "disconnected") || (was_up && is_lost(&reason));
        if !worker.params.reconnect || !dropped {
            return reason;
        }
        worker.log.note(&format!("Reconnecting in {delay} s: {reason}"));
        report(Update::Reconnecting(delay));
        if !worker.wait(Duration::from_secs(delay)) {
            return "disconnected".into();
        }
        delay = (delay * 2).min(30);
    }
}

impl Worker<'_> {
    /// Wait between attempts. Returns `false` if asked to hang up.
    fn wait(&mut self, time: Duration) -> bool {
        let until = Instant::now() + time;
        while Instant::now() < until {
            match self.commands.try_recv() {
                Ok(Command::Hangup) | Err(TryRecvError::Disconnected) => return false,
                Ok(Command::Press(hold)) => self.gate.press(Instant::now(), hold),
                Ok(Command::Release) => self.gate.release(),
                Ok(_) => {}
                Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(20)),
            }
            self.gate.poll(Instant::now(), false);
        }
        true
    }

    fn socket(&self) -> Result<UdpSocket, String> {
        let server = (self.params.host.as_str(), self.params.port)
            .to_socket_addrs()
            .map_err(|e| format!("cannot find the server: {e}"))?
            .next()
            .ok_or("host not found")?;
        let socket = UdpSocket::bind(if server.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })
            .and_then(|s| s.connect(server).map(|_| s))
            .and_then(|s| s.set_read_timeout(Some(Duration::from_millis(5))).map(|_| s))
            .map_err(|e| format!("network error: {e}"))?;
        Ok(socket)
    }

    /// Run one call to its end. Returns why, and whether it was answered.
    fn call(&mut self) -> (String, bool) {
        let socket = match self.socket() {
            Ok(s) => s,
            // Treated as a lost connection, so reconnecting carries on.
            Err(e) => {
                (self.report)(Update::Notice(e));
                return ("no response from server".into(), false);
            }
        };
        self.log.note(&format!(
            "asl-dispatch {} node {} at {}:{}, explicit-key {}",
            env!("CARGO_PKG_VERSION"),
            self.params.config.node,
            self.params.host,
            self.params.port,
            self.params.config.explicit_key
        ));
        let local = (std::process::id() % 0x7FFE) as u16 + 1;
        let mut call = Call::new(self.params.config.clone(), local, Instant::now());
        let (mut answered, mut busy) = (false, false);
        let mut next_frame = Instant::now();
        let mut next_digit = Instant::now();
        let mut reason = String::new();
        let mut buf = [0u8; 2048];
        self.digits.clear();
        self.meters.reset_link();

        while !call.is_ended() {
            match socket.recv(&mut buf) {
                Ok(n) => {
                    self.meters.heard();
                    self.log.received(&buf[..n]);
                    call.handle_datagram(&buf[..n], Instant::now())
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                // An unreachable port or network; let the call time out.
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
            let now = Instant::now();

            loop {
                match self.commands.try_recv() {
                    Ok(Command::Press(hold)) => self.gate.press(now, hold),
                    Ok(Command::Release) => self.gate.release(),
                    Ok(Command::Toggle) => {
                        let was = self.gate.is_pressed();
                        self.gate.release();
                        if !was {
                            self.gate.press(now, None);
                        }
                    }
                    Ok(Command::Dtmf(digits)) => self.digits.extend(digits.chars()),
                    Ok(Command::Note(text)) => self.log.note(&format!("** NOTE {text}")),
                    Ok(Command::Volume(v)) => self.audio.set_volume(v),
                    Ok(Command::Courtesy(on)) => self.params.courtesy = on,
                    Ok(Command::Hangup) | Err(TryRecvError::Disconnected) => {
                        self.gate.release();
                        call.hangup(now);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }

            let ptt = self.gate.poll(now, call.is_up());
            if ptt.timed_out {
                self.log.note("** time-out");
                (self.report)(Update::TimedOut);
            }
            if call.is_up() && ptt.keyed != call.is_keyed() {
                call.set_keyed(ptt.keyed, now);
                self.log.note(if ptt.keyed { "** PTT on" } else { "** PTT off" });
                next_frame = now;
                self.audio.discard_mic();
                (self.report)(Update::Transmit(ptt.keyed));
            }
            while call.is_keyed() && now >= next_frame {
                next_frame += Duration::from_millis(20);
                if let Some(frame) = self.audio.mic_frame() {
                    self.meters.mic(&frame);
                    let encoded: Vec<u8> = frame.iter().map(|&s| ulaw::encode(s)).collect();
                    call.send_voice(&encoded, now);
                }
            }

            // Space the digits out so the node hears each one.
            if call.is_up() && now >= next_digit {
                if let Some(d) = self.digits.pop_front() {
                    next_digit = now + Duration::from_millis(150);
                    if !call.send_dtmf(d, now) {
                        (self.report)(Update::Notice(format!("\"{d}\" is not a DTMF digit")));
                    }
                }
            }

            call.tick(now);
            self.log.tick();
            while let Some(event) = call.poll_event() {
                match event {
                    Event::Answered => {
                        answered = true;
                        (self.report)(Update::Connected);
                    }
                    Event::Voice(bytes) => {
                        let samples: Vec<i16> = bytes.iter().map(|&b| ulaw::decode(b)).collect();
                        self.meters.rx(&samples);
                        self.audio.play(&samples);
                    }
                    Event::RemoteKeyed(on) => {
                        self.log.note(if on { "<<< node busy (receiving)" } else { "--- node clear" });
                        if busy && !on && self.params.courtesy && !call.is_keyed() {
                            self.audio.courtesy_tone();
                        }
                        busy = on;
                        (self.report)(Update::Busy(on));
                    }
                    // "L ..." is app_rpt's list of linked nodes, sent repeatedly.
                    Event::Text(t) if t == "L" || t.starts_with("L ") || t.starts_with("!NEWKEY") => {}
                    Event::Text(t) => (self.report)(Update::Text(t)),
                    Event::RoundTrip(time) => self.meters.set_round_trip(time.as_millis() as u32),
                    Event::Dtmf(d) => (self.report)(Update::Dtmf(d)),
                    Event::Ended(why) => {
                        self.log.note(&format!("Call ended: {why}"));
                        reason = why;
                    }
                }
            }
            while let Some(datagram) = call.poll_transmit() {
                self.log.sent(&datagram);
                // Send errors are transient on UDP; retransmission covers them.
                let _ = socket.send(&datagram);
            }
        }
        // A hang-up queues its last frames as the call ends.
        while let Some(datagram) = call.poll_transmit() {
            self.log.sent(&datagram);
            let _ = socket.send(&datagram);
        }
        // Stays unkeyed until the input is released and pressed again.
        self.gate.poll(Instant::now(), false);
        (self.report)(Update::Transmit(false));
        (reason, answered)
    }
}
