// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Command-line client for one node: audio both ways, keying and DTMF.

use std::io::BufRead;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use asld_client::{Command, Config, Engine, Link, Mdc, Meters, NodeSpec, Options, Start, Update};

const TIMEOUT: Duration = Duration::from_secs(180);
const USAGE: &str = "usage: asld-cli --host HOST --user NAME --node NUMBER [--port 4569] [--context NAME] [--tone] [--log FILE] [--voice-keyed]
The password is read from ASLD_SECRET, or typed at a hidden prompt.
--tone sends a 1 kHz test tone instead of the microphone.
--log writes every signaling frame to FILE, without the password.
--voice-keyed goes back to judging traffic from the audio alone.";

/// The command line's options.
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

/// Read the options; `None` if they cannot be understood.
fn parse() -> Option<Args> {
    let mut it = std::env::args().skip(1);
    let (mut host, mut user, mut node, mut context) = (None, None, None, None);
    let (mut port, mut tone) = (4569, false);
    let (mut log, mut explicit_key) = (None, true);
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
            "--voice-keyed" => explicit_key = false,
            _ => return None,
        }
    }
    Some(Args { host: host?, port, user: user?, node: node?, context, tone, log, explicit_key })
}

fn main() {
    if std::env::args().any(|a| a == "--version") {
        println!("asld-cli {}\n{}", asld_core::build(), asld_core::about());
        return;
    }
    let Some(args) = parse() else {
        eprintln!("asld-cli {}\n{}\n\n{USAGE}", asld_core::build(), asld_core::about());
        std::process::exit(2);
    };
    if let Err(e) = run(args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

/// Connect to the node, then key, send DTMF or quit as typed.
fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let secret = match std::env::var("ASLD_SECRET") {
        Ok(s) => s,
        Err(_) => rpassword::prompt_password("IAX password: ")?,
    };
    let node = args.node.clone();
    println!("asld-cli {}. {}. {}.", asld_core::VERSION, asld_core::COPYRIGHT, asld_core::VIBE);
    println!("Connecting to node {node} at {}:{} ...", args.host, args.port);
    let options =
        Options { talk_permit: false, talk_deny: false, courtesy: false, mute_all: false, ..Options::default() };
    let engine = Engine::start(
        Start {
            mic: None,
            speaker: None,
            tone: args.tone,
            log: args.log.map(PathBuf::from),
            options,
            reconnect: false,
        },
        || {},
    );
    engine.send(Command::Connect(NodeSpec {
        id: 0,
        label: format!("node {node}"),
        host: args.host,
        port: args.port,
        config: Config {
            username: args.user,
            secret,
            node: args.node,
            context: args.context,
            explicit_key: args.explicit_key,
        },
        timeout: TIMEOUT,
        accurate_busy: false,
        courtesy_delay: Duration::ZERO,
        busy_lockout: false,
        listen_only: false,
        dtmf: true,
        mdc: Mdc::default(),
        scan: false,
        muted: false,
        meters: Arc::new(Meters::default()),
    }));

    let (lines_tx, lines) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if lines_tx.send(line).is_err() {
                return;
            }
        }
        let _ = lines_tx.send("q".into());
    });

    // Lines typed or piped before the call is up wait until it is.
    let mut connected = false;
    loop {
        if connected {
            while let Ok(line) = lines.try_recv() {
                engine.send(match line.trim() {
                    "" => Command::Toggle,
                    "q" => {
                        println!("Call ended: disconnected");
                        return Ok(());
                    }
                    text if text.starts_with('/') => Command::Note(text[1..].to_string()),
                    digits => Command::Dtmf(digits.to_string()),
                });
            }
        }
        let Ok(update) = engine.updates.recv_timeout(Duration::from_millis(20)) else { continue };
        match update {
            Update::Node(_, Link::Connected) => {
                connected = true;
                println!("Connected. Enter = key/unkey, digits = DTMF, q = quit.");
            }
            Update::Node(_, Link::Ended(reason)) => {
                println!("Call ended: {reason}");
                return Ok(());
            }
            Update::Transmit(Some(_)) => println!(">>> TRANSMITTING on {node} (Enter to stop)"),
            Update::Transmit(None) => println!("--- receive"),
            Update::TimedOut => println!("!!! time-out: unkeyed after {} s", TIMEOUT.as_secs()),
            Update::Busy(_, true) => println!("<<< node busy (receiving)"),
            Update::Busy(_, false) => println!("--- node clear"),
            Update::Text(_, t) => println!("text from node: {t}"),
            Update::Dtmf(_, d) => println!("DTMF from node: {d}"),
            Update::Denied(why) => println!("not transmitting: {why}"),
            Update::Notice(n) => println!("{n}"),
            _ => {}
        }
    }
}
