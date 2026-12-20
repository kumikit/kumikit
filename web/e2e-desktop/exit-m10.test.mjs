// M10 phase D on the real desktop app (ADR 0042): a UI plugin granted `webview` shows a
// page in a native child webview. The page cannot call the app's commands, cannot leave
// http(s), follows its view as the layout around it changes, and a core port opened with
// `ctx.ui.openPort` loads in it. Granted `automate` too (ADR 0051), the plugin inspects,
// types into, clicks and snapshots a form page. The pages come from a loopback server in this test, which
// also records what the page reports about itself (its IPC attempts and its own size).
//
// Needs what exit.test.mjs needs (KK_APP, KK_CORE_BIN, KK_BUNDLE, tauri-driver).
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { after, before, test } from 'node:test';

import { PROTOCOL_VERSION } from '../../scripts/protocol-version.mjs';
import { Session } from './webdriver.mjs';

const need = (name) => {
  const v = process.env[name];
  if (!v) throw new Error(`${name} is not set; see the comment at the top of exit.test.mjs`);
  return v;
};
const windows = process.platform === 'win32';
const work = mkdtempSync(join(windows ? tmpdir() : '/tmp', 'kk10-'));
const socket = windows ? `\\\\.\\pipe\\kumikit-e2e10-${process.pid}` : join(work, 's.sock');
const bundle = need('KK_BUNDLE');
const remoteSocket = windows ? `\\\\.\\pipe\\kumikit-e2e10r-${process.pid}` : join(work, 'r.sock');
const remoteProject = join(work, 'remote-proj');
const ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const step = (what) => process.stderr.write(`[e2e-m10] ${what}\n`);

/** What the pages reported, in order: `{ path, query }`. */
const seen = [];
let server;
let port;
let driver;
let remote;
let remoteAddress;

/** One request on a core's local socket, after `core.hello`. */
function localCall(address, method, params) {
  return new Promise((ok, fail) => {
    const c = net.connect(address);
    const lines = createInterface({ input: c });
    lines.on('line', (l) => {
      const m = JSON.parse(l);
      if (m.id !== 2) return;
      c.end();
      m.error ? fail(new Error(m.error.message)) : ok(m.result);
    });
    c.once('error', fail);
    c.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'core.hello', params: { protocol: PROTOCOL_VERSION, client: { name: 'e2e', version: '0' } } }) + '\n');
    c.write(JSON.stringify({ jsonrpc: '2.0', id: 2, method, params }) + '\n');
  });
}

// The probe page: tries the app's IPC, then reports the result and its own size, and
// reports its size again whenever the webview is resized.
const PAGE = `<!doctype html><title>Web probe</title><body>probe<script>
(async () => {
  const report = (path, q) => fetch(path + '?' + new URLSearchParams(q)).catch(() => {});
  const ipc = window.__TAURI_INTERNALS__;
  const attempt = async (cmd, args) => {
    if (!ipc || typeof ipc.invoke !== 'function') return 'absent';
    try { await ipc.invoke(cmd, args); return 'allowed'; } catch (e) { return 'denied'; }
  };
  const bridge = await attempt('bridge_connect', { profile: 'local' });
  const plugins = await attempt('client_plugins_list', {});
  const opener = await attempt('open_external', { url: 'https://example.com/' });
  await report('/done', { bridge, plugins, opener });
  const size = () => report('/size', { w: innerWidth, h: innerHeight });
  size();
  addEventListener('resize', size);
})();
</script>`;

// The form page for automation: it reports what is typed into it and clicked.
const FORM = `<!doctype html><title>Form fixture</title><body><h1>Sign up</h1>
<label>Name <input id="name"></label> <button id="go" type="button">Send</button><script>
const name = document.getElementById('name');
name.addEventListener('input', () => fetch('/typed?' + new URLSearchParams({ v: name.value })));
document.getElementById('go').addEventListener('click', () => fetch('/clicked?' + new URLSearchParams({ name: name.value })));
</script>`;

before(async () => {
  server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    seen.push({ path: url.pathname, query: Object.fromEntries(url.searchParams) });
    if (url.pathname === '/page' || url.pathname === '/served') {
      res.writeHead(200, { 'content-type': 'text/html' });
      res.end(PAGE);
    } else if (url.pathname === '/form') {
      res.writeHead(200, { 'content-type': 'text/html' });
      res.end(FORM);
    } else if (url.pathname === '/escape') {
      // Tries to load the app itself inside the child webview.
      res.writeHead(200, { 'content-type': 'text/html' });
      res.end(`<!doctype html><title>Escape</title><script>location.href = ${JSON.stringify(windows ? 'http://kumikit-app.localhost/index.html' : 'kumikit-app://localhost/index.html')};</script>`);
    } else {
      res.writeHead(204);
      res.end();
    }
  });
  await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
  port = server.address().port;

  // A second core, as if on another machine, with remote access on loopback.
  mkdirSync(remoteProject);
  remote = spawn(
    need('KK_CORE_BIN'),
    ['serve', '--socket', remoteSocket, '--data-dir', join(work, 'remote-core'), '--listen', '127.0.0.1:0'],
    { stdio: ['ignore', 'pipe', 'inherit'] },
  );
  await new Promise((ok, fail) => {
    createInterface({ input: remote.stdout }).on('line', (l) => {
      if (l.startsWith('remote ')) remoteAddress = l.split(' ')[1].replace('wss://', '').replace('/rpc', '');
      if (l.startsWith('ready ')) ok();
    });
    remote.once('exit', (c) => fail(new Error(`the remote core exited (${c})`)));
  });

  // The test plugin is bundled here, as the app's own plugins are, so it needs no trust
  // prompt.
  const plugins = join(work, 'ui-plugins');
  cpSync(join(bundle, 'ui-plugins'), plugins, { recursive: true });
  cpSync(join(bundle, 'test-ui-plugins', 'test.ui-web'), join(plugins, 'test.ui-web'), { recursive: true });
  const env = {
    ...process.env,
    KUMIKIT_SOCKET: socket,
    KUMIKIT_CORE_DATA_DIR: join(work, 'core'),
    KUMIKIT_CLIENT_DATA_DIR: join(work, 'client'),
    KUMIKIT_CORE_BIN: need('KK_CORE_BIN'),
    KUMIKIT_UI_DIR: join(bundle, 'ui'),
    KUMIKIT_BUNDLED_UI_PLUGINS: plugins,
    KUMIKIT_BUNDLED_CORE_PLUGINS: join(bundle, 'core-plugins'),
    WEBKIT_DISABLE_DMABUF_RENDERER: '1',
  };
  driver = spawn('tauri-driver', [], { env, stdio: 'inherit' });
  for (let i = 0; i < 200; i++) {
    const up = await new Promise((r) => net.connect(4444, '127.0.0.1').once('connect', function () { this.end(); r(true); }).once('error', () => r(false)));
    if (up) return;
    await new Promise((r) => setTimeout(r, 50));
  }
  throw new Error('tauri-driver did not start');
});

after(async () => {
  await new Promise((done) => {
    const c = net.connect(socket);
    c.once('error', () => done());
    c.once('connect', () => {
      c.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'core.hello', params: { protocol: PROTOCOL_VERSION, client: { name: 'e2e', version: '0' } } }) + '\n');
      c.write('{"jsonrpc":"2.0","id":2,"method":"core.shutdown","params":{}}\n');
    });
    c.once('close', () => done());
    c.resume();
  });
  driver?.kill();
  remote?.kill();
  server?.close();
  rmSync(work, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
});

/** Waits until the page reported `path` (after `from` reports), and returns it. */
async function reported(path, from = 0, check = () => true, timeout = 30_000) {
  const end = Date.now() + timeout;
  for (;;) {
    const hit = seen.slice(from).find((r) => r.path === path && check(r.query));
    if (hit) return hit;
    if (Date.now() > end) throw new Error(`the page did not report ${path}; saw ${JSON.stringify(seen)}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

async function palette(b, title) {
  await b.keys(['Control', 'k']);
  await b.type(await b.wait('input[aria-label="Command"]'), title);
  await b.keys('Enter');
}

async function go(b, address) {
  const field = await b.wait('input[aria-label="Address"]');
  await b.execute('arguments[0].value = ""', [{ 'element-6066-11e4-a52e-4f735466cecf': field }]);
  await b.type(field, address);
  await b.keys('Enter');
}

/** The input inside the label whose text contains `text`. */
async function field(b, text) {
  await b.wait('label', text);
  const el = await b.execute(
    'return [...document.querySelectorAll("label")].find((l) => l.textContent.includes(arguments[0]))?.querySelector("input") ?? null',
    [text],
  );
  return el[ELEMENT];
}

/** A data attribute of the plugin's `output`. */
const outData = (b, key) => b.execute('return document.querySelector(\'output[aria-label="Page"]\')?.dataset[arguments[0]] ?? ""', [key]);

/** Runs an automation command in the plugin and returns the result in `key`. */
async function automate(b, command, key) {
  await b.execute('const o = document.querySelector(\'output[aria-label="Page"]\'); delete o.dataset[arguments[0]]; delete o.dataset.failed', [key]);
  await go(b, command);
  await b.until(async () => (await outData(b, key)) !== '' || (await outData(b, 'failed')) !== '', `the plugin to run ${command}`);
  return { value: await outData(b, key), failed: await outData(b, 'failed') };
}

const pageText = (b) => b.execute('return document.querySelector(\'output[aria-label="Page"]\')?.textContent ?? ""');

test('a plugin page in a native webview: isolated, kept on http(s), following its view', { timeout: 300_000 }, async () => {
  const b = await Session.start('http://127.0.0.1:4444', { 'tauri:options': { application: need('KK_APP') } });
  try {
    await b.wait('[data-core-status="connected"]');

    step('opening the view and a page');
    await palette(b, 'Open Web test');
    await go(b, `http://127.0.0.1:${port}/page`);
    const done = await reported('/done');
    step(`IPC from the page: ${JSON.stringify(done.query)}`);
    for (const [cmd, result] of Object.entries(done.query)) {
      assert.notEqual(result, 'allowed', `the page could call ${cmd}`);
    }
    await b.until(async () => (await pageText(b)).includes('Web probe') || (await pageText(b)).includes('loaded'), 'page events in the plugin');
    const first = await reported('/size');
    const wide = Number(first.query.w);
    assert.ok(wide > 50, `the page has a real width (${wide})`);

    // The page's own innerWidth is the native webview's width: it must follow the pane as
    // the layout changes. (A split remounts the view, so its page reloads; a sidebar
    // keeps the view and only resizes its pane.)
    step('widening the pane');
    let mark = seen.length;
    await palette(b, 'Toggle left sidebar');
    const wider = await reported('/size', mark, (q) => Number(q.w) > wide + 50);
    step(`width ${wide} → ${wider.query.w}`);
    mark = seen.length;
    await palette(b, 'Toggle left sidebar');
    await reported('/size', mark, (q) => Math.abs(Number(q.w) - wide) <= 2);

    step('covering it with the palette');
    await b.keys(['Control', 'k']);
    await b.wait('input[aria-label="Command"]');
    await b.until(
      async () => (await b.execute('return document.querySelector(\'[aria-label="Web page"]\')?.dataset.kkWebview')) === 'covered',
      'the page to be covered',
    );
    await b.keys('Escape');
    await b.until(
      async () => (await b.execute('return document.querySelector(\'[aria-label="Web page"]\')?.dataset.kkWebview')) === 'shown',
      'the page to show again',
    );

    step('driving a page: inspect, type, click, snapshot');
    await go(b, `http://127.0.0.1:${port}/form`);
    await b.until(async () => (await outData(b, 'loaded')).endsWith('/form'), 'the form to load');
    const inspected = await automate(b, 'inspect', 'inspect');
    assert.equal(inspected.failed, '');
    const info = JSON.parse(inspected.value);
    step(`inspected: ${inspected.value}`);
    assert.equal(info.title, 'Form fixture');
    assert.match(info.text, /Sign up/);
    assert.ok(info.elements.includes('#name|textbox|Name'), 'the field, by its label');
    assert.ok(info.elements.includes('#go|button|Send'), 'the button, by its text');
    const typedFrom = seen.length;
    assert.equal((await automate(b, 'type:#name=Ada', 'done')).failed, '');
    await reported('/typed', typedFrom, (q) => q.v === 'Ada');
    assert.equal((await automate(b, 'click:#go', 'done')).failed, '');
    await reported('/clicked', typedFrom, (q) => q.name === 'Ada');
    assert.match((await automate(b, 'click:#missing', 'done')).failed, /not_found|no element/);
    const shot = await automate(b, 'snapshot', 'snapshot');
    assert.equal(shot.failed, '');
    const size = /^image\/png (\d+)x(\d+) (\d+)$/.exec(shot.value);
    assert.ok(size && Number(size[1]) > 50 && Number(size[2]) > 50 && Number(size[3]) > 100, `a picture of the page (${shot.value})`);

    step('a page that tries to load the app');
    await go(b, `http://127.0.0.1:${port}/escape`);
    await b.until(
      async () => /kumikit-app/.test(await b.execute('return document.querySelector(\'output[aria-label="Page"]\')?.dataset.blocked ?? ""')),
      'the app URL to be blocked',
    );

    step('a file URL from the plugin');
    await go(b, 'file:///etc/hostname');
    await b.until(async () => (await pageText(b)).startsWith('refused:'), 'the file URL to be refused');

    step('a core port');
    const before = seen.length;
    await go(b, `port:${port}/served`);
    await reported('/done', before);
    assert.ok(seen.slice(before).some((r) => r.path === '/served'), 'the port proxy reached the server');

    step('pairing a remote core');
    const printed = JSON.parse(execFileSync(need('KK_CORE_BIN'), ['pair', '--json', '--socket', remoteSocket], { encoding: 'utf8' }));
    await palette(b, 'Cores: add, remove, reconnect');
    await b.click(await b.wait('main button', 'With a pairing code'));
    await b.type(await field(b, 'Address'), remoteAddress);
    await b.type(await field(b, 'Pairing code'), printed.code);
    await b.type(await field(b, 'Name'), 'Dev box');
    await b.click(await b.wait('form button', 'Check the core'));
    await b.click(await b.wait('main button', 'It matches: pair'));
    await b.until(async () => (await b.text(await b.wait('ul[aria-label="Cores"] li', 'Dev box'))).includes('Connected'), 'the remote core to connect');
    await b.click(await b.wait('[data-overlay="cores"] button[aria-label="Close"]'));
    await b.click(await b.wait('section[aria-label="Dev box"] button[aria-label^="Open folder"]'));
    await b.type(await field(b, 'Path on'), remoteProject);
    await b.click(await b.wait('[role="dialog"] button', 'Open'));
    // Wait for the remote workspace tab to open and become active (the sidebar section
    // already carries `[data-core="dev-box"]`, so scoping to the tab bar avoids racing
    // `workspace.open` before opening the second view).
    await b.wait('nav[aria-label="Open workspaces"] [data-core="dev-box"] [aria-current="page"]');

    step('a remote core port, refused until allowed');
    await palette(b, 'Open Web test');
    await b.wait('nav[aria-label="Open workspaces"] [data-core="dev-box"][data-view-tab] [aria-current="page"]');
    await b.until(
      async () =>
        (await b.execute(
          'return [...document.querySelectorAll(\'input[aria-label="Address"]\')].filter((e) => e.offsetParent !== null).length',
        )) === 1 &&
        (await b.execute('return document.querySelectorAll(\'input[aria-label="Address"]\').length')) === 2,
      'a second view',
    );
    const remoteGo = async (address) => {
      const fields = await b.execute('return [...document.querySelectorAll(\'input[aria-label="Address"]\')].filter((e) => e.offsetParent !== null)');
      const f = fields.at(-1)[ELEMENT];
      await b.execute('arguments[0].value = ""', [{ [ELEMENT]: f }]);
      await b.type(f, address);
      await b.keys('Enter');
    };
    const visiblePage = () =>
      b.execute('return [...document.querySelectorAll(\'output[aria-label="Page"]\')].filter((e) => e.offsetParent !== null).at(-1)?.textContent ?? ""');
    await remoteGo(`port:${port}/served`);
    await b.until(async () => (await visiblePage()).startsWith('port refused:'), 'the remote core to refuse ports');
    await localCall(remoteSocket, 'core.config.set', { allowRemotePorts: true });
    const tunnelled = seen.length;
    await remoteGo(`port:${port}/served`);
    await reported('/done', tunnelled);
    const visibleUrl = () =>
      b.execute('return [...document.querySelectorAll(\'output[aria-label="Page"]\')].filter((e) => e.offsetParent !== null).at(-1)?.dataset.url ?? ""');
    await b.until(async () => /^http:\/\/127\.0\.0\.1:\d+\/served$/.test(await visibleUrl()), 'the page through the tunnel');
    const shown = await visibleUrl();
    assert.ok(!shown.includes(`:${port}/`), `the page came through the shell's own port, not the server's (${shown})`);
  } catch (e) {
    const out = process.env.KK_ARTIFACTS ?? work;
    mkdirSync(out, { recursive: true });
    await b.screenshot(join(out, 'failure-m10.png')).catch(() => {});
    step(`page text: ${await b.execute('return document.body.textContent').catch((x) => String(x))}`);
    throw e;
  } finally {
    await b.end().catch(() => {});
  }
});
