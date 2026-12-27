//! Phase 1 protocol proof: one node, audio both ways, keying and DTMF.

mod audio;
mod log;

use std::collections::VecDeque;
use std::io::{BufRead, ErrorKind};
use std::net::{ToSocketAddrs, UdpSocket};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use asld_core::{ulaw, Call, Config, Event};

const TIMEOUT: Duration = Duration::from_secs(180);
const USAGE: &str = "usage: asld-cli --host HOST --user NAME --node NUMBER [--port 4569] [--context NAME] [--tone] [--log FILE] [--explicit-key]
The password is read from ASLD_SECRET, or typed at a hidden prompt.
--tone sends a 1 kHz test tone instead of the microphone.
--log writes every signaling frame to FILE, without the password.
--explicit-key asks the node to signal real traffic (experimental).";

struct Args {
    host: String,
    port: u16,
    user: String,
    node: String,
    context: Option<String>,
    tone: bool,
    log: Option<String>,
    explicit_key: bool,
}

fn parse() -> Option<Args> {
    let mut it = std::env::args().skip(1);
    let (mut host, mut user, mut node, mut context) = (None, None, None, None);
    let (mut port, mut tone) = (4569, false);
    let (mut log, mut explicit_key) = (None, false);
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--host" => host = it.next(),
            "--user" => user = it.next(),
            "--node" => node = it.next(),
            "--context" => context = it.next(),
            "--port" => port = it.next()?.parse().ok()?,
            "--tone" => tone = true,
            "--log" => log = Some(it.next()?),
            "--explicit-key" => explicit_key = true,
            _ => return None,
        }
    }
    Some(Args { host: host?, port, user: user?, node: node?, context, tone, log, explicit_key })
}

fn main() {
    let Some(args) = parse() else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    if let Err(e) = run(args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let secret = match std::env::var("ASLD_SECRET") {
        Ok(s) => s,
        Err(_) => rpassword::prompt_password("IAX password: ")?,
    };
    let server = (args.host.as_str(), args.port)
        .to_socket_addrs()?
        .next()
        .ok_or("host not found")?;
    let socket = UdpSocket::bind(if server.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" })?;
    socket.connect(server)?;
    socket.set_read_timeout(Some(Duration::from_millis(5)))?;

    let audio = audio::Audio::open(args.tone);
    if let Some(note) = audio.note() {
        println!("{note}");
    }

    let (tx, commands) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
        let _ = tx.send("q".into());
    });

    let mut log = log::Log::open(args.log.as_deref())?;
    log.note(&format!(
        "asld-cli {} node {} at {server}, explicit-key {}",
        env!("CARGO_PKG_VERSION"),
        args.node,
        args.explicit_key
    ));
    let config = Config {
        username: args.user,
        secret,
        node: args.node.clone(),
        context: args.context,
        explicit_key: args.explicit_key,
    };
    let local = (std::process::id() % 0x7FFE) as u16 + 1;
    let mut call = Call::new(config, local, Instant::now());
    let mut keyed_at = Instant::now();
    let mut next_frame = Instant::now();
    let mut received = 0u64;
    let mut pending_digits = VecDeque::new();
    let mut next_digit = Instant::now();
    let mut buf = [0u8; 2048];

    println!("Connecting to node {} at {server} ...", args.node);
    while !call.is_ended() {
        match socket.recv(&mut buf) {
            Ok(n) => {
                log.received(&buf[..n]);
                call.handle_datagram(&buf[..n], Instant::now())
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            // Windows and Linux report an unreachable port here; let the call time out.
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused) => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(e) => return Err(e.into()),
        }
        let now = Instant::now();

        while let Ok(line) = commands.try_recv() {
            match line.trim() {
                "" => {
                    call.set_keyed(!call.is_keyed(), now);
                    log.note(if call.is_keyed() { "** PTT on" } else { "** PTT off" });
                    if call.is_keyed() {
                        keyed_at = now;
                        next_frame = now;
                        audio.discard_mic();
                        println!(">>> TRANSMITTING on {} (Enter to stop)", args.node);
                    } else if call.is_up() {
                        println!("--- receive");
                    }
                }
                "q" => call.hangup(now),
                text if text.starts_with('/') => log.note(&format!("** NOTE {}", &text[1..])),
                digits => pending_digits.extend(digits.chars()),
            }
        }

        // Space the digits out so the node hears each one.
        if now >= next_digit {
            if let Some(d) = pending_digits.pop_front() {
                next_digit = now + Duration::from_millis(150);
                if call.send_dtmf(d, now) {
                    println!("DTMF {d}");
                } else {
                    println!("not sent: {d}");
                }
            }
        }

        if call.is_keyed() {
            if now.duration_since(keyed_at) >= TIMEOUT {
                call.set_keyed(false, now);
                println!("!!! time-out: unkeyed after {} s", TIMEOUT.as_secs());
            }
            while call.is_keyed() && now >= next_frame {
                next_frame += Duration::from_millis(20);
                if let Some(frame) = audio.mic_frame() {
                    let encoded: Vec<u8> = frame.iter().map(|&s| ulaw::encode(s)).collect();
                    call.send_voice(&encoded, now);
                }
            }
        }

        call.tick(now);
        log.tick();
        while let Some(event) = call.poll_event() {
            match event {
                Event::Answered => println!("Connected. Enter = key/unkey, digits = DTMF, q = quit."),
                Event::Voice(bytes) => {
                    received += 1;
                    audio.play(&bytes.iter().map(|&b| ulaw::decode(b)).collect::<Vec<_>>());
                }
                Event::RemoteKeyed(on) => {
                    let text = if on { "<<< node busy (receiving)" } else { "--- node clear" };
                    log.note(text);
                    println!("{text}");
                }
                // "L ..." is app_rpt's list of linked nodes, sent repeatedly.
                Event::Text(t) if t == "L" || t.starts_with("L ") => {}
                Event::Text(t) => println!("text from node: {t}"),
                Event::Dtmf(d) => println!("DTMF from node: {d}"),
                Event::Ended(reason) => {
                    log.note(&format!("Call ended: {reason}"));
                    println!("Call ended: {reason}");
                }
            }
        }
        while let Some(datagram) = call.poll_transmit() {
            log.sent(&datagram);
            // Send errors are transient on UDP; retransmission covers them.
            let _ = socket.send(&datagram);
        }
    }
    while let Some(datagram) = call.poll_transmit() {
        log.sent(&datagram);
        let _ = socket.send(&datagram);
    }
    println!("Audio frames received: {received}");
    Ok(())
}
