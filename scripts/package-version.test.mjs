import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import { debVersion, isEntrypoint, releaseVersion, tauriConfig } from './package-version.mjs';

const SCRIPT_PATH = fileURLToPath(new URL('./package-version.mjs', import.meta.url));

describe('the release version', () => {
  it('drops the tag prefix', () => {
    expect(releaseVersion('v0.2.0')).toBe('0.2.0');
    expect(releaseVersion('v0.2.0-nightly.20261205')).toBe('0.2.0-nightly.20261205');
    expect(tauriConfig('v0.1.0-m10.4')).toEqual({ version: '0.1.0-m10.4' });
  });

  it('refuses a tag that is not a version', () => {
    expect(() => releaseVersion('nightly')).toThrow(/not v<semver>/);
    expect(() => releaseVersion('v0.2')).toThrow(/not v<semver>/);
    expect(() => releaseVersion('v0.2.0-')).toThrow(/not v<semver>/);
  });
});

describe('the Debian version', () => {
  it('keeps a stable version', () => {
    expect(debVersion('v0.2.0')).toBe('0.2.0');
    expect(debVersion('v1.10.3')).toBe('1.10.3');
  });

  it('puts a pre-release after a tilde so it sorts before the release', () => {
    expect(debVersion('v0.2.0-nightly.20261205')).toBe('0.2.0~nightly.20261205');
    expect(debVersion('v0.1.0-m10.4')).toBe('0.1.0~m10.4');
  });

  it('leaves no hyphen, which dpkg would read as a revision', () => {
    expect(debVersion('v1.0.0-rc-1')).toBe('1.0.0~rc.1');
    expect(debVersion('v1.0.0-rc.1+build-7')).toBe('1.0.0~rc.1+build.7');
  });
});

describe('the CLI entrypoint', () => {
  it('matches Windows file URLs with drive letters', () => {
    const url = 'file:///D:/a/kumikit/kumikit/scripts/package-version.mjs';
    expect(isEntrypoint('D:\\a\\kumikit\\kumikit\\scripts\\package-version.mjs', url, true)).toBe(true);
    expect(isEntrypoint('d:/a/kumikit/kumikit/scripts/package-version.mjs', url, true)).toBe(true);
    expect(isEntrypoint('D:\\a\\kumikit\\kumikit\\scripts\\other.mjs', url, true)).toBe(false);
  });

  it('matches POSIX file URLs and decodes spaces', () => {
    const url = 'file:///home/user/my%20repo/scripts/package-version.mjs';
    expect(isEntrypoint('/home/user/my repo/scripts/package-version.mjs', url, false)).toBe(true);
    expect(isEntrypoint('/home/user/my repo/scripts/other.mjs', url, false)).toBe(false);
    expect(isEntrypoint(undefined, url, false)).toBe(false);
  });

  it('writes the Tauri version config overlay when invoked as a script', () => {
    const dir = mkdtempSync(join(tmpdir(), 'kumikit-pkg-ver-'));
    try {
      const out = join(dir, 'tauri.version.conf.json');
      const stdout = execFileSync(process.execPath, [SCRIPT_PATH, 'tauri-config', 'v0.0.0-ci.145', out], {
        encoding: 'utf8',
      });
      expect(stdout.trim()).toBe(`wrote ${out}: version 0.0.0-ci.145`);
      expect(JSON.parse(readFileSync(out, 'utf8'))).toEqual({ version: '0.0.0-ci.145' });
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
