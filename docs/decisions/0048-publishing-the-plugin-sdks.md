# 0048 — Publishing the plugin SDKs as 0.x packages

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

A third-party plugin author needs the SDKs: `kumikit-plugin`, `kumikit-provider` and
`kumikit-tool` for core plugins in Rust, and `@kumikit/ui-sdk` (with `@kumikit/protocol`,
its types) for UI plugins. Until now none was published. The Rust templates took the
crates from the Kumikit repository through an unpinned `git` dependency, and the UI
templates needed a Kumikit checkout (`KUMIKIT_UI_SDK=/path/to/kumikit/web/sdk`). This is
the first step of the plugin authoring workflow (#50, #51).

Three things stood in the way:

- The SDK crates read their WIT files from `../../wit/`, outside the crate, so
  `cargo package` could not include them.
- The npm packages point at their TypeScript sources (`./src/index.ts`), with
  extensionless relative imports. That suits the workspace's bundlers, but not Node or a
  `nodenext` TypeScript project.
- `@kumikit/protocol` was stuck at `0.1.0` (the crate version) while the protocol moved
  to 0.20, so its version said nothing about its types.

The interfaces are still `0.x` and freeze at 1.0
([ADR 0020](0020-interface-freeze-after-m5.md)). Waiting for 1.0 would keep authors on a
checkout until then. Publishing `0.x` versions now, with semver, lets them start and still
leaves room to change.

## Decision

1. **Publish `0.x` versions now.** The Rust SDK crates go to crates.io and the two npm
   packages to npm. Semver applies as usual for `0.x`: a change that can break a plugin
   bumps the minor version (`0.1.x` → `0.2.0`); an additive change bumps the patch.
2. **Each SDK crate has its own version**, independent of the application version and
   of the other crates (starting at `0.1.0`). Each crate carries copies of the WIT
   packages its bindings use, in its own `wit/` folder. A test in `kumikit-plugin-host`
   fails when a copy differs from `wit/`, when a used package is missing, or when an
   unused one is left; `KUMIKIT_BLESS=1` rewrites the copies. Published WIT never changes
   ([`wit/PUBLISHED`](../../wit/PUBLISHED)), so copies only change when an SDK starts
   using a new WIT version.
3. **`@kumikit/protocol`'s version follows the protocol version**: protocol `0.20` is
   package `0.20.0`. It is generated with the types, so a protocol change always comes
   with a new package version. `@kumikit/ui-sdk` keeps its own version
   ([ADR 0014](0014-ui-sdk-versioning.md)) and, when published, depends on
   `^<protocol package version>`. Inside the repository, workspace packages depend on
   `@kumikit/protocol` as `*`, so a protocol bump does not touch them.
4. **The published npm packages are built, not the source folders.** The workspace
   packages keep their TypeScript entry points and `"private": true`, so a source folder
   cannot be published by mistake. `scripts/npm-packages.mjs` compiles each package into
   `target/npm/<name>/` (`.js` plus `.d.ts`, relative imports with `.js` extensions,
   `exports` with `types`, `files`) and checks the packed tarballs in a fresh consumer:
   type-checking with `bundler` and `nodenext` resolution, and importing in Node.
5. **Packages are published by the release workflow, with stable releases only**, after
   the GitHub release exists. Every package whose version is not on its registry yet is
   published; the others are skipped. Authentication uses trusted publishing (OIDC) on
   crates.io and npm, so no token is stored in the repository. The job is off until the
   repository variable `PUBLISH_SDKS` is `true`, because the first publish of each
   package and the trusted-publisher setup are manual.
6. **The templates use the published packages** (`kumikit-provider = "0.1"`,
   `"@kumikit/ui-sdk": "^0.1.13"`). `scripts/check-templates.sh` builds them against the
   packages made from the checkout: the `.crate` files through `[patch.crates-io]`, and
   the npm tarballs unpacked into the template's `node_modules`.

## Consequences

- Authors build plugins with `cargo` and `npm` alone, without a checkout.
- Changing an SDK means bumping its version in the same change. A change without a bump
  is not published: the release skips versions that already exist.
- A pull request that touches the SDKs runs CI's `sdk-packages` job, which packages the
  crates (building them from their `.crate` contents) and checks the npm tarballs.
- Maintainers create the `kumikit` npm organization, publish each package once by hand,
  configure trusted publishing for `release.yml`, and then set `PUBLISH_SDKS`
  ([CONTRIBUTING](../../CONTRIBUTING.md#publishing-the-sdks)).
- The official registry still accepts only early publishers until 1.0
  ([ADR 0020](0020-interface-freeze-after-m5.md)); this decision does not change that.
