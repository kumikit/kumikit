// @vitest-environment jsdom
/**
 * Settings → Agents, Programs (ADR 0043): a program the core cannot find is called out,
 * opened, and can be given a path; Enter ignores IME composition; a path can be cleared.
 */
import type { PluginProgramsResult } from '@kumikit/protocol';
import { flushSync, mount, tick, unmount } from 'svelte';
import { describe, expect, it, vi } from 'vitest';

import type { CoreConnection } from '../src/connections/connection.svelte';
import AgentPrograms from '../src/ui/AgentPrograms.svelte';

const missing: PluginProgramsResult = {
  programs: [{ name: 'copilot', error: '`copilot` was not found on PATH' }],
  searchPath: '/usr/bin:/bin',
};
const set: PluginProgramsResult = {
  programs: [{ name: 'copilot', path: '/home/u/.local/bin/copilot', resolved: '/home/u/.local/bin/copilot' }],
  searchPath: '/usr/bin:/bin',
};

async function settle() {
  for (let i = 0; i < 5; i++) await tick();
  flushSync();
}

function render(call: (method: string, params: unknown) => Promise<unknown>) {
  const connection = { label: 'WSL', call: vi.fn(call) } as unknown as CoreConnection;
  const notify = vi.fn();
  const target = document.createElement('div');
  document.body.append(target);
  const c = mount(AgentPrograms, { target, props: { connection, plugin: 'acme.agents', notify } });
  return {
    connection: connection as unknown as { call: ReturnType<typeof vi.fn> },
    notify,
    target,
    cleanup() {
      unmount(c);
      target.remove();
    },
  };
}

describe('AgentPrograms', () => {
  it('calls out a missing program and saves the path typed for it', async () => {
    const r = render(async (method) => (method === 'plugin.programs' ? missing : set));
    await settle();
    expect(r.target.querySelector('[role="alert"]')?.textContent).toContain('`copilot` not found on WSL');
    expect(r.target.querySelector('details')?.open).toBe(true);
    expect(r.target.textContent).toContain('/usr/bin:/bin');

    const input = r.target.querySelector<HTMLInputElement>('input')!;
    input.value = ' /home/u/.local/bin/copilot ';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    // Enter while composing (an IME) does nothing.
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true }));
    expect(r.connection.call).toHaveBeenCalledTimes(1);
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    await settle();
    expect(r.connection.call).toHaveBeenLastCalledWith('plugin.programs.set', {
      plugin: 'acme.agents',
      program: 'copilot',
      path: '/home/u/.local/bin/copilot',
    });
    expect(r.target.querySelector('[role="alert"]')).toBeNull();
    expect(r.target.textContent).toContain('set to /home/u/.local/bin/copilot');

    const usePath = Array.from(r.target.querySelectorAll('button')).find((b) => b.textContent === 'Use PATH')!;
    usePath.click();
    await settle();
    expect(r.connection.call).toHaveBeenLastCalledWith('plugin.programs.set', { plugin: 'acme.agents', program: 'copilot' });
    r.cleanup();
  });

  it('shows why the core refused a path', async () => {
    const r = render(async (method) => {
      if (method === 'plugin.programs') return missing;
      throw new Error('the file must be named `copilot`, not `node`');
    });
    await settle();
    const input = r.target.querySelector<HTMLInputElement>('input')!;
    input.value = '/usr/bin/node';
    input.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    Array.from(r.target.querySelectorAll('button')).find((b) => b.textContent === 'Save')!.click();
    await settle();
    expect(r.target.textContent).toContain('copilot: the file must be named `copilot`, not `node`');
    r.cleanup();
  });
});
