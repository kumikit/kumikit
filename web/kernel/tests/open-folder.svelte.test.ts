// @vitest-environment jsdom
/**
 * Remote folder browser (`OpenFolder.svelte` and `open-folder.ts`):
 * breadcrumbs, filtering, directory navigation, hidden toggle, direct typed path,
 * `Go` jump, and graceful fallback when connected to an older core.
 */
import type { CoreFsListResult } from '@kumikit/protocol';
import { flushSync, mount, unmount } from 'svelte';
import { describe, expect, it, vi } from 'vitest';

import type { Kernel } from '../src/app.svelte';
import { RpcError } from '../src/rpc/client';
import { filterEntries, pathBreadcrumbs } from '../src/ui/open-folder';
import OpenFolder from '../src/ui/OpenFolder.svelte';

async function settle(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
  flushSync();
}

function makeTree(): Record<string, CoreFsListResult> {
  return {
    '/home/alice': {
      path: '/home/alice',
      parent: '/home',
      home: '/home/alice',
      entries: [
        { name: 'code', path: '/home/alice/code' },
        { name: 'notes', path: '/home/alice/notes' },
      ],
      truncated: false,
    },
    '/home/alice/code': {
      path: '/home/alice/code',
      parent: '/home/alice',
      home: '/home/alice',
      entries: [
        { name: 'kumikit', path: '/home/alice/code/kumikit', isGit: true },
        { name: 'sandbox', path: '/home/alice/code/sandbox' },
      ],
      truncated: false,
    },
    '/home/alice/code/kumikit': {
      path: '/home/alice/code/kumikit',
      parent: '/home/alice/code',
      home: '/home/alice',
      entries: [],
      truncated: false,
    },
    '/home': {
      path: '/home',
      parent: '/',
      home: '/home/alice',
      entries: [{ name: 'alice', path: '/home/alice' }],
      truncated: false,
    },
  };
}

function openDialog(
  listDirectories: (path?: string, showHidden?: boolean) => Promise<CoreFsListResult>,
  lastBrowsedDir?: string,
) {
  const openWorkspaceFolder = vi.fn(async () => {});
  const conn = {
    id: 'remote',
    label: 'Dev box',
    hello: { core: { name: 'devbox' } },
    lastBrowsedDir,
    listDirectories: vi.fn(listDirectories),
  };
  const kernel = {
    dialog: { kind: 'open-folder', connection: 'remote' },
    connectionFor: () => conn,
    openWorkspaceFolder,
  } as unknown as Kernel;
  const target = document.createElement('div');
  document.body.append(target);
  const component = mount(OpenFolder, { target, props: { kernel, connection: 'remote' } });
  flushSync();
  return {
    kernel,
    conn,
    openWorkspaceFolder,
    target,
    cleanup() {
      unmount(component);
      target.remove();
    },
  };
}

describe('open-folder helpers', () => {
  it('splits POSIX and Windows paths into breadcrumbs', () => {
    expect(pathBreadcrumbs('/home/alice/code')).toEqual([
      { label: '/', path: '/' },
      { label: 'home', path: '/home' },
      { label: 'alice', path: '/home/alice' },
      { label: 'code', path: '/home/alice/code' },
    ]);
    expect(pathBreadcrumbs('/')).toEqual([{ label: '/', path: '/' }]);
    expect(pathBreadcrumbs('C:\\Users\\alice')).toEqual([
      { label: 'C:\\', path: 'C:\\' },
      { label: 'Users', path: 'C:\\Users' },
      { label: 'alice', path: 'C:\\Users\\alice' },
    ]);
  });

  it('filters entries case-insensitively', () => {
    const entries = [
      { name: 'Kumikit', path: '/a/Kumikit', isGit: true },
      { name: 'sandbox', path: '/a/sandbox' },
    ];
    expect(filterEntries(entries, 'kumi').map((e) => e.name)).toEqual(['Kumikit']);
    expect(filterEntries(entries, '  ').length).toBe(2);
  });
});

describe('OpenFolder', () => {
  it('browses folders, navigates breadcrumbs and parent, and opens the browsed folder', async () => {
    const tree = makeTree();
    const { conn, openWorkspaceFolder, target, cleanup } = openDialog(async (path, showHidden) => {
      const key = path ?? '/home/alice';
      const base = tree[key];
      if (!base) throw new RpcError('not_found', `cannot open ${key}`);
      if (showHidden && key === '/home/alice') {
        return {
          ...base,
          entries: [{ name: '.config', path: '/home/alice/.config' }, ...base.entries],
        };
      }
      return base;
    });

    await settle();
    expect(conn.listDirectories).toHaveBeenCalledWith(undefined, false);
    expect(target.textContent).toContain('code');
    expect(target.textContent).toContain('notes');

    // Toggle hidden folders on.
    const hiddenBox = target.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    hiddenBox.click();
    await settle();
    expect(conn.listDirectories).toHaveBeenLastCalledWith('/home/alice', true);
    expect(target.textContent).toContain('.config');

    // Enter `code`, then `kumikit`.
    const codeBtn = Array.from(target.querySelectorAll<HTMLButtonElement>('button[data-entry]')).find(
      (b) => b.textContent?.includes('code'),
    )!;
    codeBtn.click();
    await settle();
    expect(target.textContent).toContain('kumikit');
    expect(target.textContent).toContain('git');

    const kumiBtn = Array.from(target.querySelectorAll<HTMLButtonElement>('button[data-entry]')).find(
      (b) => b.textContent?.includes('kumikit'),
    )!;
    kumiBtn.click();
    await settle();

    // Submit opens the browsed directory even with the typed path input empty.
    const form = target.querySelector<HTMLFormElement>('form')!;
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    await settle();

    expect(openWorkspaceFolder).toHaveBeenCalledWith('remote', '/home/alice/code/kumikit');
    expect(conn.lastBrowsedDir).toBe('/home/alice/code/kumikit');
    cleanup();
  });

  it('opens a typed path directly and jumps when Go is clicked', async () => {
    const tree = makeTree();
    const { conn, openWorkspaceFolder, target, cleanup } = openDialog(async (path) => {
      const key = path ?? '/home/alice';
      const base = tree[key];
      if (!base) throw new RpcError('not_found', `cannot open ${key}`);
      return base;
    });
    await settle();

    const pathInput = target.querySelector<HTMLInputElement>('#kk-open-path')!;
    pathInput.value = '/home/alice/code';
    pathInput.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    // Clicking Go browses to the typed path and clears the override.
    const goBtn = Array.from(target.querySelectorAll<HTMLButtonElement>('button')).find(
      (b) => b.textContent?.trim() === 'Go',
    )!;
    goBtn.click();
    await settle();
    expect(conn.listDirectories).toHaveBeenLastCalledWith('/home/alice/code', false);
    expect(pathInput.value).toBe('');

    // Typing another path and submitting opens the typed path directly.
    pathInput.value = '/srv/custom-project';
    pathInput.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    const form = target.querySelector<HTMLFormElement>('form')!;
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    await settle();
    expect(openWorkspaceFolder).toHaveBeenCalledWith('remote', '/srv/custom-project');
    cleanup();
  });

  it('falls back to plain path input when an older core does not support core.fs.list', async () => {
    const { openWorkspaceFolder, target, cleanup } = openDialog(async () => {
      throw new RpcError('method_not_found', 'unknown method core.fs.list');
    });
    await settle();

    expect(target.querySelector('section.browser')).toBeNull();
    const pathInput = target.querySelector<HTMLInputElement>('#kk-open-path')!;
    pathInput.value = '/srv/old-core-proj';
    pathInput.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();

    const form = target.querySelector<HTMLFormElement>('form')!;
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    await settle();
    expect(openWorkspaceFolder).toHaveBeenCalledWith('remote', '/srv/old-core-proj');
    cleanup();
  });
});
