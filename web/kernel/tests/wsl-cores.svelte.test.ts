// @vitest-environment jsdom
/** Windows-only WSL direct connection option in CoresView (issue #147, ADR 0055). */
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { Kernel } from '../src/app.svelte';
import { ConnectError, type Platform, type ProfileInfo, type SshProbeResult, type SshSyncResult } from '../src/platform/index';
import CoresView from '../src/ui/CoresView.svelte';
import { FakeCore, ManualTimers, platformOf, settle } from './fake-core';

describe('CoresView WSL option', () => {
  let target: HTMLElement;

  beforeEach(() => {
    target = document.createElement('div');
    document.body.append(target);
  });

  afterEach(() => {
    target.remove();
  });

  it('hides the WSL connection option when the platform does not support WSL (non-Windows)', async () => {
    const local = new FakeCore();
    const kernel = new Kernel({ platform: platformOf({ local }), timers: new ManualTimers() });
    await kernel.start();
    await settle();

    const view = mount(CoresView, { target, props: { kernel } });
    flushSync();

    const buttons = [...target.querySelectorAll('button')].map((b) => b.textContent?.trim());
    expect(buttons).toContain('With a pairing code…');
    expect(buttons).toContain('Through SSH…');
    expect(buttons).not.toContain('Through WSL…');
    void unmount(view);
  });

  it('shows Through WSL on Windows, lists distributions, and adds a WSL profile', async () => {
    const local = new FakeCore();
    const ubuntu = new FakeCore();
    const base = platformOf({ local, ubuntu }, {}, ['local']);
    const listWslDistros = vi.fn(async () => ['Ubuntu-24.04', 'Debian']);
    const addWsl = vi.fn(async (req): Promise<ProfileInfo> => ({
      name: 'ubuntu',
      label: req.label,
      kind: 'wsl',
      autoSync: req.autoSync ?? false,
    }));
    const updateWsl = vi.fn(async (req): Promise<ProfileInfo> => ({
      name: req.name,
      label: 'Ubuntu-24.04',
      kind: 'wsl',
      autoSync: req.autoSync,
    }));
    const platform: Platform = {
      ...base,
      profiles: {
        ...base.profiles,
        listWslDistros,
        addWsl,
        updateWsl,
      },
    };
    const kernel = new Kernel({ platform, timers: new ManualTimers() });
    await kernel.start();
    await settle();

    const view = mount(CoresView, { target, props: { kernel } });
    flushSync();

    const wslBtn = [...target.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Through WSL…');
    expect(wslBtn).toBeDefined();
    wslBtn!.click();
    await settle();
    flushSync();

    expect(listWslDistros).toHaveBeenCalledTimes(1);
    const select = target.querySelector<HTMLSelectElement>('select');
    expect(select).not.toBeNull();
    expect([...select!.options].map((o) => o.value)).toEqual(['Ubuntu-24.04', 'Debian']);
    expect(select!.value).toBe('Ubuntu-24.04');

    const form = target.querySelector<HTMLFormElement>('form[aria-label="Add a core through WSL"]');
    expect(form).not.toBeNull();
    form!.dispatchEvent(new Event('submit', { cancelable: true }));
    await settle();
    flushSync();

    expect(addWsl).toHaveBeenCalledWith({
      name: 'ubuntu-24-04',
      label: 'Ubuntu-24.04',
      distro: 'Ubuntu-24.04',
      autoSync: false,
    });
    expect(kernel.connectionFor('ubuntu')?.kind).toBe('wsl');
    expect(target.textContent).toContain('Through WSL');

    // Removing the added core through the confirmation dialog removes it cleanly.
    const card = target.querySelector<HTMLLIElement>('li[data-core="ubuntu"]');
    expect(card).not.toBeNull();
    const removeOpen = [...card!.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Remove…');
    removeOpen!.click();
    flushSync();
    const dialog = target.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog).not.toBeNull();
    const confirmRemove = [...dialog!.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Remove');
    confirmRemove!.click();
    await settle();
    flushSync();
    expect(kernel.connectionFor('ubuntu')).toBeUndefined();
    void unmount(view);
  });

  it('offers one-click Linux core install inside WSL when kumikit is missing', async () => {
    const local = new FakeCore();
    const ubuntu = new FakeCore();
    const base = platformOf({ local, ubuntu }, {}, ['local']);
    let installed = false;
    const addWsl = vi.fn(async (req): Promise<ProfileInfo> => {
      if (!installed) throw new ConnectError('unreachable', 'wsl: kumikit: command not found');
      return { name: 'ubuntu', label: req.label, kind: 'wsl', autoSync: req.autoSync ?? false };
    });
    const probeWsl = vi.fn(async (): Promise<SshProbeResult> => ({
      os: 'Linux',
      arch: 'x86_64',
      target: 'x86_64-unknown-linux-gnu',
      supported: true,
      localVersion: '0.2.0',
      status: 'missing',
    }));
    const syncWsl = vi.fn(async (): Promise<SshSyncResult> => {
      installed = true;
      return {
        installedVersion: '0.2.0',
        remoteBinary: '/home/me/.local/bin/kumikit',
        startedCore: true,
      };
    });
    const platform: Platform = {
      ...base,
      profiles: {
        ...base.profiles,
        listWslDistros: async () => ['Ubuntu-24.04'],
        addWsl,
        probeWsl,
        syncWsl,
      },
    };
    const kernel = new Kernel({ platform, timers: new ManualTimers() });
    await kernel.start();
    await settle();

    const view = mount(CoresView, { target, props: { kernel } });
    flushSync();

    const wslBtn = [...target.querySelectorAll('button')].find((b) => b.textContent?.trim() === 'Through WSL…');
    wslBtn!.click();
    await settle();
    flushSync();

    const form = target.querySelector<HTMLFormElement>('form[aria-label="Add a core through WSL"]');
    form!.dispatchEvent(new Event('submit', { cancelable: true }));
    await settle();
    flushSync();

    expect(probeWsl).toHaveBeenCalledWith({ distro: 'Ubuntu-24.04' });
    const installBtn = [...target.querySelectorAll('button')].find((b) =>
      b.textContent?.includes('Install Kumikit v0.2.0 & connect'),
    );
    expect(installBtn).toBeDefined();
    installBtn!.click();
    await settle();
    flushSync();

    expect(syncWsl).toHaveBeenCalledWith({ distro: 'Ubuntu-24.04', ifIdle: true });
    expect(kernel.connectionFor('ubuntu')?.kind).toBe('wsl');
    void unmount(view);
  });
});
