# ASL Dispatch 0.9.0-beta.1

The first public beta: a desktop app and a web gateway for listening and talking
on AllStarLink nodes. See the [user manual](https://github.com/DSAdriaanse/RPT-Dispatch/blob/main/docs/MANUAL.md).

**This is beta software that keys real transmitters.** Before relying on it,
check on your own nodes that they unkey if the app is closed, the network drops
or the gateway stops while you are talking. A time-out timer on the repeater
itself is your backstop. You are responsible for operating within your licence.

## Downloads

| Your system | Desktop app | Gateway |
|---|---|---|
| Windows (64-bit) | `asl-dispatch-…-windows-x64.zip` | `asld-gateway-…-windows-x64.zip` |
| Linux, PC | `asl-dispatch-…-linux-x64.tar.gz` | `asld-gateway-…-linux-x64.tar.gz` |
| Linux, ARM such as a Raspberry Pi | `asl-dispatch-…-linux-arm64.tar.gz` | `asld-gateway-…-linux-arm64.tar.gz` |
| macOS (Apple silicon) | `asl-dispatch-…-macos-arm64.tar.gz` | `asld-gateway-…-macos-arm64.tar.gz` |

`SHA256SUMS.txt` lists a checksum for each file.

The programs are not code signed. Windows SmartScreen or security software, and
macOS Gatekeeper, may warn about or block them. Download them only from this
page and compare the checksum.

## Known limits

- MDC1200 and the gateway's logo are not available in the desktop app's gateway
  mode. The web console has no MDC1200.
- A phone stops playing when it locks or you leave the page.
- Administrators have no two-factor sign-in, and the program has had no
  independent security review.
- The gateway keeps node passwords unencrypted in its settings folder. Protect
  that folder.
- The macOS and Linux builds, and ARM in particular, have had little or no
  testing on real hardware.

## Upgrading from a development build

Replace the program and keep the settings folder. The gateway files the old
`activity.log` with its daily logs, and removes audio recordings earlier builds
kept.

## Credits and licence

Copyright © 2026 David Adriaanse, K6DSA. Vibe coded with Claude.

ASL Dispatch is free software: you can redistribute it and modify it under the
terms of the GNU General Public License, version 3 or later, as published by the
Free Software Foundation. It comes with no warranty, without even the implied
warranty of merchantability or fitness for a particular purpose.
