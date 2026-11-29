/** End-to-end test for M10 Phase B (ADR 0040): a core plugin using `kumikit:host@0.3.0`
 * (`files`, `watch`, `topics`, `confirm`) paired with a sandboxed UI panel that subscribes
 * to the core plugin's topic through the bridge, drives live status-bar button text and
 * confirms a destructive delete through the UI kernel dialog. */
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

import { ROOT, command, expect, open, test } from './fixtures';
import { writeKkp } from './kkp';

const TARGET = process.env.CARGO_TARGET_DIR ?? join(ROOT, 'target');
const FILES_WASM = join(TARGET, 'kumikit-test/wasm32-wasip2/release/kumikit_test_files.wasm');
const FILES_MANIFEST = readFileSync(join(ROOT, 'test-plugins/files/plugin.toml'), 'utf8');

const UI_MANIFEST = `
id = "test.files-ui"
name = "Files UI"
version = "0.1.0"
kind = ["ui"]
api = "^0.1.9"
[ui]
entry = "index.html"
isolation = "iframe"
[requires]
core = ["test.files@^0.1"]
[contributes]
slots = [
  { slot = "sidebar.section", id = "files", title = "Live files", placements = ["sidebar.section", "inspector.tab", "view"] },
  { slot = "statusbar.button", id = "count", title = "Workspace files", text = "0 files", topic = { plugin = "test.files", name = "count", scope = "workspace" }, opens = { in = "popover" } },
]
`;

const UI_HTML = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Live files</title></head>
<body>
<div id="status">loading</div>
<div id="denied"></div>
<ul id="list"></ul>
<button id="del" type="button">Delete added.txt</button>
<script type="module" src="main.js"></script>
</body>
</html>`;

const UI_JS = `
let port, nextId = 0;
const pending = new Map();
const subs = new Map();
function req(method, params) {
  return new Promise((resolve, reject) => {
    const id = ++nextId;
    pending.set(id, { resolve, reject });
    port.postMessage({ id, method, params });
  });
}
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
async function refresh() {
  const res = await req('call', { method: 'test.files/list', params: { path: '', publishCount: true } });
  const ul = document.getElementById('list');
  ul.replaceChildren();
  for (const entry of res.entries) {
    const li = document.createElement('li');
    li.textContent = entry.name;
    ul.append(li);
  }
  document.getElementById('status').textContent = 'ready';
}
async function start(hello) {
  try {
    await req('subscribe', { topic: 'plugin:other.plugin/secret', after: 0 });
    document.getElementById('denied').textContent = 'allowed';
  } catch (err) {
    document.getElementById('denied').textContent = err.code ?? 'err';
  }
  if (!hello.address?.workspace) return;
  await refresh();
  await req('call', { method: 'test.files/watch', params: { path: '', recursive: true, forward: 'changes' } });
  const { sub } = await req('subscribe', { topic: 'plugin:test.files/changes/' + hello.address.workspace, after: 0 });
  subs.set(sub, () => void refresh());
  document.getElementById('del').addEventListener('click', async () => {
    await req('call', { method: 'test.files/remove', params: { path: 'added.txt', confirm: true } });
    await refresh();
  });
}
`;

test('core files + watch + plugin topics + live button text + confirm dialog work end-to-end', async ({ page, kk }) => {
  writeFileSync(join(kk.project, 'first.txt'), 'hello');
  await open(page, kk);

  // Open the project workspace first so the sidebar panel mounts with `address.workspace`.
  await kk.pick(kk.project);
  await command(page, 'Open folder');

  // Install & enable the core plugin (`test.files`).
  const coreKkp = writeKkp(join(kk.work, 'files-core.kkp'), {
    'plugin.toml': FILES_MANIFEST,
    'plugin.wasm': readFileSync(FILES_WASM),
  });
  await kk.pick(coreKkp);
  await command(page, 'Manage plugins');
  const pluginsRegion = page.getByRole('region', { name: 'Plugins' });
  const coreSection = pluginsRegion.getByRole('region', { name: 'On this core' });
  await coreSection.getByRole('button', { name: 'Install from file…' }).click();
  const grantDialog = page.getByRole('dialog');
  await expect(grantDialog).toBeVisible();
  await grantDialog.getByRole('button', { name: /Enable|Install|Grant/i }).click();
  await expect(coreSection.getByRole('listitem').filter({ hasText: 'test.files' })).toContainText('Enabled', { timeout: 20_000 });

  // Install the sandboxed UI plugin (`test.files-ui`).
  const uiKkp = writeKkp(join(kk.work, 'files-ui.kkp'), {
    'plugin.toml': UI_MANIFEST,
    'index.html': UI_HTML,
    'main.js': UI_JS,
  });
  await kk.pick(uiKkp);
  const clientSection = pluginsRegion.getByRole('region', { name: 'On this client' });
  await clientSection.getByRole('button', { name: 'Install from file…' }).click();
  await expect(clientSection.getByRole('listitem').filter({ hasText: 'test.files-ui' })).toContainText('Enabled');

  await pluginsRegion.getByRole('button', { name: 'Close' }).click();

  const frame = page.frameLocator('iframe[title="Live files"]');
  await expect(frame.locator('#status')).toHaveText('ready', { timeout: 15_000 });
  await expect(frame.locator('#denied')).toHaveText('permission_denied');
  await expect(frame.locator('#list li')).toHaveText(['first.txt']);

  // Live status bar button text updated from the `count` plugin topic.
  const statusBtn = page.locator('[data-plugin-button="test.files-ui/count"]');
  await expect(statusBtn).toContainText('1 files', { timeout: 10_000 });

  // Writing a file on disk triggers the debounced watch -> topic -> panel refresh & button update.
  writeFileSync(join(kk.project, 'added.txt'), 'live change');
  await expect(frame.locator('#list li')).toHaveText(['added.txt', 'first.txt'], { timeout: 10_000 });
  await expect(statusBtn).toContainText('2 files', { timeout: 10_000 });

  // Clicking Delete inside the panel triggers `confirm.requested` -> UI kernel dialog -> removes file.
  await frame.locator('#del').click();
  const confirmDlg = page.getByRole('alertdialog', { name: 'Delete added.txt?' });
  await expect(confirmDlg).toBeVisible({ timeout: 10_000 });
  await confirmDlg.getByRole('button', { name: 'Confirm' }).click();
  await expect(confirmDlg).toHaveCount(0);
  await expect(frame.locator('#list li')).toHaveText(['first.txt'], { timeout: 10_000 });
  expect(existsSync(join(kk.project, 'added.txt'))).toBe(false);
});
