import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';

import { addExtensions } from './npm-packages.mjs';

const dir = mkdtempSync(join(tmpdir(), 'kk-npm-'));
mkdirSync(join(dir, 'folder'));
writeFileSync(join(dir, 'file.ts'), '');
afterAll(() => rmSync(dir, { recursive: true, force: true }));

describe('addExtensions', () => {
  it('adds .js to relative imports and exports', () => {
    const code = [
      "import type { A } from './file';",
      'export * from "./methods";',
      "export type * from '../up/Thing';",
      "import './side-effect';",
      "const m = await import('./lazy');",
    ].join('\n');
    expect(addExtensions(code, dir)).toBe(
      [
        "import type { A } from './file.js';",
        'export * from "./methods.js";',
        "export type * from '../up/Thing.js';",
        "import './side-effect.js';",
        "const m = await import('./lazy.js');",
      ].join('\n'),
    );
  });

  it('points a directory import at its index', () => {
    expect(addExtensions("export * from './folder';", dir)).toBe("export * from './folder/index.js';");
  });

  it('leaves packages and explicit extensions alone', () => {
    const code = [
      "import type { E } from '@kumikit/protocol';",
      "import { x } from './done.js';",
      "import data from './data.json';",
    ].join('\n');
    expect(addExtensions(code, dir)).toBe(code);
  });
});
