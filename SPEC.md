# ASL Dispatch spec

## Purpose and scope

Build a native, open-source AllStarLink client for Windows, macOS and Linux that replaces IAXRPT. It connects directly over IAX2 to several nodes at once, and each user supplies only a login.

- **Stack:** Rust core, GPL license, native desktop app first, with an optional web gateway later.
- **Server:** ASL3, starting with nodes 401–408 and 451–454 on `your.server.example`, UDP 4569.
- **Access:** each user has one password per server, which opens all nodes on that server. The app stores one login per server.
- **Out of scope for version 1:** mobile apps, QR setup, Web Transceiver mode, Node Mode and EchoLink.

## Features and acceptance criteria

| Feature | Done when |
| --- | --- |
| Simultaneous connections | 12 nodes stay connected at once; dropping one does not disturb the others |
| Simultaneous receive | Active nodes are mixed, each with its own volume, mute and activity light |
| Transmit selection | Exactly one node is marked for transmit; PTT never keys more than one |
| Zones | Named sets of nodes; only the active zone is shown and connected, and changing zones moves the connections. Carried in the node file |
| Talk permit | The microphone opens only after the tone has finished, so the tone is not transmitted |
| Scan resume | Carrier operated (quiet for a dwell time), time operated (after a set time, busy or not) or seek (stop) |
| Scan | Plays one active node at a time; the transmit node has priority; either moves on after an adjustable dwell time (3 s default) or stops on the active node |
| Ducking | Outside scan, nodes other than the transmit node play lower by a set amount (-6 dB default) |
| DTMF | Keypad and saved command buttons send to the transmit node |
| Audio mode | While transmitting, mute all nodes (default, simplex) or only the node being sent to |
| Provisioning | A Provisioning tab imports and exports the node file; an export holds no logins or unit IDs |
| Audio devices | Microphone and speaker are selectable and remembered |
| Credentials | Stored in the operating system keychain, never in a config file |
| Reconnect | A dropped call retries with backoff and shows its state |
| Activity log | Connects, disconnects, key-ups and errors carry timestamps |

### Transmit follow

The user chooses what happens to transmit selection when another node receives, as on a commercial radio. The screen always shows both the receiving node and the transmit node.

- **Manual (default):** transmit stays on the selected node until the user moves it.
- **Ask to switch:** the app offers to move transmit to the node just received. Ignoring the offer changes nothing.
- **Follow last received:** transmit moves to the node last heard.
- **Safety:** transmit never moves while PTT is held. A press goes to the node named on the button pressed.

### Server and node settings

The hierarchy is server, then nodes, then node settings. Anything true of the whole repeater system is set once per server.

- **Per server:** login, time-out timer (180 s by default), accurate busy detection, courtesy tone delay, busy lockout and MDC1200.
- **Per node:** number, name, scan and mute.
- **App-wide:** which tones play, transmit follow, only show active node, leave DTMF keypad open, theme, always on top, audio devices.
- **Courtesy tone delay:** with accurate busy on, the app waits this long after a node goes clear before playing its tone, to match the repeater.
- **Courtesy tone, active channel only** (default): it plays only for the transmit node, or the one scan has stopped on.
- **Node file:** a JSON list of servers and nodes can be imported. Personal values (username, unit ID, scan and mute) survive a re-import.

### MDC1200 begin and end of transmission IDs

An optional data burst sent inside the transmit audio, separate from the key and unkey signaling.

- **Selectable:** off, BOT only, EOT only, or both, set per server. Off by default.
- **Programmable:** 4-digit hex unit ID, entered per server. Sends PTT ID (opcode 01, argument 80 for BOT and 00 for EOT).
- **Timing:** key, pre-delay, BOT, then mic audio. On release, mic closes, EOT, tail, then unkey. The pre-delay is adjustable. A time-out still sends EOT.
- **Codec:** use G.711 µ-law on nodes with MDC on, since compressed codecs can corrupt the burst.
- **Code:** our own encoder. [mdc-encode-decode](https://github.com/atmatthewat/mdc-encode-decode) is GPL version 2 only, so it cannot be included in this GPL-3.0 project.
- **Done when:** a radio or decoder on the far end of a node reads the correct ID for both BOT and EOT.

### Talk permit tone

A MOTOTRBO-style four-tone warble that tells the operator to start talking. It plays in the operator’s own audio and is never transmitted.

- **Pattern:** 1569, 1046, 1569, then 1317 Hz, 40 ms each with no gaps. These values come from an [unofficial approximation](https://www.rogerbeeps.com/beeps/trbo-tpt/), so adjust by ear.
- **When:** on every PTT source, after the key is sent and any MDC BOT burst has finished. Mic audio opens when the tone ends.
- **Settings:** on or off. On by default.
- **Audio:** generated by the app, with no copied sound files. With open speakers it must not reach the mic.
- **Done when:** the warble is heard locally on each press, the far end does not hear it, and no first syllable is clipped.

### Talk deny tone

A low tone that tells the operator the press was refused.

- **Disconnected:** always denies when the selected node has no live connection.
- **Busy:** denies while the node is receiving someone else. This lockout is set per server, on by default, so it can be turned off where break-in is needed.
- **Behavior:** nothing is sent (no key, MDC or audio). A continuous low tone plays locally while PTT is held, with pitch tuned by ear. Release and press again to retry.
- **Protocol check:** app_rpt source shows the node sends radio key to the client while receiving. Confirm it on a live node.
- **Done when:** a press while disconnected or locked out sounds the tone and the node never keys.

### PTT and DTMF signaling

The client signals as IAXRPT does, inside the IAX2 session and not as audio tones.

- **Key and unkey:** IAX2 control frames, `RADIO_KEY` (subclass 12) and `RADIO_UNKEY` (13). A community [proof of concept](https://github.com/dougbram72/allstarpoc) describes these.
- **DTMF:** IAX2 DTMF frames.
- **Do not use:** `*99` and `#` phone-mode keying, VOX or whole-call keying.
- **Phase 1 check:** capture an IAXRPT session on UDP 4569 and match its frames. Confirm the chosen IAX2 library can send and receive them.

## PTT inputs and safety

Every PTT source is hold-to-talk by default and passes through one gate, so the same safety rules apply to all.

| Rule | Behavior |
| --- | --- |
| Hotkey choice | Unbound until set; requires two modifiers plus a key, such as Ctrl+Alt+F12 |
| Hardware Control switch | Off (at startup) releases the chosen input (RC-28, controller or hotkey); on takes it back. It keys only while it is on |
| Release | Key-up on release, device unplug, screen lock, sleep or lost connection |
| Time-out timer | Forces unkey at the server’s limit (180 s default) and requires a fresh press |
| Indicator | A clear transmit banner names the keyed node |

### Icom RC-28

The RC-28 is a USB HID device, vendor `0x0C26`, product `0x001E`. This layout comes from the community [FlexRC-28](https://github.com/ah2ej/FlexRC-28) project (GPL-3.0), which reverse-engineered it. Verify it on your unit.

| Control | Report data | Proposed use |
| --- | --- | --- |
| TRANSMIT button | Byte 5, bit 0, active low | PTT |
| F1 | Byte 5, bit 1 | Next transmit node |
| F2 | Byte 5, bit 2 | Scan on or off |
| Dial | Byte 3 direction, byte 1 speed | Receive volume |
| LEDs | Output report, byte 1, active low | Transmit, F1, F2 and link state |

Linux needs a udev rule to give the user access to the device.

## Look and feel

Proposed direction: a calm modern dispatch console, where the screen stays quiet until a node needs attention.

- **Modes:** dark (default) and high contrast.
- **Node display:** laid out like a handheld radio screen: state and timer bar, node number at the top right, large repeater name, link, busy mode, volume and log indicators, an audio level meter and a time-out bar. With several nodes, each is a card in one vertical stack with its own talk button, under a strip of server-wide settings. A Multi / Single switch on the main screen chooses between the cards and a single node. Single replaces the stack with the radio screen and a node list, and only that node is heard unless scan is on.
- **Main buttons:** DTMF, SCAN and CONFIGURE, which opens a separate window. The keypad is hidden until asked for.
- **Color means state only:** green receiving, red transmitting, amber scan or warning, grey disconnected.
- **High contrast:** a light theme: white background, black text, heavy black borders, strong state colors.
- **Style:** follows the Priority Watch console: slate background, rounded cards, a tinted status card.
- **Constant layout:** elements keep their places. Controls grey out instead of appearing or disappearing.
- **Done when:** every state is also shown by a word or icon, so it reads without color, in both modes.

### Controls (built)

- **RC-28:** TRANSMIT is fixed. Dial is channel (stiff, adjustable), volume or off. F1 and F2 each have a press and a 1 s hold action: channel up or down, zone up or down, mute, set TX to received, Multi / Single view, or nothing.
  Switching Multi / Single view is also assignable, here and on controller buttons.
- **Input:** one of none, Icom RC-28, game controller or keyboard shortcut. Controller buttons are added by pressing them, then given a function, including transmit.
- **Hardware Control:** a main-screen switch. Off (at startup) releases the chosen input to other programs.
- **Connect on startup:** on by default; connects the zone last used.
- **Sole use:** taken on Windows and macOS when the app opens the RC-28 first. Not possible on Linux.
- **While transmitting:** mute all (default), mute current, or full duplex, which needs a headset.

## Links and hosted configuration

A click on the priority watch console opens the app, connects to the node and shows it, in receive only.

`asldispatch://connect?node=401`

- The app registers the `asldispatch` scheme on all three systems. A running app takes the link instead of opening a second copy.
- A link never keys the transmitter, moves transmit selection, or carries a host or credentials.
- Only nodes in the loaded profile are accepted. The browser may ask before opening the app.

### Hosted profile

The app reads a public JSON file over HTTPS, then asks only for the user’s login.

The format is [examples/nodes.example.json](examples/nodes.example.json), the same file the app imports by hand.

- A first-run link, `asldispatch://setup?profile=<https URL>`, shows the URL and asks before loading it.
- The app refreshes the profile at launch and keeps a cached copy for offline use.
- A changed host or port needs the user’s approval, so an altered file cannot quietly redirect logins.
- The file holds no usernames or secrets.

## Architecture and platforms

*Diagram: One core owns every connection and the transmit gate (client architecture)*

Desktop interface · Nodes, scan, DTMF, log\
PTT inputs · Screen, hotkey, RC-28\
Links and profile · asldispatch:// and hosted JSON\
Rust core · One IAX2 call per node · Transmit gate and timer · Scan and mixer control · Reconnect and logging\
ASL3 nodes · IAX2 over UDP 4569\
Audio devices · Microphone and speaker

Every input goes through the core, so no button, key or link can bypass the transmit gate.

| Platform | Hotkey | RC-28 | Link registration |
| --- | --- | --- | --- |
| Windows | System hotkey | HID | Registry or installer |
| macOS | May need a privacy permission | HID | App bundle `Info.plist` |
| Linux X11 | System hotkey | HID with udev rule | `.desktop` file |
| Linux Wayland | Desktop portal, user assigns the key | HID with udev rule | `.desktop` file |

Wayland is the weak spot. The Rust `global-hotkey` crate’s [portal support](https://github.com/tauri-apps/global-hotkey/pull/162) was still an open pull request. Confirm that key release is reported before allowing hotkey PTT there.

## Build phases

Each phase ends with a test against live nodes before the next one starts.

1. **Protocol proof:** command-line client connects to one node, passes audio both ways and sends DTMF. Choose the IAX2 library here.
2. **Single-node app:** interface, audio devices, keychain login and on-screen PTT on all three systems.
3. **Multi-node:** simultaneous connections, mixing, transmit selection, scan, tones, MDC1200, node file import and the card interface.
4. **Hardware and keys:** hotkey and RC-28.
5. **Links and profile:** `asldispatch://` handling and the hosted JSON file.
6. **Release:** installers, signing and a short member guide.

Claude Code should write tests for the transmit gate first: release on unplug, sleep, disconnect and time-out.

### Later: web gateway

After phase 6, an optional server that lets outside users work the nodes from a browser, including on phones. It reuses the Rust core.

- **Off by default:** an administrator enables it.
- **Accounts:** each user has their own username and password, stored hashed. The gateway alone holds the IAX login, so users are never added to the repeater system.
- **Permissions:** per user, which nodes they may hear and which they may transmit on. Only licensed operators get transmit.
- **Safety:** the gateway enforces the time-out timer and unkeys when the browser disconnects or the page is hidden.
- **Accountability:** log who connected and who keyed, and when. Each user's name is sent with their call.
- **Hosting:** HTTPS only, behind a reverse proxy. Browsers require it for microphone access.
- **Open:** audio transport (WebRTC or WebSocket), and how well phones keep audio running with the screen off.

## Risks and open decisions

**Risks**

- The Rust `iax2` crate is experimental. If phase 1 stalls, fall back to `iaxclient` or [DroidStar](https://github.com/nostar/droidstar) code.
- [astar](https://github.com/rcludwick/astar) describes itself as a Rust AllStarLink IAX2 client under AGPL-3.0. Its features are not yet reviewed, so check it for overlap first.
- Your ASL3 nodes have not needed call tokens. Support them anyway so a server change does not lock clients out.

**Open decisions**

- [ ] Interface toolkit (suggested: egui or Slint)
- [ ] Whether a clicked link should also offer to move transmit selection
- [ ] Which DTMF command buttons ship in the profile
- [ ] Code signing for Windows and macOS releases

## Gateway (built, first version)

A separate program, `asld-gateway`; the desktop app keeps connecting directly.

- Each signed-in page runs the same engine as the app, with the browser as its
  microphone and speaker, so the transmit gate, time-out and busy lockout apply.
- One login per node server, held by the gateway. Users never see it.
- One call per node, held while the gateway runs and shared by all users. The
  node sees one caller. The gateway gives the floor to one user at a time,
  passes their audio to the others, and keeps one user's DTMF from being mixed
  with another's.
- Per user: listen or talk for each node, DTMF permission, disable.
- PTT must be confirmed continuously; a lost page or network unkeys.
- Audio is G.711 over the page's WebSocket (TCP), not WebRTC.
- Activity log records sign-ins and sign-outs, consoles opened and closed,
  transmissions with their length, DTMF and administrator actions.
- Administrators only disconnect or reconnect a node, for everyone; it stays
  down until reconnected. Users join their nodes automatically.
- Name and logo are set by an administrator.
- Later: sign-in from the desktop app, MDC1200, two-factor sign-in.
