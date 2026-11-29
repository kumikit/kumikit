// @vitest-environment jsdom
/** ctx.ui.openExternal (07-ui-plugins; ADR 0039): which links, and the first-use prompt. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Kernel, externalUrl } from '../src/app.svelte';
import { FakeCore, platformOf, settle } from './fake-core';

async function kernel(open?: (url: string) => Promise<void>) {
  const platform = platformOf({ local: new FakeCore() });
  if (open) platform.openExternal = open;
  const k = new Kernel({ platform });
  await k.start();
  await settle();
  return k;
}

/** Answers the open confirmation dialog. */
async function answer(k: Kernel, yes: boolean) {
  const d = k.dialog;
  if (d?.kind !== 'confirm') throw new Error('no confirmation');
  k.dialog = undefined;
  if (yes) await d.onConfirm();
  else d.onCancel?.();
}

beforeEach(() => {
  vi.stubGlobal('fetch', async () => new Response('{}'));
  localStorage.clear();
});
afterEach(() => vi.unstubAllGlobals());

describe('externalUrl', () => {
  it('allows https anywhere and http on this computer only', () => {
    for (const ok of ['https://github.com/a/b/pull/1', 'http://localhost:5173/', 'http://127.0.0.1:8080/x', 'http://[::1]:3000/']) {
      expect(externalUrl(ok)?.href, ok).toBeDefined();
    }
    for (const bad of [
      'http://github.com/',
      'javascript:alert(1)',
      'file:///etc/passwd',
      'kumikit-plugin://x/y',
      'data:text/html,hi',
      'https://user:pw@github.com/',
      'https://',
      'not a url',
      `https://e.com/${'a'.repeat(9000)}`,
      42,
    ]) {
      expect(externalUrl(bad), String(bad)).toBeUndefined();
    }
  });
});

describe('openExternal', () => {
  it('shows the whole URL the first time per plugin and host, then opens without asking', async () => {
    const opened: string[] = [];
    const k = await kernel(async (u) => void opened.push(u));
    const first = k.openExternal('acme.gh', 'https://github.com/acme/x/pull/7');
    expect(k.dialog).toMatchObject({ kind: 'confirm', title: 'Open a link to github.com?', detail: 'https://github.com/acme/x/pull/7' });
    await answer(k, true);
    await expect(first).resolves.toBe(true);
    await expect(k.openExternal('acme.gh', 'https://github.com/acme/x/issues')).resolves.toBe(true);
    expect(k.dialog).toBeUndefined();
    expect(opened).toEqual(['https://github.com/acme/x/pull/7', 'https://github.com/acme/x/issues']);
    expect(k.settings.value.externalHosts).toEqual({ 'acme.gh': ['github.com'] });

    // Another plugin, or another host, asks again.
    const other = k.openExternal('other.p', 'https://github.com/');
    expect(k.dialog?.kind).toBe('confirm');
    await answer(k, false);
    await expect(other).resolves.toBe(false);
    const host = k.openExternal('acme.gh', 'https://docs.github.com/');
    expect(k.dialog?.kind).toBe('confirm');
    await answer(k, false);
    await expect(host).resolves.toBe(false);
    expect(opened).toHaveLength(2);
    expect(k.settings.value.externalHosts).toEqual({ 'acme.gh': ['github.com'] });
  });

  it('refuses links it does not allow without asking, and says when links cannot open here', async () => {
    const opened: string[] = [];
    const k = await kernel(async (u) => void opened.push(u));
    await expect(k.openExternal('acme.gh', 'http://github.com/')).resolves.toBe(false);
    expect(k.dialog).toBeUndefined();
    expect(k.toasts.at(-1)?.message).toContain('links must be https');

    const none = await kernel();
    await expect(none.openExternal('acme.gh', 'https://github.com/')).resolves.toBe(false);
    expect(none.toasts.at(-1)?.message).toBe('Links cannot be opened here: https://github.com/');
    expect(opened).toEqual([]);
  });

  it('reports a failure to open', async () => {
    const k = await kernel(async () => {
      throw new Error('no browser');
    });
    k.settings.update({ externalHosts: { 'acme.gh': ['github.com'] } });
    await expect(k.openExternal('acme.gh', 'https://github.com/')).resolves.toBe(false);
    expect(k.toasts.at(-1)?.message).toBe('Cannot open the link: no browser');
  });
});
