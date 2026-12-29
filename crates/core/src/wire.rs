// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! IAX2 wire format (RFC 5456), only the parts this client uses.

pub const DTMF: u8 = 1;
pub const VOICE: u8 = 2;
pub const CONTROL: u8 = 4;
pub const IAX: u8 = 6;
pub const TEXT: u8 = 7;

/// Subclasses of IAX frames.
pub mod iax {
    pub const NEW: u8 = 1;
    pub const PING: u8 = 2;
    pub const PONG: u8 = 3;
    pub const ACK: u8 = 4;
    pub const HANGUP: u8 = 5;
    pub const REJECT: u8 = 6;
    pub const ACCEPT: u8 = 7;
    pub const AUTHREQ: u8 = 8;
    pub const AUTHREP: u8 = 9;
    pub const INVAL: u8 = 10;
    pub const LAGRQ: u8 = 11;
    pub const LAGRP: u8 = 12;
    pub const VNAK: u8 = 18;
    pub const CALLTOKEN: u8 = 40;
}

/// Subclasses of control frames (Asterisk `AST_CONTROL_*`).
pub mod control {
    pub const HANGUP: u8 = 1;
    pub const ANSWER: u8 = 4;
    pub const BUSY: u8 = 5;
    pub const CONGESTION: u8 = 8;
    pub const RADIO_KEY: u8 = 12;
    pub const RADIO_UNKEY: u8 = 13;
}

/// Information element types.
pub mod ie {
    pub const CALLED_NUMBER: u8 = 1;
    pub const CALLING_NUMBER: u8 = 2;
    pub const CALLING_NAME: u8 = 4;
    pub const CALLED_CONTEXT: u8 = 5;
    pub const USERNAME: u8 = 6;
    pub const CAPABILITY: u8 = 8;
    pub const FORMAT: u8 = 9;
    pub const VERSION: u8 = 11;
    pub const CHALLENGE: u8 = 15;
    pub const MD5_RESULT: u8 = 16;
    pub const CAUSE: u8 = 22;
    pub const CALLTOKEN: u8 = 54;
}

pub const FORMAT_ULAW: u32 = 4;

/// A full IAX2 frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Full {
    pub src_call: u16,
    pub dst_call: u16,
    pub retransmit: bool,
    pub timestamp: u32,
    pub oseq: u8,
    pub iseq: u8,
    pub kind: u8,
    pub subclass: u8,
    pub body: Vec<u8>,
}

/// A decoded datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    Full(Full),
    Mini { src_call: u16, timestamp: u16, payload: Vec<u8> },
}

impl Full {
    /// The frame as bytes on the wire.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + self.body.len());
        out.extend_from_slice(&(0x8000 | self.src_call).to_be_bytes());
        let retry = if self.retransmit { 0x8000 } else { 0 };
        out.extend_from_slice(&(retry | self.dst_call).to_be_bytes());
        out.extend_from_slice(&self.timestamp.to_be_bytes());
        out.extend_from_slice(&[self.oseq, self.iseq, self.kind, self.subclass]);
        out.extend_from_slice(&self.body);
        out
    }
}

/// A mini frame carrying voice.
pub fn encode_mini(src_call: u16, timestamp: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(src_call & 0x7FFF).to_be_bytes());
    out.extend_from_slice(&timestamp.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// Read a datagram.
pub fn decode(buf: &[u8]) -> Option<Packet> {
    let word = |i: usize| u16::from_be_bytes([buf[i], buf[i + 1]]);
    if buf.len() < 4 {
        return None;
    }
    if word(0) & 0x8000 == 0 {
        // Source call 0 marks trunk and video frames, which we never ask for.
        if word(0) == 0 {
            return None;
        }
        return Some(Packet::Mini { src_call: word(0), timestamp: word(2), payload: buf[4..].to_vec() });
    }
    if buf.len() < 12 {
        return None;
    }
    // A set high bit means the subclass is a power of two (large codec ids).
    let subclass = if buf[11] & 0x80 != 0 { 0 } else { buf[11] };
    Some(Packet::Full(Full {
        src_call: word(0) & 0x7FFF,
        dst_call: word(2) & 0x7FFF,
        retransmit: word(2) & 0x8000 != 0,
        timestamp: u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]),
        oseq: buf[8],
        iseq: buf[9],
        kind: buf[10],
        subclass,
        body: buf[12..].to_vec(),
    }))
}

/// Append one information element.
pub fn push_ie(out: &mut Vec<u8>, kind: u8, data: &[u8]) {
    let data = &data[..data.len().min(255)];
    out.push(kind);
    out.push(data.len() as u8);
    out.extend_from_slice(data);
}

/// Returns the first element of `kind`; stops at a truncated element.
pub fn find_ie(mut body: &[u8], kind: u8) -> Option<&[u8]> {
    while body.len() >= 2 {
        let len = body[1] as usize;
        let data = body.get(2..2 + len)?;
        if body[0] == kind {
            return Some(data);
        }
        body = &body[2 + len..];
    }
    None
}
