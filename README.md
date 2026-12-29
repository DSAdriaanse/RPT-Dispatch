# ASL Dispatch

A native, open-source AllStarLink client that connects directly over IAX2.

**Status:** public beta. [Download](https://github.com/DSAdriaanse/RPT-Dispatch/releases). See [SPEC.md](SPEC.md) and [NOTES.md](NOTES.md).

**[User manual](docs/MANUAL.md):** for users and administrators, with diagrams of
direct and gateway modes.

## Gateway mode

Under Configure, Connection, the desktop app can work through a gateway instead
of calling the repeater servers itself. Sign in with the gateway's name or
address, your user name and password. A gateway with its own certificate shows
its fingerprint the first time, to compare with the one it printed at startup.
The nodes, zones and name come from the gateway, and stay connected; your
hotkeys, RC-28, controller, sound devices and theme stay on your computer. The
password is kept in the system keychain until you sign out. MDC is not sent
through a gateway yet, and the gateway's logo is not shown.

## The app

    cargo run --release -p asl-dispatch

**Load your nodes.** Drop a node file on the window, or use CONFIGURE,
Provisioning, which also exports one. The format is in [examples/nodes.example.json](examples/nodes.example.json);
it holds no usernames or passwords. Then enter your username and password under
CONFIGURE, Servers, and press Connect all.

**Hardware PTT.** An Icom RC-28 and a keyboard combination (CONFIGURE, Hardware)
are used only while **Hardware Control** is lit (pick one input under
Configure > Hardware: RC-28, game controller or keyboard shortcut), and it starts off. Releasing it
leaves both for other programs. On the RC-28, TRANSMIT is
always push to talk; the dial changes channel or volume; F1 and F2 each take a
press and a one second hold action. Sole use of the RC-28 is taken on Windows and
macOS if no other program has it open first; Linux cannot do that. Linux also
needs access to the device, in `/etc/udev/rules.d/70-rc28.rules`:

    KERNEL=="hidraw*", ATTRS{idVendor}=="0c26", ATTRS{idProduct}=="001e", TAG+="uaccess"

The keyboard combination needs X11 on Linux (not Wayland).

**Zones.** CONFIGURE, Zones groups nodes as a radio does. Only the active zone's
nodes are shown and connected; change zones with the selector above the nodes.

**Talk.** Hold a node's TALK button, or the large one at the bottom for the node
marked TX. Only one node is ever keyed. Use a headset.

- **While transmitting** all nodes are muted. CONFIGURE, Audio can instead mute
  only the node you are talking on.
- **SCAN** plays one node at a time from those marked Scan. The TX node takes
  priority. CONFIGURE, General sets the dwell time, or stops on the active node.
- **Ducking:** without SCAN, nodes other than the TX node play 6 dB lower. Change
  it under CONFIGURE, Audio.
- **DTMF** shows the keypad, which sends to the TX node.
- **CONFIGURE** opens its own window, with servers and nodes, audio, tones and MDC, general choices and the log.

Time-out, accurate busy detection, courtesy tone delay, busy lockout and MDC1200
are set once per server and apply to all its nodes. Passwords are kept in the
system keychain if you ask for that, never in the settings file.

**Accurate busy detection** needs the repeater administrator to add
`guilinkdefault = 0` to every node in `rpt.conf` and reload `app_rpt`. Without
it, busy lasts through the courtesy tone and hang time.

**MDC1200** is heard on the air by everyone. It is off until you choose start,
end or both and enter a four-digit unit ID.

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

## Gateway and web console

`asld-gateway` is a separate server program. Users sign in to it from a browser
and get the nodes they have been given, with one login and no node passwords.
The desktop app does not need it.

```
asld-gateway --import nodes.json
```

Then open `https://<that computer>:8073` and sign in as `admin` / `admin`. A new
password is required at once, and the default works only from the local network.
Then enter each server's node login under Administration > Nodes.
`nodes.json` is the file the desktop app exports (Configure > Provisioning); one
placed beside the program is loaded on first start. Servers, nodes, zones and
users can all be edited in the browser.

- **Connections:** the gateway holds one call to each node that has a login,
  shared by everyone, however many are signed in. The node sees one station;
  the activity log says who keyed. One person talks on a node at a time, and the
  others hear them.
- **Disconnecting a node** is for administrators. It takes the gateway's call
  down for everyone and keeps it down until one of them reconnects it. Other
  users have no connect or disconnect buttons.
- **Branding:** set your own name and logo under Administration > Branding.
- **Choppy transmit:** each "transmit end" line in the Activity log gives what
  arrived from the microphone and what went to the node. Audio is saved only
  with `--record-audio`, as `last-mic.wav`, `last-sent.wav` and
  `last-received.wav`. The activity log also has a `played` line from the page
  itself: how long it waited for audio, how often it ran dry and whether the
  microphone was open. `Listen only` in the menu keeps the microphone closed.
  `Keep screen awake`, on by default, stops a phone locking while the console is
  open (iPhone: iOS 18.4 or later for the home screen icon). Echo and noise
  removal are off unless turned on in the user's Settings.
- **On a phone:** open the page, then in Safari use Share > Add to Home Screen,
  or in Chrome use the menu > Add to Home screen. It uses your name and logo.
  This needs a certificate the phone trusts, so put the gateway behind a reverse
  proxy with a real one (`--http`). Sound stops if the phone locks or the app is
  left.
- **Activity:** sign-ins and sign-outs, consoles opened and closed, each
  transmission with its length, and DTMF, in the Activity tab and in daily
  files in the `logs` folder, kept for 7 days unless changed.
- **HTTPS:** on by default with a self-made certificate, because browsers allow
  the microphone only over HTTPS. A plain `http://` address is redirected. Behind a reverse proxy that does HTTPS, use
  `--http`; the proxy must pass WebSockets, keep the `Host` header and send
  `X-Forwarded-For` and `X-Forwarded-Proto`. Without `X-Forwarded-For`, everyone
  through the proxy looks local, so change the default password first.
- **Settings** are in `asld-gateway-data` beside the program (or `--data`). The
  file holds the node passwords, so keep it private.
- **Forgot the password:** `asld-gateway --reset-admin`.
- **Hardware in the browser:** the RC-28 needs Chrome or Edge. Game controllers
  and the space bar work only while the page is in front.
- **Not yet:** MDC1200.

To run it as a Linux service, save as `/etc/systemd/system/asld-gateway.service`:

```
[Unit]
Description=ASL Dispatch gateway
After=network-online.target

[Service]
ExecStart=/opt/asld-gateway/asld-gateway --data /var/lib/asld-gateway
DynamicUser=yes
StateDirectory=asld-gateway
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

## Credits and licence

Copyright © 2026 David Adriaanse, K6DSA. Vibe coded with Claude.

ASL Dispatch is free software: you can redistribute it and modify it under the
terms of the GNU General Public License, version 3 or later, as published by the
Free Software Foundation. It comes with no warranty, without even the implied
warranty of merchantability or fitness for a particular purpose.
