/** Plugin views as tabs (06-client, View tabs; ADR 0039): two instances of a panel's view
 * opened from the palette, one moved into a split, each with its own key, title, status
 * and saved args, restored after a reload. The view is test-plugins/ui-panel's. */
import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';

import { ROOT, command, expect, modelButton, open, test } from './fixtures';
import { writeKkp } from './kkp';

const PANEL = join(ROOT, 'target/bundle/test-ui-plugins/test.ui-panel');

function files(dir: string, root = dir): Record<string, string> {
  const out: Record<string, string> = {};
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) Object.assign(out, files(p, root));
    else out[relative(root, p).split('\\').join('/')] = readFileSync(p, 'utf8');
  }
  return out;
}

async function axe(page: Page, where: string) {
  const r = await new AxeBuilder({ page: page as never }).withTags(['wcag2a', 'wcag2aa', 'wcag21aa']).analyze();
  const problems = r.violations.map((v) => `${where}: ${v.id} (${v.impact}): ${v.nodes.map((n) => `${n.target.join(' ')} ${n.html.slice(0, 80)}`).slice(0, 3).join(', ')}`);
  expect(problems).toEqual([]);
}

/** What the view in a pane reported, once its frame is ready. */
async function viewIn(page: Page, pane: string): Promise<{ view: { key: string; loads: number } }> {
  const out = page.frameLocator(`[data-pane="${pane}"] .view-slot:not([hidden]) iframe`).locator('#out[data-ready="1"]');
  await expect(out).toBeVisible({ timeout: 15_000 });
  return JSON.parse((await out.textContent())!) as { view: { key: string; loads: number } };
}

test('two view tabs in a split keep their own state and come back after a reload', async ({ page, kk }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await open(page, kk);
  await kk.pick(writeKkp(join(kk.work, 'panel.kkp'), files(PANEL)));
  await command(page, 'Manage plugins');
  const client = page.getByRole('region', { name: 'On this client' });
  await client.getByRole('button', { name: 'Install from file…' }).click();
  await expect(client.getByRole('listitem').filter({ hasText: 'test.ui-panel' })).toContainText('Enabled');

  await command(page, 'Open Panel view');
  await command(page, 'Open Panel view');
  const tabs = page.getByRole('navigation', { name: 'Open workspaces' });
  await expect(tabs.getByRole('button', { name: 'Probe view-1 #1 (running)', exact: true })).toBeVisible();
  await expect(tabs.getByRole('button', { name: 'Probe view-2 #1 (running)', exact: true })).toBeVisible();
  // The view set its status light; the tab shows it.
  await expect(page.locator('[data-view-tab="view-2"] .kk-status.running')).toBeVisible();

  for (const theme of ['Theme: Kumikit Light', 'Theme: Kumikit Dark']) {
    await command(page, theme);
    await axe(page, `${theme}, view tabs`);
  }

  // Move the second instance into a split on the right.
  await page.locator('[data-view-tab="view-2"]').click({ button: 'right' });
  const menu = page.getByRole('menu', { name: 'Tab actions' });
  await axe(page, 'tab menu');
  await menu.getByRole('menuitem', { name: 'Move to a new split on the right' }).click();
  await expect(page.locator('[data-pane]')).toHaveCount(2);
  // Each view is mounted again in its new place (06-client, View tabs) and counts it in
  // its saved args.
  const before = [(await viewIn(page, 'pane-1')).view, (await viewIn(page, 'pane-2')).view];
  expect(before.map((v) => v.key)).toEqual(['view-1', 'view-2']);
  expect(before[1]!.loads).toBeGreaterThan(1);

  // A reload restores both tabs in their panes; each view mounts once more, from the args
  // it saved.
  await page.reload();
  await expect(page.getByRole('status').filter({ hasText: 'Connected' })).toBeVisible();
  await expect(page.locator('[data-pane]')).toHaveCount(2);
  const after = [(await viewIn(page, 'pane-1')).view, (await viewIn(page, 'pane-2')).view];
  expect(after.map((v) => ({ key: v.key, loads: v.loads }))).toEqual([
    { key: 'view-1', loads: before[0]!.loads + 1 },
    { key: 'view-2', loads: before[1]!.loads + 1 },
  ]);
  await expect(page.locator('[data-view-tab="view-1"]')).toContainText(`Probe view-1 #${after[0]!.loads}`);

  // Closing the last tab of the split pane closes the pane.
  await page.locator('[data-pane="pane-2"]').getByRole('button', { name: `Close Probe view-2 #${after[1]!.loads}` }).click();
  await expect(page.locator('[data-pane]')).toHaveCount(1);
});

test('a panel moves from the left sidebar to a main tab and to the right sidebar, and stays there', async ({ page, kk }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await open(page, kk);
  await kk.pick(writeKkp(join(kk.work, 'panel.kkp'), files(PANEL)));
  await command(page, 'Manage plugins');
  const client = page.getByRole('region', { name: 'On this client' });
  await client.getByRole('button', { name: 'Install from file…' }).click();
  await expect(client.getByRole('listitem').filter({ hasText: 'test.ui-panel' })).toContainText('Enabled');
  await page.getByRole('button', { name: 'Close', exact: true }).click();

  const slotOf = async (frame: ReturnType<Page['frameLocator']>) => {
    const out = frame.locator('#out[data-ready="1"]');
    await expect(out).toBeVisible({ timeout: 15_000 });
    return (JSON.parse((await out.textContent())!) as { slot: string }).slot;
  };
  const section = page.getByRole('region', { name: 'Panel test' });
  expect(await slotOf(section.frameLocator('iframe'))).toBe('sidebar.section');

  // Left sidebar → a main tab.
  const more = section.getByRole('button', { name: 'More actions for Panel test' });
  const sectionMenu = page.getByRole('menu', { name: 'Section actions' });
  for (const theme of ['Theme: Kumikit Light', 'Theme: Kumikit Dark']) {
    await command(page, theme);
    await more.click();
    await expect(sectionMenu).toBeVisible();
    await axe(page, `${theme}, section menu`);
    await page.keyboard.press('Escape');
    await expect(sectionMenu).toHaveCount(0);
  }
  await more.click();
  await sectionMenu.getByRole('menuitem', { name: 'Move to a main tab' }).click();
  await expect(page.getByRole('region', { name: 'Panel test' })).toHaveCount(0);
  expect(await slotOf(page.frameLocator('[data-pane] .view-slot:not([hidden]) iframe'))).toBe('view');

  // The main tab → the right sidebar; the view tab closes.
  await page.locator('[data-view-tab]').click({ button: 'right' });
  await page.getByRole('menu', { name: 'Tab actions' }).getByRole('menuitem', { name: 'Move to the right sidebar' }).click();
  await expect(page.locator('[data-view-tab]')).toHaveCount(0);
  const inspector = page.locator('.inspector');
  expect(await slotOf(inspector.frameLocator('iframe'))).toBe('inspector.tab');

  // The choice is kept across a reload.
  await page.reload();
  await expect(page.getByRole('status').filter({ hasText: 'Connected' })).toBeVisible();
  expect(await slotOf(page.locator('.inspector').frameLocator('iframe'))).toBe('inspector.tab');
  await expect(page.getByRole('region', { name: 'Panel test' })).toHaveCount(0);

  // The inspector tab's menu moves it back to the left sidebar.
  await page.locator('.inspector').getByRole('button', { name: 'Panel test', exact: true }).click({ button: 'right' });
  const panelMenu = page.getByRole('menu', { name: 'Panel actions' });
  await axe(page, 'inspector tab menu');
  await panelMenu.getByRole('menuitem', { name: 'Move to the left sidebar' }).click();
  expect(await slotOf(page.getByRole('region', { name: 'Panel test' }).frameLocator('iframe'))).toBe('sidebar.section');
});

test('panel buttons open a frame of the panel in a dialog and in a composer popover', async ({ page, kk }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const refused: string[] = [];
  page.on('console', (m) => {
    if (/img-src|icon\.svg/.test(m.text())) refused.push(m.text());
  });
  await open(page, kk);
  await kk.pick(writeKkp(join(kk.work, 'panel.kkp'), files(PANEL)));
  await command(page, 'Manage plugins');
  const client = page.getByRole('region', { name: 'On this client' });
  await client.getByRole('button', { name: 'Install from file…' }).click();
  await expect(client.getByRole('listitem').filter({ hasText: 'test.ui-panel' })).toContainText('Enabled');
  // An agent and a thread, for the composer.
  await kk.pick(kk.provider('claude-text'));
  await page.getByRole('region', { name: /On this core/ }).getByRole('button', { name: 'Install from folder…' }).click();
  await page.getByRole('button', { name: 'Grant and enable' }).click();
  await page.getByRole('button', { name: 'Close', exact: true }).click();
  await kk.pick(kk.project);
  await page.getByRole('navigation', { name: 'Workspaces', exact: true }).getByRole('button', { name: 'Open folder…' }).click();
  await expect(modelButton(page)).toBeVisible();
  await page.getByLabel('Message').fill('Say hello');
  await page.getByLabel('Message').press('Enter');
  await expect(page.getByRole('log', { name: 'Transcript' })).toContainText(' out');

  const opened = async () => {
    const out = page.frameLocator('.kk-overlay iframe').locator('#out[data-ready="1"]');
    await expect(out).toBeVisible({ timeout: 15_000 });
    return (JSON.parse((await out.textContent())!) as { slot: string; opened: { contribution: string; composer: boolean } });
  };

  // The status bar button: its text, then a small dialog with a frame of the panel.
  const statusButton = page.getByRole('contentinfo').getByRole('button', { name: 'Probe (Panel status)' });
  // Its icon is the plugin's own SVG, drawn as a mask in the text color, under the CSP.
  const mask = await statusButton.locator('[data-kk-icon]').evaluate((el) => getComputedStyle(el).maskImage || getComputedStyle(el).webkitMaskImage);
  expect(mask).toContain('icon.svg');
  for (const theme of ['Theme: Kumikit Light', 'Theme: Kumikit Dark']) {
    await command(page, theme);
    await statusButton.click();
    const dialog = page.getByRole('dialog', { name: 'Panel status' });
    await expect(dialog).toBeVisible();
    expect(await opened()).toMatchObject({ slot: 'dialog', opened: { contribution: 'status-probe', composer: false } });
    await axe(page, `${theme}, panel dialog`);
    // The panel closes its own dialog; focus goes back to the button.
    await page.frameLocator('.kk-overlay iframe').getByRole('button', { name: 'Done' }).click();
    await expect(dialog).toHaveCount(0);
    await expect(statusButton).toBeFocused();
  }

  // The composer button: a popover whose frame inserts into the composer.
  const composerButton = page.locator('main').getByRole('button', { name: 'Insert from panel' });
  await composerButton.click();
  const popover = page.getByRole('dialog', { name: 'Insert from panel' });
  await expect(popover).toBeVisible();
  expect(await opened()).toMatchObject({ slot: 'popover', opened: { contribution: 'compose-probe', composer: true } });
  await axe(page, 'panel popover');
  await page.frameLocator('.kk-overlay iframe').getByRole('button', { name: 'Insert hello' }).click();
  await expect(popover).toHaveCount(0);
  await expect(page.getByLabel('Message')).toHaveValue(/hello from the panel/);
  // Escape closes it too.
  await composerButton.click();
  await expect(popover).toBeVisible();
  await opened();
  await page.keyboard.press('Escape');
  await expect(popover).toHaveCount(0);
  expect(refused).toEqual([]);
});

test('a panel opens an external link after confirming the host once', async ({ page, kk }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.addInitScript(() => {
    const calls: Array<[string, string | undefined, string | undefined]> = [];
    (window as unknown as { __opened: typeof calls }).__opened = calls;
    window.open = ((url?: string | URL, target?: string, features?: string) => {
      calls.push([String(url ?? ''), target, features]);
      return null;
    }) as typeof window.open;
  });
  await open(page, kk);
  await kk.pick(writeKkp(join(kk.work, 'panel.kkp'), files(PANEL)));
  await command(page, 'Manage plugins');
  const client = page.getByRole('region', { name: 'On this client' });
  await client.getByRole('button', { name: 'Install from file…' }).click();
  await expect(client.getByRole('listitem').filter({ hasText: 'test.ui-panel' })).toContainText('Enabled');
  await page.getByRole('button', { name: 'Close', exact: true }).click();

  const statusButton = page.getByRole('contentinfo').getByRole('button', { name: 'Probe (Panel status)' });
  const panelFrame = page.frameLocator('.kk-overlay iframe');
  const openLink = panelFrame.getByRole('button', { name: 'Open link' });

  // First time for this plugin and host: shows the full URL and asks. Check axe in both themes.
  for (const theme of ['Theme: Kumikit Light', 'Theme: Kumikit Dark']) {
    await command(page, theme);
    await statusButton.click();
    await expect(panelFrame.locator('#out[data-ready="1"]')).toBeVisible({ timeout: 15_000 });
    await openLink.click();
    const confirm = page.getByRole('alertdialog', { name: 'Open a link to example.com?' });
    await expect(confirm).toBeVisible();
    await expect(confirm).toContainText('https://example.com/pull/42');
    await axe(page, `${theme}, openExternal confirm`);
    await confirm.getByRole('button', { name: 'Cancel' }).click();
    await expect(confirm).toHaveCount(0);
    await expect.poll(async () =>
      (JSON.parse((await panelFrame.locator('#out').textContent())!) as { external?: boolean[] }).external,
    ).toEqual([false]);
    await panelFrame.getByRole('button', { name: 'Done' }).click();
    await expect(page.getByRole('dialog', { name: 'Panel status' })).toHaveCount(0);
  }
  expect(await page.evaluate(() => (window as unknown as { __opened: unknown[] }).__opened)).toEqual([]);

  // Confirming opens the link and remembers the host.
  await statusButton.click();
  await expect(panelFrame.locator('#out[data-ready="1"]')).toBeVisible({ timeout: 15_000 });
  const externalResults = async () =>
    (JSON.parse((await panelFrame.locator('#out').textContent())!) as { external?: boolean[] }).external;
  await openLink.click();
  const confirm = page.getByRole('alertdialog', { name: 'Open a link to example.com?' });
  await confirm.getByRole('button', { name: 'Open' }).click();
  await expect(confirm).toHaveCount(0);
  await expect.poll(externalResults).toEqual([true]);

  // Second time to the same host: opens directly without asking.
  await openLink.click();
  await expect(page.getByRole('alertdialog', { name: 'Open a link to example.com?' })).toHaveCount(0);
  await expect.poll(externalResults).toEqual([true, true]);
  expect(await page.evaluate(() => (window as unknown as { __opened: unknown[] }).__opened)).toEqual([
    ['https://example.com/pull/42', '_blank', 'noopener,noreferrer'],
    ['https://example.com/pull/42', '_blank', 'noopener,noreferrer'],
  ]);
});

