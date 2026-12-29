// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Tests of one IAX2 call, playing the server's side by hand.

use std::time::{Duration, Instant};

use asld_core::wire::{self, control, iax, ie, Full, Packet};
use asld_core::{ulaw, Call, Config, Event};

fn cfg() -> Config {
    Config { username: "u".into(), secret: "s".into(), node: "401".into(), context: None, explicit_key: false }
}

fn server(oseq: u8, iseq: u8, kind: u8, subclass: u8, body: Vec<u8>) -> Vec<u8> {
    Full { src_call: 9, dst_call: 1, retransmit: false, timestamp: 5, oseq, iseq, kind, subclass, body }.encode()
}

fn sent(call: &mut Call) -> Vec<Packet> {
    std::iter::from_fn(|| call.poll_transmit()).map(|d| wire::decode(&d).unwrap()).collect()
}

fn full_subclasses(p: &[Packet], kind: u8) -> Vec<u8> {
    p.iter()
        .filter_map(|p| match p {
            Packet::Full(f) if f.kind == kind => Some(f.subclass),
            _ => None,
        })
        .collect()
}

fn up(now: Instant) -> Call {
    let mut c = Call::new(cfg(), 1, now);
    c.handle_datagram(&server(0, 1, wire::IAX, iax::ACCEPT, vec![]), now);
    c.handle_datagram(&server(1, 1, wire::CONTROL, control::ANSWER, vec![]), now);
    assert_eq!(c.poll_event(), Some(Event::Answered));
    sent(&mut c);
    c
}

#[test]
fn call_token_restarts_the_call() {
    let now = Instant::now();
    let mut c = Call::new(cfg(), 1, now);
    sent(&mut c);
    let mut body = Vec::new();
    wire::push_ie(&mut body, ie::CALLTOKEN, b"tok");
    c.handle_datagram(&server(0, 1, wire::IAX, iax::CALLTOKEN, body), now);
    let out = sent(&mut c);
    let Packet::Full(f) = &out[0] else { panic!() };
    assert_eq!((f.subclass, f.oseq, f.dst_call), (iax::NEW, 0, 0));
    assert_eq!(wire::find_ie(&f.body, ie::CALLTOKEN), Some(&b"tok"[..]));
}

#[test]
fn nothing_is_sent_to_the_node_unless_keyed() {
    let now = Instant::now();
    let mut c = up(now);
    c.send_voice(&[0xFF; 160], now);
    assert!(sent(&mut c).is_empty());

    c.set_keyed(true, now);
    c.send_voice(&[0xFF; 160], now);
    c.send_voice(&[0xFF; 160], now);
    let out = sent(&mut c);
    assert_eq!(full_subclasses(&out, wire::CONTROL), vec![control::RADIO_KEY]);
    assert_eq!(full_subclasses(&out, wire::VOICE).len(), 1);
    assert!(matches!(out[2], Packet::Mini { .. }));

    c.set_keyed(false, now);
    c.send_voice(&[0xFF; 160], now);
    let out = sent(&mut c);
    assert_eq!(full_subclasses(&out, wire::CONTROL), vec![control::RADIO_UNKEY]);
    assert_eq!(out.len(), 1);
}

#[test]
fn reports_remote_keying_and_never_echoes_newkey() {
    let now = Instant::now();
    let mut c = up(now);
    c.handle_datagram(&server(2, 1, wire::TEXT, 0, b"!NEWKEY1!\0".to_vec()), now);
    c.handle_datagram(&server(3, 1, wire::CONTROL, control::RADIO_KEY, vec![]), now);
    assert_eq!(c.poll_event(), Some(Event::Text("!NEWKEY1!".into())));
    assert_eq!(c.poll_event(), Some(Event::RemoteKeyed(true)));
    assert!(full_subclasses(&sent(&mut c), wire::TEXT).is_empty());
}

#[test]
fn audio_alone_marks_the_node_busy() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut c = up(start);
    let mini = wire::encode_mini(9, 20, &[0xFF; 160]);
    let busy = |c: &mut Call| {
        std::iter::from_fn(|| c.poll_event())
            .filter_map(|e| match e {
                Event::RemoteKeyed(on) => Some(on),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    c.handle_datagram(&mini, at(0));
    assert!(busy(&mut c).is_empty(), "one stray frame is not traffic");
    c.handle_datagram(&mini, at(20));
    assert_eq!(busy(&mut c), vec![true]);
    c.tick(at(200));
    assert!(busy(&mut c).is_empty());
    c.tick(at(400));
    assert_eq!(busy(&mut c), vec![false]);
}

#[test]
fn explicit_keying_is_requested_repeated_and_trusted() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut c = Call::new(Config { explicit_key: true, ..cfg() }, 1, start);
    let out = sent(&mut c);
    let Packet::Full(new) = &out[0] else { panic!() };
    assert_eq!(wire::find_ie(&new.body, ie::CALLING_NUMBER), Some(&b"0"[..]));
    assert_eq!(wire::find_ie(&new.body, ie::CALLING_NAME), Some(&b"0u"[..]));
    c.handle_datagram(&server(0, 1, wire::IAX, iax::ACCEPT, vec![]), start);
    sent(&mut c);
    c.handle_datagram(&server(1, 1, wire::CONTROL, control::ANSWER, vec![]), start);
    let out = sent(&mut c);
    assert!(out.iter().any(|p| matches!(p, Packet::Full(f) if f.kind == wire::TEXT && f.body == b"!NEWKEY!\0")));
    c.handle_datagram(&server(2, 2, wire::TEXT, 0, b"!NEWKEY!\0".to_vec()), start);
    while c.poll_event().is_some() {}
    sent(&mut c);

    let mini = wire::encode_mini(9, 20, &[0xFF; 160]);
    c.handle_datagram(&mini, at(0));
    c.handle_datagram(&mini, at(20));
    assert!(!std::iter::from_fn(|| c.poll_event()).any(|e| matches!(e, Event::RemoteKeyed(_))));

    c.set_keyed(true, at(100));
    sent(&mut c);
    c.handle_datagram(&server(3, 4, wire::IAX, iax::ACK, vec![]), at(100));
    c.tick(at(2200));
    assert!(full_subclasses(&sent(&mut c), wire::CONTROL).contains(&control::RADIO_KEY));
}

#[test]
fn logs_never_contain_login_material() {
    let mut body = Vec::new();
    wire::push_ie(&mut body, ie::MD5_RESULT, b"0123456789abcdef");
    wire::push_ie(&mut body, ie::CHALLENGE, b"424242");
    let line = asld_core::describe::describe(&server(0, 0, wire::IAX, iax::AUTHREP, body)).unwrap();
    assert!(line.contains("AUTHREP") && line.contains("hidden"));
    assert!(!line.contains("0123456789abcdef") && !line.contains("424242"));
}

#[test]
fn repeats_are_acked_but_not_delivered_twice() {
    let now = Instant::now();
    let mut c = up(now);
    let key = server(2, 1, wire::CONTROL, control::RADIO_KEY, vec![]);
    c.handle_datagram(&key, now);
    c.handle_datagram(&key, now);
    assert_eq!(c.poll_event(), Some(Event::RemoteKeyed(true)));
    assert_eq!(c.poll_event(), None);
    assert_eq!(full_subclasses(&sent(&mut c), wire::IAX), vec![iax::ACK, iax::ACK]);
}

#[test]
fn gives_up_when_the_server_is_silent() {
    let now = Instant::now();
    let mut c = Call::new(cfg(), 1, now);
    c.tick(now + Duration::from_secs(31));
    assert!(c.is_ended());
}

#[test]
fn ulaw_round_trip() {
    for byte in 0..=255u8 {
        // 0x7F is negative zero and decodes to the same value as 0xFF.
        let expect = if byte == 0x7F { 0xFF } else { byte };
        assert_eq!(ulaw::encode(ulaw::decode(byte)), expect);
    }
}
