import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import type { Permissions } from '@kumikit/protocol';
import { expect, it } from 'vitest';

import { describePermissions } from '../src/plugins/permissions';

const fixture = JSON.parse(
  readFileSync(fileURLToPath(new URL('../../../crates/kumikit-core/tests/fixtures/permission-wording.json', import.meta.url)), 'utf8'),
) as { cases: { permissions: Permissions; lines: string[] }[] };

it('words permissions exactly as the CLI does', () => {
  for (const c of fixture.cases) expect(describePermissions(c.permissions)).toEqual(c.lines);
});

it('says what a UI plugin asks for, page automation and agent tools included', async () => {
  const { describeUiNeeds, uiNeedsOf } = await import('../src/plugins/permissions');
  const needs = uiNeedsOf({
    ui: { webview: true, ports: true, automate: true },
    contributes: { tools: [{ name: 'navigate' }, { name: 'read' }, { name: 42 }] },
  });
  expect(describeUiNeeds(['ui'], needs)).toEqual([
    'runs its code inside the app, with full access to the app and every connected core (asks for trust)',
    'can show web pages',
    'can open web servers running on a core’s machine',
    'can read and control the pages it shows',
    'agents can use: navigate, read',
  ]);
  expect(describeUiNeeds(['ui'], uiNeedsOf({ ui: { isolation: 'iframe' } }))).toHaveLength(1);
});

it('describes [requires] uses on UI plugins', async () => {
  const { describeUiNeeds, uiNeedsOf } = await import('../src/plugins/permissions');
  const needs = uiNeedsOf({
    ui: { isolation: 'iframe' },
    requires: { uses: ['kumikit.usage@1', 'acme.metrics@1'] },
  });
  expect(describeUiNeeds(['ui'], needs)).toEqual([
    'runs in a sandboxed panel: it sees only its own tab’s core, read-only',
    'can read and use Plan limits (`kumikit.usage@1`)',
    'can read and use `acme.metrics@1`',
  ]);
});
