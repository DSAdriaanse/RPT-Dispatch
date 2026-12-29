// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

// The web console: signing in, and the same screen as the desktop app.
import { adminPage } from '/admin.js';

const root = document.getElementById('root');

// Safari on iOS ignores the viewport's zoom limit, so refuse the pinch itself.
for (const type of ['gesturestart', 'gesturechange']) {
  document.addEventListener(type, (event) => event.preventDefault(), { passive: false });
}

// ---- helpers ----
export function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (key.startsWith('on')) node.addEventListener(key.slice(2), value);
    else if (key === 'class') node.className = value;
    else if (key in node && typeof value !== 'string') node[key] = value;
    else node.setAttribute(key, value);
  }
  node.append(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}

// Call the gateway and return its JSON, or throw what it said.
export async function api(method, path, body) {
  const response = await fetch(path, {
    method,
    headers: body ? { 'content-type': 'application/json' } : {},
    body: body ? JSON.stringify(body) : undefined,
  });
  if (!response.ok) throw new Error((await response.text()) || response.statusText);
  return response.json();
}

const stored = (key, fallback) => {
  try {
    return { ...fallback, ...JSON.parse(localStorage.getItem(key)) };
  } catch {
    return { ...fallback };
  }
};

const FUNCTIONS = {
  talk: 'Transmit (hold)',
  channelUp: 'Channel up',
  channelDown: 'Channel down',
  zoneUp: 'Zone up',
  zoneDown: 'Zone down',
  mute: 'Mute transmit node',
  setTx: 'Set TX to received',
  view: 'Multi / Single view',
  none: 'Nothing',
};

// What this browser remembers.
const prefs = stored('asld', {
  scan: false,
  solo: false,
  scanMode: 'carrier',
  dwell: 3,
  stay: 5,
  fullDuplex: false,
  muteAll: true,
  follow: 'manual',
  volume: 100,
  light: false,
  zone: 0,
  micCleanup: false,
  listenOnly: false,
  awake: true,
  channel: {},
  input: 'off',
  pad: [],
  dial: 'off',
  travel: 25,
  f1: 'channelDown',
  f1Hold: 'zoneUp',
  f2: 'channelUp',
  f2Hold: 'zoneDown',
  nodes: {},
});
const save = () => {
  try {
    localStorage.setItem('asld', JSON.stringify(prefs));
  } catch {
    /* private window */
  }
};
const theme = () => document.documentElement.classList.toggle('light', prefs.light);
theme();

let me = null;
let brand = { name: 'ASL Dispatch', logo: false };
// Version and credits, as the gateway reports them.
let program = {};

// Fetch the name, logo and credits shown on every screen.
export async function loadBrand() {
  const given = await api('GET', '/api/brand').catch(() => ({ name: '', logo: false }));
  brand = { name: given.name || 'ASL Dispatch', logo: given.logo };
  program = given;
  document.title = brand.name;
  if (brand.logo) document.querySelector('link[rel=icon]').href = '/logo';
}
const logo = (kind) => (brand.logo ? el('img', { class: kind, src: '/logo', alt: '' }) : null);

// ---- credits ----
// Shown wherever there is room: version, author, and the notice the GPL asks for.
export function credits() {
  if (!program.version) return null;
  return el(
    'div',
    { class: 'credits' },
    el('div', {}, `ASL Dispatch ${program.build}`),
    el('div', {}, `${program.copyright}. ${program.vibe}.`),
    el(
      'div',
      {},
      `${program.license} `,
      el('a', { href: program.source, target: '_blank', rel: 'noopener' }, 'Source and licence'),
    ),
  );
}

// ---- sign in ----
function loginPage(message = '') {
  const name = el('input', { placeholder: 'User name', autocomplete: 'username', required: true });
  const password = el('input', {
    type: 'password',
    placeholder: 'Password',
    autocomplete: 'current-password',
  });
  const error = el('p', { class: 'error' }, message);
  root.replaceChildren(
    el(
      'form',
      {
        class: 'center',
        onsubmit: async (e) => {
          e.preventDefault();
          try {
            me = await api('POST', '/api/login', { name: name.value, password: password.value });
            if (me.mustChange) passwordPage(password.value);
            else start();
          } catch (x) {
            error.textContent = x.message;
          }
        },
      },
      logo('logo'),
      el('h1', {}, brand.name),
      name,
      password,
      el('button', { class: 'on' }, 'Sign in'),
      error,
      credits(),
    ),
  );
  name.focus();
}

// The change password screen, forced or chosen.
function passwordPage(old, back) {
  const current = el('input', {
    type: 'password',
    placeholder: 'Current password',
    autocomplete: 'current-password',
  });
  const fresh = el('input', {
    type: 'password',
    placeholder: 'New password (8 or more)',
    autocomplete: 'new-password',
  });
  const again = el('input', {
    type: 'password',
    placeholder: 'New password again',
    autocomplete: 'new-password',
  });
  const error = el('p', { class: 'error' });
  root.replaceChildren(
    el(
      'form',
      {
        class: 'center',
        onsubmit: async (e) => {
          e.preventDefault();
          if (fresh.value !== again.value) {
            error.textContent = 'The two do not match.';
            return;
          }
          try {
            await api('POST', '/api/password', { old: old ?? current.value, new: fresh.value });
            me.mustChange = false;
            (back ?? start)();
          } catch (x) {
            error.textContent = x.message;
          }
        },
      },
      el('h1', {}, 'Choose a new password'),
      old ? null : current,
      fresh,
      again,
      el('button', { class: 'on' }, 'Save'),
      back ? el('button', { type: 'button', onclick: back }, 'Cancel') : null,
      error,
    ),
  );
}

// A click is needed before a browser will play or record anything.
function start() {
  root.replaceChildren(
    el(
      'div',
      { class: 'center' },
      logo('logo'),
      el('h1', {}, brand.name),
      el('p', { class: 'muted' }, `Signed in as ${me.name}.`),
      el('button', { class: 'on', onclick: () => console_() }, 'Open console'),
      me.admin
        ? el(
            'button',
            {
              onclick: () =>
                adminPage(root, async () => {
                  await loadBrand();
                  start();
                }),
            },
            'Administration',
          )
        : null,
      el('button', { onclick: () => passwordPage(null, start) }, 'Change password'),
      el('button', { onclick: signOut }, 'Sign out'),
      credits(),
    ),
  );
}

// Sign out and start over.
async function signOut() {
  await api('POST', '/api/logout').catch(() => {});
  location.reload();
}

// ---- the console ----
const state = {
  socket: null,
  nodes: [],
  zones: [],
  live: new Map(),
  selected: null,
  tx: null,
  scanning: null,
  offer: null,
  message: '',
  panel: null,
  engaged: false,
  learning: false,
  off: [],
};
let audio = null;

const zoneNodes = () => {
  if (!state.zones.length) return state.nodes;
  prefs.zone = Math.min(prefs.zone, state.zones.length - 1);
  return state.zones[prefs.zone].nodes.map((id) => state.nodes[id - 1]);
};
const liveOf = (id) => state.live.get(id) ?? { link: null, busy: false, level: 0 };
const nodeKey = (n) => `${n.server}/${n.number}`;
const choice = (n) => ({ scan: n.scan, muted: false, ...prefs.nodes[nodeKey(n)] });
const active = (id) => ['connecting', 'connected', 'reconnecting'].includes(liveOf(id).link?.state);
const send = (message) => {
  if (state.socket?.readyState === WebSocket.OPEN) state.socket.send(JSON.stringify(message));
};
const options = () => send({ t: 'options', ...prefs });

// The channel last used in each zone, so leaving the page does not lose it.
function remember(id) {
  if (!zoneNodes().some((n) => n.id === id)) return;
  prefs.channel[prefs.zone] = id;
  save();
}
// The node last used in this zone, or the first.
function remembered() {
  const shown = zoneNodes();
  return (shown.find((n) => n.id === prefs.channel[prefs.zone]) ?? shown[0])?.id ?? null;
}
// Tell the gateway a node's scan and mute choices.
function sendChoice(n) {
  send({ t: 'set', id: n.id, ...choice(n) });
}
// Ask to listen to a node.
function connect(id) {
  send({ t: 'connect', id });
  state.live.set(id, { ...liveOf(id), link: { state: 'connecting' } });
}
// Stop listening to a node.
function disconnect(id) {
  send({ t: 'disconnect', id });
  state.live.delete(id);
}
// Listen to every node in the zone.
function connectAll() {
  zoneNodes()
    .filter((n) => !active(n.id))
    .forEach((n) => connect(n.id));
  render();
}

// The gateway's own calls to the nodes, which everyone shares.
const isOff = (id) => state.off.includes(id);
// Administrators: drop or restore the gateway's calls for everyone.
function link(nodes, on) {
  const what = nodes.length === 1 ? `${nodes[0].number} ${nodes[0].name}` : `all ${nodes.length} nodes shown`;
  if (!on && !confirm(`Disconnect ${what} for everyone? It stays down until an administrator reconnects it.`))
    return;
  send({ t: 'link', ids: nodes.map((n) => n.id), on });
}
// Make a node the transmit node.
function select(id) {
  if (ptt.held.size) return;
  state.selected = id;
  remember(id);
  state.offer = null;
  send({ t: 'select', id });
  render();
}
// Move to another zone.
function setZone(zone) {
  if (ptt.held.size || state.tx || !state.zones.length) return;
  const count = state.zones.length;
  // Leave the old zone's calls; the gateway keeps them up.
  [...state.live.keys()].forEach(disconnect);
  prefs.zone = (zone + count) % count;
  save();
  const last = remembered();
  if (last) select(last);
  connectAll();
  render();
}

// ---- push to talk ----
// Each source holds by name. The gateway unkeys unless it keeps hearing from
// us, so a lost page or network cannot leave a repeater keyed.
const ptt = {
  held: new Set(),
  sent: 0,
  press(source) {
    if (this.held.has(source)) return;
    // Never key up with a microphone that has been taken away.
    if (audioLost()) {
      restoreAudio();
      return;
    }
    if (prefs.listenOnly) {
      flash('Listen only is on. Turn it off in MENU to talk.');
      return;
    }
    this.held.add(source);
    this.confirm(true);
    render();
  },
  release(source) {
    if (!this.held.delete(source)) return;
    // The gateway runs a little behind the microphone: let the last word out.
    if (!this.held.size)
      setTimeout(() => {
        if (!this.held.size) send({ t: 'ptt', down: false });
      }, 150);
    render();
  },
  confirm(now = false) {
    if (!this.held.size || (!now && performance.now() - this.sent < 100)) return;
    this.sent = performance.now();
    send({ t: 'ptt', down: true });
  },
  releaseAll() {
    [...this.held].forEach((s) => this.release(s));
  },
};
setInterval(() => ptt.confirm(), 100);

// A button that talks on a node while held.
function talkButton(source, id, ...label) {
  return el(
    'button',
    {
      class: `talk${state.tx === id && id !== null ? ' keyed' : ''}`,
      'data-talk': source,
      onpointerdown: (e) => {
        e.preventDefault();
        if (id !== null && state.selected !== id) select(id);
        ptt.press('screen');
      },
      oncontextmenu: (e) => e.preventDefault(),
    },
    ...label,
  );
}
for (const event of ['pointerup', 'pointercancel']) addEventListener(event, () => ptt.release('screen'));
addEventListener('blur', () => {
  ptt.release('screen');
  ptt.release('space');
});
document.addEventListener('visibilitychange', () => {
  if (document.hidden) {
    ptt.release('screen');
    ptt.release('space');
    ptt.release('pad');
    padHeld.clear();
  }
});

// ---- audio ----
const ulawDecode = (byte) => {
  const b = ~byte & 0xff;
  const v = ((((b & 0x0f) << 3) + 0x84) << ((b >> 4) & 7)) - 0x84;
  return b & 0x80 ? -v : v;
};
const ulawEncode = (sample) => {
  const sign = sample < 0 ? 0x80 : 0;
  const v = Math.min(Math.abs(sample), 32635) + 0x84;
  let exponent = 7;
  for (let mask = 0x4000; !(v & mask) && exponent > 0; mask >>= 1) exponent -= 1;
  return ~(sign | (exponent << 4) | ((v >> (exponent + 3)) & 0x0f)) & 0xff;
};

// Open the microphone and speaker for the console.
async function openAudio() {
  // The microphone first: opening it can change the rate the phone's sound
  // hardware runs at, and a player set up before that stutters on iOS.
  if (navigator.audioSession) navigator.audioSession.type = prefs.listenOnly ? 'playback' : 'play-and-record';
  let stream = null;
  if (!prefs.listenOnly)
    try {
      // Echo and noise removal can chop speech up, so they are off unless asked
      // for. Received audio is muted while talking, so there is little to echo.
      const clean = prefs.micCleanup;
      stream = await navigator.mediaDevices.getUserMedia({
        audio: { echoCancellation: clean, noiseSuppression: clean, autoGainControl: true },
      });
    } catch {
      state.message =
        location.protocol === 'https:' || location.hostname === 'localhost'
          ? 'No microphone: you can listen only. Allow it in the browser and reload.'
          : 'Browsers allow the microphone only over HTTPS: you can listen only.';
    }
  const context = new AudioContext();
  await context.audioWorklet.addModule('/audio.js');
  // Another app, a call or the lock screen can take the sound away.
  context.onstatechange = () => {
    if (audio?.context === context) noticeAudio();
  };
  const playback = new AudioWorkletNode(context, 'playback', { outputChannelCount: [2] });
  const volume = new GainNode(context, { gain: prefs.volume / 100 });
  playback.connect(volume).connect(context.destination);
  audio = { context, playback, volume, mic: stream };
  playback.port.onmessage = (e) => send({ t: 'heard', ...e.data, mic: !!stream });
  await context.resume();
  if (!stream) return;
  stream.getAudioTracks()[0].onended = () => {
    if (audio?.mic === stream) restoreAudio();
  };
  const capture = new AudioWorkletNode(context, 'capture');
  context.createMediaStreamSource(stream).connect(capture);
  // Silent, but it keeps the capture running.
  capture.connect(new GainNode(context, { gain: 0 })).connect(context.destination);
  capture.port.onmessage = (e) => {
    // This arrives even when the page is in the background.
    ptt.confirm();
    if (!(ptt.held.size || state.tx !== null) || state.socket?.readyState !== WebSocket.OPEN) return;
    state.socket.send(Uint8Array.from(e.data, ulawEncode));
  };
}

// iPhones and iPads cut the microphone off when locked or left, and do not give
// it back to the same page on their own.
const APPLE_TOUCH =
  /iP(hone|ad|od)/.test(navigator.userAgent) ||
  (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);
const LOST = 'Sound was interrupted. Tap anywhere to restore it.';

// Whether sound has been taken away, by a call or the lock screen.
function audioLost() {
  if (!audio) return true;
  const track = audio.mic?.getAudioTracks()[0];
  return audio.context.state !== 'running' || (!!track && (track.readyState !== 'live' || track.muted));
}
// Tell the user when sound is lost, and clear that when it returns.
function noticeAudio() {
  const message = audioLost() ? LOST : state.message === LOST ? '' : state.message;
  if (message === state.message) return;
  state.message = message;
  render();
}
// Let go of the microphone and speaker.
function closeAudio() {
  if (!audio) return;
  const { context, mic } = audio;
  audio = null;
  mic?.getTracks().forEach((t) => t.stop());
  context.close().catch(() => {});
}
let restoring = null;
// Close and reopen the sound.
function restoreAudio() {
  restoring ??= (async () => {
    closeAudio();
    await openAudio().catch(() => {});
    // Locked again while it was being rebuilt.
    if (document.hidden && APPLE_TOUCH) closeAudio();
    restoring = null;
    noticeAudio();
  })();
}
document.addEventListener('visibilitychange', () => {
  if (!state.socket) return;
  if (document.hidden) {
    // Let go of the sound once and cleanly, rather than have it pulled away.
    if (APPLE_TOUCH) {
      ptt.releaseAll();
      closeAudio();
    }
  } else if (audioLost()) {
    restoreAudio();
  }
});
// ---- keeping the screen on ----
let wake = null;
let waking = false;
// The browser drops the lock whenever the page is hidden, so ask again.
async function keepAwake() {
  if (!prefs.awake || !state.socket || document.hidden) {
    wake?.release().catch(() => {});
    wake = null;
    return;
  }
  if (waking || (wake && !wake.released) || !navigator.wakeLock) return;
  waking = true;
  // Refused in low power mode, for one: the next touch tries again.
  try {
    wake = await navigator.wakeLock.request('screen');
  } catch {
    wake = null;
  }
  waking = false;
}
document.addEventListener('visibilitychange', () => keepAwake());
addEventListener('pointerdown', () => keepAwake(), true);

// iOS may only allow sound to start from a touch.
addEventListener(
  'pointerdown',
  () => {
    if (state.socket && audioLost()) restoreAudio();
  },
  true,
);

// ---- connection to the gateway ----
async function console_() {
  await openAudio();
  open();
}

// Open the live connection, reconnecting whenever it drops.
function open() {
  const scheme = location.protocol === 'https:' ? 'wss' : 'ws';
  const socket = new WebSocket(`${scheme}://${location.host}/ws`);
  socket.binaryType = 'arraybuffer';
  state.socket = socket;
  keepAwake();
  let reload = false;
  socket.onmessage = (e) => {
    if (typeof e.data !== 'string') {
      audio?.playback.port.postMessage(Int16Array.from(new Uint8Array(e.data), ulawDecode));
      return;
    }
    const m = JSON.parse(e.data);
    if (m.t === 'reload') reload = true;
    else receive(m);
  };
  socket.onclose = async () => {
    ptt.releaseAll();
    state.live.clear();
    state.tx = state.scanning = null;
    state.message = reload ? 'Settings changed. Reconnecting.' : 'Lost the gateway. Reconnecting.';
    render();
    try {
      me = await api('GET', '/api/me');
    } catch (x) {
      if (/sign in/i.test(x.message)) {
        location.reload();
        return;
      }
    }
    setTimeout(open, reload ? 200 : 2000);
  };
}

// Act on one message from the gateway.
function receive(m) {
  switch (m.t) {
    case 'hello': {
      state.nodes = m.nodes;
      state.zones = m.zones;
      state.message = m.nodes.length ? '' : 'No nodes have been assigned to you yet.';
      options();
      state.nodes.forEach(sendChoice);
      state.selected = remembered();
      if (state.selected) send({ t: 'select', id: state.selected });
      connectAll();
      break;
    }
    case 'link':
      state.live.set(m.id, {
        ...liveOf(m.id),
        link: m.link,
        ...(m.link.state === 'connected' ? {} : { busy: false }),
      });
      break;
    case 'busy':
      state.live.set(m.id, { ...liveOf(m.id), busy: m.on });
      break;
    case 'levels':
      for (const [id, live] of state.live) live.level = m.v[id] ?? 0;
      drawMeters();
      return;
    case 'off':
      state.off = m.ids;
      break;
    case 'selected':
      state.selected = m.id;
      remember(m.id);
      break;
    case 'offer':
      state.offer = m.id;
      break;
    case 'scanning':
      state.scanning = m.id;
      break;
    case 'tx':
      state.tx = m.id;
      state.message = '';
      break;
    case 'timeout':
      flash('Time-out: release and press again.');
      break;
    case 'denied':
      flash(`Cannot transmit: ${m.why}.`);
      break;
    case 'notice':
      flash(m.text);
      break;
    default:
      return;
  }
  render();
}

let flashTimer;
// Show a message for a few seconds.
function flash(text) {
  state.message = text;
  clearTimeout(flashTimer);
  flashTimer = setTimeout(() => {
    state.message = '';
    render();
  }, 5000);
}

// ---- hardware ----
function act(name) {
  const nodes = zoneNodes();
  const at = nodes.findIndex((n) => n.id === state.selected);
  const step = (up) => {
    if (at >= 0) select(nodes[(at + (up ? 1 : nodes.length - 1)) % nodes.length].id);
  };
  if (name === 'channelUp') step(true);
  else if (name === 'channelDown') step(false);
  else if (name === 'zoneUp') setZone(prefs.zone + 1);
  else if (name === 'zoneDown') setZone(prefs.zone - 1);
  else if (name === 'view') {
    prefs.solo = !prefs.solo;
    save();
    options();
    render();
  } else if (name === 'mute' && at >= 0) toggle(nodes[at], 'muted');
  else if (name === 'setTx') {
    const heard = state.scanning ?? nodes.find((n) => liveOf(n.id).busy)?.id;
    if (heard) select(heard);
  }
}

// Switch a node's scan or mute.
function toggle(n, what) {
  prefs.nodes[nodeKey(n)] = { ...choice(n), [what]: !choice(n)[what] };
  save();
  sendChoice(n);
  render();
}

addEventListener('keydown', (e) => {
  if (e.code !== 'Space' || prefs.input !== 'keyboard' || !state.engaged) return;
  if (/^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName)) return;
  e.preventDefault();
  if (!e.repeat) ptt.press('space');
});
addEventListener('keyup', (e) => {
  if (e.code === 'Space' && prefs.input === 'keyboard') {
    e.preventDefault();
    ptt.release('space');
  }
});

// Game controllers report only to the page in front.
const padHeld = new Set();
let padSeen = null;
// Watch game controller buttons, once per screen refresh.
function pads() {
  requestAnimationFrame(pads);
  const wanted = prefs.input === 'controller' && (state.engaged || state.learning) && !document.hidden;
  if (!wanted) {
    padSeen = null;
    padHeld.clear();
    ptt.release('pad');
    return;
  }
  const down = new Map();
  for (const pad of navigator.getGamepads?.() ?? []) {
    pad?.buttons.forEach((b, i) => {
      if (b.pressed) down.set(`${pad.id}|${i}`, { device: pad.id, button: i });
    });
  }
  // Buttons already down when we start looking count once released.
  if (padSeen === null) padSeen = new Set(down.keys());
  for (const key of [...padSeen]) if (!down.has(key)) padSeen.delete(key);
  for (const key of [...padHeld]) if (!down.has(key)) padHeld.delete(key);
  let talk = false;
  for (const [key, b] of down) {
    if (padSeen.has(key)) continue;
    const bound = prefs.pad.find((p) => p.device === b.device && p.button === b.button);
    if (!padHeld.has(key)) {
      padHeld.add(key);
      if (state.learning) {
        state.learning = false;
        if (!bound) {
          prefs.pad.push({ ...b, action: 'none' });
          save();
        }
        render();
        continue;
      }
      if (bound && bound.action !== 'talk') act(bound.action);
    }
    if (bound?.action === 'talk' && state.engaged) talk = true;
  }
  if (talk) ptt.press('pad');
  else ptt.release('pad');
}
requestAnimationFrame(pads);

// Icom RC-28 over WebHID, where the browser has it.
const rc28 = {
  device: null,
  f: [false, false],
  since: [0, 0],
  fired: [false, false],
  travel: 0,
  lastTurn: 0,
  armed: false,
  async take(ask) {
    if (!navigator.hid) return;
    const filter = { vendorId: 0x0c26, productId: 0x001e };
    let [device] = (await navigator.hid.getDevices()).filter((d) => d.vendorId === filter.vendorId);
    if (!device && ask) [device] = await navigator.hid.requestDevice({ filters: [filter] });
    if (!device) return;
    if (!device.opened) await device.open();
    this.device = device;
    this.armed = false;
    device.oninputreport = (e) =>
      this.report(new Uint8Array(e.data.buffer, e.data.byteOffset, e.data.byteLength));
  },
  async release() {
    ptt.release('rc28');
    const device = this.device;
    this.device = null;
    if (!device) return;
    await this.lights(device, 0x0f);
    await device.close().catch(() => {});
  },
  async lights(device, mask) {
    const data = new Uint8Array(32);
    data.set([0x01, mask]);
    await device.sendReport(0, data).catch(() => {});
  },
  show() {
    if (!this.device) return;
    const lit = [state.tx !== null, this.f[0], this.f[1], [...state.live.keys()].some(active)];
    const mask = lit.reduce((m, on, bit) => (on ? m & ~(1 << bit) : m), 0x0f);
    if (mask !== this.mask) {
      this.mask = mask;
      this.lights(this.device, mask);
    }
  },
  report(data) {
    if (data[0] !== 1 || data.length < 6 || !state.engaged) return;
    const [, speed, , direction, , buttons] = data;
    const down = (bit) => !(buttons & (1 << bit));
    // A transmit button already down when taken counts once released.
    if (!down(0)) {
      this.armed = true;
      ptt.release('rc28');
    } else if (this.armed) ptt.press('rc28');
    [1, 2].forEach((bit, i) => this.button(i, down(bit)));
    const turn = direction === 1 ? speed : direction === 2 ? -speed : 0;
    if (turn) this.turn(turn);
    this.show();
  },
  button(i, down) {
    const [press, hold] = i ? [prefs.f2, prefs.f2Hold] : [prefs.f1, prefs.f1Hold];
    if (down && !this.f[i]) {
      this.fired[i] = false;
      this.since[i] = setTimeout(() => {
        if (hold !== 'none') {
          this.fired[i] = true;
          act(hold);
        }
      }, 1000);
    } else if (!down && this.f[i]) {
      clearTimeout(this.since[i]);
      if (!this.fired[i]) act(press);
    }
    this.f[i] = down;
  },
  turn(by) {
    if (prefs.dial === 'volume') {
      prefs.volume = Math.max(0, Math.min(200, prefs.volume + Math.sign(by)));
      if (audio) audio.volume.gain.value = prefs.volume / 100;
      save();
    } else if (prefs.dial === 'channel') {
      if (performance.now() - this.lastTurn > 400 || Math.sign(by) !== Math.sign(this.travel))
        this.travel = 0;
      this.lastTurn = performance.now();
      this.travel += by;
      if (Math.abs(this.travel) >= prefs.travel) {
        act(this.travel > 0 ? 'channelUp' : 'channelDown');
        this.travel = 0;
      }
    }
  },
};

// Take or release the hardware.
async function engage(on) {
  state.engaged = on;
  if (on && prefs.input === 'rc28') {
    await rc28.take(true).catch(() => {});
    if (!rc28.device) flash(navigator.hid ? 'No RC-28 found.' : 'This browser cannot use the RC-28.');
  } else {
    await rc28.release();
    ptt.release('space');
    ptt.release('pad');
  }
  render();
}

// ---- drawing ----
function condition(id) {
  const live = liveOf(id);
  if (isOff(id)) return ['', 'DISCONNECTED'];
  if (state.tx === id) return ['tx', 'TRANSMITTING'];
  if (live.link?.state === 'connected') return live.busy ? ['rx', 'RECEIVING'] : ['clear', 'CLEAR'];
  if (live.link?.state === 'connecting') return ['wait', 'CONNECTING'];
  if (live.link?.state === 'reconnecting') return ['wait', 'RECONNECTING'];
  return ['', 'DISCONNECTED'];
}

// One node's card.
function nodeCard(n) {
  const [kind, word] = condition(n.id);
  const live = liveOf(n.id);
  const chosen = choice(n);
  const chip = (label, on, run) => el('button', { class: on ? 'on' : '', onclick: run }, label);
  return el(
    'div',
    { class: `card node ${kind}${state.selected === n.id ? ' chosen' : ''}` },
    el(
      'div',
      { class: 'title' },
      el('span', { class: 'number' }, n.number),
      el('span', { class: 'name' }, n.name),
      el('span', { class: 'state' }, state.scanning === n.id ? '▶ SCAN' : word),
    ),
    el('div', { class: 'meter' }, el('i', { 'data-meter': String(n.id) })),
    live.link?.state === 'ended' && live.link.why !== 'disconnected'
      ? el('div', { class: 'why' }, live.link.why)
      : null,
    el(
      'div',
      { class: 'controls' },
      n.talk
        ? talkButton(`node${n.id}`, n.id, 'TALK')
        : el('button', { class: 'talk', disabled: true }, 'LISTEN ONLY'),
      chip('TX', state.selected === n.id, () => select(n.id)),
      chip('Scan', chosen.scan, () => toggle(n, 'scan')),
      chip('Mute', chosen.muted, () => toggle(n, 'muted')),
      me.admin
        ? chip(isOff(n.id) ? 'Connect' : 'Disconnect', isOff(n.id), () => link([n], isOff(n.id)))
        : null,
    ),
  );
}

// Set each level meter from the latest peaks.
function drawMeters() {
  for (const bar of root.querySelectorAll('[data-meter]')) {
    const peak = liveOf(Number(bar.dataset.meter)).level;
    const db = peak ? 20 * Math.log10(peak / 32768) : -60;
    bar.style.width = `${Math.max(0, Math.min(100, ((db + 45) / 45) * 100))}%`;
  }
}

// The middle of the console: zone row, panels and node cards.
function view() {
  const nodes = zoneNodes();
  const parts = [];
  const set = (solo) => () => {
    prefs.solo = solo;
    save();
    options();
    render();
  };
  const zones = state.zones.length
    ? [
        el('button', { onclick: () => setZone(prefs.zone - 1) }, '◀'),
        el(
          'select',
          { class: 'grow', onchange: (e) => setZone(Number(e.target.value)) },
          state.zones.map((z, i) => el('option', { value: String(i), selected: i === prefs.zone }, z.name)),
        ),
        el('button', { onclick: () => setZone(prefs.zone + 1) }, '▶'),
      ]
    : [el('span', { class: 'grow' })];
  parts.push(
    el(
      'div',
      { class: 'card' },
      el(
        'div',
        { class: 'row zones' },
        zones,
        el(
          'span',
          { class: 'switch' },
          el('button', { class: prefs.solo ? '' : 'on', onclick: set(false) }, 'Multi'),
          el('button', { class: prefs.solo ? 'on' : '', onclick: set(true) }, 'Single'),
        ),
      ),
      prefs.solo
        ? el(
            'div',
            { class: 'row gap-top' },
            el(
              'select',
              { class: 'grow', onchange: (e) => select(Number(e.target.value)) },
              nodes.map((n) =>
                el(
                  'option',
                  { value: String(n.id), selected: n.id === state.selected },
                  `${n.number} ${n.name} · ${condition(n.id)[1].toLowerCase()}`,
                ),
              ),
            ),
          )
        : null,
    ),
  );
  if (state.offer && state.offer !== state.selected) {
    const n = state.nodes[state.offer - 1];
    parts.push(
      el(
        'div',
        { class: 'card row' },
        el('span', { class: 'grow' }, `${n.name} is receiving`),
        el('button', { class: 'on', onclick: () => select(n.id) }, 'Move Here'),
      ),
    );
  }
  if (state.panel === 'dtmf') parts.push(keypad());
  if (state.panel === 'settings') parts.push(settings());
  parts.push(...nodes.filter((n) => !prefs.solo || n.id === state.selected).map(nodeCard));
  return parts;
}

// The DTMF keypad.
function keypad() {
  const n = state.nodes[(state.selected ?? 0) - 1];
  if (!n?.dtmf) return el('div', { class: 'card muted' }, 'You may not send DTMF to this node.');
  return el(
    'div',
    { class: 'card' },
    el(
      'div',
      { class: 'keypad' },
      [...'123A456B789C*0#D'].map((d) => el('button', { onclick: () => send({ t: 'dtmf', digits: d }) }, d)),
    ),
  );
}

// A labelled drop-down bound to a preference.
function field(label, key, choices, after = () => {}) {
  return [
    el('label', {}, label),
    el(
      'select',
      {
        onchange: (e) => {
          prefs[key] = e.target.value;
          save();
          after();
          render();
        },
      },
      Object.entries(choices).map(([value, text]) =>
        el('option', { value, selected: prefs[key] === value }, text),
      ),
    ),
  ];
}

// A labelled tick box bound to a preference.
function check(label, key, after = () => {}) {
  return [
    el('label', {}, label),
    el('input', {
      type: 'checkbox',
      checked: prefs[key],
      onchange: (e) => {
        prefs[key] = e.target.checked;
        save();
        after();
        render();
      },
    }),
  ];
}

// A labelled number field bound to a preference.
function number(label, key, min, max, after = () => {}) {
  return [
    el('label', {}, label),
    el('input', {
      inputmode: 'numeric',
      value: String(prefs[key]),
      size: '6',
      onchange: (e) => {
        const v = parseInt(e.target.value, 10);
        if (!Number.isNaN(v)) prefs[key] = Math.max(min, Math.min(max, v));
        save();
        after();
        render();
      },
    }),
  ];
}

// The Settings panel: scan, audio and hardware.
function settings() {
  const functions = { ...FUNCTIONS };
  delete functions.talk;
  const hardware = [];
  if (prefs.input === 'keyboard')
    hardware.push(el('p', { class: 'muted' }, 'Hold the space bar to talk while this page is in front.'));
  if (prefs.input === 'rc28') {
    hardware.push(
      el(
        'p',
        { class: 'muted' },
        navigator.hid
          ? 'Press HARDWARE CONTROL and pick the RC-28 when the browser asks.'
          : 'This browser cannot use the RC-28. Use Chrome or Edge.',
      ),
      el(
        'div',
        { class: 'form' },
        field('Dial', 'dial', { channel: 'Channel', volume: 'Volume', off: 'Off' }),
        number('Turn per channel', 'travel', 5, 200),
        field('F1 press', 'f1', functions),
        field('F1 hold', 'f1Hold', functions),
        field('F2 press', 'f2', functions),
        field('F2 hold', 'f2Hold', functions),
      ),
    );
  }
  if (prefs.input === 'controller') {
    hardware.push(
      el('p', { class: 'muted' }, 'Controllers work only while this page is in front.'),
      ...prefs.pad.map((b, i) =>
        el(
          'div',
          { class: 'row gap-bottom' },
          el('span', { class: 'grow' }, `Button ${b.button + 1} (${b.device.slice(0, 40)})`),
          el(
            'select',
            {
              onchange: (e) => {
                b.action = e.target.value;
                save();
              },
            },
            Object.entries(FUNCTIONS).map(([value, text]) =>
              el(
                'option',
                { value, selected: b.action === value },
                value === 'none' && b.action === 'none' ? 'Choose a function' : text,
              ),
            ),
          ),
          el(
            'button',
            {
              onclick: () => {
                prefs.pad.splice(i, 1);
                save();
                render();
              },
            },
            'Remove',
          ),
        ),
      ),
      el(
        'button',
        {
          onclick: () => {
            state.learning = !state.learning;
            render();
          },
        },
        state.learning ? 'Cancel' : 'Add button',
      ),
      state.learning ? el('p', { class: 'muted' }, 'Press the button on the controller.') : null,
    );
  }
  return el(
    'div',
    { class: 'card' },
    el('h2', {}, 'Scan'),
    el(
      'div',
      { class: 'form' },
      field(
        'Resume',
        'scanMode',
        { carrier: 'Carrier operated', time: 'Time operated', seek: 'Seek (stop)' },
        options,
      ),
      number('Quiet for (s)', 'dwell', 1, 60, options),
      number('Stay for (s)', 'stay', 1, 300, options),
      field(
        'Other traffic',
        'follow',
        { manual: 'Keep transmit where I put it', ask: 'Ask to move', last: 'Move to last heard' },
        options,
      ),
    ),
    el('h2', {}, 'Audio'),
    el(
      'div',
      { class: 'form' },
      number('Volume %', 'volume', 0, 200, () => {
        if (audio) audio.volume.gain.value = prefs.volume / 100;
      }),
      check('Full duplex (headset)', 'fullDuplex', options),
      check('Mic echo and noise removal', 'micCleanup', () =>
        flash('Press MENU and reopen the console to apply.'),
      ),
      check('Mute all while talking (simplex)', 'muteAll', options),
      check('Listen only (microphone closed)', 'listenOnly', restoreAudio),
      check('Keep screen awake', 'awake', keepAwake),
      check('High contrast (light)', 'light', theme),
    ),
    el('h2', {}, 'Hardware'),
    el(
      'div',
      { class: 'form' },
      field(
        'Input',
        'input',
        { off: 'None', rc28: 'Icom RC-28', controller: 'Game controller', keyboard: 'Space bar' },
        () => {
          state.learning = false;
          engage(false);
        },
      ),
    ),
    hardware,
    credits(),
  );
}

let dragging = false;
// Redraw the console.
function render() {
  rc28.show();
  if (!state.socket) return;
  // Redrawing would close an open list or lose what is being typed.
  if (document.activeElement && /^(SELECT|INPUT)$/.test(document.activeElement.tagName) && dragging) return;
  const shown = zoneNodes();
  const allOff = shown.length > 0 && shown.every((n) => isOff(n.id));
  const panel = (name) => () => {
    state.panel = state.panel === name ? null : name;
    render();
  };
  const selected = state.nodes[(state.selected ?? 0) - 1];
  const receiving = zoneNodes()
    .filter((n) => liveOf(n.id).busy)
    .map((n) => n.name);
  const tools = (label, on, run) => el('button', { class: on ? 'on' : '', onclick: run }, label);
  const scroll = window.scrollY;
  root.replaceChildren(
    el(
      'header',
      {},
      el(
        'div',
        { class: 'row' },
        logo('mark'),
        el(
          'div',
          { class: 'grow' },
          el('h1', {}, brand.name),
          el('small', {}, `WEB CONSOLE · ${me.name.toUpperCase()} · v${program.version}`),
        ),
        me.admin && shown.length
          ? el(
              'button',
              { class: 'on', onclick: () => link(shown, allOff) },
              allOff ? 'Connect all' : 'Disconnect all',
            )
          : null,
      ),
      el(
        'div',
        { class: 'row tools' },
        tools('DTMF', state.panel === 'dtmf', panel('dtmf')),
        tools('SCAN', prefs.scan, () => {
          prefs.scan = !prefs.scan;
          save();
          options();
          render();
        }),
        tools('SETTINGS', state.panel === 'settings', panel('settings')),
        tools('MENU', false, () => {
          state.socket.onclose = null;
          state.socket.close();
          location.reload();
        }),
      ),
    ),
    el('main', {}, view()),
    el(
      'footer',
      {},
      el(
        'div',
        { class: 'in' },
        el(
          'div',
          { class: `status${state.message ? ' error' : ' muted'}` },
          state.message || (receiving.length ? `Receiving: ${receiving.join(', ')}` : ''),
        ),
        el(
          'div',
          { class: 'row' },
          prefs.input === 'off'
            ? null
            : el(
                'button',
                {
                  class: `hardware${state.engaged ? ' on' : ''}`,
                  onclick: () => engage(!state.engaged),
                },
                'HARDWARE CONTROL',
              ),
          selected && !selected.talk
            ? el(
                'button',
                { class: 'talk', disabled: true },
                'LISTEN ONLY',
                el('span', {}, `${selected.number} ${selected.name}`),
              )
            : talkButton(
                'main',
                state.tx,
                state.tx !== null ? 'TRANSMITTING' : 'TALK',
                el('span', {}, selected ? `${selected.number} ${selected.name}` : 'No node'),
              ),
        ),
      ),
    ),
  );
  window.scrollTo(0, scroll);
  drawMeters();
}
addEventListener('focusin', (e) => {
  dragging = /^(SELECT|INPUT)$/.test(e.target.tagName);
});
addEventListener('focusout', () => {
  dragging = false;
});
// A list that has been chosen from is closed, so the screen may follow it.
// Captured, to happen before the list's own handler redraws.
addEventListener(
  'change',
  (e) => {
    if (e.target.tagName === 'SELECT') dragging = false;
  },
  true,
);

loadBrand()
  .then(() => api('GET', '/api/me'))
  .then(
    (user) => {
      me = user;
      if (me.mustChange) passwordPage(null);
      else start();
    },
    () => loginPage(),
  );
