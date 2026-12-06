#!/usr/bin/env node
// Builds the publishable npm packages of the plugin SDK (docs/spec/07-ui-plugins.md#sdk-packages).
//
// The workspace packages in web/protocol and web/sdk point at their TypeScript sources so
// the repository builds without a compile step, and they stay "private" so the source
// folders cannot be published by mistake. This script stages what goes to npm instead:
//
//   node scripts/npm-packages.mjs build     compile into target/npm/<name>/ (.js + .d.ts)
//   node scripts/npm-packages.mjs pack      build, then `npm pack` into target/npm/*.tgz
//   node scripts/npm-packages.mjs check     pack, then check the tarballs as a consumer would
//   node scripts/npm-packages.mjs publish [npm publish flags]
//                                           build, then publish each package whose version
//                                           is not on the registry yet (protocol first)
import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { isEntrypoint } from './package-version.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const out = join(root, 'target', 'npm');
const tsc = createRequire(join(root, 'package.json')).resolve('typescript/bin/tsc');
const npm = process.platform === 'win32' ? 'npm.cmd' : 'npm';

/** The packages, in publish order (a package's dependencies come before it). */
const PACKAGES = [
  {
    dir: 'web/protocol',
    entries: { '.': 'index' },
    description: 'TypeScript types for the Kumikit client–core protocol.',
    keywords: ['kumikit', 'protocol', 'types'],
  },
  {
    dir: 'web/sdk',
    entries: { '.': 'index', './panel': 'panel' },
    copy: ['api'],
    keywords: ['kumikit', 'plugin', 'sdk', 'ui'],
  },
];

const readJson = (file) => JSON.parse(readFileSync(file, 'utf8'));
const run = (cmd, args, opts = {}) => execFileSync(cmd, args, { stdio: 'inherit', ...opts });

function filesUnder(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? filesUnder(path) : [path];
  });
}

/** Adds `.js` (or `/index.js`) to relative import specifiers, which Node's ESM resolution
 * and TypeScript's `nodenext` need; the sources use extensionless bundler-style imports. */
export function addExtensions(code, fileDir) {
  const fix = (spec) => {
    if (!spec.startsWith('./') && !spec.startsWith('../')) return spec;
    if (/\.(m?js|json)$/.test(spec)) return spec;
    return existsSync(join(fileDir, spec)) && statSync(join(fileDir, spec)).isDirectory()
      ? `${spec}/index.js`
      : `${spec}.js`;
  };
  return code
    .replace(/(\bfrom\s*)(['"])([^'"]+)\2/g, (_, a, q, s) => `${a}${q}${fix(s)}${q}`)
    .replace(/(\bimport\s*)(['"])([^'"]+)\2/g, (_, a, q, s) => `${a}${q}${fix(s)}${q}`)
    .replace(/(\bimport\s*\(\s*)(['"])([^'"]+)\2/g, (_, a, q, s) => `${a}${q}${fix(s)}${q}`);
}

function protocolVersion() {
  return readJson(join(root, 'web/protocol/package.json')).version;
}

function build() {
  rmSync(out, { recursive: true, force: true });
  const staged = [];
  for (const pkg of PACKAGES) {
    const src = join(root, pkg.dir);
    const source = readJson(join(src, 'package.json'));
    const dest = join(out, source.name.replace(/^@kumikit\//, ''));
    const dist = join(dest, 'dist');
    mkdirSync(dest, { recursive: true });

    // Compile with the package's own settings, emitting JavaScript and declarations.
    const tsconfig = join(dest, 'tsconfig.build.json');
    writeFileSync(
      tsconfig,
      JSON.stringify({
        extends: join(src, 'tsconfig.json'),
        compilerOptions: {
          noEmit: false,
          declaration: true,
          outDir: dist,
          rootDir: join(src, 'src'),
          types: [],
        },
        include: [join(src, 'src')],
      }),
    );
    run(process.execPath, [tsc, '-p', tsconfig]);
    rmSync(tsconfig);
    for (const file of filesUnder(dist)) {
      writeFileSync(file, addExtensions(readFileSync(file, 'utf8'), dirname(file)));
    }
    for (const extra of pkg.copy ?? []) cpSync(join(src, extra), join(dest, extra), { recursive: true });
    cpSync(join(src, 'README.md'), join(dest, 'README.md'));
    cpSync(join(root, 'LICENSE'), join(dest, 'LICENSE'));

    const exports = {};
    for (const [key, entry] of Object.entries(pkg.entries)) {
      exports[key] = { types: `./dist/${entry}.d.ts`, default: `./dist/${entry}.js` };
    }
    for (const extra of pkg.copy ?? []) exports[`./${extra}/*`] = `./${extra}/*`;
    const dependencies = {};
    for (const name of Object.keys(source.dependencies ?? {})) {
      // In the repository the SDK packages use each other from the workspace; published,
      // they depend on the version beside them (0.x: a caret range stays in one minor).
      if (name !== '@kumikit/protocol') throw new Error(`${source.name}: unexpected dependency ${name}`);
      dependencies[name] = `^${protocolVersion()}`;
    }
    const manifest = {
      name: source.name,
      version: source.version,
      description: pkg.description ?? source.description,
      license: source.license,
      keywords: pkg.keywords,
      homepage: 'https://github.com/kumikit/kumikit',
      repository: { type: 'git', url: 'git+https://github.com/kumikit/kumikit.git', directory: pkg.dir },
      bugs: 'https://github.com/kumikit/kumikit/issues',
      type: 'module',
      sideEffects: false,
      types: './dist/index.d.ts',
      exports,
      files: ['dist', ...(pkg.copy ?? [])],
      ...(Object.keys(dependencies).length ? { dependencies } : {}),
      publishConfig: { access: 'public' },
    };
    writeFileSync(join(dest, 'package.json'), `${JSON.stringify(manifest, null, 2)}\n`);
    staged.push({ dest, manifest });
    console.log(`staged ${manifest.name}@${manifest.version} in ${relative(root, dest)}`);
  }
  return staged;
}

function pack(staged) {
  return staged.map(({ dest, manifest }) => {
    const [info] = JSON.parse(
      execFileSync(npm, ['pack', '--json', '--pack-destination', out], {
        cwd: dest,
        encoding: 'utf8',
        shell: process.platform === 'win32',
      }),
    );
    return { dest, manifest, tarball: join(out, info.filename), files: info.files.map((f) => f.path) };
  });
}

/** Checks the tarballs as a plugin author would use them: complete, nothing from the
 * repository leaking in, type-checking under `bundler` and `nodenext`, importable by Node. */
function check(packed) {
  const problems = [];
  for (const { manifest, files } of packed) {
    for (const required of ['package.json', 'README.md', 'LICENSE']) {
      if (!files.includes(required)) problems.push(`${manifest.name}: ${required} is missing`);
    }
    for (const target of Object.values(manifest.exports).flatMap((e) => (typeof e === 'string' ? [] : Object.values(e)))) {
      if (!files.includes(target.slice(2))) problems.push(`${manifest.name}: export target ${target} is missing`);
    }
    for (const f of files) {
      if (/^(src|tests|scripts|node_modules)\//.test(f) || f.endsWith('.ts') && !f.endsWith('.d.ts')) {
        problems.push(`${manifest.name}: ${f} should not be published`);
      }
    }
  }

  const consumer = join(out, 'consumer');
  for (const { manifest, tarball } of packed) {
    const dir = join(consumer, 'node_modules', manifest.name);
    mkdirSync(dir, { recursive: true });
    run('tar', ['-xzf', tarball, '-C', dir, '--strip-components=1']);
  }
  writeFileSync(join(consumer, 'package.json'), '{ "name": "consumer", "private": true, "type": "module" }\n');
  writeFileSync(
    join(consumer, 'index.ts'),
    `import type { Methods } from '@kumikit/protocol';
import { PROTOCOL_VERSION } from '@kumikit/protocol';
import type { PluginContext, Slot } from '@kumikit/ui-sdk';
import { SLOTS, tokenVar } from '@kumikit/ui-sdk';
import { connectPanel, type PanelContext } from '@kumikit/ui-sdk/panel';

export const slot: Slot = SLOTS[0];
export const accent: string = tokenVar('accent');
export const version: string = PROTOCOL_VERSION;
export type ThreadList = Methods['thread.list']['result'];
export type Ctx = PluginContext | PanelContext;
export const connect: typeof connectPanel = connectPanel;
`,
  );
  for (const [module, resolution] of [
    ['esnext', 'bundler'],
    ['nodenext', 'nodenext'],
  ]) {
    writeFileSync(
      join(consumer, 'tsconfig.json'),
      JSON.stringify({
        compilerOptions: {
          strict: true,
          noEmit: true,
          skipLibCheck: false,
          target: 'es2022',
          lib: ['es2023', 'dom'],
          module,
          moduleResolution: resolution,
          verbatimModuleSyntax: true,
          types: [],
        },
        files: ['index.ts'],
      }),
    );
    try {
      run(process.execPath, [tsc, '-p', join(consumer, 'tsconfig.json')]);
    } catch {
      problems.push(`the consumer does not type-check with moduleResolution ${resolution}`);
    }
  }
  writeFileSync(
    join(consumer, 'run.mjs'),
    `import { PROTOCOL_VERSION } from '@kumikit/protocol';
import { SDK_VERSION, SLOTS } from '@kumikit/ui-sdk';
import { BRIDGE_VERSION, connectPanel } from '@kumikit/ui-sdk/panel';
if (!PROTOCOL_VERSION || !SDK_VERSION || !SLOTS.length || BRIDGE_VERSION !== 1 || typeof connectPanel !== 'function') {
  throw new Error('unexpected exports');
}
`,
  );
  try {
    run(process.execPath, [join(consumer, 'run.mjs')], { cwd: consumer });
  } catch {
    problems.push('Node cannot import the packages');
  }

  if (problems.length) {
    console.error(`npm packages: ${problems.length} problem(s)\n  ${problems.join('\n  ')}`);
    process.exit(1);
  }
  for (const { manifest, tarball } of packed) {
    console.log(`ok ${manifest.name}@${manifest.version} (${relative(root, tarball)})`);
  }
}

/** True when `name@version` is already on the registry. */
function published(name, version) {
  try {
    const found = execFileSync(npm, ['view', `${name}@${version}`, 'version'], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      shell: process.platform === 'win32',
    });
    return found.trim() === version;
  } catch (e) {
    if (String(e.stderr).includes('E404')) return false;
    throw e;
  }
}

function publish(staged, flags) {
  for (const { dest, manifest } of staged) {
    if (published(manifest.name, manifest.version)) {
      console.log(`${manifest.name}@${manifest.version} is already published; skipped`);
      continue;
    }
    run(npm, ['publish', ...flags], { cwd: dest, shell: process.platform === 'win32' });
  }
}

if (isEntrypoint(process.argv[1], import.meta.url)) {
  const [command = 'build', ...rest] = process.argv.slice(2);
  switch (command) {
    case 'build':
      build();
      break;
    case 'pack':
      for (const { tarball } of pack(build())) console.log(relative(root, tarball));
      break;
    case 'check':
      check(pack(build()));
      break;
    case 'publish':
      publish(build(), rest);
      break;
    default:
      console.error(`unknown command ${command}; use build, pack, check or publish`);
      process.exit(2);
  }
}
