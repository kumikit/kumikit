// @vitest-environment jsdom
/** Composer insertion (`ctx.composer.insert` / `ctx.composer.register`) and panel bridge
 * `thread` injection + `composer.insert` across inspector, sidebar and view slots
 * (07-ui-plugins, ADR 0050; UI SDK 0.1.14). */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Kernel } from '../src/app.svelte';
import { createContext } from '../src/plugins/context';
import { mountPanel, type PanelPlugin } from '../src/plugins/panel';
import { FakeCore, platformOf, settle } from './fake-core';

const thread1 = {
  id: 't1',
  workspace: 'w1',
  provider: 'acme/p',
  model: 'm1',
  status: 'idle' as const,
  created: '2026-12-01T00:00:00Z',
  updated: '2026-12-01T00:00:00Z',
};
const thread2 = { ...thread1, id: 't2' };

async function setup() {
  const core = new FakeCore();
  core.handle('workspace.list', () => ({ workspaces: [{ id: 'w1', name: 'proj', root: '/p' }] }));
  core.handle('thread.list', () => ({ threads: [thread1, thread2] }));
  core.handle('acme.files/status', (params) => ({ echo: params }));
  const k = new Kernel({ platform: platformOf({ local: core }) });
  await k.start();
  await settle();
  k.openTab('local', 'w1', 't1');
  await settle();
  return { k, core };
}

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
  localStorage.clear();
});

afterEach(() => {
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

describe('inline composer registry (ctx.composer)', () => {
  it('routes inserts to the focused thread or an explicit address and returns false when none is open', async () => {
    const { k } = await setup();
    const disposers: (() => void)[] = [];
    const chatCtx = createContext(k, 'example.chat', disposers);
    const callerCtx = createContext(k, 'example.files', disposers);

    // No composer registered yet.
    expect(await callerCtx.composer!.insert('hello')).toBe(false);

    const t1Inserted: string[] = [];
    const t2Inserted: string[] = [];
    const unreg1 = chatCtx.composer!.register(
      { connection: 'local', workspace: 'w1', thread: 't1' },
      { insert: (t) => t1Inserted.push(t) },
    );
    chatCtx.composer!.register(
      { connection: 'local', workspace: 'w1', thread: 't2' },
      { insert: (t) => t2Inserted.push(t) },
    );

    // Default target: focused thread (t1).
    expect(await callerCtx.composer!.insert('@src/app.ts ')).toBe(true);
    expect(t1Inserted).toEqual(['@src/app.ts ']);
    expect(t2Inserted).toEqual([]);

    // Explicit target: t2 even though t1 is focused.
    expect(
      await callerCtx.composer!.insert('snippet', {
        address: { connection: 'local', workspace: 'w1', thread: 't2' },
      }),
    ).toBe(true);
    expect(t2Inserted).toEqual(['snippet']);

    // After unregistering t1, default insert returns false.
    unreg1();
    expect(await callerCtx.composer!.insert('gone')).toBe(false);

    for (const d of disposers) d();
    expect(
      await callerCtx.composer!.insert('also gone', {
        address: { connection: 'local', workspace: 'w1', thread: 't2' },
      }),
    ).toBe(false);
  });
});

/** Mounts a sandboxed panel into a jsdom container and wires a mock `contentWindow` so
 * we can drive its `MessagePort` directly without a real browser. */
async function mountBridgePanel(
  k: Kernel,
  slot: 'inspector.tab' | 'sidebar.section' | 'view' | 'settings.page',
  props?: unknown,
) {
  const host = document.createElement('div');
  document.body.append(host);
  const plugin: PanelPlugin = { id: 'acme.ui-files', entry: 'index.html', requires: ['acme.files'] };
  const unmount = mountPanel(k, plugin, slot, { id: 'files', title: 'Files' }, host, props);
  const frame = host.querySelector('iframe')!;

  let panelPort: MessagePort | undefined;
  Object.defineProperty(frame, 'contentWindow', {
    configurable: true,
    value: {
      postMessage(_msg: unknown, _target: string, transfer?: Transferable[]) {
        panelPort = transfer?.[0] as MessagePort | undefined;
      },
    },
  });

  frame.dispatchEvent(new Event('load'));
  expect(panelPort).toBeDefined();

  let hello: Record<string, unknown> | undefined;
  const pending = new Map<number, { resolve: (v: unknown) => void; reject: (e: unknown) => void }>();
  const helloReady = new Promise<Record<string, unknown>>((resolve) => {
    panelPort!.onmessage = (e: MessageEvent) => {
      const m = e.data as { type?: string; hello?: Record<string, unknown>; id?: number; result?: unknown; error?: { code: string; message: string } };
      if (m.type === 'hello' && m.hello) {
        hello = m.hello;
        resolve(m.hello);
        return;
      }
      if (typeof m.id === 'number') {
        const p = pending.get(m.id);
        pending.delete(m.id);
        if (m.error) p?.reject(m.error);
        else p?.resolve(m.result);
      }
    };
  });
  panelPort!.start();
  await helloReady;

  let nextId = 0;
  const call = (method: string, params: Record<string, unknown>) =>
    new Promise<unknown>((resolve, reject) => {
      const id = ++nextId;
      pending.set(id, { resolve, reject });
      panelPort!.postMessage({ id, method, params });
    });

  return { hello: hello!, call, unmount };
}

describe('panel bridge thread injection and composer.insert', () => {
  it.each(['inspector.tab', 'sidebar.section'] as const)(
    '%s injects the active thread into plugin calls and supports composer.insert',
    async (slot) => {
      const { k } = await setup();
      const inserted: string[] = [];
      const unreg = k.registerComposer(
        { connection: 'local', workspace: 'w1', thread: 't1' },
        { insert: (t) => inserted.push(t) },
      );

      const panel = await mountBridgePanel(k, slot);
      expect(panel.hello.composer).toBe(true);
      expect(panel.hello.address).toEqual({ connection: 'local', workspace: 'w1', thread: 't1' });

      // Spoofed workspace/thread in panel params are replaced by the tab's real ones.
      const res = (await panel.call('call', {
        method: 'acme.files/status',
        params: { path: 'src', workspace: 'evil-ws', thread: 'evil-thread' },
      })) as { echo: Record<string, unknown> };
      expect(res.echo).toEqual({ path: 'src', workspace: 'w1', thread: 't1' });

      // composer.insert reaches the active thread's composer.
      expect(await panel.call('composer.insert', { text: '@src/index.ts ' })).toEqual({ inserted: true });
      expect(inserted).toEqual(['@src/index.ts ']);

      // Once no composer is open for that thread, composer.insert resolves { inserted: false }.
      unreg();
      expect(await panel.call('composer.insert', { text: 'late' })).toEqual({ inserted: false });

      panel.unmount();
    },
  );

  it('view tab inherits its opened thread for plugin calls and composer.insert', async () => {
    const { k } = await setup();
    const inserted: string[] = [];
    k.registerComposer(
      { connection: 'local', workspace: 'w1', thread: 't1' },
      { insert: (t) => inserted.push(t) },
    );

    const viewProps = k.viewProps({
      kind: 'view',
      key: 'view-1',
      plugin: 'acme.ui-files',
      view: 'files',
      connection: 'local',
      workspace: 'w1',
      thread: 't1',
    });
    const panel = await mountBridgePanel(k, 'view', viewProps);
    expect(panel.hello.composer).toBe(true);
    expect(panel.hello.address).toEqual({ connection: 'local', workspace: 'w1', thread: 't1' });

    // Even if another thread is later focused, the view tab acts for its own thread.
    k.openTab('local', 'w1', 't2');
    await settle();

    const res = (await panel.call('call', {
      method: 'acme.files/status',
      params: { workspace: 'wrong', thread: 't2' },
    })) as { echo: Record<string, unknown> };
    expect(res.echo).toEqual({ workspace: 'w1', thread: 't1' });

    expect(await panel.call('composer.insert', { text: 'from view' })).toEqual({ inserted: true });
    expect(inserted).toEqual(['from view']);

    panel.unmount();
  });

  it('settings.page does not expose composer.insert', async () => {
    const { k } = await setup();
    const panel = await mountBridgePanel(k, 'settings.page');
    expect(panel.hello.composer).toBeUndefined();
    await expect(panel.call('composer.insert', { text: 'nope' })).rejects.toMatchObject({
      code: 'method_not_found',
    });
    panel.unmount();
  });
});
