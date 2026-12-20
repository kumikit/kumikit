/**
 * The Archived box in the sidebar (06-client, Sidebar): when it scrolls, its scrollbar must
 * not cover the `⋯` menu button at the right of each row (issue #47). Overlay scrollbars
 * (WebKitGTK, macOS) are drawn on top of the content, so the rows keep a clear strip at the
 * right edge of the list's content box.
 */
import { expect, open, test } from './fixtures';

/** Room an overlay scrollbar needs, in CSS pixels (GTK draws up to about 8 px on hover). */
const OVERLAY_SCROLLBAR = 8;

test('the archived list scrollbar leaves the row menu buttons clickable', async ({ page, kk }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.setViewportSize({ width: 1280, height: 720 });
  await open(page, kk);

  await kk.pick(kk.provider('claude-text'));
  await page.locator('footer').getByRole('button', { name: 'Manage plugins' }).click();
  await page.getByRole('region', { name: /On this core/ }).getByRole('button', { name: 'Install from folder…' }).click();
  await page.getByRole('button', { name: 'Grant and enable' }).click();
  await page.locator('[data-overlay-scrim]').click({ position: { x: 8, y: 8 } });
  await expect(page.locator('[data-overlay="plugins"]')).toHaveCount(0);

  const sidebar = page.getByRole('navigation', { name: 'Workspaces', exact: true });
  const transcript = page.getByRole('log', { name: 'Transcript' });
  // Enough archived threads to make the list (at most 200 px high) scroll.
  const count = 10;
  for (let i = 1; i <= count; i++) {
    await sidebar.locator('.core .head').first().getByRole('button', { name: 'New chat' }).click();
    await page.getByLabel('Message').fill(`Archived thread ${i}`);
    await page.getByLabel('Message').press('Enter');
    await expect(transcript).toContainText('hello from kumikit');
    const row = sidebar.locator('li.row', { hasText: `Archived thread ${i}` });
    await expect(row.locator('button.thread')).toHaveAttribute('data-status', 'idle');
    await row.getByRole('button', { name: 'Thread actions' }).click();
    await page.getByRole('menuitem', { name: 'Archive' }).click();
  }

  const archived = sidebar.getByRole('region', { name: 'Archived threads' });
  await archived.getByRole('button', { name: /^Archived/ }).click();
  const list = archived.locator('.archived-list');
  await expect(list.locator('li.row')).toHaveCount(count);
  expect(await list.evaluate((el) => el.scrollHeight > el.clientHeight)).toBe(true);

  // Every menu button ends clear of the strip an overlay scrollbar would cover.
  const gaps = await list.evaluate((el) => {
    const box = el.getBoundingClientRect();
    const contentRight = box.left + el.clientLeft + el.clientWidth;
    return [...el.querySelectorAll('.row-more')].map((b) => contentRight - b.getBoundingClientRect().right);
  });
  expect(gaps).toHaveLength(count);
  for (const gap of gaps) expect(gap).toBeGreaterThanOrEqual(OVERLAY_SCROLLBAR);

  // And the menu opens from a row once scrolled to the end.
  const last = list.locator('li.row').last();
  await last.scrollIntoViewIfNeeded();
  await last.hover();
  await last.getByRole('button', { name: 'Thread actions' }).click();
  await expect(page.getByRole('menuitem', { name: 'Unarchive' })).toBeVisible();
});
