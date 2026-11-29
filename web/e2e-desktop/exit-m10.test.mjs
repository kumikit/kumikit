// M10 phase D on the real desktop app (ADR 0042): a UI plugin granted `webview` shows a
// page in a native child webview. The page cannot call the app's commands, cannot leave
// http(s), follows its view as the layout around it changes, and a core port opened with
// `ctx.ui.openPort` loads in it. The pages come from a loopback server in this test, which
// also records what the page reports about itself (its IPC attempts and its own size).
//
// Needs what exit.test.mjs needs (KK_APP, KK_CORE_BIN, KK_BUNDLE, tauri-driver).
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, before, test } from 'node:test';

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
const step = (what) => process.stderr.write(`[e2e-m10] ${what}\n`);

/** What the pages reported, in order: `{ path, query }`. */
const seen = [];
let server;
let port;
let driver;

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

before(async () => {
  server = http.createServer((req, res) => {
    const url = new URL(req.url, 'http://127.0.0.1');
    seen.push({ path: url.pathname, query: Object.fromEntries(url.searchParams) });
    if (url.pathname === '/page' || url.pathname === '/served') {
      res.writeHead(200, { 'content-type': 'text/html' });
      res.end(PAGE);
    } else if (url.pathname === '/escape') {
      // Tries to load the app itself inside the child webview.
      res.writeHead(200, { 'content-type': 'text/html' });
      res.end(`<!doctype html><title>Escape</title><script>location.href = ${JSON.stringify(windows ? 'http://kumikit.localhost/index.html' : 'kumikit://localhost/index.html')};</script>`);
    } else {
      res.writeHead(204);
      res.end();
    }
  });
  await new Promise((ok) => server.listen(0, '127.0.0.1', ok));
  port = server.address().port;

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
      c.write('{"jsonrpc":"2.0","id":1,"method":"core.hello","params":{"protocol":"0.17","client":{"name":"e2e","version":"0"}}}\n');
      c.write('{"jsonrpc":"2.0","id":2,"method":"core.shutdown","params":{}}\n');
    });
    c.once('close', () => done());
    c.resume();
  });
  driver?.kill();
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

const pageText = (b) => b.execute('return document.querySelector(\'output[aria-label="Page"]\')?.textContent ?? ""');

test('a plugin page in a native webview: isolated, kept on http(s), following its view', { timeout: 300_000 }, async () => {
  const b = await Session.start('http://127.0.0.1:4444', { 'tauri:options': { application: need('KK_APP') } });
  try {
    await b.wait('footer', 'Connected');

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

    step('a page that tries to load the app');
    await go(b, `http://127.0.0.1:${port}/escape`);
    await b.until(async () => (await pageText(b)).startsWith('blocked:'), 'the app URL to be blocked');

    step('a file URL from the plugin');
    await go(b, 'file:///etc/hostname');
    await b.until(async () => (await pageText(b)).startsWith('refused:'), 'the file URL to be refused');

    step('a core port');
    const before = seen.length;
    await go(b, `port:${port}/served`);
    await reported('/done', before);
    assert.ok(seen.slice(before).some((r) => r.path === '/served'), 'the port proxy reached the server');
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
