//! Command-line client for one node: audio both ways, keying and DTMF.

use std::io::BufRead;
use std::path::PathBuf;
use std::time::Duration;

use asld_client::{Command, Config, Params, Session, Update};

const TIMEOUT: Duration = Duration::from_secs(180);
const USAGE: &str = "usage: asld-cli --host HOST --user NAME --node NUMBER [--port 4569] [--context NAME] [--tone] [--log FILE] [--voice-keyed]
The password is read from ASLD_SECRET, or typed at a hidden prompt.
--tone sends a 1 kHz test tone instead of the microphone.
--log writes every signaling frame to FILE, without the password.
--voice-keyed goes back to judging traffic from the audio alone.";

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
    let node = args.node.clone();
    println!("Connecting to node {node} at {}:{} ...", args.host, args.port);
    let session = Session::start(
        Params {
            host: args.host,
            port: args.port,
            config: Config {
                username: args.user,
                secret,
                node: args.node,
                context: args.context,
                explicit_key: args.explicit_key,
            },
            mic: None,
            speaker: None,
            volume: 1.0,
            tone: args.tone,
            log: args.log.map(PathBuf::from),
            timeout: TIMEOUT,
            courtesy: false,
            reconnect: false,
        },
        || {},
    );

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
                session.send(match line.trim() {
                    "" => Command::Toggle,
                    "q" => Command::Hangup,
                    text if text.starts_with('/') => Command::Note(text[1..].to_string()),
                    digits => Command::Dtmf(digits.to_string()),
                });
            }
        }
        let Ok(update) = session.updates.recv_timeout(Duration::from_millis(20)) else { continue };
        match update {
            Update::Connecting | Update::Reconnecting(_) => {}
            Update::Connected => {
                connected = true;
                println!("Connected. Enter = key/unkey, digits = DTMF, q = quit.");
            }
            Update::Transmit(true) => println!(">>> TRANSMITTING on {node} (Enter to stop)"),
            Update::Transmit(false) => println!("--- receive"),
            Update::TimedOut => println!("!!! time-out: unkeyed after {} s", TIMEOUT.as_secs()),
            Update::Busy(true) => println!("<<< node busy (receiving)"),
            Update::Busy(false) => println!("--- node clear"),
            Update::Text(t) => println!("text from node: {t}"),
            Update::Dtmf(d) => println!("DTMF from node: {d}"),
            Update::Notice(n) => println!("{n}"),
            Update::Ended(reason) => {
                println!("Call ended: {reason}");
                return Ok(());
            }
        }
    }
}
