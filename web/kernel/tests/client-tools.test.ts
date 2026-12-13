// @vitest-environment jsdom
/** Client tools (07-ui-plugins, ADR 0051): UI plugins' agent tools registered on every
 * connection, the focused thread reported, and the core's calls served by
 * `ctx.tools.handle`. */
import type { ClientTool, ToolClientResultParams } from '@kumikit/protocol';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Kernel } from '../src/app.svelte';
import type { ClientPluginEntry, Platform } from '../src/platform/index';
import { ClientTools, declaredTools, toContent, type ToolConnection } from '../src/plugins/tools';
import { FakeCore, settle } from './fake-core';

/** A connection that records what it was sent. */
function fakeConnection(id = 'local') {
  const sent: { method: string; params: unknown }[] = [];
  const c: ToolConnection & { ready: boolean } = {
    id,
    ready: true,
    call: async (method: string, params: unknown) => {
      sent.push({ method, params });
      return {};
    },
    notify: (method: string, params: unknown) => {
      sent.push({ method, params });
    },
  };
  return { c, sent };
}

const tool = (name: string): ClientTool => ({ plugin: 'acme.browser', name, description: `${name} it`, inputSchema: { type: 'object' }, effect: 'read' });

const call = (id: string, name: string, input: unknown = {}) => ({ id, plugin: 'acme.browser', tool: name, thread: 'T', workspace: 'W', input });

describe('ClientTools', () => {
  it('registers on connect and when the list changes, not otherwise', async () => {
    const t = new ClientTools();
    const { c, sent } = fakeConnection();
    t.setDeclared([tool('read')], [c]);
    t.setDeclared([tool('read')], [c]);
    await settle();
    expect(sent.filter((m) => m.method === 'tool.client.register')).toHaveLength(1);
    // A reconnect starts afresh on the core: register again.
    t.connected(c);
    await settle();
    expect(sent.filter((m) => m.method === 'tool.client.register')).toHaveLength(2);
    t.setDeclared([], [c]);
    await settle();
    expect(sent.at(-1)).toEqual({ method: 'tool.client.register', params: { tools: [] } });
  });

  it('reports the focused thread to its connection, again after a reconnect', () => {
    const t = new ClientTools();
    const a = fakeConnection('a');
    const b = fakeConnection('b');
    t.focus({ connection: 'b', thread: 'T' }, [a.c, b.c]);
    t.focus({ connection: 'b', thread: 'T' }, [a.c, b.c]);
    expect(a.sent).toEqual([]);
    expect(b.sent).toEqual([{ method: 'client.focus', params: { thread: 'T' } }]);
    t.focus(undefined, [a.c, b.c]);
    t.focus({ connection: 'b', thread: 'T' }, [a.c, b.c]);
    expect(b.sent).toHaveLength(2);
    b.sent.length = 0;
    t.connected(b.c);
    expect(b.sent.find((m) => m.method === 'client.focus')).toEqual({ method: 'client.focus', params: { thread: 'T' } });
  });

  it('serves a call with its handler and answers with the content', async () => {
    const t = new ClientTools();
    const { c, sent } = fakeConnection();
    t.setDeclared([tool('read'), tool('shot'), tool('none')], [c]);
    const seen: unknown[] = [];
    t.handle('acme.browser', 'read', (input, ctx) => {
      seen.push(input, ctx.thread, ctx.workspace);
      return 'the page';
    });
    t.handle('acme.browser', 'shot', async () => [{ type: 'image', data: 'AAA=', mimeType: 'image/png' }]);
    await t.call(c, call('ct-1', 'read', { selector: 'h1' }));
    expect(seen).toEqual([{ selector: 'h1' }, { connection: 'local', workspace: 'W', thread: 'T' }, 'W']);
    await t.call(c, call('ct-2', 'shot'));
    await t.call(c, call('ct-3', 'none'));
    await t.call(c, { ...call('ct-4', 'read'), plugin: 'other.plugin' });
    const results = sent.filter((m) => m.method === 'tool.client.result').map((m) => m.params as ToolClientResultParams);
    expect(results[0]).toEqual({ id: 'ct-1', content: [{ type: 'text', text: 'the page' }] });
    expect(results[1]).toEqual({ id: 'ct-2', content: [{ type: 'image', data: 'AAA=', mimeType: 'image/png' }] });
    expect(results[2]!.error).toMatch(/not available/);
    expect(results[3]!.error).toMatch(/not available/);
  });

  it('turns a thrown error into a failed call and stops serving after dispose', async () => {
    const t = new ClientTools();
    const { c, sent } = fakeConnection();
    t.setDeclared([tool('click')], [c]);
    const stop = t.handle('acme.browser', 'click', () => {
      throw new Error('no element matches');
    });
    await t.call(c, call('ct-1', 'click'));
    stop();
    await t.call(c, call('ct-2', 'click'));
    const results = sent.filter((m) => m.method === 'tool.client.result').map((m) => m.params as ToolClientResultParams);
    expect(results).toEqual([
      { id: 'ct-1', error: 'no element matches' },
      { id: 'ct-2', error: expect.stringMatching(/not available/) as unknown as string },
    ]);
  });

  it('aborts a cancelled call and does not answer it', async () => {
    const t = new ClientTools();
    const { c, sent } = fakeConnection();
    t.setDeclared([tool('wait')], [c]);
    let aborted = false;
    t.handle('acme.browser', 'wait', (_input, ctx) =>
      new Promise((_resolve, reject) => {
        ctx.signal.addEventListener('abort', () => {
          aborted = true;
          reject(new Error('stopped'));
        });
      }),
    );
    const pending = t.call(c, call('ct-1', 'wait'));
    t.cancel(c, 'ct-1');
    await pending;
    expect(aborted).toBe(true);
    expect(sent.some((m) => m.method === 'tool.client.result')).toBe(false);

    const again = t.call(c, call('ct-2', 'wait'));
    t.disconnected(c);
    await again;
    expect(sent.some((m) => m.method === 'tool.client.result')).toBe(false);
  });
});

describe('tool content and declarations', () => {
  it('accepts text and agent-readable images only', () => {
    expect(toContent('hi')).toEqual([{ type: 'text', text: 'hi' }]);
    expect(() => toContent({ url: 'x' })).toThrow();
    expect(() => toContent([{ type: 'image', data: 'x', mimeType: 'image/svg+xml' }])).toThrow();
    expect(() => toContent([{ type: 'html', html: '<p>' }])).toThrow();
  });

  it('reads the schemas of well-formed declarations', async () => {
    const files: Record<string, unknown> = { 'tools/read.json': { type: 'object' }, 'tools/bad.json': [1] };
    const got = await declaredTools(
      'acme.browser',
      [
        { name: 'read', title: 'Read', description: 'Reads', input: 'tools/read.json', effect: 'read' },
        { name: 'click', description: 'Clicks', input: 'tools/read.json' },
        { name: 'Bad', description: 'x', input: 'tools/read.json' },
        { name: 'bad_schema', description: 'x', input: 'tools/bad.json' },
        { name: 'missing', description: 'x', input: 'tools/missing.json' },
      ],
      async (p) => {
        if (!(p in files)) throw new Error('404');
        return files[p];
      },
    );
    expect(got).toEqual([
      { plugin: 'acme.browser', name: 'read', title: 'Read', description: 'Reads', inputSchema: { type: 'object' }, effect: 'read' },
      { plugin: 'acme.browser', name: 'click', description: 'Clicks', inputSchema: { type: 'object' }, effect: 'write' },
    ]);
  });
});

describe('a UI plugin serving a tool through the kernel', () => {
  const PLUGIN = `export default {
    activate(ctx) {
      ctx.tools.handle('read', (input, c) => 'read ' + JSON.stringify(input) + ' for ' + c.thread.thread);
    },
  };`;
  const manifest = {
    id: 'acme.browser',
    name: 'Browser',
    version: '1.0.0',
    kind: ['ui'],
    ui: { entry: 'index.js' },
    contributes: {
      tools: [
        { name: 'read', description: 'Reads the page', input: 'tools/read.json', effect: 'read' },
        { name: 'click', description: 'Clicks', input: 'tools/click.json' },
      ],
    },
  };
  const files: Record<string, string> = {
    'kk-test://acme.browser/index.js': PLUGIN,
    'kk-test://acme.browser/tools/read.json': '{"type":"object"}',
    'kk-test://acme.browser/tools/click.json': '{"type":"object","properties":{"selector":{"type":"string"}}}',
  };

  beforeEach(() => {
    localStorage.clear();
    vi.stubGlobal('fetch', async (u: string) => {
      const body = files[u];
      return body === undefined ? new Response('{}', { status: u.startsWith('kk-test:') ? 404 : 200 }) : new Response(body);
    });
  });
  afterEach(() => vi.unstubAllGlobals());

  it('registers the tools, reports focus and answers calls', async () => {
    const core = new FakeCore();
    const entries: ClientPluginEntry[] = [{ id: 'acme.browser', version: '1.0.0', source: 'bundled', manifest }];
    const platform: Platform = {
      ...core.platform(),
      pluginUrl: (id, path) => {
        const code = files[`kk-test://${id}/${path}`];
        return code !== undefined && path.endsWith('.js') ? `data:text/javascript,${encodeURIComponent(code)}` : `kk-test://${id}/${path}`;
      },
      clientPlugins: { list: async () => entries, install: async () => { throw new Error('no'); }, remove: async () => {} },
    };
    const k = new Kernel({ platform, systemDark: () => true });
    await k.start();
    const registers = () => core.requests.filter((r) => r.method === 'tool.client.register');
    // The first register, on connect, may come before the plugin is active.
    for (let i = 0; i < 50 && !registers().some((r) => (r.params.tools as unknown[]).length > 0); i++) await settle();
    const registered = core.requests.filter((r) => r.method === 'tool.client.register').at(-1)!;
    expect((registered.params.tools as ClientTool[]).map((t) => [t.name, t.effect, t.inputSchema])).toEqual([
      ['read', 'read', { type: 'object' }],
      ['click', 'write', { type: 'object', properties: { selector: { type: 'string' } } }],
    ]);

    k.openTab('local', 'W', 'T');
    await settle();
    expect(core.notifications.filter((r) => r.method === 'client.focus').at(-1)?.params).toEqual({ thread: 'T' });

    core.handle('tool.client.result', () => ({}));
    core.notify('tool.client.call', { id: 'ct-1', plugin: 'acme.browser', tool: 'read', thread: 'T', workspace: 'W', input: { a: 1 } });
    core.notify('tool.client.call', { id: 'ct-2', plugin: 'acme.browser', tool: 'click', thread: 'T', workspace: 'W', input: {} });
    for (let i = 0; i < 10 && core.requests.filter((r) => r.method === 'tool.client.result').length < 2; i++) await settle();
    const results = core.requests.filter((r) => r.method === 'tool.client.result').map((r) => r.params);
    expect(results).toContainEqual({ id: 'ct-1', content: [{ type: 'text', text: 'read {"a":1} for T' }] });
    expect(results.find((r) => r.id === 'ct-2')?.error).toMatch(/not available/);

    // Disabling the plugin takes its tools off the connection.
    await k.clientPlugins.setEnabled('acme.browser', false);
    for (let i = 0; i < 10 && (core.requests.filter((r) => r.method === 'tool.client.register').at(-1)!.params.tools as unknown[]).length > 0; i++) await settle();
    expect(core.requests.filter((r) => r.method === 'tool.client.register').at(-1)!.params).toEqual({ tools: [] });
  });
});
