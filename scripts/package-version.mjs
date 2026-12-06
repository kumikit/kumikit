// Package versions for the desktop installers, from a release tag (docs/spec/10-distribution.md,
// Packages and versions).
//
//   node scripts/package-version.mjs tauri-config <tag> <out.json>
//       writes a Tauri config overlay that sets `version`, passed to `tauri build` as a
//       second `--config`
//   node scripts/package-version.mjs deb <tag>
//       prints the Debian package version
//
// Tauri's `.rpm` bundler already writes `0.2.0-nightly.N` as `0.2.0~nightly.N`, and its NSIS
// bundler keeps only the numeric `X.Y.Z` for the Windows version fields. Its `.deb` bundler
// writes the version as is, so the release workflow rewrites it with `debVersion`.
import { writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SEMVER =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/;

/** The semver version of a release tag (`v0.2.0-nightly.20261205` → `0.2.0-nightly.20261205`). */
export function releaseVersion(tag) {
  const version = tag.trim().replace(/^v/, '');
  if (!SEMVER.test(version)) {
    throw new Error(`release tag \`${tag}\` is not v<semver>`);
  }
  return version;
}

/** The Tauri config overlay for a release tag. */
export function tauriConfig(tag) {
  return { version: releaseVersion(tag) };
}

/**
 * The Debian version for a release tag. A pre-release follows `~`, which dpkg sorts before
 * the release (`0.2.0~nightly.20261205` < `0.2.0`); `-` would start a Debian revision and sort
 * after it. Hyphens inside the pre-release become dots, as Tauri does for `.rpm`.
 */
export function debVersion(tag) {
  const match = SEMVER.exec(releaseVersion(tag));
  // releaseVersion checked the pattern.
  const [, major, minor, patch, pre, build] = match;
  let version = `${major}.${minor}.${patch}`;
  if (pre) version += `~${pre.replaceAll('-', '.')}`;
  if (build) version += `+${build.replaceAll('-', '.')}`;
  return version;
}

/** Whether this script is being run directly rather than imported. */
export function isEntrypoint(argv1, moduleUrl, windows = process.platform === 'win32') {
  if (!argv1) return false;
  const resolve = windows ? path.win32.resolve : path.posix.resolve;
  const self = resolve(fileURLToPath(moduleUrl, { windows }));
  const entry = resolve(argv1);
  return windows ? entry.toLowerCase() === self.toLowerCase() : entry === self;
}

if (isEntrypoint(process.argv[1], import.meta.url)) {
  const [command, tag, out] = process.argv.slice(2);
  if (command === 'tauri-config' && tag && out) {
    writeFileSync(out, `${JSON.stringify(tauriConfig(tag), null, 2)}\n`);
    console.log(`wrote ${out}: version ${releaseVersion(tag)}`);
  } else if (command === 'deb' && tag) {
    console.log(debVersion(tag));
  } else {
    console.error('usage: node scripts/package-version.mjs tauri-config <tag> <out.json> | deb <tag>');
    process.exit(2);
  }
}
