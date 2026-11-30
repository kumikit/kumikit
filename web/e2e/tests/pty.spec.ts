/** End-to-end test for M10 Phase C (ADR 0041): a core plugin opening a kernel-owned
 * PTY session (`kumikit:host@0.4.0`) paired with a sandboxed terminal view panel that
 * writes commands, sees output, resizes, escapes keyboard capture with Ctrl+Shift+Escape,
 * and reattaches to the same PTY scrollback across a page reload. */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

import { ROOT, command, expect, open, test } from './fixtures';
import { writeKkp } from './kkp';

const TARGET = process.env.CARGO_TARGET_DIR ?? join(ROOT, 'target');
const PTY_WASM = join(TARGET, 'kumikit-test/wasm32-wasip2/release/kumikit_test_pty.wasm');
const PTY_MANIFEST = readFileSync(join(ROOT, 'test-plugins/pty/plugin.toml'), 'utf8');

const UI_MANIFEST = `
id = "test.pty-ui"
name = "Terminal UI"
version = "0.1.0"
kind = ["ui"]
api = "^0.1.11"
[ui]
entry = "index.html"
isolation = "iframe"
[requires]
core = ["test.pty@^0.1"]
[contributes]
slots = [
  { slot = "view", id = "term", title = "Terminal test" },
]
`;

const UI_HTML = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Terminal test</title></head>
<body>
<div id="meta">loading</div>
<pre id="out"></pre>
<input id="cmd" type="text" aria-label="Shell command">
<button id="send" type="button">Send</button>
<button id="resize" type="button">Resize</button>
<script type="module" src="main.js"></script>
</body>
</html>`;

const IS_WIN = process.platform === 'win32';
const SHELL_PROG = IS_WIN ? 'cmd.exe' : 'sh';
const SHELL_ARGS = IS_WIN ? ['/Q'] : ['-s'];

const UI_JS = `
let port, nextId = 0, ptyId = null, captureKeys = false;
const pending = new Map();
const subs = new Map();
function req(method, params) {
  return new Promise((resolve, reject) => {
    const id = ++nextId;
    pending.set(id, { resolve, reject });
    port.postMessage({ id, method, params });
  });
}
window.addEventListener('keydown', (e) => {
  if (!captureKeys || e.isComposing || e.keyCode === 229) return;
  if (e.ctrlKey && e.shiftKey && !e.altKey && !e.metaKey && e.key === 'Escape') {
    e.preventDefault();
    e.stopPropagation();
    void req('view.escape', {});
  }
}, true);
window.addEventListener('message', (e) => {
  if (!e.data || e.data.type !== 'kumikit.panel' || !e.ports[0]) return;
  port = e.ports[0];
  port.onmessage = (ev) => {
    const m = ev.data;
    if ('id' in m) {
      const p = pending.get(m.id);
      pending.delete(m.id);
      if (m.error) p?.reject(m.error); else p?.resolve(m.result);
      return;
    }
    if (m.type === 'hello') void start(m.hello);
    else if (m.type === 'event') subs.get(m.sub)?.(m.event);
  };
  port.start();
});
function decodeB64(b64) {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return new TextDecoder().decode(bytes);
}
async function start(hello) {
  captureKeys = true;
  await req('view.setCaptureKeys', { capture: true });
  const existing = hello.view && hello.view.args && hello.view.args.ptyId;
  if (typeof existing === 'string' && existing.length > 0) {
    ptyId = existing;
  } else {
    const opened = await req('call', {
      method: 'test.pty/open',
      params: { program: ${JSON.stringify(SHELL_PROG)}, args: ${JSON.stringify(SHELL_ARGS)}, cols: 80, rows: 24, title: 'E2E shell' },
    });
    ptyId = opened.id;
    await req('view.setArgs', { args: { ptyId } });
  }
  const { sub } = await req('subscribe', { topic: 'pty:' + ptyId, after: 0 });
  subs.set(sub, (ev) => {
    if (ev.kind === 'pty.output') {
      document.getElementById('out').textContent += decodeB64(ev.data.data);
    }
  });
  const listed = await req('call', { method: 'pty.list', params: {} });
  const mine = listed.sessions.find((s) => s.id === ptyId);
  document.getElementById('meta').textContent = ptyId + ':' + (mine ? mine.cols + 'x' + mine.rows : 'missing');
}
document.getElementById('send').addEventListener('click', async () => {
  const input = document.getElementById('cmd');
  await req('call', { method: 'pty.write', params: { id: ptyId, text: input.value + '\\r\\n' } });
  input.value = '';
});
document.getElementById('resize').addEventListener('click', async () => {
  await req('call', { method: 'pty.resize', params: { id: ptyId, cols: 100, rows: 30 } });
  const listed = await req('call', { method: 'pty.list', params: {} });
  const mine = listed.sessions.find((s) => s.id === ptyId);
  document.getElementById('meta').textContent = ptyId + ':' + (mine ? mine.cols + 'x' + mine.rows : 'missing');
});
`;

test('terminal view runs shell commands, resizes, escapes capture, and reattaches after reload', async ({ page, kk }) => {
  await open(page, kk);

  // Open workspace first so view tabs act for this workspace.
  await kk.pick(kk.project);
  await page.getByRole('navigation', { name: 'Workspaces', exact: true }).getByRole('button', { name: 'Open folder…' }).click();
  await expect(page.getByRole('navigation', { name: 'Open workspaces' }).getByRole('button', { name: 'proj', exact: true })).toBeVisible();

  // Install core PTY plugin and check the interactive shell permission wording.
  const coreKkp = writeKkp(join(kk.work, 'test.pty.kkp'), {
    'plugin.toml': PTY_MANIFEST,
    'plugin.wasm': readFileSync(PTY_WASM),
  });
  const uiKkp = writeKkp(join(kk.work, 'test.pty-ui.kkp'), {
    'plugin.toml': UI_MANIFEST,
    'index.html': UI_HTML,
    'main.js': UI_JS,
  });

  await command(page, 'Manage plugins');
  await kk.pick(coreKkp);
  await page.getByRole('region', { name: /On this core/ }).getByRole('button', { name: 'Install from file…' }).click();
  const grant = page.getByRole('dialog', { name: /Enable PTY test/ });
  await expect(grant).toContainText('can run an interactive shell');
  await grant.getByRole('button', { name: 'Grant and enable' }).click();
  await expect(grant).toHaveCount(0, { timeout: 30_000 });
  await expect(page.getByRole('region', { name: /On this core/ }).getByRole('listitem').filter({ hasText: 'test.pty' })).toContainText('Enabled');

  await kk.pick(uiKkp);
  await page.getByRole('region', { name: 'On this client' }).getByRole('button', { name: 'Install from file…' }).click();
  await expect(page.getByRole('region', { name: 'On this client' }).getByRole('listitem').filter({ hasText: 'test.pty-ui' })).toContainText('Enabled');
  await page.locator('[data-overlay="plugins"]').getByRole('button', { name: 'Close', exact: true }).click();

  // Open the terminal view tab from the command palette.
  await command(page, 'Open Terminal test');
  const frame = page.frameLocator('iframe[title="Terminal test"]');
  await expect(frame.locator('#meta')).toContainText(':80x24', { timeout: 15_000 });
  const initialMeta = (await frame.locator('#meta').textContent())!;
  const ptyId = initialMeta.split(':')[0]!;

  // Type a command and see output.
  await frame.locator('#cmd').fill('echo PTY_E2E_FIRST');
  await frame.locator('#send').click();
  await expect(frame.locator('#out')).toContainText('PTY_E2E_FIRST', { timeout: 15_000 });

  // Resize and verify dimensions update on the core.
  await frame.locator('#resize').click();
  await expect(frame.locator('#meta')).toContainText(`${ptyId}:100x30`, { timeout: 10_000 });

  // Escape chord from inside the terminal iframe opens the command palette.
  await frame.locator('#cmd').focus();
  await page.keyboard.press('Control+Shift+Escape');
  await expect(page.getByRole('dialog', { name: 'Commands' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog', { name: 'Commands' })).toHaveCount(0);

  // Reload the page: the view tab comes back and reattaches to the SAME PTY with its scrollback.
  await page.reload();
  const frameAfter = page.frameLocator('iframe[title="Terminal test"]');
  await expect(frameAfter.locator('#meta')).toContainText(`${ptyId}:100x30`, { timeout: 15_000 });
  await expect(frameAfter.locator('#out')).toContainText('PTY_E2E_FIRST', { timeout: 15_000 });

  // Running another command proves the reattached PTY is still live.
  await frameAfter.locator('#cmd').fill('echo PTY_E2E_SECOND');
  await frameAfter.locator('#send').click();
  await expect(frameAfter.locator('#out')).toContainText('PTY_E2E_SECOND', { timeout: 15_000 });
});
