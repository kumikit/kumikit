// @vitest-environment jsdom
/** View tabs mount once and stay mounted (ADR 0039): only when first shown, kept while
 * another tab is in front, and not remounted by the view's own handle calls. */
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { ViewProps } from '@kumikit/ui-sdk';
import { Kernel } from '../src/app.svelte';
import SplitHost from '../src/ui/SplitHost.svelte';
import { FakeCore, platformOf, settle } from './fake-core';

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
});
afterEach(() => {
  vi.unstubAllGlobals();
});

async function setup() {
  const c = new FakeCore();
  c.handle('workspace.list', () => ({ workspaces: [{ id: 'w1', name: 'proj', root: '/p' }] }));
  c.handle('thread.list', () => ({ threads: [] }));
  const k = new Kernel({ platform: platformOf({ local: c }) });
  await k.start();
  await settle();
  const mounts: { key: string; args: unknown }[] = [];
  const unmounts: string[] = [];
  k.slots.register('acme.term', 'view', {
    id: 'term',
    title: 'Terminal',
    mount(el: HTMLElement, props: ViewProps) {
      mounts.push({ key: props.view.key, args: props.args });
      el.textContent = `term ${props.view.key}`;
      return () => unmounts.push(props.view.key);
    },
  });
  return { k, mounts, unmounts };
}

describe('view tabs in a pane', () => {
  it('mounts a view when first shown and keeps it while another tab is in front', async () => {
    const { k, mounts, unmounts } = await setup();
    k.openTab('local', 'w1');
    const a = k.openView('acme.term', 'term', { n: 1 });
    const b = k.openView('acme.term', 'term', { n: 2 });
    // Like a restore: b is in front, a was never shown in this window.
    const node = $state({ v: k.layoutRoot });
    const target = document.createElement('div');
    const host = mount(SplitHost, {
      target,
      props: {
        kernel: k,
        get node() {
          return node.v;
        },
      },
    });
    flushSync();
    expect(mounts.map((m) => m.key)).toEqual([b]);

    k.focusView(a);
    node.v = k.layoutRoot;
    flushSync();
    expect(mounts.map((m) => m.key)).toEqual([b, a]);
    expect(mounts[1]?.args).toEqual({ n: 1 });
    expect(unmounts).toEqual([]);
    unmount(host);
    expect(unmounts.sort()).toEqual([a, b].sort());
  });

  it('does not remount for its own setTitle, setArgs and status, and keeps a hidden view mounted', async () => {
    const { k, mounts, unmounts } = await setup();
    k.openTab('local', 'w1');
    const a = k.openView('acme.term', 'term', { n: 1 });
    const node = $state({ v: k.layoutRoot });
    const target = document.createElement('div');
    const host = mount(SplitHost, {
      target,
      props: {
        kernel: k,
        get node() {
          return node.v;
        },
      },
    });
    const sync = () => {
      node.v = k.layoutRoot;
      flushSync();
    };
    sync();
    expect(mounts.map((m) => m.key)).toEqual([a]);

    const h = k.viewHandle(a);
    h.setTitle('zsh');
    h.setArgs({ n: 5 });
    h.setStatus('running');
    h.setDirty(true);
    sync();
    expect(mounts).toHaveLength(1);

    // Another tab in front: the view stays mounted, hidden.
    k.selectTab(0);
    sync();
    expect(unmounts).toEqual([]);
    const slot = target.querySelector('.view-slot');
    expect(slot?.hasAttribute('hidden')).toBe(true);
    expect(slot?.textContent).toContain(`term ${a}`);

    k.focusView(a);
    sync();
    expect(mounts).toHaveLength(1);
    expect(target.querySelector('.view-slot')?.hasAttribute('hidden')).toBe(false);

    // Closing the tab unmounts it.
    k.closeView(a);
    sync();
    expect(unmounts).toEqual([a]);
    unmount(host);
  });

  it('shows a placeholder until the plugin registers the view, then mounts it with the saved args', async () => {
    const { k, mounts } = await setup();
    k.openTab('local', 'w1');
    const key = k.openView('acme.other', 'files', { root: 'src' });
    const node = $state({ v: k.layoutRoot });
    const target = document.createElement('div');
    const host = mount(SplitHost, {
      target,
      props: {
        kernel: k,
        get node() {
          return node.v;
        },
      },
    });
    flushSync();
    // Plugins have loaded and none registered it.
    expect(target.textContent).toContain('is not available here');
    k.slots.register('acme.other', 'view', {
      id: 'files',
      title: 'Files',
      mount(el: HTMLElement, props: ViewProps) {
        mounts.push({ key: props.view.key, args: props.args });
      },
    });
    flushSync();
    expect(mounts).toEqual([{ key, args: { root: 'src' } }]);
    unmount(host);
  });
});
