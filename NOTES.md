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

## Phase 2 (desktop app)
- egui with the glow renderer. `crates/client` holds the socket, audio, the
  push-to-talk gate and the log, shared with the command line.
- Every PTT source goes through `gate.rs`. Lost connection, time-out or an
  unconfirmed hold unkeys until a fresh press.
- Explicit keying is the default. A dropped call is retried with backoff.
- Layout is fixed: controls grey out, they do not appear or disappear.
- The node display borrows its layout from the Ferrite firmware screen for the
  Radtel RT-950 (layout idea only, no code).
- Dark theme follows the Priority Watch console; high contrast is a light theme.
- Checked on Linux, on a virtual screen, against a local Asterisk. Not yet
  checked: real audio devices, the Windows and macOS keychains, a live node.

## Busy detection results (node 408)
- `--explicit-key` (number "0", name "0<user>") works: the node sends RADIO_KEY.
- By default the key stayed on about 3.8 s after the owner unkeyed, through the
  courtesy tone, so it follows the transmitter.
- With `guilinkdefault = 0` (tested by the owner, 2026-12-27) the node unkeyed
  as soon as the voice ended and sent no courtesy tone audio. The app should
  then play its own courtesy tone.
- Transmit and a long key hold work in explicit-key mode (owner, 2026-12-27).
