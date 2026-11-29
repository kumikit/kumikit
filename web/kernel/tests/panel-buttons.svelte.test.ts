// @vitest-environment jsdom
/** Panel buttons (07-ui-plugins; ADR 0039): a sandboxed plugin's declarative composer and
 * status bar buttons open a new frame of its panel in a popover or dialog, or a view tab. */
import type { PanelButton } from '@kumikit/ui-sdk';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Kernel } from '../src/app.svelte';
import { isViewTab } from '../src/layout/layout';
import { iconPath } from '../src/plugins/client.svelte';
import type { ClientPluginEntry, Platform } from '../src/platform/index';
import { closeOverlaysOf, openOverlayCount } from '../src/ui/overlay';
import { buttonOpen, pressPanelButton } from '../src/ui/panel-button';
import StatusBar from '../src/ui/StatusBar.svelte';
import { FakeCore, settle } from './fake-core';

const manifest = (slots: object[]): ClientPluginEntry['manifest'] => ({
  id: 'acme.prs',
  name: 'PRs',
  version: '1.0.0',
  kind: ['ui'],
  ui: { entry: 'index.html', isolation: 'iframe' },
  contributes: { slots },
});

async function setup(slots: object[]) {
  const c = new FakeCore();
  c.handle('workspace.list', () => ({ workspaces: [{ id: 'w1', name: 'proj', root: '/p' }] }));
  c.handle('thread.list', () => ({ threads: [] }));
  const platform: Platform = {
    ...c.platform(),
    pluginUrl: (id, path) => `kk-test://${id}/${path}`,
    clientPlugins: {
      list: async () => [{ id: 'acme.prs', version: '1.0.0', source: 'installed', manifest: manifest(slots) }],
      install: async () => {
        throw new Error('no');
      },
      remove: async () => {},
    },
  };
  const k = new Kernel({ platform });
  await k.start();
  await settle();
  return k;
}

const status = { slot: 'statusbar.button', id: 'list', title: 'Pull requests', text: '3', icon: 'icons/pr.svg', opens: { in: 'dialog', size: 'large' } };
const compose = { slot: 'composer.button', id: 'snip', title: 'Snippets', opens: { in: 'popover' } };
const tab = { slot: 'statusbar.button', id: 'board', title: 'Board', opens: { in: 'tab', view: 'board' } };
const board = { slot: 'view', id: 'board', title: 'Board' };

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
  localStorage.clear();
});
afterEach(() => {
  closeOverlaysOf('acme.prs');
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});

describe('reading button entries', () => {
  it('keeps valid buttons and refuses ones without what they open', async () => {
    const k = await setup([status, compose, { slot: 'statusbar.button', id: 'bad', title: 'Bad', opens: { in: 'window' } }, { ...compose, id: 'noicon', icon: '../x.svg' }]);
    expect(k.slotsIn('statusbar.button').map((e) => e.contribution)).toEqual([
      { id: 'list', title: 'Pull requests', text: '3', icon: 'icons/pr.svg', opens: { in: 'dialog', size: 'large' } },
    ]);
    // A bad icon path is dropped, the button kept.
    expect(k.slotsIn('composer.button').map((e) => e.contribution)).toEqual([
      { id: 'snip', title: 'Snippets', opens: { in: 'popover' } },
      { id: 'noicon', title: 'Snippets', opens: { in: 'popover' } },
    ]);
    expect(k.toasts.map((t) => t.message)).toContain('PRs: a statusbar.button needs an id, a title and what it opens');
  });

  it('accepts only relative SVG paths inside the package', () => {
    expect(iconPath('icon.svg')).toBe('icon.svg');
    expect(iconPath('icons/pr.svg')).toBe('icons/pr.svg');
    for (const bad of ['../x.svg', '/x.svg', 'a/../x.svg', 'x.png', 'a//x.svg', 'x".svg', 'https://e.com/x.svg', './x.svg', 7]) {
      expect(iconPath(bad), String(bad)).toBeUndefined();
    }
  });

  it('inline plugins cannot register panel buttons', async () => {
    const k = await setup([]);
    const { createContext } = await import('../src/plugins/context');
    const ctx = createContext(k, 'inline.p', []);
    expect(() => ctx.slots.register('statusbar.button', { id: 'x', title: 'X', opens: { in: 'popover' } })).toThrow(
      "statusbar.button is declared in a sandboxed panel plugin's manifest",
    );
  });
});

describe('pressing a button', () => {
  it('opens a new frame of the panel in a dialog, scoped to the composer, and a second press closes it', async () => {
    const k = await setup([compose]);
    const anchor = document.createElement('button');
    document.body.append(anchor);
    const button = k.slotsIn('composer.button')[0]!.contribution as PanelButton;
    const inserted: string[] = [];
    const h = pressPanelButton(k, 'acme.prs', button, anchor, { connection: 'local', workspace: 'w1', insert: (t) => inserted.push(t) });
    expect(h).toBeDefined();
    const pop = document.querySelector<HTMLElement>('[role="dialog"][aria-label="Snippets"]')!;
    const frame = pop.querySelector('iframe')!;
    expect(frame.getAttribute('sandbox')).toBe('allow-scripts');
    expect(frame.getAttribute('src')).toBe('kk-test://acme.prs/index.html');
    expect(buttonOpen('acme.prs/snip')).toBe(true);

    expect(pressPanelButton(k, 'acme.prs', button, anchor)).toBeUndefined();
    await h!.closed;
    expect(buttonOpen('acme.prs/snip')).toBe(false);
    expect(openOverlayCount()).toBe(0);
  });

  it('a tab button opens or focuses its view', async () => {
    const k = await setup([tab, board]);
    k.openTab('local', 'w1');
    const button = k.slotsIn('statusbar.button')[0]!.contribution as PanelButton;
    const anchor = document.createElement('button');
    pressPanelButton(k, 'acme.prs', button, anchor);
    await settle();
    k.selectTab(0);
    pressPanelButton(k, 'acme.prs', button, anchor);
    await settle();
    expect(k.allTabs.filter(isViewTab).map((t) => [t.plugin, t.view, t.workspace])).toEqual([['acme.prs', 'board', 'w1']]);
    expect(isViewTab(k.activeTab)).toBe(true);
  });

  it('the status bar shows the button with its icon, text and state', async () => {
    const k = await setup([status]);
    const target = document.createElement('div');
    document.body.append(target);
    const bar = mount(StatusBar, { target, props: { kernel: k } });
    flushSync();
    const b = target.querySelector<HTMLButtonElement>('[data-plugin-button="acme.prs/list"]')!;
    expect(b.textContent?.replace(/\s+/g, ' ').trim()).toBe('3 (Pull requests)');
    expect(b.getAttribute('aria-haspopup')).toBe('dialog');
    expect(b.getAttribute('aria-expanded')).toBe('false');
    expect(b.querySelector('[data-kk-icon]')).not.toBeNull();
    b.click();
    flushSync();
    expect(b.getAttribute('aria-expanded')).toBe('true');
    const d = document.querySelector<HTMLElement>('[role="dialog"][aria-modal="true"]')!;
    expect(d.classList.contains('large')).toBe(true);
    closeOverlaysOf('acme.prs');
    await settle();
    flushSync();
    expect(b.getAttribute('aria-expanded')).toBe('false');
    // Focus returns to the button even when clicking it did not move focus (WebKit).
    expect(document.activeElement).toBe(b);
    unmount(bar);
  });
});
