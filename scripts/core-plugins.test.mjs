import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

import { describe, expect, it } from 'vitest';

import { CORE_PLUGINS } from './core-plugins.mjs';

const ROOT = join(import.meta.dirname, '..');
const read = (path) => readFileSync(join(ROOT, path), 'utf8');

describe('the bundled core plugins', () => {
  it('are all the core plugins in plugins/', () => {
    // A core plugin is a crate; UI plugins have none.
    const crates = readdirSync(join(ROOT, 'plugins'))
      .map((name) => `plugins/${name}`)
      .filter((dir) => existsSync(join(ROOT, dir, 'Cargo.toml')));
    expect(CORE_PLUGINS.map((p) => p.dir).sort()).toEqual(crates.sort());
  });

  it.each(CORE_PLUGINS)('$dir names its crate and ships the files its manifest uses', ({ dir, crate, files }) => {
    expect(read(`${dir}/Cargo.toml`)).toContain(`name = "${crate}"`);
    const used = [...read(`${dir}/plugin.toml`).matchAll(/"([\w./-]+\.(?:json|svg|png))"/g)].map((m) => m[1].split('/')[0]);
    expect([...new Set(used)].filter((f) => !files.includes(f))).toEqual([]);
    for (const f of files) expect(existsSync(join(ROOT, dir, f)), f).toBe(true);
  });

  it('come from this list in the CLI archives, which seed the desktop bundle', () => {
    expect(read('scripts/bundle.mjs')).toContain("from './core-plugins.mjs'");
    expect(read('.github/workflows/release-core.yml')).toContain('node scripts/core-plugins.mjs');
  });
});
