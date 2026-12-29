// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Everything the gateway keeps, in one file: node servers, zones and users.

use chrono::{Days, NaiveDate};
use std::collections::{BTreeMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use serde::{Deserialize, Serialize};

pub const DEFAULT_ADMIN: &str = "admin";
pub const DEFAULT_PASSWORD: &str = "admin";
pub const MIN_PASSWORD: usize = 8;

/// Everything the gateway keeps, stored as gateway.json.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    pub servers: Vec<Server>,
    pub zones: Vec<Zone>,
    pub users: Vec<User>,
    /// The name shown on the web pages; blank for the program's own.
    pub brand: String,
    /// Days of activity log to keep; 0 keeps everything. Seven if never set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_days: Option<u32>,
}

pub const LOG_DAYS: u32 = 7;

/// A repeater server, its login and its nodes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub name: String,
    pub host: String,
    pub port: u16,
    /// The one login the gateway uses on this node server.
    pub user: String,
    pub password: String,
    pub timeout_s: u64,
    pub accurate_busy: bool,
    pub courtesy_delay_ms: u64,
    pub busy_lockout: bool,
    pub nodes: Vec<Node>,
}

impl Default for Server {
    fn default() -> Self {
        Server {
            name: String::new(),
            host: String::new(),
            port: 4569,
            user: String::new(),
            password: String::new(),
            timeout_s: 180,
            accurate_busy: false,
            courtesy_delay_ms: 0,
            busy_lockout: true,
            nodes: Vec::new(),
        }
    }
}

/// One node.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    pub number: String,
    pub name: String,
    /// In the scan group.
    pub scan: bool,
    /// Disconnected by an administrator: the gateway does not call it.
    pub off: bool,
}

impl Default for Node {
    fn default() -> Self {
        Node { number: String::new(), name: String::new(), scan: true, off: false }
    }
}

/// A named set of nodes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Zone {
    pub name: String,
    /// Node numbers, or "host:port/number" where a number is on two servers.
    pub nodes: Vec<String>,
}

/// What a user may do on a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Listen,
    Talk,
}

/// A gateway account. Only a hash of the password is kept.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct User {
    pub name: String,
    pub callsign: String,
    pub hash: String,
    pub admin: bool,
    pub disabled: bool,
    /// May send DTMF, which can command a node.
    pub dtmf: bool,
    pub must_change: bool,
    /// By [`node_key`]; "*" stands for every node.
    pub access: BTreeMap<String, Access>,
}

impl User {
    /// What this user may do with a node, if anything.
    pub fn access_to(&self, key: &str) -> Option<Access> {
        if self.admin {
            return Some(Access::Talk);
        }
        self.access.get(key).max_by_rank(self.access.get("*"))
    }
}

/// Combine a node's own access with the access given to all nodes.
trait MaxByRank {
    fn max_by_rank(self, other: Self) -> Option<Access>;
}

impl MaxByRank for Option<&Access> {
    /// The node's own entry wins over the one for every node.
    fn max_by_rank(self, other: Self) -> Option<Access> {
        self.or(other).copied()
    }
}

/// The name access rights and zones know a node by.
pub fn node_key(server: &Server, node: &Node) -> String {
    format!("{}:{}/{}", server.host.trim().to_ascii_lowercase(), server.port, node.number.trim())
}

impl Data {
    /// Whether a zone's member names this node.
    pub fn in_zone(zone: &Zone, server: &Server, node: &Node) -> bool {
        let key = node_key(server, node);
        zone.nodes.iter().any(|m| m.trim() == node.number.trim() || m.trim().eq_ignore_ascii_case(&key))
    }

    /// Take the servers and zones from a file the desktop app exported. Logins
    /// already entered for a server are kept.
    pub fn import(&mut self, text: &str) -> Result<usize, String> {
        #[derive(Deserialize)]
        struct File {
            version: u32,
            servers: Vec<Server>,
            #[serde(default)]
            zones: Vec<Zone>,
        }
        let file: File =
            serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("Not a node file: {e}"))?;
        if file.version != 1 || file.servers.iter().any(|s| s.host.trim().is_empty()) {
            return Err("Not a node file this version can read".into());
        }
        let mut count = 0;
        for mut new in file.servers {
            count += new.nodes.len();
            let same = |s: &&mut Server| s.host.eq_ignore_ascii_case(&new.host) && s.port == new.port;
            match self.servers.iter_mut().find(same) {
                Some(old) => {
                    (new.user, new.password) = (old.user.clone(), old.password.clone());
                    *old = new;
                }
                None => self.servers.push(new),
            }
        }
        for zone in file.zones {
            match self.zones.iter_mut().find(|z| z.name == zone.name) {
                Some(old) => *old = zone,
                None => self.zones.push(zone),
            }
        }
        Ok(count)
    }

    /// There must always be someone who can get back in.
    pub fn has_admin(&self) -> bool {
        self.users.iter().any(|u| u.admin && !u.disabled)
    }

    /// Find a user, ignoring case.
    pub fn user(&self, name: &str) -> Option<&User> {
        self.users.iter().find(|u| u.name.eq_ignore_ascii_case(name))
    }
}

/// Random bytes from the operating system.
pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    bytes
}

/// Hash a password with Argon2 and a fresh salt.
pub fn hash(password: &str) -> String {
    let salt = SaltString::encode_b64(&random::<16>()).expect("16 bytes is a valid salt");
    Argon2::default().hash_password(password.as_bytes(), &salt).expect("hashing").to_string()
}

/// Check a password against a stored hash.
pub fn verify(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

/// Write a file only its owner can read: it holds the node passwords.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_extension("new");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&temporary)?.write_all(bytes)?;
    std::fs::rename(temporary, path)
}

const LOG_LINES: usize = 500;

/// The name of one day's log file.
fn log_name(date: NaiveDate) -> String {
    format!("activity-{}.log", date.format("%Y-%m-%d"))
}

/// The daily log files, oldest first. Other files are left alone.
fn log_files(folder: &Path) -> Vec<(NaiveDate, PathBuf)> {
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let name = path.file_name()?.to_str()?;
            let date = name.strip_prefix("activity-")?.strip_suffix(".log")?;
            Some((NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?, path))
        })
        .collect();
    files.sort();
    files
}

/// Earlier versions kept one ever-growing file. File it under the day it was
/// last written, so that it ages out like the rest.
fn adopt_old_log(folder: &Path) {
    let old = folder.join("activity.log");
    let Ok(modified) = std::fs::metadata(&old).and_then(|m| m.modified()) else { return };
    let date = chrono::DateTime::<chrono::Local>::from(modified).date_naive();
    let to = folder.join("logs").join(log_name(date));
    if !to.exists() {
        let _ = std::fs::rename(old, to);
    }
}

/// The picture types accepted as a logo, told from how the file starts. SVG is
/// left out, as it can carry script.
fn image_kind(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

/// The settings folder: accounts, nodes, logo and logs.
pub struct Store {
    folder: PathBuf,
    data: Mutex<Data>,
    recent: Mutex<VecDeque<String>>,
    /// The day old logs were last cleared out.
    pruned: Mutex<Option<NaiveDate>>,
    /// Keep the audio of transmissions, for fault finding. Off unless asked for.
    record: bool,
}

impl Store {
    /// Read the folder's settings, or start fresh with the default account.
    pub fn open(folder: PathBuf) -> Result<Store, String> {
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let path = folder.join("gateway.json");
        let data = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let admin = User {
                    name: DEFAULT_ADMIN.into(),
                    hash: hash(DEFAULT_PASSWORD),
                    admin: true,
                    dtmf: true,
                    must_change: true,
                    ..User::default()
                };
                Data { users: vec![admin], ..Data::default() }
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let logs = folder.join("logs");
        std::fs::create_dir_all(&logs).map_err(|e| format!("{}: {e}", logs.display()))?;
        adopt_old_log(&folder);
        let mut recent = VecDeque::new();
        for (_, path) in log_files(&logs).iter().rev() {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            for line in text.lines().rev().take(LOG_LINES - recent.len()) {
                recent.push_front(line.to_string());
            }
            if recent.len() >= LOG_LINES {
                break;
            }
        }
        let store = Store {
            folder,
            data: Mutex::new(data),
            recent: Mutex::new(recent),
            pruned: Mutex::new(None),
            record: false,
        };
        store.change(|_| Ok(()))?;
        store.prune_logs();
        Ok(store)
    }

    /// Look at the settings.
    pub fn read<T>(&self, look: impl FnOnce(&Data) -> T) -> T {
        look(&self.data.lock().unwrap())
    }

    /// Apply a change and save it. Nothing changes if it is refused.
    pub fn change<T>(&self, edit: impl FnOnce(&mut Data) -> Result<T, String>) -> Result<T, String> {
        let mut data = self.data.lock().unwrap();
        let mut next = data.clone();
        let result = edit(&mut next)?;
        let text = serde_json::to_string_pretty(&next).map_err(|e| e.to_string())?;
        write_private(&self.folder.join("gateway.json"), text.as_bytes()).map_err(|e| format!("Not saved: {e}"))?;
        *data = next;
        Ok(result)
    }

    /// Where the uploaded logo is kept.
    fn logo_path(&self) -> PathBuf {
        self.folder.join("logo")
    }

    /// Where the home screen icon is kept.
    fn icon_path(&self) -> PathBuf {
        self.folder.join("icon.png")
    }

    /// The home screen icon made from the logo.
    pub fn icon(&self) -> Option<Vec<u8>> {
        std::fs::read(self.icon_path()).ok()
    }

    /// Keep a new home screen icon.
    pub fn set_icon(&self, bytes: &[u8]) -> Result<(), String> {
        if image_kind(bytes) != Some("image/png") {
            return Err("The icon must be a PNG".into());
        }
        write_private(&self.icon_path(), bytes).map_err(|e| format!("Not saved: {e}"))
    }

    /// The uploaded logo and its kind.
    pub fn logo(&self) -> Option<(&'static str, Vec<u8>)> {
        let bytes = std::fs::read(self.logo_path()).ok()?;
        Some((image_kind(&bytes)?, bytes))
    }

    /// Keep a new logo, or with `None` go back to having none.
    pub fn set_logo(&self, bytes: Option<&[u8]>) -> Result<(), String> {
        // The icon belongs to the logo it was made from.
        if bytes.is_none_or(|b| image_kind(b).is_some()) {
            let _ = std::fs::remove_file(self.icon_path());
        }
        let done = match bytes {
            Some(bytes) if image_kind(bytes).is_none() => return Err("The logo must be a PNG, JPEG or WebP".into()),
            Some(bytes) => write_private(&self.logo_path(), bytes),
            None => match std::fs::remove_file(self.logo_path()) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            },
        };
        done.map_err(|e| format!("Not saved: {e}"))
    }

    /// Keep audio from now on, or remove what an earlier run kept.
    pub fn record_audio(&mut self, on: bool) {
        self.record = on;
        if !on {
            for name in ["last-mic.wav", "last-sent.wav", "last-received.wav"] {
                let _ = std::fs::remove_file(self.folder.join(name));
            }
        }
    }

    /// Keep the audio of the last transmission, for finding faults in it.
    pub fn save_audio(&self, name: &str, samples: &[i16]) {
        if !self.record {
            return;
        }
        let size = samples.len() as u32 * 2;
        let mut wav = Vec::with_capacity(size as usize + 44);
        wav.extend(b"RIFF");
        wav.extend((size + 36).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        // PCM, one channel, 8 kHz, 16 bits.
        for (value, bytes) in [(16u32, 4), (1, 2), (1, 2), (8000, 4), (16000, 4), (2, 2), (16, 2)] {
            wav.extend(&value.to_le_bytes()[..bytes]);
        }
        wav.extend(b"data");
        wav.extend(size.to_le_bytes());
        samples.iter().for_each(|s| wav.extend(s.to_le_bytes()));
        let _ = write_private(&self.folder.join(name), &wav);
    }

    /// Add to the record of who did what, in today's file.
    pub fn log(&self, who: &str, what: &str) {
        let now = chrono::Local::now();
        if *self.pruned.lock().unwrap() != Some(now.date_naive()) {
            self.prune_logs();
        }
        let line = format!("{}  {who}  {what}", now.format("%Y-%m-%d %H:%M:%S"));
        let line: String = line.chars().filter(|c| !c.is_control()).collect();
        let path = self.folder.join("logs").join(log_name(now.date_naive()));
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path);
        if let Ok(mut file) = file {
            let _ = writeln!(file, "{line}");
        }
        let mut recent = self.recent.lock().unwrap();
        recent.push_back(line);
        if recent.len() > LOG_LINES {
            recent.pop_front();
        }
    }

    /// How many days of logs are kept.
    pub fn log_days(&self) -> u32 {
        self.read(|d| d.log_days.unwrap_or(LOG_DAYS))
    }

    /// Delete the log files older than the number of days kept.
    pub fn prune_logs(&self) {
        let today = chrono::Local::now().date_naive();
        *self.pruned.lock().unwrap() = Some(today);
        let days = self.log_days();
        if days == 0 {
            return;
        }
        let Some(oldest) = today.checked_sub_days(Days::new(u64::from(days - 1))) else { return };
        for (date, path) in log_files(&self.folder.join("logs")) {
            if date < oldest {
                let _ = std::fs::remove_file(path);
            }
        }
        let oldest = oldest.format("%Y-%m-%d").to_string();
        self.recent.lock().unwrap().retain(|line| line.get(..10).is_some_and(|d| d >= oldest.as_str()));
    }

    /// The latest log lines, oldest first.
    pub fn recent(&self) -> Vec<String> {
        self.recent.lock().unwrap().iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_older_than_the_days_kept_are_deleted() {
        let folder = std::env::temp_dir().join(format!("asld-logs-{}", std::process::id()));
        let logs = folder.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let today = chrono::Local::now().date_naive();
        let dated = |ago| logs.join(log_name(today.checked_sub_days(Days::new(ago)).unwrap()));
        for ago in [0, 6, 7, 30] {
            std::fs::write(dated(ago), "x\n").unwrap();
        }
        std::fs::write(logs.join("notes.txt"), "mine").unwrap();
        std::fs::write(folder.join("last-mic.wav"), "audio").unwrap();
        let mut store = Store::open(folder.clone()).unwrap();
        store.record_audio(false);
        store.save_audio("last-sent.wav", &[1, 2, 3]);
        assert!(dated(0).exists() && dated(6).exists() && logs.join("notes.txt").exists());
        assert!(!dated(7).exists() && !dated(30).exists());
        assert!(!folder.join("last-mic.wav").exists() && !folder.join("last-sent.wav").exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    fn server() -> Server {
        let node = |n: &str| Node { number: n.into(), name: n.into(), scan: true, off: false };
        Server { host: "Node.Example".into(), nodes: vec![node("401"), node("402")], ..Server::default() }
    }

    #[test]
    fn access_is_per_node_unless_admin() {
        let mut user = User::default();
        assert_eq!(user.access_to("node.example:4569/401"), None);
        user.access.insert("*".into(), Access::Listen);
        user.access.insert("node.example:4569/401".into(), Access::Talk);
        assert_eq!(user.access_to("node.example:4569/401"), Some(Access::Talk));
        assert_eq!(user.access_to("node.example:4569/402"), Some(Access::Listen));
        user.admin = true;
        assert_eq!(user.access_to("anything"), Some(Access::Talk));
    }

    #[test]
    fn import_keeps_the_login() {
        let mut data = Data { servers: vec![server()], ..Data::default() };
        (data.servers[0].user, data.servers[0].password) = ("gw".into(), "test".into());
        let file = r#"{"version":1,"servers":[{"host":"node.example","nodes":[{"number":"403","name":"C"}]}],
            "zones":[{"name":"Z","nodes":["403"]}]}"#;
        assert_eq!(data.import(file), Ok(1));
        assert_eq!((data.servers.len(), data.servers[0].user.as_str()), (1, "gw"));
        assert!(Data::in_zone(&data.zones[0], &data.servers[0], &data.servers[0].nodes[0]));
        assert!(data.import("nonsense").is_err());
    }

    #[test]
    fn passwords_are_hashed() {
        let h = hash("correct horse");
        assert!(verify("correct horse", &h) && !verify("wrong", &h) && !h.contains("correct"));
    }
}
