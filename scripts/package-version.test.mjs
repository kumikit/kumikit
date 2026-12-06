import { describe, expect, it } from 'vitest';

import { debVersion, releaseVersion, tauriConfig } from './package-version.mjs';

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
