// @vitest-environment jsdom
/** Regression test for issue #147: an attached terminal split on a thread tab must keep
 * focus when pressing Enter triggers plugin storage updates or view title changes. */
import { PROTOCOL_VERSION } from '@kumikit/protocol';
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { Kernel } from '../src/app.svelte';
import { isThreadTab, tabKey } from '../src/layout/layout';
import SplitHost from '../src/ui/SplitHost.svelte';
import { FakeCore, settle } from './fake-core';

describe('attached split focus stability', () => {
  let target: HTMLElement;

  beforeEach(() => {
    target = document.createElement('div');
    document.body.append(target);
  });

  afterEach(() => {
    target.remove();
  });

  it('does not steal focus from an attached terminal view into the draft composer on settings or title updates', async () => {
    const core = new FakeCore();
    core.handle('core.hello', () => ({
      protocol: PROTOCOL_VERSION,
      core: { version: '0.2.0', name: 'fake', os: 'linux' },
      plugins: [],
      capabilities: ['threads', 'approvals', 'plugins', 'providers', 'workspace_events'],
    }));
    core.handle('workspace.list', () => ({
      workspaces: [{ id: 'w1', name: 'proj', root: '/p' }],
    }));
    core.handle('thread.list', () => ({ threads: [] }));
    core.handle('provider.list', () => ({
      providers: [{ id: 'a/b', name: 'Agent', plugin: 'a' }],
    }));
    core.handle('provider.models', () => ({
      models: [{ id: 'm1', label: 'Model 1', capabilities: [] }],
    }));

    const kernel = new Kernel({ platform: core.platform() });
    await kernel.start();
    await settle();

    let terminalInput: HTMLInputElement | undefined;
    let viewHandle: { setTitle(t: string): void } | undefined;
    kernel.slots.register('acme.ui-term', 'view', {
      id: 'terminal',
      title: 'Terminal',
      scope: 'workspace',
      mount: (el, props) => {
        viewHandle = props.view;
        const input = el.ownerDocument.createElement('input');
        input.setAttribute('data-terminal-focus', '');
        el.append(input);
        terminalInput = input;
        return () => input.remove();
      },
    });

    kernel.openTab('local', 'w1');
    const threadTab = kernel.activePane.tabs[0]!;
    expect(isThreadTab(threadTab)).toBe(true);
    const termKey = kernel.openPluginView('acme.ui-term', 'terminal');

    // Attach the terminal tab as a bottom split inside the draft thread tab.
    kernel.selectTab(0, kernel.activePaneId);
    kernel.executeTabDrop(
      { kind: 'tab', paneId: kernel.activePaneId, key: termKey },
      { kind: 'pane', paneId: kernel.activePaneId, zone: 'bottom' },
    );

    const host = mount(SplitHost, { target, props: { kernel, node: kernel.layoutRoot } });
    flushSync();

    const composer = target.querySelector<HTMLTextAreaElement>('textarea');
    expect(composer).not.toBeNull();
    expect(terminalInput).toBeDefined();
    expect(tabKey(threadTab)).toBeTruthy();

    // User focuses the attached terminal and runs a command (Enter).
    terminalInput!.focus();
    expect(document.activeElement).toBe(terminalInput);

    // Simulate PTY output persisting cursor/seq in pluginStorage (settings.update).
    kernel.settings.update({
      pluginStorage: { ...kernel.settings.value.pluginStorage, 'acme.ui-term': { seq: '42' } },
    });
    flushSync();
    expect(document.activeElement).toBe(terminalInput);

    // Simulate shell OSC title change on Enter (view.setTitle -> #commitLayout -> settings.update).
    viewHandle!.setTitle('bash — /p');
    flushSync();
    expect(document.activeElement).toBe(terminalInput);

    // Explicitly starting a new draft thread still focuses the composer as intended.
    kernel.startDraftThread({ connection: 'local', workspace: 'w1' });
    flushSync();
    expect(document.activeElement).toBe(target.querySelector('textarea'));

    void unmount(host);
  });
});
