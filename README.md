# ASL Dispatch

A native, open-source AllStarLink client that connects directly over IAX2.

**Status:** phase 1, a command-line protocol proof. See [SPEC.md](SPEC.md) and [NOTES.md](NOTES.md).

## Try phase 1

    cargo build --release
    target/release/asld-cli --host your.server.example --user NAME --node 401

The password is asked for at a hidden prompt, or read from `ASLD_SECRET`.
Enter keys and unkeys, digits followed by Enter send DTMF, and `q` quits.
Add `--tone` to send a test tone instead of the microphone. Use a headset.

Linux needs `libasound2-dev` to build.

## License

GPL-3.0-or-later.
