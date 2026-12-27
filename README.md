# ASL Dispatch

A native, open-source AllStarLink client that connects directly over IAX2.

**Status:** phase 2, a single-node desktop app. See [SPEC.md](SPEC.md) and [NOTES.md](NOTES.md).

## The app

    cargo run --release -p asl-dispatch

Enter the server, username, password and node number, then Connect. Hold the talk
button with the mouse or a finger to transmit. Use a headset.
Always on top is on the Setup tab.

The password is kept in the system keychain if you ask for that, never in the
settings file. The Log tab can write a diagnostic file, next to the settings.

**Accurate busy detection** (Node tab) needs the repeater administrator to add
`guilinkdefault = 0` to the node in `rpt.conf` and reload `app_rpt`. Without it,
busy lasts through the courtesy tone and hang time.

## The command line

    cargo run --release -p asld-cli -- --host your.server.example --user NAME --node 401

The password is asked for at a hidden prompt, or read from `ASLD_SECRET`.
Enter keys and unkeys, digits followed by Enter send DTMF, and `q` quits.
`--tone` sends a test tone, `--log call.log` records every signaling frame without
the password, and `--voice-keyed` judges traffic from audio alone.

Linux needs `libasound2-dev` to build.

## License

GPL-3.0-or-later.

The bundled Inter font is under the SIL Open Font License 1.1.
