// Probes the bridge from inside a sandboxed panel and writes what happened into #out,
// as JSON, for the tests to read.
import { connectPanel, PanelError } from '@kumikit/ui-sdk/panel';

const out = document.getElementById('out')!;
const results: Record<string, unknown> = {};
const show = () => {
  out.textContent = JSON.stringify(results);
  out.dataset.ready = '1';
};
const code = (e: unknown) => (e instanceof PanelError ? e.code : String(e));

const ctx = await connectPanel();
results.slot = ctx.slot;
results.accent = getComputedStyle(document.documentElement).getPropertyValue('--kk-accent').trim();
try {
  const r = (await ctx.connection.call('plugin.list', {})) as { plugins: unknown[] };
  results.pluginList = Array.isArray(r.plugins) ? 'ok' : 'odd';
} catch (e) {
  results.pluginList = code(e);
}
for (const [name, method, params] of [
  ['send', 'thread.send', { thread: 'x', input: { text: 'hi' } }],
  ['devices', 'auth.devices.list', {}],
  ['install', 'plugin.install', { registry: { id: 'x.y' } }],
  ['shutdown', 'core.shutdown', {}],
] as const) {
  try {
    await ctx.connection.call(method, params);
    results[name] = 'ALLOWED';
  } catch (e) {
    results[name] = code(e);
  }
}
try {
  await fetch('https://kumikit-smoke.invalid/');
  results.network = 'REACHED';
} catch {
  results.network = 'blocked';
}
results.parent = (() => {
  try {
    void parent.document.title;
    return 'READABLE';
  } catch {
    return 'blocked';
  }
})();
ctx.theme.onChange(() => {
  results.accent = getComputedStyle(document.documentElement).getPropertyValue('--kk-accent').trim();
  results.themeChanges = Number(results.themeChanges ?? 0) + 1;
  show();
});
await ctx.storage.set('seen', 'yes');
results.storage = await ctx.storage.get('seen');
// In a view tab: count the loads in the saved args (they survive a reload), and name the
// tab after the instance.
if (ctx.view) {
  const loads = Number((ctx.view.args as { loads?: number } | undefined)?.loads ?? 0) + 1;
  await ctx.view.setArgs({ loads });
  await ctx.view.setTitle(`Probe ${ctx.view.key} #${loads}`);
  await ctx.view.setStatus('running');
  results.view = { key: ctx.view.key, loads, address: ctx.address };
}
// In a popover or dialog a panel button opened: report where, and offer to insert into
// the composer (from a composer button) and to close.
if (ctx.slot === 'popover' || ctx.slot === 'dialog') {
  results.opened = { contribution: ctx.contribution, address: ctx.address, composer: Boolean(ctx.composer) };
  if (ctx.composer) {
    const insert = document.createElement('button');
    insert.textContent = 'Insert hello';
    insert.addEventListener('click', () => void ctx.composer!.insert('hello from the panel').then(() => ctx.ui.close()));
    document.body.append(insert);
  }
  const link = document.createElement('button');
  link.textContent = 'Open link';
  link.addEventListener('click', () => {
    void ctx.ui.openExternal('https://example.com/pull/42').then((ok) => {
      results.external = [...((results.external as boolean[] | undefined) ?? []), ok];
      show();
    });
  });
  document.body.append(link);
  const close = document.createElement('button');
  close.textContent = 'Done';
  close.addEventListener('click', () => void ctx.ui.close());
  document.body.append(close);
}
show();
