// @vitest-environment jsdom
/** ctx.ui.webview and ctx.ui.openPort (07-ui-plugins; ADR 0042): the grants, following the
 * element, hiding under covers, and port proxies through the connection. */
import type { WebviewEvent } from '@kumikit/ui-sdk';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Kernel } from '../src/app.svelte';
import type { ClientPluginEntry, LineConnection, PlatformWebviews, WebviewBounds, WebviewPageEvent } from '../src/platform/index';
import { fitSnapshot, PluginWebviews, snapshotSize, webviewUrl } from '../src/plugins/webviews';
import { FakeCore, platformOf, settle } from './fake-core';

type Call = { op: string; label?: string; arg?: unknown };

/** A fake shell: records every call and lets a test send page events. */
function fakeShell() {
  const calls: Call[] = [];
  const events = new Map<string, (e: WebviewPageEvent) => void>();
  let n = 0;
  const shell: PlatformWebviews = {
    async create(plugin, url, bounds, visible, on) {
      const label = `plugin-web-${++n}`;
      events.set(label, on);
      calls.push({ op: 'create', label, arg: { plugin, url, bounds, visible } });
      return label;
    },
    async setBounds(label, bounds) {
      calls.push({ op: 'bounds', label, arg: bounds });
    },
    async navigate(label, url) {
      calls.push({ op: 'navigate', label, arg: url });
    },
    async action(label, action) {
      calls.push({ op: action, label });
    },
  };
  return { shell, calls, events };
}

/** An element whose box the test sets. */
function box(rect: WebviewBounds): HTMLElement & { rect: WebviewBounds } {
  const el = Object.assign(document.createElement('div'), { rect });
  el.getBoundingClientRect = () => new DOMRect(el.rect.x, el.rect.y, el.rect.width, el.rect.height);
  document.body.append(el);
  return el;
}

const flush = async () => {
  await settle();
  await new Promise((r) => requestAnimationFrame(() => r(undefined)));
  await settle();
};

afterEach(() => {
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

describe('webviewUrl', () => {
  it('lets only web pages through', () => {
    expect(webviewUrl('https://example.com/a')).toBe('https://example.com/a');
    expect(webviewUrl('http://localhost:5173/')).toBe('http://localhost:5173/');
    expect(webviewUrl('about:blank')).toBe('about:blank');
    for (const bad of ['kumikit-app://localhost/', 'http://kumikit-app.localhost/index.html', 'http://ipc.localhost/x', 'file:///etc/passwd', 'javascript:alert(1)', 'data:text/html,x', 'about:config', '', 42]) {
      expect(webviewUrl(bad), String(bad)).toBeUndefined();
    }
  });
});

describe('PluginWebviews', () => {
  it('opens over the element, follows it, and queues calls until the shell answers', async () => {
    const { shell, calls } = fakeShell();
    const w = new PluginWebviews(shell, () => {});
    const el = box({ x: 10, y: 20, width: 300, height: 200 });
    const h = w.open('acme.web', el, { url: 'https://example.com/' })!;
    const nav = h.navigate('https://example.com/next');
    await nav;
    expect(calls.map((c) => c.op)).toEqual(['create', 'navigate']);
    expect(calls[0]!.arg).toEqual({ plugin: 'acme.web', url: 'https://example.com/', bounds: { x: 10, y: 20, width: 300, height: 200 }, visible: true });

    el.rect = { x: 10, y: 20, width: 150, height: 200 };
    w.sync();
    expect(calls.at(-1)).toEqual({ op: 'bounds', label: 'plugin-web-1', arg: { x: 10, y: 20, width: 150, height: 200 } });
    const before = calls.length;
    w.sync();
    expect(calls.length, 'unchanged bounds are not sent again').toBe(before);

    await expect(h.navigate('file:///etc/passwd')).rejects.toThrow(/http/);
    h.close();
    expect(calls.at(-1)).toEqual({ op: 'close', label: 'plugin-web-1' });
    expect(w.size).toBe(0);
    await h.reload();
    expect(calls.at(-1)?.op, 'a closed handle does nothing').toBe('close');
  });

  it('hides under a dialog or menu and shows a placeholder with the title', async () => {
    const { shell, calls, events } = fakeShell();
    const w = new PluginWebviews(shell, () => {});
    const el = box({ x: 0, y: 0, width: 400, height: 300 });
    const h = w.open('acme.web', el, { url: 'https://example.com/' })!;
    await flush();
    events.get('plugin-web-1')!({ kind: 'title', title: 'Example' });
    expect(h.title).toBe('Example');

    const menu = box({ x: 100, y: 100, width: 50, height: 80 });
    menu.setAttribute('role', 'menu');
    w.sync();
    expect(calls.at(-1)).toEqual({ op: 'hide', label: 'plugin-web-1' });
    expect(el.dataset.kkWebview).toBe('covered');
    expect(el.dataset.kkWebviewTitle).toBe('Example');

    menu.remove();
    w.sync();
    expect(calls.at(-1)).toEqual({ op: 'show', label: 'plugin-web-1' });
    expect(el.dataset.kkWebview).toBe('shown');

    // A dialog the page sits inside (a sheet) does not cover it.
    const sheet = box({ x: 0, y: 0, width: 800, height: 600 });
    sheet.setAttribute('role', 'dialog');
    sheet.append(el);
    w.sync();
    expect(el.dataset.kkWebview).toBe('shown');

    // A hidden element (a background tab) hides the page without a placeholder.
    el.rect = { x: 0, y: 0, width: 0, height: 0 };
    w.sync();
    expect(calls.at(-1)).toEqual({ op: 'hide', label: 'plugin-web-1' });
    expect(el.dataset.kkWebview).toBe('hidden');
  });

  it('reports page events to the plugin and tracks loading', async () => {
    const { shell, events } = fakeShell();
    const w = new PluginWebviews(shell, () => {});
    const h = w.open('acme.web', box({ x: 0, y: 0, width: 10, height: 10 }), { url: 'https://example.com/' })!;
    await flush();
    const seen: WebviewEvent[] = [];
    const stop = h.onEvent((e) => seen.push(e));
    const send = events.get('plugin-web-1')!;
    send({ kind: 'loading', url: 'https://example.com/a' });
    expect(h.loading).toBe(true);
    send({ kind: 'loaded', url: 'https://example.com/a' });
    expect([h.url, h.loading]).toEqual(['https://example.com/a', false]);
    send({ kind: 'new_window', url: 'https://other.example/' });
    stop();
    send({ kind: 'blocked', url: 'file:///x' });
    expect(seen.map((e) => e.kind)).toEqual(['loading', 'loaded', 'new_window']);
  });

  it('refuses a non-web first page without calling the shell', () => {
    const { shell, calls } = fakeShell();
    const report = vi.fn();
    const w = new PluginWebviews(shell, report);
    expect(w.open('acme.web', box({ x: 0, y: 0, width: 1, height: 1 }), { url: 'kumikit-app://localhost/' })).toBeUndefined();
    expect(calls).toEqual([]);
    expect(report).toHaveBeenCalledOnce();
  });
});

const uiEntry = (id: string, ui: Record<string, unknown>): ClientPluginEntry => ({
  id,
  version: '1.0.0',
  source: 'installed',
  manifest: { id, name: id, version: '1.0.0', kind: ['ui'], api: '^0.1', ui: { entry: 'index.js', isolation: 'iframe', ...ui } },
});

async function kernel(core: FakeCore, entries: ClientPluginEntry[], extra: { webviews?: PlatformWebviews; proxy?: LineConnection['proxy'] } = {}) {
  const platform = platformOf({ local: core });
  platform.clientPlugins = { list: async () => entries, install: async () => { throw new Error('no'); }, remove: async () => {} };
  if (extra.webviews) Object.assign(platform, { webviews: extra.webviews });
  if (extra.proxy) {
    const connect = platform.connect;
    platform.connect = async (profile, on) => ({ ...(await connect(profile, on)), proxy: extra.proxy! });
  }
  const k = new Kernel({ platform });
  await k.start();
  await settle();
  return k;
}

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
  localStorage.clear();
});

describe('Kernel.openWebview', () => {
  it('needs the platform and the webview grant', async () => {
    const { shell, calls } = fakeShell();
    const el = box({ x: 0, y: 0, width: 10, height: 10 });
    const none = await kernel(new FakeCore(), [uiEntry('acme.web', { webview: true })]);
    expect(none.openWebview('acme.web', el, { url: 'https://example.com/' }), 'no webviews in a browser').toBeUndefined();

    const k = await kernel(new FakeCore(), [uiEntry('acme.web', { webview: true }), uiEntry('acme.plain', {})], { webviews: shell });
    expect(k.openWebview('acme.plain', el, { url: 'https://example.com/' })).toBeUndefined();
    expect(calls).toEqual([]);
    expect(k.openWebview('acme.web', el, { url: 'https://example.com/' })).toBeDefined();
    await settle();
    expect(calls.map((c) => c.op)).toEqual(['create']);
  });
});

describe('Kernel.openPort', () => {
  it('opens a proxy on the core, serves it here and closes both', async () => {
    const core = new FakeCore();
    core.handle('proxy.open', (p) => ({ id: 'px-1', port: p.port, ticket: 'tick' }));
    core.handle('proxy.close', () => ({}));
    const served: unknown[] = [];
    const proxy = {
      listen: async (id: string, port: number, ticket?: string) => {
        served.push(['listen', id, port, ticket]);
        return 'http://127.0.0.1:40000/';
      },
      close: async (id: string) => {
        served.push(['close', id]);
      },
    };
    const k = await kernel(core, [uiEntry('acme.web', { ports: true }), uiEntry('acme.plain', {})], { proxy });
    expect(await k.openPort('acme.plain', 5173)).toBeUndefined();
    expect(core.requests.some((r) => r.method === 'proxy.open'), 'no grant, no call').toBe(false);

    const p = (await k.openPort('acme.web', 5173))!;
    expect(p.url).toBe('http://127.0.0.1:40000/');
    expect(served).toEqual([['listen', 'px-1', 5173, 'tick']]);
    await p.close();
    await p.close();
    expect(served).toEqual([['listen', 'px-1', 5173, 'tick'], ['close', 'px-1']]);
    expect(core.requests.filter((r) => r.method === 'proxy.close')).toEqual([{ method: 'proxy.close', params: { id: 'px-1' } }]);
    await expect(k.openPort('acme.web', 0)).rejects.toThrow(RangeError);
  });

  it('closes the core proxy again where nothing can listen', async () => {
    const core = new FakeCore();
    core.handle('proxy.open', (p) => ({ id: 'px-2', port: p.port }));
    core.handle('proxy.close', () => ({}));
    const k = await kernel(core, [uiEntry('acme.web', { ports: true })]);
    expect(await k.openPort('acme.web', 8080)).toBeUndefined();
    expect(core.requests.filter((r) => r.method.startsWith('proxy.')).map((r) => r.method)).toEqual(['proxy.open', 'proxy.close']);
  });

  it('passes the core refusing remote ports on to the plugin', async () => {
    const core = new FakeCore();
    core.handle('proxy.open', () => ({ error: { code: 'permission_denied', message: 'port forwarding is disabled over remote access' } }));
    const k = await kernel(core, [uiEntry('acme.web', { ports: true })]);
    await expect(k.openPort('acme.web', 8080)).rejects.toThrow(/disabled/);
  });
});

/** A fake shell that also automates pages (ADR 0051). */
function automatingShell() {
  const base = fakeShell();
  const shell: PlatformWebviews = {
    ...base.shell,
    async inspect(label) {
      base.calls.push({ op: 'inspect', label });
      return { url: 'https://example.com/', title: 'Example', text: 'Hello', elements: [{ selector: '#go', role: 'button', name: 'Go', tag: 'button' }] };
    },
    async click(label, selector) {
      base.calls.push({ op: 'click', label, arg: selector });
      if (selector === '#missing') throw Object.assign(new Error('no element matches #missing'), { code: 'not_found' });
    },
    async type(label, selector, text) {
      base.calls.push({ op: 'type', label, arg: [selector, text] });
    },
    async pick(label) {
      base.calls.push({ op: 'pick', label });
    },
    async pickCancel(label) {
      base.calls.push({ op: 'pick_cancel', label });
    },
    async snapshot(label) {
      base.calls.push({ op: 'snapshot', label });
      return { data: 'A'.repeat(400), width: 4096, height: 1024 };
    },
  };
  return { ...base, shell };
}

describe('page automation', () => {
  it('needs the automate grant', async () => {
    const { shell, calls } = automatingShell();
    const w = new PluginWebviews(shell, () => {});
    const h = w.open('acme.web', box({ x: 0, y: 0, width: 100, height: 100 }), { url: 'https://example.com/' })!;
    await expect(h.inspect!()).rejects.toThrow(/automate = true/);
    await expect(h.click!('#go')).rejects.toThrow(/automate = true/);
    await expect(h.type!('#q', 'x')).rejects.toThrow(/automate = true/);
    await expect(h.pick!()).rejects.toThrow(/automate = true/);
    await expect(h.snapshot!()).rejects.toThrow(/automate = true/);
    await settle();
    expect(calls.map((c) => c.op)).toEqual(['create']);
  });

  it('inspects, clicks and types through the shell, and checks the arguments', async () => {
    const { shell, calls } = automatingShell();
    const w = new PluginWebviews(shell, () => {});
    const h = w.open('acme.web', box({ x: 0, y: 0, width: 100, height: 100 }), { url: 'https://example.com/' }, true)!;
    expect((await h.inspect!()).elements[0]!.selector).toBe('#go');
    await h.click!('#go');
    await expect(h.click!('#missing')).rejects.toThrow(/no element/);
    await h.type!('#q', 'kumikit');
    await expect(h.click!('')).rejects.toThrow(/selector/);
    await expect(h.type!('#q', 'x'.repeat(70_000))).rejects.toThrow(/64 KiB/);
    expect(calls.slice(1)).toEqual([
      { op: 'inspect', label: 'plugin-web-1' },
      { op: 'click', label: 'plugin-web-1', arg: '#go' },
      { op: 'click', label: 'plugin-web-1', arg: '#missing' },
      { op: 'type', label: 'plugin-web-1', arg: ['#q', 'kumikit'] },
    ]);
    h.close();
    await expect(h.inspect!()).rejects.toThrow(/closed/);
  });

  it('resolves a pick from the page event, which plugins do not see as an event', async () => {
    const { shell, events } = automatingShell();
    const w = new PluginWebviews(shell, () => {});
    const h = w.open('acme.web', box({ x: 0, y: 0, width: 100, height: 100 }), { url: 'https://example.com/' }, true)!;
    const seen: WebviewEvent[] = [];
    h.onEvent((e) => seen.push(e));
    await settle();
    const first = h.pick!();
    await settle();
    // A second pick ends the first one without an element.
    const second = h.pick!();
    await expect(first).resolves.toBeUndefined();
    const element = { url: 'https://example.com/', title: 'Example', selector: 'h1', tag: 'h1', text: 'Hello', markup: '<h1>Hello</h1>', bounds: { x: 1, y: 2, width: 3, height: 4 } };
    events.get('plugin-web-1')!({ kind: 'picked', element });
    await expect(second).resolves.toEqual(element);
    const third = h.pick!();
    await settle();
    events.get('plugin-web-1')!({ kind: 'pick_ended' });
    await expect(third).resolves.toBeUndefined();
    expect(seen).toEqual([]);
  });

  it('fits snapshots within 2048 px and 5 MiB', async () => {
    expect(snapshotSize(1280, 720)).toEqual({ width: 1280, height: 720 });
    expect(snapshotSize(4096, 1024)).toEqual({ width: 2048, height: 512 });
    expect(snapshotSize(1000, 3000)).toEqual({ width: 683, height: 2048 });
    const scaled: [number, number][] = [];
    const scale = async (_png: { data: string }, width: number, height: number) => {
      scaled.push([width, height]);
      return { data: 'B'.repeat(100), width, height };
    };
    const { shell } = automatingShell();
    const w = new PluginWebviews(shell, () => {}, scale);
    const h = w.open('acme.web', box({ x: 0, y: 0, width: 100, height: 100 }), { url: 'https://example.com/' }, true)!;
    expect(await h.snapshot!()).toEqual({ data: 'B'.repeat(100), mimeType: 'image/png', width: 2048, height: 512 });
    expect(scaled).toEqual([[2048, 512]]);
    // Still too large at that size: smaller again.
    const big = 'C'.repeat(7 * 1024 * 1024);
    let calls = 0;
    const shrinking = async (_png: { data: string }, width: number, height: number) => ({ data: ++calls < 2 ? big : 'D', width, height });
    const shot = await fitSnapshot({ data: big, width: 1000, height: 1000 }, shrinking);
    expect(shot.width).toBe(490);
    await expect(fitSnapshot({ data: big, width: 10, height: 10 }, async (_p, width, height) => ({ data: big, width, height }))).rejects.toThrow(/5 MiB/);
  });
});

describe('Kernel.listPorts', () => {
  it('needs the ports grant and asks the core', async () => {
    const core = new FakeCore();
    core.handle('proxy.listeners', () => ({ listeners: [{ port: 5173, address: '127.0.0.1', pid: 42, process: 'node' }] }));
    const k = await kernel(core, [uiEntry('acme.web', { ports: true }), uiEntry('acme.plain', {})]);
    await expect(k.listPorts('acme.plain')).rejects.toThrow(/ports = true/);
    expect(core.requests.some((r) => r.method === 'proxy.listeners')).toBe(false);
    expect(await k.listPorts('acme.web')).toEqual([{ port: 5173, address: '127.0.0.1', pid: 42, process: 'node' }]);
  });

  it('gives pages automation only with the grant', async () => {
    const { shell, calls } = automatingShell();
    const el = box({ x: 0, y: 0, width: 10, height: 10 });
    const k = await kernel(new FakeCore(), [uiEntry('acme.auto', { webview: true, automate: true }), uiEntry('acme.web', { webview: true })], { webviews: shell });
    const auto = k.openWebview('acme.auto', el, { url: 'https://example.com/' })!;
    const plain = k.openWebview('acme.web', el, { url: 'https://example.com/' })!;
    await auto.inspect!();
    await expect(plain.inspect!()).rejects.toThrow(/automate/);
    expect(calls.filter((c) => c.op === 'inspect')).toHaveLength(1);
  });
});
