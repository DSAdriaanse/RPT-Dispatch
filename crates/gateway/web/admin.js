// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

// Administration: node servers, zones, users and the record of activity.
import { api, credits, el } from '/app.js';

// Draw the Administration screen on the chosen tab.
export async function adminPage(root, back, tab = 'users', note = '') {
  let data;
  try {
    data = await api('GET', '/api/admin');
  } catch (x) {
    alert(x.message);
    back();
    return;
  }
  const message = el('p', { class: 'muted' }, note);
  const show = (next, text) => adminPage(root, back, next, text);
  const attempt = async (run, next, done) => {
    try {
      await run();
      show(next, done);
    } catch (x) {
      message.textContent = x.message;
      message.className = 'error';
    }
  };
  const tabs = {
    users: 'Users',
    servers: 'Nodes',
    zones: 'Zones',
    branding: 'Branding',
    import: 'Import',
    log: 'Activity',
  };
  const body = { users, servers, zones, branding, import: importing, log }[tab](data, attempt, show);
  root.replaceChildren(
    el(
      'header',
      {},
      el(
        'div',
        { class: 'row' },
        el('h1', { class: 'grow' }, 'Administration'),
        el('button', { onclick: back }, 'Done'),
      ),
    ),
    el(
      'main',
      { class: 'wide' },
      el(
        'div',
        { class: 'tabs' },
        Object.entries(tabs).map(([key, label]) =>
          el('button', { class: key === tab ? 'on' : '', onclick: () => show(key) }, label),
        ),
      ),
      message,
      body,
      credits(),
    ),
  );
}

const input = (value, attrs = {}) => el('input', { value: value ?? '', ...attrs });
const tick = (checked) => el('input', { type: 'checkbox', checked });
const allNodes = (data) =>
  data.servers.flatMap((s) =>
    s.nodes.map((n, i) => ({ key: s.keys[i], label: `${n.number} ${n.name}`, server: s.name || s.host })),
  );

// Users tab: the list, with a form to add or edit one.
function users(data, attempt) {
  const holder = el('div');
  const edit = (user) => holder.replaceChildren(userForm(data, user, attempt));
  return el(
    'div',
    {},
    el(
      'div',
      { class: 'card scroll' },
      el(
        'table',
        {},
        data.users.map((u) =>
          el(
            'tr',
            {},
            el('td', {}, el('b', {}, u.name), ' ', u.callsign),
            el(
              'td',
              { class: 'muted' },
              [
                u.admin ? 'administrator' : 'user',
                u.disabled ? 'disabled' : null,
                u.online ? 'online' : null,
                u.mustChange ? 'must change password' : null,
              ]
                .filter(Boolean)
                .join(', '),
            ),
            el('td', {}, el('button', { onclick: () => edit(u) }, 'Edit')),
          ),
        ),
      ),
    ),
    el('button', { class: 'on', onclick: () => edit(null) }, 'Add user'),
    holder,
  );
}

// The form for one user, including their access to each node.
function userForm(data, user, attempt) {
  const name = input(user?.name, { readOnly: !!user, autocomplete: 'off' });
  const callsign = input(user?.callsign);
  const password = input('', {
    type: 'password',
    autocomplete: 'new-password',
    placeholder: user ? 'Unchanged' : '8 or more characters',
  });
  const admin = tick(user?.admin ?? false);
  const disabled = tick(user?.disabled ?? false);
  const dtmf = tick(user?.dtmf ?? false);
  const access = { ...(user?.access ?? {}) };
  const levels = { listen: 'Listen only', talk: 'Listen and talk' };
  // What a node left alone gets, spelled out on each one.
  const same = () => `Same as All nodes (${(levels[access['*']] ?? 'No access').toLowerCase()})`;
  const inherited = [];
  const pick = (key, first) => {
    const blank = el('option', { value: '', selected: !access[key] }, first);
    if (key !== '*') inherited.push(blank);
    return el(
      'select',
      {
        onchange: (e) => {
          if (e.target.value) access[key] = e.target.value;
          else delete access[key];
          if (key === '*')
            inherited.forEach((o) => {
              o.textContent = same();
            });
        },
      },
      blank,
      Object.entries(levels).map(([value, text]) =>
        el('option', { value, selected: access[key] === value }, text),
      ),
    );
  };
  return el(
    'div',
    { class: 'card' },
    el('h2', {}, user ? `Edit ${user.name}` : 'New user'),
    el(
      'div',
      { class: 'form' },
      el('label', {}, 'User name'),
      name,
      el('label', {}, 'Callsign'),
      callsign,
      el('label', {}, 'Password'),
      password,
      el('label', {}, 'Administrator'),
      admin,
      el('label', {}, 'May send DTMF'),
      dtmf,
      el('label', {}, 'Disabled'),
      disabled,
    ),
    el('h2', {}, 'Nodes'),
    el(
      'p',
      { class: 'muted' },
      'Administrators can use every node. For others, "All nodes" sets the usual level; change a node only where it differs.',
    ),
    el(
      'div',
      { class: 'form' },
      el('label', {}, 'All nodes'),
      pick('*', 'No access'),
      allNodes(data).flatMap((n) => [el('label', {}, `${n.label} (${n.server})`), pick(n.key, same())]),
    ),
    el(
      'div',
      { class: 'row gap-top' },
      el(
        'button',
        {
          class: 'on',
          onclick: () =>
            attempt(
              () =>
                api('PUT', '/api/admin/user', {
                  name: name.value,
                  callsign: callsign.value,
                  password: password.value,
                  admin: admin.checked,
                  disabled: disabled.checked,
                  dtmf: dtmf.checked,
                  access,
                }),
              'users',
              `Saved ${name.value}.`,
            ),
        },
        'Save user',
      ),
      user
        ? el(
            'button',
            {
              onclick: () => {
                if (confirm(`Remove ${user.name}?`))
                  attempt(
                    () => api('DELETE', `/api/admin/user/${encodeURIComponent(user.name)}`),
                    'users',
                    'Removed.',
                  );
              },
            },
            'Remove',
          )
        : null,
    ),
  );
}

const saveSetup = (data, attempt, tab) =>
  attempt(
    () => api('PUT', '/api/admin/setup', { servers: data.servers, zones: data.zones }),
    tab,
    'Saved. Open consoles reconnect.',
  );

// Nodes tab: servers, their logins and their nodes.
function servers(data, attempt) {
  const holder = el('div');
  const draw = () =>
    holder.replaceChildren(
      ...data.servers.map((s, i) => {
        const text = (label, key, attrs = {}) => [
          el('label', {}, label),
          input(String(s[key] ?? ''), {
            ...attrs,
            oninput: (e) => {
              s[key] = e.target.value;
            },
          }),
        ];
        const number = (label, key) => [
          el('label', {}, label),
          input(String(s[key]), {
            inputmode: 'numeric',
            oninput: (e) => {
              s[key] = parseInt(e.target.value, 10) || 0;
            },
          }),
        ];
        const flag = (label, key) => [
          el('label', {}, label),
          el('input', {
            type: 'checkbox',
            checked: s[key],
            onchange: (e) => {
              s[key] = e.target.checked;
            },
          }),
        ];
        return el(
          'div',
          { class: 'card' },
          el('h2', {}, `Server: ${s.name || s.host || 'new'}`),
          s.hasPassword || s.password
            ? null
            : el('p', { class: 'error' }, 'Enter this server’s node login and password, then Save.'),
          el(
            'div',
            { class: 'form' },
            text('Name', 'name'),
            text('Host', 'host'),
            number('Port', 'port'),
            text('Node login', 'user', { autocomplete: 'off' }),
            text('Node password', 'password', {
              type: 'password',
              autocomplete: 'new-password',
              placeholder: s.hasPassword ? 'Unchanged' : 'Not set',
            }),
            number('Time-out timer (s)', 'timeout_s'),
            flag('Accurate busy detection', 'accurate_busy'),
            number('Courtesy tone delay (ms)', 'courtesy_delay_ms'),
            flag('Busy lockout', 'busy_lockout'),
          ),
          el('h2', {}, 'Nodes'),
          s.nodes.map((n, j) =>
            el(
              'div',
              { class: 'row gap-bottom' },
              input(n.number, {
                size: '6',
                placeholder: 'Number',
                oninput: (e) => {
                  n.number = e.target.value;
                },
              }),
              input(n.name, {
                class: 'grow',
                placeholder: 'Name',
                oninput: (e) => {
                  n.name = e.target.value;
                },
              }),
              el(
                'label',
                {},
                el('input', {
                  type: 'checkbox',
                  checked: n.scan,
                  onchange: (e) => {
                    n.scan = e.target.checked;
                  },
                }),
                ' Scan',
              ),
              el(
                'button',
                {
                  onclick: () => {
                    s.nodes.splice(j, 1);
                    draw();
                  },
                },
                'Remove',
              ),
            ),
          ),
          el(
            'div',
            { class: 'row' },
            el(
              'button',
              {
                onclick: () => {
                  s.nodes.push({ number: '', name: '', scan: true });
                  draw();
                },
              },
              'Add node',
            ),
            el(
              'button',
              {
                onclick: () => {
                  if (confirm(`Remove server ${s.name || s.host}?`)) {
                    data.servers.splice(i, 1);
                    draw();
                  }
                },
              },
              'Remove server',
            ),
          ),
        );
      }),
    );
  draw();
  return el(
    'div',
    {},
    holder,
    el(
      'div',
      { class: 'row' },
      el(
        'button',
        {
          onclick: () => {
            data.servers.push({
              name: '',
              host: '',
              port: 4569,
              user: '',
              password: '',
              timeout_s: 180,
              accurate_busy: false,
              courtesy_delay_ms: 0,
              busy_lockout: true,
              nodes: [],
            });
            draw();
          },
        },
        'Add server',
      ),
      el('button', { class: 'on', onclick: () => saveSetup(data, attempt, 'servers') }, 'Save'),
    ),
  );
}

// Zones tab: which nodes each zone holds.
function zones(data, attempt) {
  const holder = el('div');
  const nodes = allNodes(data);
  const names = (z, key) => {
    const number = key.split('/')[1];
    return z.nodes.some((m) => m === number || m.toLowerCase() === key);
  };
  const draw = () =>
    holder.replaceChildren(
      ...data.zones.map((z, i) =>
        el(
          'div',
          { class: 'card' },
          el(
            'div',
            { class: 'row' },
            input(z.name, {
              class: 'grow',
              placeholder: 'Zone name',
              oninput: (e) => {
                z.name = e.target.value;
              },
            }),
            el(
              'button',
              {
                onclick: () => {
                  data.zones.splice(i, 1);
                  draw();
                },
              },
              'Remove zone',
            ),
          ),
          nodes.map((n) =>
            el(
              'label',
              { class: 'member' },
              el('input', {
                type: 'checkbox',
                checked: names(z, n.key),
                onchange: (e) => {
                  z.nodes = nodes
                    .filter((o) => (o.key === n.key ? e.target.checked : names(z, o.key)))
                    .map((o) => o.key);
                },
              }),
              ` ${n.label} (${n.server})`,
            ),
          ),
        ),
      ),
    );
  draw();
  return el(
    'div',
    {},
    el('p', { class: 'muted' }, 'With no zones, every node a user has is shown together.'),
    holder,
    el(
      'div',
      { class: 'row' },
      el(
        'button',
        {
          onclick: () => {
            data.zones.push({ name: '', nodes: [] });
            draw();
          },
        },
        'Add zone',
      ),
      el('button', { class: 'on', onclick: () => saveSetup(data, attempt, 'zones') }, 'Save'),
    ),
  );
}

// A phone's home screen wants a square picture with no clear parts.
async function squareIcon(file) {
  const picture = await createImageBitmap(file);
  const canvas = el('canvas', { width: '512', height: '512' });
  const draw = canvas.getContext('2d');
  draw.fillStyle = '#1f2937';
  draw.fillRect(0, 0, 512, 512);
  const scale = 440 / Math.max(picture.width, picture.height);
  const [w, h] = [picture.width * scale, picture.height * scale];
  draw.drawImage(picture, (512 - w) / 2, (512 - h) / 2, w, h);
  return new Promise((done) => canvas.toBlob(done, 'image/png'));
}

// Branding tab: the name and logo.
function branding(data, attempt) {
  const name = input(data.brand, { maxlength: '40', placeholder: 'ASL Dispatch' });
  const upload = async (file) => {
    const response = await fetch('/api/admin/logo', { method: 'PUT', body: file });
    if (!response.ok)
      throw new Error(response.status === 413 ? 'The logo must be under 1 MB.' : await response.text());
    await fetch('/api/admin/icon', { method: 'PUT', body: await squareIcon(file) });
  };
  const picture = el('img', { class: 'logo', src: `/logo?${Date.now()}`, alt: 'No logo' });
  return el(
    'div',
    { class: 'card' },
    el('h2', {}, 'Name'),
    el(
      'div',
      { class: 'row' },
      name,
      el(
        'button',
        {
          class: 'on',
          onclick: () =>
            attempt(() => api('PUT', '/api/admin/brand', { name: name.value }), 'branding', 'Saved.'),
        },
        'Save name',
      ),
    ),
    el('h2', {}, 'Logo'),
    el(
      'p',
      { class: 'muted' },
      'PNG, JPEG or WebP, up to 1 MB. A square or wide picture with a clear background looks best.',
    ),
    picture,
    el(
      'div',
      { class: 'row' },
      el('input', {
        type: 'file',
        accept: 'image/png,image/jpeg,image/webp',
        onchange: (e) => attempt(() => upload(e.target.files[0]), 'branding', 'Logo saved.'),
      }),
      el(
        'button',
        { onclick: () => attempt(() => api('DELETE', '/api/admin/logo'), 'branding', 'Logo removed.') },
        'Remove logo',
      ),
    ),
  );
}

// Import tab: load a node file.
function importing(data, attempt) {
  const text = el('textarea', { rows: '12', class: 'wide-text', placeholder: 'Or paste the file here' });
  const file = el('input', {
    type: 'file',
    accept: '.json,application/json',
    onchange: async (e) => {
      text.value = await e.target.files[0].text();
    },
  });
  return el(
    'div',
    { class: 'card' },
    el(
      'p',
      { class: 'muted' },
      'Load a node file exported by the desktop app (Configure > Provisioning). Logins already entered are kept. Then enter each server’s node login under Nodes.',
    ),
    file,
    text,
    el(
      'button',
      {
        class: 'on',
        onclick: () =>
          attempt(
            () => api('POST', '/api/admin/import', { text: text.value }),
            'servers',
            'Imported. Check the node logins below.',
          ),
      },
      'Import',
    ),
  );
}

// Activity tab: log retention, the log and the state of each node call.
function log(data, attempt) {
  const up = data.calls.filter((c) => c.up).length;
  const days = input(String(data.logDays), { inputmode: 'numeric', size: '5' });
  return el(
    'div',
    {},
    el(
      'p',
      { class: 'muted' },
      'Newest first. There is one file a day in the logs folder of the gateway’s settings.',
    ),
    el(
      'div',
      { class: 'row gap-bottom' },
      el('label', {}, 'Keep logs for (days, 0 keeps all)'),
      days,
      el(
        'button',
        {
          onclick: () => {
            const value = Number(days.value);
            if (!Number.isInteger(value) || value < 0) {
              alert('Enter a whole number of days.');
              return;
            }
            attempt(() => api('PUT', '/api/admin/logs', { days: value }), 'log', 'Saved.');
          },
        },
        'Save',
      ),
    ),
    el(
      'div',
      { class: 'card scroll log' },
      el('pre', {}, [...data.log].reverse().join('\n') || 'Nothing yet.'),
    ),
    el('h2', {}, `Node connections: ${up} of ${data.calls.length} up`),
    el(
      'div',
      { class: 'card scroll' },
      el(
        'table',
        {},
        data.calls.map((c) =>
          el(
            'tr',
            {},
            el('td', {}, c.node),
            el('td', { class: 'muted' }, c.up ? 'connected' : 'not connected'),
            el('td', { class: 'muted' }, `${c.people} listening`),
          ),
        ),
      ),
    ),
  );
}
