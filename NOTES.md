# Notes

## Decisions
- Own IAX2 core (`crates/core`, sans-io) instead of the `iax2` crate 0.2.2, which
  has no RADIO_KEY command and is built around registering to a PBX.
- The core has no desktop dependencies, so it can be reused on mobile.

## app_rpt behavior (read from source, version 3.11.1)
- With `rpt(NODE,X)` the node sends the text `!NEWKEY1!` on answer. The client
  must not echo it. Echoing switches the node to keying on audio.
- The node sends RADIO_KEY and RADIO_UNKEY to the client while it receives, which
  is what busy detection and talk deny will use.

## Tested
- Unit tests in `crates/core/tests`.
- Against a local Asterisk 20 (no app_rpt): call token, MD5 login, key/unkey
  frames, audio echo, DTMF echo, ping, hangup, wrong password, unknown number.

## Not yet tested
- A real AllStarLink node.
- Real microphone and speaker on any system.

## Next
- Owner tests on node 401: connect, hear traffic, key, speak, DTMF, busy message.
