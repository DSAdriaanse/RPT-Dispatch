// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pages, sign-in and the administrator's requests.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use asld_client::{TrunkSpec, Trunks};
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State, WebSocketUpgrade};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::session;
use crate::store::{self, Data, Server, Store, User, Zone};

const SESSION_LIFE: Duration = Duration::from_secs(12 * 3600);
const WINDOW: Duration = Duration::from_secs(300);
const TRIES: usize = 8;
const LARGEST_LOGO: usize = 1024 * 1024;
/// Open pages per user.
const MAX_LIVE: usize = 4;

/// One signed-in browser or app.
struct SignIn {
    user: String,
    /// The password as it was; changing it ends the sign-in.
    hash: String,
    since: Instant,
}

/// What every request handler shares.
pub struct App {
    pub store: Store,
    /// One call to each node, shared by every page.
    pub trunks: Trunks,
    tls: bool,
    sessions: Mutex<HashMap<String, SignIn>>,
    failures: Mutex<HashMap<String, Vec<Instant>>>,
    pub live: Mutex<HashMap<String, usize>>,
    /// Raised when servers or zones change, so open pages reload.
    pub revision: std::sync::atomic::AtomicU64,
}

type Shared = State<Arc<App>>;

/// How the gateway calls a node. Pages must ask for the same, to share it.
pub fn trunk_spec(server: &Server, node: &store::Node) -> TrunkSpec {
    TrunkSpec {
        host: server.host.clone(),
        port: server.port,
        config: asld_core::Config {
            username: server.user.clone(),
            secret: server.password.clone(),
            node: node.number.trim().to_string(),
            context: None,
            explicit_key: true,
        },
    }
}
type Reply = Result<Json<Value>, (StatusCode, String)>;

/// An error reply.
fn refuse(status: StatusCode, why: &str) -> (StatusCode, String) {
    (status, why.to_string())
}

/// An error reply for a request that cannot be done.
fn bad(why: String) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, why)
}

impl App {
    /// Set up the shared state and place the calls to the nodes.
    pub fn new(store: Store, tls: bool) -> App {
        let app = App {
            trunks: Trunks::default(),
            store,
            tls,
            sessions: Mutex::default(),
            failures: Mutex::default(),
            live: Mutex::default(),
            revision: Default::default(),
        };
        app.connect_nodes();
        app
    }

    /// Hold a call to every node that has a login and has not been
    /// disconnected.
    pub fn connect_nodes(&self) {
        let (keep, off) = self.store.read(|d| {
            let all = || d.servers.iter().flat_map(|s| s.nodes.iter().map(move |n| (s, n)));
            let keep = all().filter(|(s, n)| !n.off && !s.password.is_empty()).map(|(s, n)| trunk_spec(s, n));
            let off = all().filter(|(_, n)| n.off).map(|(s, n)| trunk_spec(s, n));
            (keep.collect(), off.collect())
        });
        self.trunks.hold(off);
        self.trunks.keep(keep);
    }

    /// The session cookie's value.
    fn token(headers: &HeaderMap) -> Option<String> {
        let cookies = headers.get(header::COOKIE)?.to_str().ok()?;
        cookies.split(';').find_map(|c| c.trim().strip_prefix("asld=")).map(String::from)
    }

    /// The signed-in user, if the sign-in still stands.
    fn signed_in(&self, headers: &HeaderMap) -> Option<User> {
        let token = Self::token(headers)?;
        let sessions = self.sessions.lock().unwrap();
        let signed = sessions.get(&token).filter(|s| s.since.elapsed() < SESSION_LIFE)?;
        self.current(&signed.user, &signed.hash)
    }

    /// The user as they are now, unless disabled or given a new password.
    pub fn current(&self, name: &str, hash: &str) -> Option<User> {
        self.store.read(|d| d.user(name).filter(|u| !u.disabled && u.hash == hash).cloned())
    }

    /// The signed-in user, or a refusal.
    fn user(&self, headers: &HeaderMap) -> Result<User, (StatusCode, String)> {
        self.signed_in(headers).ok_or_else(|| refuse(StatusCode::UNAUTHORIZED, "Sign in first"))
    }

    /// The signed-in administrator, or a refusal.
    fn admin(&self, headers: &HeaderMap) -> Result<User, (StatusCode, String)> {
        let user = self.user(headers)?;
        if !user.admin || user.must_change {
            return Err(refuse(StatusCode::FORBIDDEN, "Administrators only"));
        }
        Ok(user)
    }

    /// Too many wrong passwords lately for this name or address.
    fn throttled(&self, keys: &[String]) -> bool {
        let mut failures = self.failures.lock().unwrap();
        failures.retain(|_, times| {
            times.retain(|t| t.elapsed() < WINDOW);
            !times.is_empty()
        });
        keys.iter().any(|k| failures.get(k).is_some_and(|t| t.len() >= TRIES))
    }
}

/// A request header as text.
fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

/// Whether an address belongs to a private or local network.
fn private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(a) => a.is_loopback() || a.is_private() || a.is_link_local(),
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => private(IpAddr::V4(v4)),
            // Loopback, unique local and link local.
            None => a.is_loopback() || (a.segments()[0] & 0xfe00) == 0xfc00 || (a.segments()[0] & 0xffc0) == 0xfe80,
        },
    }
}

/// Whether a request came from this network, including through a proxy on it.
fn local(headers: &HeaderMap, peer: IpAddr) -> bool {
    let forwarded = header_text(headers, "x-forwarded-for");
    private(peer) && forwarded.is_none_or(|list| list.split(',').all(|a| a.trim().parse().is_ok_and(private)))
}

/// Browsers say which page a request came from; it must be one of ours.
pub fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = header_text(headers, "origin") else { return false };
    let from = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    [header_text(headers, "host"), header_text(headers, "x-forwarded-host")]
        .into_iter()
        .flatten()
        .any(|host| host.eq_ignore_ascii_case(from))
}

/// Refuse changes sent from other sites, and add the usual guards to replies.
async fn guard(mut request: Request, next: Next) -> Response {
    // HTTP/2 names the host in the address rather than in a header.
    let authority = request.uri().authority().and_then(|a| a.as_str().parse().ok());
    if let Some(authority) = authority.filter(|_| !request.headers().contains_key(header::HOST)) {
        request.headers_mut().insert(header::HOST, authority);
    }
    if request.method() != Method::GET && !same_origin(request.headers()) {
        return (StatusCode::FORBIDDEN, "Wrong origin").into_response();
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        ("content-security-policy", "default-src 'self'; connect-src 'self' ws: wss:; frame-ancestors 'none'"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cache-control", "no-store"),
    ] {
        headers.insert(name, value.parse().expect("a fixed header"));
    }
    response
}

macro_rules! page {
    ($kind:literal, $file:literal) => {
        get(|| async { ([(header::CONTENT_TYPE, $kind)], include_str!(concat!("../web/", $file))) })
    };
}

/// Every address the gateway answers.
pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", page!("text/html; charset=utf-8", "index.html"))
        .route("/style.css", page!("text/css", "style.css"))
        .route("/app.js", page!("text/javascript", "app.js"))
        .route("/admin.js", page!("text/javascript", "admin.js"))
        .route("/audio.js", page!("text/javascript", "audio.js"))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/me", get(me))
        .route("/api/password", post(password))
        .route("/api/admin", get(overview))
        .route("/api/admin/logs", put(set_log_days))
        .route("/api/admin/setup", put(setup))
        .route("/api/admin/import", post(import))
        .route("/api/admin/user", put(save_user))
        .route("/api/admin/user/{name}", delete(delete_user))
        .route("/api/brand", get(brand))
        .route("/logo", get(logo))
        .route("/icon.png", get(icon))
        .route("/manifest.webmanifest", get(manifest))
        .route("/api/admin/icon", put(set_icon).layer(DefaultBodyLimit::max(LARGEST_LOGO)))
        .route("/api/admin/brand", put(set_brand))
        .route("/api/admin/logo", put(set_logo).delete(remove_logo).layer(DefaultBodyLimit::max(LARGEST_LOGO)))
        .route("/ws", get(socket))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .layer(middleware::from_fn(guard))
        .with_state(app)
}

/// A sign-in request.
#[derive(Deserialize)]
struct Login {
    name: String,
    password: String,
}

/// The header that sets or clears the session cookie.
fn cookie(app: &App, headers: &HeaderMap, token: &str) -> [(header::HeaderName, String); 1] {
    let secure = app.tls || header_text(headers, "x-forwarded-proto") == Some("https");
    let secure = if secure { "; Secure" } else { "" };
    let age = if token.is_empty() { 0 } else { SESSION_LIFE.as_secs() };
    let value = format!("asld={token}; Path=/; Max-Age={age}; HttpOnly; SameSite=Strict{secure}");
    [(header::SET_COOKIE, value)]
}

/// Check a password and start a session, throttling repeated failures.
async fn login(
    State(app): Shared,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(given): Json<Login>,
) -> Result<Response, (StatusCode, String)> {
    let name = given.name.trim().to_ascii_lowercase();
    // Behind a proxy every request has its address, so use what it reports.
    let address = header_text(&headers, "x-forwarded-for")
        .filter(|_| private(peer.ip()))
        .and_then(|l| l.rsplit(',').next())
        .map_or_else(|| peer.ip().to_string(), |a| a.trim().to_string());
    let keys = [format!("name {name}"), format!("from {address}")];
    if app.throttled(&keys) {
        return Err(refuse(StatusCode::TOO_MANY_REQUESTS, "Too many tries. Wait five minutes."));
    }
    let user = app.store.read(|d| d.user(&name).cloned());
    // Hash even for unknown names, so they take as long to refuse.
    let (hash, password) = (user.as_ref().map(|u| u.hash.clone()), given.password.clone());
    let right = tokio::task::spawn_blocking(move || match hash {
        Some(hash) => store::verify(&password, &hash),
        None => {
            store::hash(&password);
            false
        }
    })
    .await
    .unwrap_or(false);
    let Some(user) = user.filter(|u| right && !u.disabled) else {
        for key in keys {
            app.failures.lock().unwrap().entry(key).or_default().push(Instant::now());
        }
        app.store.log(&name, &format!("sign-in refused from {address}"));
        return Err(refuse(StatusCode::UNAUTHORIZED, "Wrong name or password"));
    };
    if given.password == store::DEFAULT_PASSWORD && !local(&headers, peer.ip()) {
        return Err(refuse(StatusCode::FORBIDDEN, "The default password works only from the gateway's own network"));
    }
    let token: String = store::random::<32>().iter().map(|b| format!("{b:02x}")).collect();
    let mut sessions = app.sessions.lock().unwrap();
    sessions.retain(|_, s| s.since.elapsed() < SESSION_LIFE);
    sessions.insert(token.clone(), SignIn { user: user.name.clone(), hash: user.hash.clone(), since: Instant::now() });
    drop(sessions);
    app.store.log(&user.name, &format!("signed in from {address}"));
    Ok((cookie(&app, &headers, &token), Json(about(&user))).into_response())
}

/// End the session.
async fn logout(State(app): Shared, headers: HeaderMap) -> Response {
    if let Some(token) = App::token(&headers) {
        let ended = app.sessions.lock().unwrap().remove(&token);
        if let Some(signed) = ended {
            app.store.log(&signed.user, "signed out");
        }
    }
    (cookie(&app, &headers, ""), Json(json!({}))).into_response()
}

/// What a page is told about an account.
fn about(user: &User) -> Value {
    json!({ "name": user.name, "callsign": user.callsign, "admin": user.admin, "mustChange": user.must_change })
}

/// A change to how long logs are kept.
#[derive(Deserialize)]
struct LogDays {
    days: u32,
}

/// Set how long logs are kept, and apply it at once.
async fn set_log_days(State(app): Shared, headers: HeaderMap, Json(given): Json<LogDays>) -> Reply {
    let admin = app.admin(&headers)?;
    let days = given.days.min(3650);
    app.store
        .change(|d| {
            d.log_days = Some(days);
            Ok(())
        })
        .map_err(bad)?;
    app.store.log(&admin.name, &format!("set logs to be kept for {days} days (0 keeps all)"));
    app.store.prune_logs();
    Ok(Json(json!({})))
}

/// Who is signed in.
async fn me(State(app): Shared, headers: HeaderMap) -> Reply {
    Ok(Json(about(&app.user(&headers)?)))
}

/// A password change request.
#[derive(Deserialize)]
struct Change {
    old: String,
    new: String,
}

/// Whether a new password is acceptable.
fn check_password(password: &str) -> Result<(), (StatusCode, String)> {
    if password.len() < store::MIN_PASSWORD {
        return Err(bad(format!("Use at least {} characters", store::MIN_PASSWORD)));
    }
    Ok(())
}

/// Change the signed-in user's password.
async fn password(
    State(app): Shared,
    headers: HeaderMap,
    Json(given): Json<Change>,
) -> Result<Response, (StatusCode, String)> {
    let user = app.user(&headers)?;
    if !store::verify(&given.old, &user.hash) {
        return Err(refuse(StatusCode::FORBIDDEN, "The current password is wrong"));
    }
    check_password(&given.new)?;
    let hash = store::hash(&given.new);
    app.store
        .change(|d| {
            let found = d.users.iter_mut().find(|u| u.name == user.name).ok_or("No such user")?;
            (found.hash, found.must_change) = (hash.clone(), false);
            Ok(())
        })
        .map_err(bad)?;
    // Keep this browser signed in; other sign-ins end with the old password.
    if let Some(token) = App::token(&headers) {
        if let Some(signed) = app.sessions.lock().unwrap().get_mut(&token) {
            signed.hash = hash;
        }
    }
    app.store.log(&user.name, "changed password");
    Ok(Json(json!({})).into_response())
}

/// Everything an administrator edits. Passwords never leave the gateway.
async fn overview(State(app): Shared, headers: HeaderMap) -> Reply {
    app.admin(&headers)?;
    let log_days = app.store.log_days();
    let live = app.live.lock().unwrap().clone();
    Ok(Json(app.store.read(|d| {
        let servers: Vec<Value> = d
            .servers
            .iter()
            .map(|s| {
                let mut value = serde_json::to_value(s).unwrap_or_default();
                value["password"] = json!("");
                value["hasPassword"] = json!(!s.password.is_empty());
                value["keys"] = json!(s.nodes.iter().map(|n| store::node_key(s, n)).collect::<Vec<_>>());
                value
            })
            .collect();
        let users: Vec<Value> = d
            .users
            .iter()
            .map(|u| {
                let mut value = about(u);
                value["disabled"] = json!(u.disabled);
                value["dtmf"] = json!(u.dtmf);
                value["access"] = json!(u.access);
                value["online"] = json!(live.get(&u.name).copied().unwrap_or(0) > 0);
                value
            })
            .collect();
        let calls: Vec<Value> = app
            .trunks
            .status()
            .into_iter()
            .map(|(node, up, people)| json!({ "node": node, "up": up, "people": people }))
            .collect();
        json!({ "servers": servers, "zones": d.zones, "users": users, "log": app.store.recent(), "logDays": log_days,
            "calls": calls,
            "brand": d.brand })
    })))
}

/// Servers and zones as edited under Administration.
#[derive(Deserialize)]
struct Setup {
    servers: Vec<Server>,
    zones: Vec<Zone>,
}

/// Apply new settings: update the calls and have open consoles reconnect.
fn reload_pages(app: &App) {
    app.connect_nodes();
    app.revision.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Save servers and zones. Blank passwords keep what was there.
async fn setup(State(app): Shared, headers: HeaderMap, Json(mut new): Json<Setup>) -> Reply {
    let admin = app.admin(&headers)?;
    app.store
        .change(|d| {
            for server in &mut new.servers {
                server.host = server.host.trim().to_string();
                server.user = server.user.trim().to_string();
                server.timeout_s = server.timeout_s.clamp(10, 600);
                if server.host.is_empty() {
                    return Err("Every server needs a host name or address".into());
                }
                // A blank password keeps the one already saved, but only for
                // the same place: it must not follow a changed address.
                if server.password.is_empty() {
                    let same = |o: &&Server| {
                        o.host.eq_ignore_ascii_case(&server.host) && o.port == server.port && o.user == server.user
                    };
                    server.password = d.servers.iter().find(same).map(|o| o.password.clone()).unwrap_or_default();
                }
                server.nodes.retain(|n| !n.number.trim().is_empty());
            }
            new.zones.retain(|z| !z.name.trim().is_empty());
            (d.servers, d.zones) = (std::mem::take(&mut new.servers), std::mem::take(&mut new.zones));
            Ok(())
        })
        .map_err(bad)?;
    reload_pages(&app);
    app.store.log(&admin.name, "changed servers or zones");
    Ok(Json(json!({})))
}

/// A node file to import.
#[derive(Deserialize)]
struct Import {
    text: String,
}

/// Load a node file exported by the desktop app.
async fn import(State(app): Shared, headers: HeaderMap, Json(given): Json<Import>) -> Reply {
    let admin = app.admin(&headers)?;
    let count = app.store.change(|d: &mut Data| d.import(&given.text)).map_err(bad)?;
    reload_pages(&app);
    app.store.log(&admin.name, &format!("imported {count} nodes"));
    Ok(Json(json!({ "nodes": count })))
}

/// A user as edited under Administration.
#[derive(Deserialize)]
struct Edit {
    name: String,
    #[serde(default)]
    callsign: String,
    /// Blank keeps the password.
    #[serde(default)]
    password: String,
    #[serde(default)]
    admin: bool,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    dtmf: bool,
    #[serde(default)]
    access: std::collections::BTreeMap<String, store::Access>,
}

/// Add or change a user.
async fn save_user(State(app): Shared, headers: HeaderMap, Json(edit): Json<Edit>) -> Reply {
    let admin = app.admin(&headers)?;
    let name = edit.name.trim().to_ascii_lowercase();
    if name.is_empty() || name.len() > 32 || !name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return Err(bad("A user name is letters, digits, dot, dash or underscore".into()));
    }
    let hash = if edit.password.is_empty() {
        None
    } else {
        check_password(&edit.password)?;
        Some(store::hash(&edit.password))
    };
    app.store
        .change(|d| {
            let user = match d.users.iter().position(|u| u.name == name) {
                Some(i) => &mut d.users[i],
                None if hash.is_none() => return Err("A new user needs a password".into()),
                None => {
                    d.users.push(User { name: name.clone(), ..User::default() });
                    d.users.last_mut().expect("just added")
                }
            };
            if let Some(hash) = hash {
                // Someone else set it, so the user picks their own next.
                (user.hash, user.must_change) = (hash, user.name != admin.name);
            }
            user.callsign = edit.callsign.trim().to_ascii_uppercase();
            (user.admin, user.disabled, user.dtmf, user.access) = (edit.admin, edit.disabled, edit.dtmf, edit.access);
            if !d.has_admin() {
                return Err("There must be at least one working administrator".into());
            }
            Ok(())
        })
        .map_err(bad)?;
    app.store.log(&admin.name, &format!("saved user {name}"));
    Ok(Json(json!({})))
}

/// Remove a user.
async fn delete_user(State(app): Shared, headers: HeaderMap, Path(name): Path<String>) -> Reply {
    let admin = app.admin(&headers)?;
    app.store
        .change(|d| {
            d.users.retain(|u| u.name != name);
            if !d.has_admin() {
                return Err("There must be at least one working administrator".into());
            }
            Ok(())
        })
        .map_err(bad)?;
    app.store.log(&admin.name, &format!("removed user {name}"));
    Ok(Json(json!({})))
}

/// The name and logo, which the sign-in page needs before anyone is known.
async fn brand(State(app): Shared) -> Json<Value> {
    Json(json!({
        "name": app.store.read(|d| d.brand.clone()),
        "logo": app.store.logo().is_some(),
        "version": asld_core::VERSION,
        "build": asld_core::build(),
        "copyright": asld_core::COPYRIGHT,
        "vibe": asld_core::VIBE,
        "license": asld_core::LICENSE_NOTE,
        "source": asld_core::SOURCE,
    }))
}

/// The uploaded logo.
async fn logo(State(app): Shared) -> Response {
    match app.store.logo() {
        Some((kind, bytes)) => ([(header::CONTENT_TYPE, kind)], bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// What a phone needs to put the console on its home screen.
async fn manifest(State(app): Shared) -> Response {
    let name = app.store.read(|d| d.brand.clone());
    let name = if name.is_empty() { "ASL Dispatch".to_string() } else { name };
    let body = json!({
        "name": name, "short_name": name, "start_url": "/", "scope": "/", "display": "standalone",
        "background_color": "#111827", "theme_color": "#1f2937",
        "icons": [{ "src": "/icon.png", "sizes": "512x512", "type": "image/png" }],
    });
    ([(header::CONTENT_TYPE, "application/manifest+json")], body.to_string()).into_response()
}

/// The home screen icon.
async fn icon(State(app): Shared) -> Response {
    let bytes = app.store.icon().unwrap_or_else(|| include_bytes!("../web/icon.png").to_vec());
    ([(header::CONTENT_TYPE, "image/png")], bytes).into_response()
}

/// Replace the home screen icon.
async fn set_icon(State(app): Shared, headers: HeaderMap, body: Bytes) -> Reply {
    app.admin(&headers)?;
    app.store.set_icon(&body).map_err(bad)?;
    Ok(Json(json!({})))
}

/// A new name for the pages.
#[derive(Deserialize)]
struct Brand {
    name: String,
}

/// Change the name shown.
async fn set_brand(State(app): Shared, headers: HeaderMap, Json(given): Json<Brand>) -> Reply {
    let admin = app.admin(&headers)?;
    let name: String = given.name.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    app.store
        .change(|d| {
            d.brand = name;
            Ok(())
        })
        .map_err(bad)?;
    app.store.log(&admin.name, "changed the name");
    Ok(Json(json!({})))
}

/// Replace the logo.
async fn set_logo(State(app): Shared, headers: HeaderMap, body: Bytes) -> Reply {
    let admin = app.admin(&headers)?;
    app.store.set_logo(Some(&body)).map_err(bad)?;
    app.store.log(&admin.name, "changed the logo");
    Ok(Json(json!({})))
}

/// Remove the logo.
async fn remove_logo(State(app): Shared, headers: HeaderMap) -> Reply {
    let admin = app.admin(&headers)?;
    app.store.set_logo(None).map_err(bad)?;
    app.store.log(&admin.name, "removed the logo");
    Ok(Json(json!({})))
}

/// Open a console's live connection.
async fn socket(
    State(app): Shared,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response, (StatusCode, String)> {
    if !same_origin(&headers) {
        return Err(refuse(StatusCode::FORBIDDEN, "Wrong origin"));
    }
    let user = app.user(&headers)?;
    if user.must_change {
        return Err(refuse(StatusCode::FORBIDDEN, "Choose a new password first"));
    }
    if app.live.lock().unwrap().get(&user.name).is_some_and(|&n| n >= MAX_LIVE) {
        return Err(refuse(StatusCode::TOO_MANY_REQUESTS, "Signed in from too many places"));
    }
    Ok(upgrade.max_message_size(16 * 1024).on_upgrade(move |socket| session::run(app, user, socket)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        pairs.iter().map(|(k, v)| (header::HeaderName::from_static(k), v.parse().unwrap())).collect()
    }

    #[test]
    fn default_password_is_for_the_local_network() {
        let lan: IpAddr = "192.168.1.5".parse().unwrap();
        assert!(local(&HeaderMap::new(), lan));
        assert!(!local(&HeaderMap::new(), "8.8.8.8".parse().unwrap()));
        assert!(!local(&headers(&[("x-forwarded-for", "8.8.8.8")]), lan));
        assert!(local(&headers(&[("x-forwarded-for", "10.0.0.2")]), lan));
    }

    #[test]
    fn requests_must_come_from_our_own_pages() {
        assert!(same_origin(&headers(&[("origin", "https://gw.example:8073"), ("host", "gw.example:8073")])));
        assert!(!same_origin(&headers(&[("origin", "https://evil.example"), ("host", "gw.example")])));
        assert!(!same_origin(&headers(&[("host", "gw.example")])));
    }
}
