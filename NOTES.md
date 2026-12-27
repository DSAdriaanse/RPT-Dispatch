# Notes

## Decisions
- Own IAX2 core (`crates/core`, sans-io) instead of the `iax2` crate 0.2.2, which
  has no RADIO_KEY command and is built around registering to a PBX.
- The core has no desktop dependencies, so it can be reused on mobile.

## app_rpt behavior (read from source, version 3.11.1)
- With `rpt(NODE,X)` the node sends the text `!NEWKEY1!` on answer. The client
  must not echo it. Echoing switches the node to keying on audio.
- On node 408 the owner saw RADIO_UNKEY but never RADIO_KEY, so the node appears
  to treat the link as keyed by audio, sending audio only during traffic (inferred
  from source, not confirmed). The core marks the node busy from RADIO_KEY if it
  ever arrives, otherwise from received audio.

## Tested
- Owner, Windows, node 408: connect, transmit audio, receive audio.
- Unit tests in `crates/core/tests`.
- Against a local Asterisk 20 (no app_rpt): call token, MD5 login, key/unkey
  frames, audio echo, DTMF echo, ping, hangup, wrong password, unknown number.

## Not yet tested
- Busy detection on a live node.
- Audio on Linux and macOS.

## Next
- Owner tests on node 401: connect, hear traffic, key, speak, DTMF, busy message.

## Busy detection results (node 408)
- `--explicit-key` (number "0", name "0<user>") works: the node sends RADIO_KEY.
- By default the key stayed on about 3.8 s after the owner unkeyed, through the
  courtesy tone, so it follows the transmitter.
- With `guilinkdefault = 0` (tested by the owner, 2026-12-27) the node unkeyed
  as soon as the voice ended and sent no courtesy tone audio. The app should
  then play its own courtesy tone.
- Transmit in explicit-key mode is not yet tested on a live node.
