// The bundled core plugins: the one list of what the core archives (release-core.yml) and
// test bundles (scripts/bundle.mjs) ship in core-plugins/; a desktop release bundles those
// of its seed core's archive (10-distribution, Bundled core plugins).
// Usage, from the repository root:
//   node scripts/core-plugins.mjs <kumikit binary> <out dir>
// builds the release components and packs each plugin as <out dir>/<id>-<version>.kkp.
import { execFileSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

import { isEntrypoint } from './package-version.mjs';

/** Each plugin's folder, its crate, and what it ships besides plugin.toml and the component. */
export const CORE_PLUGINS = [
  { dir: 'plugins/provider-acp', crate: 'kumikit-provider-acp', files: ['acp.schema.json'] },
  { dir: 'plugins/threads', crate: 'kumikit-threads', files: ['tools'] },
  { dir: 'plugins/plugin-dev', crate: 'kumikit-plugin-dev', files: ['tools'] },
  { dir: 'plugins/usage', crate: 'kumikit-usage', files: [] },
];

const run = (cmd, args) => execFileSync(cmd, args, { stdio: 'inherit' });
const tomlString = (text, key) => new RegExp(`^${key}\\s*=\\s*"([^"]+)"`, 'm').exec(text)?.[1];

/** Builds every plugin's component in release mode. */
export function buildCorePlugins() {
  const crates = CORE_PLUGINS.flatMap((p) => ['-p', p.crate]);
  run('cargo', ['build', '-q', '--locked', '--release', ...crates, '--target', 'wasm32-wasip2']);
}

/** Packs the built plugins into `out` with the `kumikit` binary. */
export function packCorePlugins(kumikit, out) {
  const target = process.env.CARGO_TARGET_DIR ?? 'target';
  mkdirSync(out, { recursive: true });
  for (const { dir, crate, files } of CORE_PLUGINS) {
    const manifest = readFileSync(join(dir, 'plugin.toml'), 'utf8');
    const name = `${tomlString(manifest, 'id')}-${tomlString(manifest, 'version')}.kkp`;
    const stage = mkdtempSync(join(tmpdir(), 'kumikit-pack-'));
    try {
      for (const f of ['plugin.toml', ...files]) cpSync(join(dir, f), join(stage, f), { recursive: true });
      cpSync(join(target, 'wasm32-wasip2/release', `${crate.replaceAll('-', '_')}.wasm`), join(stage, 'plugin.wasm'));
      run(kumikit, ['plugin', 'pack', stage, '-o', join(out, name)]);
    } finally {
      rmSync(stage, { recursive: true, force: true });
    }
  }
}

if (isEntrypoint(process.argv[1], import.meta.url)) {
  const [kumikit, out] = process.argv.slice(2);
  if (!kumikit || !out) {
    console.error('usage: node scripts/core-plugins.mjs <kumikit binary> <out dir>');
    process.exit(2);
  }
  buildCorePlugins();
  packCorePlugins(resolve(kumikit), out);
}
