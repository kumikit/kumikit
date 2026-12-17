/** What a sandboxed panel may call (07-ui-plugins, Level 2; ADR 0019). The bridge itself
 * runs in the browser suites (web/e2e/tests/panels.spec.ts). */
import { describe, expect, it } from 'vitest';

import { tokenProperty } from '@kumikit/ui-sdk/panel';
import { PANEL_SLOTS, panelMethodParams, panelRefusal, panelTopic, topicRefusal, type PanelScope } from '../src/plugins/panel';

const scope: PanelScope = {
  workspace: 'w1',
  threadWorkspace: (t) => ({ t1: 'w1', t2: 'w2' })[t],
  requires: ['acme.git'],
};
const noTab: PanelScope = { ...scope, workspace: undefined };

describe('the panel policy', () => {
  it('allows reads in the tab’s workspace', () => {
    for (const [m, p] of [
      ['plugin.list', {}],
      ['provider.list', {}],
      ['provider.models', { provider: 'a/b' }],
      ['workspace.list', {}],
      ['thread.list', { workspace: 'w1' }],
      ['thread.get', { thread: 't1' }],
    ] as const) {
      expect(panelRefusal(m, p, scope), m).toBeNull();
    }
  });

  it('refuses every write, and reads outside the tab’s workspace', () => {
    for (const [m, p] of [
      ['thread.send', { thread: 't1', input: { text: 'x' } }],
      ['thread.respondApproval', { approval: 'a', decision: 'allow' }],
      ['thread.create', { workspace: 'w1' }],
      ['plugin.install', { registry: { id: 'x.y' } }],
      ['plugin.enable', { plugin: 'x.y' }],
      ['registry.add', { url: 'https://x' }],
      ['auth.devices.list', {}],
      ['auth.devices.revoke', { device: 'd' }],
      ['core.shutdown', {}],
      ['workspace.open', { path: '/' }],
      ['thread.list', { workspace: 'w2' }],
      ['thread.get', { thread: 't2' }],
      ['thread.get', { thread: 'unknown' }],
      ['other.plugin/status', {}],
    ] as const) {
      expect(panelRefusal(m, p, scope), m).not.toBeNull();
    }
    expect(panelRefusal('thread.list', { workspace: 'w1' }, noTab)).not.toBeNull();
  });

  it('forwards methods of the plugins it requires', () => {
    expect(panelRefusal('acme.git/status', { path: '.' }, scope)).toBeNull();
  });

  it('allows PTY calls and topics only with a required core plugin and workspace', () => {
    const noReqs: PanelScope = { workspace: 'w1', threadWorkspace: () => undefined, requires: [] };
    expect(panelRefusal('pty.list', {}, scope)).toBeNull();
    expect(panelRefusal('pty.write', { id: 'p1', text: 'hi\n' }, scope)).toBeNull();
    expect(panelRefusal('pty.resize', { id: 'p1', cols: 80, rows: 24 }, scope)).toBeNull();
    expect(panelRefusal('pty.close', { id: 'p1' }, scope)).toBeNull();
    expect(topicRefusal('pty:p1', scope)).toBeNull();

    expect(panelRefusal('pty.list', {}, noReqs)).not.toBeNull();
    expect(panelRefusal('pty.list', {}, noTab)).not.toBeNull();
    expect(panelRefusal('pty.write', { id: '' }, scope)).not.toBeNull();
    expect(topicRefusal('pty:', scope)).not.toBeNull();
    expect(topicRefusal('pty:p1', noReqs)).not.toBeNull();
    expect(topicRefusal('pty:p1', noTab)).not.toBeNull();
  });

  it('follows only topics of the tab’s workspace and required plugins', () => {
    expect(topicRefusal('workspace:w1', scope)).toBeNull();
    expect(topicRefusal('thread:t1', scope)).toBeNull();
    expect(topicRefusal('plugin:acme.git/status', scope)).toBeNull();
    expect(topicRefusal('plugin:acme.git/changes/w1', scope)).toBeNull();
    expect(topicRefusal('plugin:acme.git/changes/w2', scope)).toBeNull();
    expect(panelTopic('plugin:acme.git/changes/w2', 'w1')).toBe('plugin:acme.git/changes/w1');
    expect(panelTopic('plugin:acme.git/status', 'w1')).toBe('plugin:acme.git/status');
    expect(topicRefusal('plugin:other.plugin/status', scope)).not.toBeNull();
    expect(topicRefusal('plugin:acme.git/changes/w1', noTab)).not.toBeNull();
    expect(topicRefusal('plugin:acme.git/status', noTab)).toBeNull();
    expect(topicRefusal('plugin:acme.git', scope)).not.toBeNull();
    expect(topicRefusal('plugin:acme.git/a/b/c', scope)).not.toBeNull();
    expect(topicRefusal('workspace:w2', scope)).not.toBeNull();
    expect(topicRefusal('thread:t2', scope)).not.toBeNull();
    expect(topicRefusal('approvals', scope)).not.toBeNull();
    expect(topicRefusal('thread:t1', noTab)).not.toBeNull();
  });

  it('panels go only in slots that can hold a frame', () => {
    expect([...PANEL_SLOTS].sort()).toEqual(['inspector.tab', 'settings.page', 'sidebar.section', 'view']);
  });

  it('token names become the theme’s custom properties', () => {
    expect(tokenProperty('surface.panel')).toBe('--kk-surface-panel');
    expect(tokenProperty('motion.ease.out')).toBe('--kk-motion-ease-out');
  });
});

describe('plugin method calls from panels', () => {
  it('act for the tab’s workspace and thread whatever the panel says', () => {
    expect(panelMethodParams({ path: '.', workspace: 'other' }, 'w1')).toEqual({ path: '.', workspace: 'w1' });
    expect(panelMethodParams({ path: '.', workspace: 'other', thread: 'spoof' }, 'w1', 't1')).toEqual({
      path: '.',
      workspace: 'w1',
      thread: 't1',
    });
    expect(panelMethodParams({ path: '.', workspace: 'other', thread: 'spoof' }, 'w1', undefined)).toEqual({
      path: '.',
      workspace: 'w1',
    });
    expect(panelMethodParams({ workspace: 'other', thread: 'spoof' }, undefined, 't1')).toEqual({});
    expect(panelMethodParams([1], 'w1', 't1')).toEqual({ workspace: 'w1', thread: 't1' });
  });

  it('gates contract topics and contract method calls by requires.uses', () => {
    const withUses = {
      workspace: 'w1',
      threadWorkspace: (t: string) => (t === 't1' ? 'w1' : undefined),
      requires: [],
      uses: ['acme.metrics@1'],
    };
    const withoutUses = { ...withUses, uses: [] };
    const noTab = { ...withUses, workspace: undefined };

    expect(panelRefusal('acme.other/acme.metrics@1/refresh', {}, withUses)).toBeNull();
    expect(panelRefusal('acme.other/acme.metrics@1/refresh', {}, withoutUses)).not.toBeNull();
    expect(panelRefusal('acme.other/acme.secret@1/read', {}, withUses)).not.toBeNull();
    expect(panelRefusal('acme.other/no-version/read', {}, withUses)).not.toBeNull();

    expect(topicRefusal('contract:acme.metrics@1/limits', withUses)).toBeNull();
    expect(topicRefusal('contract:acme.metrics@1/limits', noTab)).toBeNull();
    expect(topicRefusal('contract:acme.metrics@1/events/w1', withUses)).toBeNull();
    expect(topicRefusal('contract:acme.metrics@1/events/w1', noTab)).not.toBeNull();
    expect(topicRefusal('contract:acme.metrics@1/limits', withoutUses)).not.toBeNull();
    expect(topicRefusal('contract:acme.secret@1/limits', withUses)).not.toBeNull();
    expect(topicRefusal('kernel:turn.finished', withUses)).not.toBeNull();

    expect(panelTopic('contract:acme.metrics@1/events/spoof', 'w1')).toBe('contract:acme.metrics@1/events/w1');
    expect(panelTopic('contract:acme.metrics@1/limits', 'w1')).toBe('contract:acme.metrics@1/limits');
  });
});
