// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! One line of readable text per signaling datagram, for diagnostic logs.
//!
//! Login material (challenge, password hash, call token) is never written.

use crate::wire::{self, ie, Full, Packet};

/// `None` for audio, which is too frequent to log frame by frame.
pub fn describe(datagram: &[u8]) -> Option<String> {
    match wire::decode(datagram) {
        Some(Packet::Full(f)) if f.kind != wire::VOICE => Some(full(&f)),
        Some(_) => None,
        None => Some(format!("undecodable, {} bytes", datagram.len())),
    }
}

/// The audio carried by a datagram, if any.
pub fn audio(datagram: &[u8]) -> Option<Vec<u8>> {
    match wire::decode(datagram) {
        Some(Packet::Full(f)) if f.kind == wire::VOICE => Some(f.body),
        Some(Packet::Mini { payload, .. }) => Some(payload),
        _ => None,
    }
}

/// One line describing a full frame.
fn full(f: &Full) -> String {
    let (kind, name) = match f.kind {
        wire::DTMF => ("DTMF", format!("'{}'", f.subclass as char)),
        wire::CONTROL => ("CONTROL", control_name(f.subclass)),
        wire::IAX => ("IAX", iax_name(f.subclass)),
        wire::TEXT => ("TEXT", f.subclass.to_string()),
        10 => ("COMFORT_NOISE", f.subclass.to_string()),
        other => ("TYPE", format!("{other}/{}", f.subclass)),
    };
    let mut line = format!(
        "{kind} {name} ts={} oseq={} iseq={}{}",
        f.timestamp,
        f.oseq,
        f.iseq,
        if f.retransmit { " retry" } else { "" }
    );
    if f.kind == wire::IAX {
        line.push_str(&elements(&f.body));
    } else if f.kind == wire::TEXT {
        line.push_str(&format!(" {:?}", String::from_utf8_lossy(&f.body)));
    } else if !f.body.is_empty() {
        line.push_str(" data=");
        line.extend(f.body.iter().map(|b| format!("{b:02x}")));
    }
    line
}

/// The name of a control frame's type.
fn control_name(sub: u8) -> String {
    match sub {
        1 => "HANGUP",
        3 => "RINGING",
        4 => "ANSWER",
        5 => "BUSY",
        8 => "CONGESTION",
        12 => "RADIO_KEY",
        13 => "RADIO_UNKEY",
        _ => return sub.to_string(),
    }
    .into()
}

/// The name of an IAX frame's type.
fn iax_name(sub: u8) -> String {
    const NAMES: [&str; 12] =
        ["NEW", "PING", "PONG", "ACK", "HANGUP", "REJECT", "ACCEPT", "AUTHREQ", "AUTHREP", "INVAL", "LAGRQ", "LAGRP"];
    match sub {
        1..=12 => NAMES[sub as usize - 1].into(),
        18 => "VNAK".into(),
        40 => "CALLTOKEN".into(),
        _ => sub.to_string(),
    }
}

/// The information elements of a frame, with secrets left out.
fn elements(mut body: &[u8]) -> String {
    let mut out = String::new();
    while body.len() >= 2 {
        let (kind, len) = (body[0], body[1] as usize);
        let Some(data) = body.get(2..2 + len) else { break };
        body = &body[2 + len..];
        let text = || format!("{:?}", String::from_utf8_lossy(data));
        let hex = || data.iter().map(|b| format!("{b:02x}")).collect::<String>();
        out.push(' ');
        out.push_str(&match kind {
            ie::CHALLENGE => "challenge=(hidden)".into(),
            ie::MD5_RESULT => "md5=(hidden)".into(),
            ie::CALLTOKEN => "calltoken=(hidden)".into(),
            ie::CALLED_NUMBER => format!("called={}", text()),
            ie::CALLED_CONTEXT => format!("context={}", text()),
            ie::USERNAME => format!("user={}", text()),
            ie::CALLING_NUMBER => format!("calling={}", text()),
            ie::CALLING_NAME => format!("name={}", text()),
            ie::CAUSE => format!("cause={}", text()),
            _ => format!("ie{kind}={}", hex()),
        });
    }
    out
}
