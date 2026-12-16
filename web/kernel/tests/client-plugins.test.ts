// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Kernel } from '../src/app.svelte';
import { uiWidens, type ClientManifest } from '../src/plugins/client.svelte';
import type { ClientPluginEntry, Platform } from '../src/platform/index';
import { FakeCore, settle } from './fake-core';

type Files = Record<string, string>;

const ui = (id: string): ClientManifest => ({ id, name: id, version: '1.0.0', kind: ['ui'], ui: { entry: 'index.js' } });

const BUNDLED_THEMES = [
  { id: 'kumikit-light', name: 'Kumikit Light', appearance: 'light', tokens: { accent: '#00f', 'surface.panel': '#fff' } },
  { id: 'kumikit-dark', name: 'Kumikit Dark', appearance: 'dark', tokens: { accent: '#88f', 'surface.panel': '#000' } },
];

function setup(entries: ClientPluginEntry[], files: Files, opts: { safe?: boolean; bundled?: object; themes?: unknown[] } = {}) {
  const url = (id: string, path: string) => `kk-test://${id}/${path}`;
  vi.stubGlobal('fetch', async (u: string) => {
    if (u === './bundled.json') {
      return new Response(JSON.stringify(opts.bundled ?? { fallbackLight: 'kumikit-light', fallbackDark: 'kumikit-dark' }));
    }
    if (u === './themes/index.json') {
      return new Response(JSON.stringify(opts.themes ?? BUNDLED_THEMES));
    }
    const body = files[u];
    return body === undefined ? new Response('missing', { status: 404 }) : new Response(body);
  });
  const platform: Platform = {
    ...new FakeCore().platform(),
    pluginUrl: (id, path) => {
      const code = files[url(id, path)];
      return code !== undefined && path.endsWith('.js') ? `data:text/javascript,${encodeURIComponent(code)}` : url(id, path);
    },
    clientPlugins: { list: async () => entries, install: async () => { throw new Error('no'); }, remove: async () => {} },
    safeMode: opts.safe ?? false,
  };
  return new Kernel({ platform, systemDark: () => true });
}

const entry = (id: string, manifest: ClientPluginEntry['manifest'], source: 'bundled' | 'installed' = 'bundled'): ClientPluginEntry => ({
  id,
  version: '1.0.0',
  source,
  manifest,
});

const PLUGIN = `export default {
  activate(ctx) {
    ctx.slots.register('statusbar.item', { id: 'hello', mount(el) { el.textContent = 'hi from ' + ctx.id; } });
    ctx.commands.register({ id: 'hello.say', title: 'Say hello' }, () => 'hello');
  },
};`;

beforeEach(() => localStorage.clear());
afterEach(() => vi.unstubAllGlobals());

describe('client plugins and themes', () => {
  it('loads bundled themes, imports and removes custom themes, and reports bad tokens', async () => {
    const k = setup([], {});
    await k.clientPlugins.load();
    expect(k.theme.shown).toBe('kumikit-dark');
    expect(k.theme.tokens).toEqual({ accent: '#88f', 'surface.panel': '#000' });

    const added = k.importThemeText(
      'night.json',
      JSON.stringify({
        name: 'Night',
        appearance: 'dark',
        tokens: { accent: '#f0f', 'text.primary': 'red; x' },
      }),
    );
    expect(added?.key).toBe('custom:night');
    expect(k.theme.tokens).toEqual({ accent: '#f0f', 'surface.panel': '#000' });
    expect(k.toasts.some((t) => t.message.includes('text.primary: not a valid color'))).toBe(true);
    expect(k.commands.commands.map((c) => c.id)).toContain('theme.select:custom:night');

    k.removeCustomTheme('custom:night');
    expect(k.theme.shown).toBe('kumikit-dark');
    expect(k.settings.value.customThemes).toEqual([]);
  });

  it('activate UI plugins, and remove what they added when disabled', async () => {
    const k = setup([entry('community.hello', ui('community.hello'))], { 'kk-test://community.hello/index.js': PLUGIN });
    await k.clientPlugins.load();
    expect(k.slots.in('statusbar.item').map((e) => e.plugin)).toEqual(['community.hello']);
    expect(await k.commands.run('hello.say')).toBe('hello');
    await k.clientPlugins.setEnabled('community.hello', false);
    expect(k.slots.in('statusbar.item')).toEqual([]);
    expect(k.commands.commands.some((c) => c.id === 'hello.say')).toBe(false);
    expect(k.settings.value.disabledPlugins).toEqual(['community.hello']);
  });

  it('report a plugin that cannot start', async () => {
    const k = setup([entry('community.bad', ui('community.bad'))], {
      'kk-test://community.bad/index.js': 'export default { activate() { throw new Error("boom"); } };',
    });
    await k.clientPlugins.load();
    expect(k.clientPlugins.plugins[0]!.error).toBe('boom');
    expect(k.toasts.at(-1)?.message).toContain('could not start: boom');
  });

  it('wait for trust before running third-party code', async () => {
    const k = setup([entry('community.hello', ui('community.hello'), 'installed')], { 'kk-test://community.hello/index.js': PLUGIN });
    await k.clientPlugins.load();
    expect(k.clientPlugins.plugins[0]).toMatchObject({ needsTrust: true, enabled: false });
    expect(k.slots.in('statusbar.item')).toEqual([]);
    await k.clientPlugins.trust('community.hello');
    expect(k.slots.in('statusbar.item')).toHaveLength(1);
  });

  it('load no UI plugin in safe mode, but still load themes', async () => {
    const k = setup(
      [entry('community.hello', ui('community.hello'))],
      { 'kk-test://community.hello/index.js': PLUGIN },
      { safe: true },
    );
    await k.clientPlugins.load();
    await settle();
    expect(k.slots.entries).toEqual([]);
    expect(k.theme.tokens.accent).toBe('#88f');
  });

  it('reload a local plugin with its new code, and refuse one from a registry', async () => {
    const id = 'local.hello';
    const entries = [{ ...entry(id, ui(id), 'installed'), local: true, sha256: 'a1' }];
    const files: Files = { [`kk-test://${id}/index.js`]: PLUGIN };
    const k = setup(entries, files);
    k.settings.update({ trustedPlugins: [id] });
    await k.clientPlugins.load();
    expect(await k.commands.run('hello.say')).toBe('hello');

    files[`kk-test://${id}/index.js`] = PLUGIN.replace("() => 'hello'", "() => 'hello again'");
    entries[0] = { ...entries[0]!, sha256: 'b2' };
    expect(await k.clientPlugins.reload(id)).toBe(true);
    expect(await k.commands.run('hello.say')).toBe('hello again');
    expect(k.slots.in('statusbar.item')).toHaveLength(1);
    expect(k.clientPlugins.plugins[0]!.entry.sha256).toBe('b2');
    expect(k.settings.value.trustedPlugins).toEqual([id]);

    entries[0] = { ...entries[0]!, local: false };
    expect(await k.clientPlugins.reload(id)).toBe(false);
    expect(k.toasts.at(-1)?.message).toContain('cannot be reloaded');
  });

  it('ask for trust again when a reloaded plugin needs more', async () => {
    const id = 'local.panel';
    const panel = { ...ui(id), ui: { entry: 'index.html', isolation: 'iframe' } } as ClientManifest;
    const entries = [{ ...entry(id, panel, 'installed'), local: true, sha256: 'a1' }];
    const k = setup(entries, { [`kk-test://${id}/index.js`]: PLUGIN });
    k.settings.update({ trustedPlugins: [id] });
    await k.clientPlugins.load();
    entries[0] = { ...entries[0]!, manifest: ui(id), sha256: 'b2' };
    await k.clientPlugins.reload(id);
    expect(k.settings.value.trustedPlugins).toEqual([]);
    expect(k.clientPlugins.plugins[0]).toMatchObject({ needsTrust: true, enabled: false });
    expect(k.slots.in('statusbar.item')).toEqual([]);
  });

  it('reload every local plugin and pick up new ones from the palette', async () => {
    const entries: ClientPluginEntry[] = [entry('community.hello', ui('community.hello'))];
    const k = setup(entries, { 'kk-test://local.new/index.js': PLUGIN });
    await k.clientPlugins.load();
    entries.push({ ...entry('local.new', { ...ui('local.new'), ui: { entry: 'index.js' } }, 'installed'), local: true, sha256: 'c3' });
    await k.commands.run('plugins.reloadLocal');
    expect(k.clientPlugins.plugins.map((p) => p.entry.id)).toEqual(['community.hello', 'local.new']);
    expect(k.clientPlugins.plugins[1]).toMatchObject({ needsTrust: true, enabled: false });
    expect(k.toasts.at(-1)?.message).toBe('Reloaded 1 local UI plugin');
  });
});

describe('uiWidens', () => {
  const m = (u: ClientManifest['ui']): ClientManifest => ({ ...(ui('a.b') as ClientManifest), ui: u });
  it('is true for new hosts, web pages, ports and inline code', () => {
    const panel = m({ entry: 'i.html', isolation: 'iframe', network: ['a.example'] });
    expect(uiWidens(panel, m({ entry: 'i.html', isolation: 'iframe', network: ['a.example', 'b.example'] }))).toBe(true);
    expect(uiWidens(panel, m({ entry: 'i.html', isolation: 'iframe', network: [], webview: true }))).toBe(true);
    expect(uiWidens(panel, m({ entry: 'i.html', isolation: 'iframe', ports: true }))).toBe(true);
    expect(uiWidens(panel, m({ entry: 'i.js' }))).toBe(true);
  });
  it('is false for the same or fewer needs', () => {
    const inline = m({ entry: 'i.js', webview: true });
    expect(uiWidens(inline, m({ entry: 'i.js' }))).toBe(false);
    expect(uiWidens(inline, inline)).toBe(false);
    expect(uiWidens(m({ entry: 'i.html', isolation: 'iframe', network: ['a.example'] }), m({ entry: 'i.html', isolation: 'iframe' }))).toBe(false);
  });
  it('widens when requires.uses adds a contract', () => {
    const base: ClientManifest = { ...m({ entry: 'i.html', isolation: 'iframe' }), requires: { uses: ['kumikit.usage@1'] } };
    const wider: ClientManifest = { ...base, requires: { uses: ['kumikit.usage@1', 'acme.metrics@1'] } };
    const narrower: ClientManifest = { ...base, requires: { uses: [] } };
    expect(uiWidens(base, wider)).toBe(true);
    expect(uiWidens(base, base)).toBe(false);
    expect(uiWidens(base, narrower)).toBe(false);
  });
});
