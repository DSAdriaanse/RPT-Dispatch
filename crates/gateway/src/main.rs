// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! ASL Dispatch gateway: user accounts and a web client in front of the nodes.
//!
//! Run it and browse to it. Everything else is set up on the web page.

mod redirect;
mod session;
mod store;
mod web;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum_server::tls_rustls::{RustlsAcceptor, RustlsConfig};

const HELP: &str = "Usage: asld-gateway [options]

  --listen ADDRESS   where to serve (default 0.0.0.0:8073)
  --data FOLDER      where settings are kept (default: asld-gateway-data
                     beside the program)
  --http             serve plain HTTP, behind a reverse proxy that does HTTPS
  --import FILE      load servers, nodes and zones from a node file exported
                     by the desktop app. A nodes.json beside the program is
                     loaded by itself the first time.
  --reset-admin      set the admin account back to the default password
  --record-audio     keep the last transmission's audio, for fault finding
  --version          show the version and build date

Activity logs are kept in the logs folder for 7 days; change that on the web
page, under Administration > Activity.

Node logins are entered on the web page, under Administration > Nodes.

It runs in this terminal with no window, so it suits a server. Stop it with
Ctrl+C.
";

/// The gateway's command line options.
struct Args {
    listen: SocketAddr,
    data: PathBuf,
    http: bool,
    reset_admin: bool,
    record_audio: bool,
    import: Option<PathBuf>,
}

/// Read the command line, or return the help text.
fn arguments() -> Result<Args, String> {
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.join("asld-gateway-data")));
    let mut args = Args {
        listen: ([0, 0, 0, 0], 8073).into(),
        data: beside.unwrap_or_else(|| "asld-gateway-data".into()),
        http: false,
        reset_admin: false,
        record_audio: false,
        import: None,
    };
    let mut given = std::env::args().skip(1);
    while let Some(arg) = given.next() {
        let mut value = || given.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--listen" => args.listen = value()?.parse().map_err(|e| format!("--listen: {e}"))?,
            "--data" => args.data = value()?.into(),
            "--http" => args.http = true,
            "--reset-admin" => args.reset_admin = true,
            "--record-audio" => args.record_audio = true,
            "--version" => {
                println!("asld-gateway {}\n{}", asld_core::build(), asld_core::about());
                std::process::exit(0);
            }
            "--import" => args.import = Some(value()?.into()),
            _ => return Err(HELP.into()),
        }
    }
    Ok(args)
}

/// A certificate of our own, made once. Browsers allow the microphone only
/// over HTTPS.
async fn certificate(folder: &std::path::Path) -> Result<RustlsConfig, String> {
    let (cert, key) = (folder.join("cert.pem"), folder.join("key.pem"));
    if !cert.exists() || !key.exists() {
        let mut names = vec!["localhost".to_string()];
        names.extend(std::env::var("HOSTNAME").ok().filter(|n| !n.is_empty()));
        let made = rcgen::generate_simple_self_signed(names).map_err(|e| e.to_string())?;
        store::write_private(&cert, made.cert.pem().as_bytes()).map_err(|e| e.to_string())?;
        store::write_private(&key, made.signing_key.serialize_pem().as_bytes()).map_err(|e| e.to_string())?;
    }
    RustlsConfig::from_pem_file(cert, key).await.map_err(|e| format!("certificate: {e}"))
}

/// The certificate's SHA-256 fingerprint, for users to compare.
fn fingerprint(folder: &std::path::Path) -> Option<String> {
    use rustls::pki_types::pem::PemObject;
    let der = rustls::pki_types::CertificateDer::from_pem_file(folder.join("cert.pem")).ok()?;
    let digest = ring::digest::digest(&ring::digest::SHA256, &der);
    Some(digest.as_ref().iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":"))
}

/// Ctrl-C, or being told to stop by the system.
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// Open the settings and serve until stopped.
async fn run(args: Args) -> Result<(), String> {
    let mut store = store::Store::open(args.data.clone())?;
    store.record_audio(args.record_audio);
    store.log("console", &format!("gateway {} started", asld_core::build()));
    if args.reset_admin {
        store.change(|data| {
            data.users.retain(|u| !u.name.eq_ignore_ascii_case(store::DEFAULT_ADMIN));
            data.users.push(store::User {
                name: store::DEFAULT_ADMIN.into(),
                hash: store::hash(store::DEFAULT_PASSWORD),
                admin: true,
                dtmf: true,
                must_change: true,
                ..store::User::default()
            });
            Ok(())
        })?;
        store.log("console", "admin password reset");
    }
    let beside = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.join("nodes.json")));
    let first = store.read(|d| d.servers.is_empty());
    if let Some(file) = args.import.clone().or_else(|| beside.filter(|f| first && f.exists())) {
        let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let count = store.change(|d| d.import(&text))?;
        store.log("console", &format!("imported {count} nodes from {}", file.display()));
        println!("Loaded {count} nodes from {}", file.display());
    }
    let unchanged = store.read(|d| d.users.iter().any(|u| u.must_change && u.name == store::DEFAULT_ADMIN));
    let store_needs: Vec<String> =
        store.read(|d| d.servers.iter().filter(|s| s.password.is_empty()).map(|s| s.host.clone()).collect());
    let state = Arc::new(web::App::new(store, !args.http));
    let trunks = state.trunks.clone();
    let keeper = state.clone();
    // A gateway that sits idle must still drop its old logs.
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            keeper.store.prune_logs();
        }
    });
    tokio::spawn(async move {
        stopped().await;
        // Hang up, so the nodes are not left waiting for calls that are gone.
        trunks.shutdown();
        std::process::exit(0);
    });
    let app = web::router(state);
    let service = app.into_make_service_with_connect_info::<SocketAddr>();

    let scheme = if args.http { "http" } else { "https" };
    let port = args.listen.port();
    println!("ASL Dispatch gateway {}\n{}\n", asld_core::build(), asld_core::about());
    if args.record_audio {
        println!("Recording audio to the settings folder. Tell your users.");
    }
    println!("Open {scheme}://localhost:{port}  (from another computer, use this one's name or address)");
    println!("Settings are in {}", args.data.display());
    if !store_needs.is_empty() {
        println!("Enter the node login under Administration > Nodes for: {}", store_needs.join(", "));
    }
    if unchanged {
        println!("Sign in as \"{}\" with password \"{}\".", store::DEFAULT_ADMIN, store::DEFAULT_PASSWORD);
    }
    if args.http {
        axum_server::bind(args.listen).serve(service).await.map_err(|e| e.to_string())
    } else {
        let tls = certificate(&args.data).await?;
        // The desktop app shows this before trusting a gateway's own certificate.
        if let Some(print) = fingerprint(&args.data) {
            println!("Certificate fingerprint (SHA-256):\n{print}");
        }
        let https = redirect::HttpsOnly(RustlsAcceptor::new(tls));
        axum_server::bind(args.listen).acceptor(https).serve(service).await.map_err(|e| e.to_string())
    }
}

/// Windows otherwise times short waits in steps of about 16 ms, which is too
/// coarse for audio sent every 20 ms.
fn fine_timer() {
    #[cfg(windows)]
    {
        #[link(name = "winmm")]
        extern "system" {
            fn timeBeginPeriod(milliseconds: u32) -> u32;
        }
        // SAFETY: a plain system call taking a number; lasts until we exit.
        unsafe { timeBeginPeriod(1) };
    }
}

/// Set up and run.
#[tokio::main]
async fn main() {
    // The other provider needs a C toolchain to build on Windows.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let _ = provider.install_default();
    fine_timer();
    let result = match arguments() {
        Ok(args) => run(args).await,
        Err(text) => Err(format!("asld-gateway {}\n{}\n\n{text}", asld_core::build(), asld_core::about())),
    };
    if let Err(why) = result {
        eprintln!("{why}");
        std::process::exit(1);
    }
}
