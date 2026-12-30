# ASL Dispatch user manual

ASL Dispatch lets you listen and talk on AllStarLink nodes from a computer or
phone, as a dispatch console does: several repeaters on one screen, zones, scan
and push to talk.

- [How it connects](#how-it-connects)
- [For users](#for-users)
- [For administrators](#for-administrators)

A gateway can be given your own name and logo, so the screen may not say "ASL
Dispatch". Examples here use `dispatch.example.org`. Use the address your
administrator gives you.

## How it connects

There are two ways to reach the repeaters.

### Direct mode

The desktop app calls the repeater servers itself.

```mermaid
flowchart LR
    A["Your computer<br/>desktop app"]
    B["Another user<br/>desktop app"]
    subgraph S1["Repeater server 1"]
        N1["Node 401"]
        N2["Node 402"]
    end
    subgraph S2["Repeater server 2"]
        N3["Node 451"]
    end
    A -- "IAX2, UDP 4569<br/>one call per node" --> S1
    A -- IAX2 --> S2
    B -- IAX2 --> S1
```

- Each user needs a node login (user name and password) for every server.
- Each user's computer holds its own calls to the nodes.

### Gateway mode

You sign in to a gateway, and the gateway calls the repeater servers.

```mermaid
flowchart LR
    P["Phone<br/>web browser"]
    W["Computer<br/>web browser"]
    D["Computer<br/>desktop app"]
    G["Gateway<br/>asld-gateway"]
    subgraph R["Repeater servers"]
        N["Nodes"]
    end
    P -- HTTPS --> G
    W -- HTTPS --> G
    D -- HTTPS --> G
    G -- "IAX2, one call per node,<br/>shared by everyone" --> N
```

- Each user has one gateway account and never sees a node password.
- A node sees one station however many people are signed in. The gateway's
  activity log records who talked.
- One person talks on a node at a time, and other gateway users hear them.

### Which should I use?

| | Direct | Gateway, desktop app | Gateway, web browser |
|---|---|---|---|
| Runs on | Windows, macOS, Linux | Windows, macOS, Linux | Phone, tablet or computer |
| Login | Node login per server | Gateway account | Gateway account |
| Servers, nodes, zones | You set them up | From the gateway | From the gateway |
| Icom RC-28 | Yes | Yes | Chrome or Edge |
| Talk key while another window is in front | Yes | Yes | No |
| MDC1200 | Yes | Not yet | Not yet |
| Delay | Lowest | Slightly more | Slightly more |

---

## For users

### Get the app

A browser needs nothing installed. For the desktop app, download `asl-dispatch`
for your system from the
[releases page](https://github.com/DSAdriaanse/RPT-Dispatch/releases), unzip it
and run it. The programs are not code signed, so your system may warn you about
them. If security software blocks one, ask your administrator rather than
switching protection off.

### Start in a browser (gateway)

1. Open the address you were given, for example `https://dispatch.example.org`.
2. Sign in. The first time, you are asked to choose a new password of at least
   8 characters.
3. Press **Open console**, and allow the microphone when asked.

**On a phone,** you can add the page to your home screen: in Safari use Share,
then Add to Home Screen; in Chrome use the menu, then Add to Home screen. This
works only when the gateway has a trusted certificate.

### Start in the desktop app (gateway)

1. Press **Sign in to a gateway instead**, or go to **CONFIGURE**,
   **Connection**, **Through a gateway**.
2. Enter the gateway address, your user name and password. A name such as
   `dispatch.example.org` uses the standard web port. For a gateway reached
   directly by number or local name, the port is 8073 unless you add another,
   as in `192.168.1.50:9000`. A public name on port 8073 needs `:8073`.
3. If asked about a certificate, compare the fingerprint with the one your
   administrator gives you. Trust it only if they match. If the app says a
   certificate has **changed**, check with your administrator before going on.

The first time, you are asked to choose a new password of at least 8
characters. The app then stays signed in. **Sign out** is under CONFIGURE, Connection.

### Start in the desktop app (direct)

1. Drop the node file from your administrator on the window, or use
   **CONFIGURE**, **Provisioning**, **Import node file**.
2. Under **CONFIGURE**, **Servers**, enter your user name and password for each
   server.
3. Press **Connect all**.

### Talk and listen

Each node has a card showing its state.

| State | Meaning |
|---|---|
| CLEAR | Connected and quiet |
| RECEIVING | Someone is talking |
| TRANSMITTING | You are talking |
| CONNECTING, RECONNECTING | Not ready yet |
| DISCONNECTED | No call to this node |

- **Hold TALK** on a card to talk on that node, and let go to listen.
- **TX** marks the node that the large TALK button at the bottom keys.
- **Mute** silences a node. **Scan** includes it in scanning.
- **Multi** shows every node in the zone. **Single** shows one.
- **Zones** work like the zone knob on a radio. Use the arrows or the list.
- **DTMF** opens the keypad and sends to the TX node.

Wait for the talk permit tone in the desktop app, and use a headset if you can.
A repeater has a time-out timer: if you hold too long you are unkeyed, and must
release and press again.

Through a gateway, the gateway unkeys you if it stops hearing from your button
for half a second, so a stalled network cannot hold a repeater keyed. If you are
still holding the button when the signal returns, it keys up again. What you said
during the gap may be lost, so repeat it.

### Scan

Press **SCAN** to hear one node at a time from those marked Scan. The TX node
takes priority. Choose how scan resumes:

- **Carrier operated:** moves on once the channel has been quiet.
- **Time operated:** moves on after a set time.
- **Seek:** stops on the active node.

You can also choose what happens when another node has traffic: keep transmit
where you put it, ask you (**Move Here**), or move to the last node heard.
These are under CONFIGURE, General in the app and SETTINGS in the browser.

### Settings

| What | Desktop app | Browser |
|---|---|---|
| Sound devices | CONFIGURE, Audio | The browser's or phone's own |
| Volume, what is muted while you talk | CONFIGURE, Audio | SETTINGS |
| Tones you hear | CONFIGURE, Tones & Telemetry | Not available |
| RC-28, game controller, keyboard | CONFIGURE, Hardware | SETTINGS, Hardware |
| Light high contrast theme | CONFIGURE, General | SETTINGS |

**Hardware** is used only while **HARDWARE CONTROL** is lit. Off, other
programs can use it. In the browser, the keyboard talk key is the space bar,
and hardware works only while the page is in front.

In the browser, **Keep screen awake** stops the phone locking while the console
is open, and **Listen only** keeps the microphone closed. **MENU** returns to
the start screen, where you can change your password or sign out.

### If something is wrong

| Problem | Try |
|---|---|
| "Wrong name or password" | Check both. After several wrong tries, wait five minutes. |
| App: "actively refused" or cannot reach the gateway | Check the address, and add the port if it is unusual. |
| Browser: listen only, no microphone | Allow the microphone for the site, then reload. Use `https://`. |
| "Sound was interrupted" | Tap the screen. |
| Phone goes silent in your pocket | Keep the console on screen. Sound stops when the phone locks or you leave the page. |
| Choppy or delayed audio | Try a better network. Tell your administrator the time it happened. |

---

## For administrators

### Prepare the repeater server

Each node is reached with an IAX login, as IAXRPT uses: a user in `iax.conf`
whose `context` in `extensions.conf` hands the call to `app_rpt` for your node
numbers. A default ASL3 system has an `[iaxrpt]` entry for this. See the
AllStarLink guides for
[iax.conf](https://allstarlink.github.io/config/iax_conf) and
[extensions.conf](https://allstarlink.github.io/config/extensions_conf).
Use a long password, and allow UDP 4569 from wherever the calls come from.

In direct mode those are your users' computers. With a gateway, it is only the
gateway.

**Accurate busy detection** (optional) needs `guilinkdefault = 0` on every node
in `rpt.conf` and an `app_rpt` reload. Without it, a node shows busy through the
courtesy tone and hang time. Turn it on per server only after that change.

### Direct mode: give users a node file

Set up servers, nodes and zones once in the desktop app, then use **CONFIGURE**,
**Provisioning**, **Export node file**. The file holds no user names, passwords
or unit IDs. Send it to users and give each their login separately. Importing a
newer file updates their servers and keeps their logins and scan choices.
[Example node file](../examples/nodes.example.json).

### Install the gateway

```mermaid
flowchart LR
    U["Users"] -- "HTTPS 443" --> X["nginx<br/>trusted certificate"]
    X -- "HTTPS 8073" --> G["asld-gateway"]
    G -- "IAX2, UDP 4569" --> R["Repeater servers"]
```

nginx is optional on a local network, and recommended for anyone connecting
from outside.

Download `asld-gateway` for your system from the
[releases page](https://github.com/DSAdriaanse/RPT-Dispatch/releases), unpack it
and run it:

```
asld-gateway
```

It listens on port 8073, keeps its settings in `asld-gateway-data` beside the
program, and prints its certificate fingerprint. On Windows, allow it through
the firewall. Ctrl+C stops it.

| Option | Purpose |
|---|---|
| `--listen ADDRESS` | Where to serve, default `0.0.0.0:8073` |
| `--data FOLDER` | Where settings are kept |
| `--http` | Plain HTTP, behind a proxy on the same machine that does HTTPS |
| `--import FILE` | Load a node file exported by the desktop app |
| `--reset-admin` | Set the admin account back to the default password |
| `--record-audio` | Keep the last transmission's audio, for fault finding |
| `--version` | Show the version and build date |

The version and build date are also shown at startup, on the web start screen
and at the top of Administration.

#### Run it as a Linux service

Put the program in `/opt/asld-gateway/` and save this as
`/etc/systemd/system/asld-gateway.service`:

```ini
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

```
sudo systemctl daemon-reload
sudo systemctl enable --now asld-gateway
journalctl -u asld-gateway
```

### First sign-in

1. **From the gateway's own network,** open `https://<gateway address>:8073`.
2. Sign in as `admin`, password `admin`, and choose a new password. Do this
   before the gateway can be reached from the internet.
3. Open **Administration**.

### Nodes and zones

Under **Nodes**, add each repeater server: host, port, the node login and
password, time-out timer, busy settings and its nodes. Or use **Import** with a
node file and then enter the logins. Press **Save**. Open consoles reconnect.

Under **Zones**, group nodes. With no zones, each user sees all the nodes they
have been given.

### Users

Give each person their own account under **Users**, **Add user**.

- Set a temporary password. They choose their own at first sign-in.
- **Nodes:** pick the usual level for **All nodes** (no access, listen only, or
  listen and talk), then change single nodes where they differ.
- **May send DTMF** allows the keypad. DTMF can control a repeater, so give it
  with care.
- **Administrator** gives every node and the Administration pages, and allows
  connecting and disconnecting the gateway's calls. Disconnecting takes a node
  down for everyone until an administrator reconnects it.
- **Disabled** blocks sign-in without removing the account.

The desktop app in gateway mode has no connect or disconnect buttons, even for
administrators. Use the web console for that.

### Name and logo

Under **Branding**, set a name and upload a PNG, JPEG or WebP logo up to 1 MB.
The desktop app shows the name only.

### Trusted certificate with nginx

A trusted certificate removes browser warnings and lets phones add the console
to the home screen. Point your name's DNS at your public address and forward
ports 80 and 443 to the nginx machine. Start with a port 80 site, using your own
name and gateway address:

```nginx
server {
    listen 80;
    server_name dispatch.example.org;

    location / {
        proxy_pass https://192.168.1.50:8073;
        proxy_http_version 1.1;
        proxy_set_header Host $http_host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_read_timeout 1h;
        proxy_send_timeout 1h;
        proxy_buffering off;
    }
}
```

Then let certbot add the certificate and the HTTPS lines:

```
sudo apt install certbot python3-certbot-nginx
sudo nginx -t && sudo systemctl reload nginx
sudo certbot --nginx -d dispatch.example.org
```

Do not leave out `X-Forwarded-For`: without it everyone looks local to the
gateway. If users inside your network cannot reach the public name, your router
needs hairpin NAT or a local DNS entry.

### Looking after it

- **Activity** shows sign-ins, each transmission and DTMF, and which node calls
  are up. There is one log file a day in the `logs` folder of the settings.
  Files older than 7 days are deleted. Change that under **Activity**, **Keep
  logs for**; 0 keeps them all.
- **Audio is not recorded.** To chase an audio fault, start the gateway with
  `--record-audio`: it then keeps the latest transmitted and received audio as
  `last-mic.wav`, `last-sent.wav` and `last-received.wav`. Tell your users. The
  next start without the option deletes them.
- **Backup:** copy the settings folder while the gateway is stopped. It holds
  node passwords, so keep it private.
- **Update:** stop the gateway, replace the program, start it again. Keep the
  settings folder.
- **Forgotten admin password:** run `asld-gateway --reset-admin` with the same
  `--data` folder, then sign in from the local network.

### Administrator troubleshooting

| Problem | Check |
|---|---|
| Node stays connecting or shows an error | Host, port and login; `iax.conf` and `extensions.conf`; UDP 4569 |
| Sign-in works, console never connects | The proxy must pass WebSockets and keep the `Host` header |
| `nginx -t` cannot load a certificate | The file does not exist yet. Start with the port 80 site above |
| "The default password works only from the gateway's own network" | Sign in locally and change it |
| A user cannot talk | Their level for that node, and whether someone else is talking |

## Credits and licence

Copyright © 2026 David Adriaanse, K6DSA. Vibe coded with Claude.

ASL Dispatch is free software: you can redistribute it and modify it under the
terms of the GNU General Public License, version 3 or later, as published by the
Free Software Foundation. It comes with no warranty, without even the implied
warranty of merchantability or fitness for a particular purpose.
