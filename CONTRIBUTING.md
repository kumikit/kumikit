# Contributing to Kumikit

Thanks for helping. This page covers how work is tracked, how a change gets merged, and
how releases are made. The rules for the code itself are in [AGENTS.md](AGENTS.md); they
apply to people and coding agents alike.

## Where things live

| What | Where |
|---|---|
| Bugs, features, tasks | [Issues](https://github.com/kumikit/kumikit/issues) |
| What is planned and when | [Milestones](https://github.com/kumikit/kumikit/milestones) and the [project board](https://github.com/orgs/kumikit/projects/1) |
| Questions and ideas that are not yet tasks | [Discussions](https://github.com/kumikit/kumikit/discussions) |
| How the system behaves | [docs/spec/](docs/spec/README.md), the source of truth |
| Why it is built this way | [docs/decisions/](docs/decisions/README.md) (ADRs) |
| How to build it | [docs/building.md](docs/building.md) |

The workflow is recorded in [ADR 0045](docs/decisions/0045-github-issues-and-milestones.md),
the release channels in [ADR 0044](docs/decisions/0044-release-channels.md).

## Picking something to work on

- Look for [`good first issue`](https://github.com/kumikit/kumikit/labels/good%20first%20issue)
  and [`help wanted`](https://github.com/kumikit/kumikit/labels/help%20wanted).
- Comment on the issue before you start so two people do not do the same work. A
  maintainer assigns it to you.
- For something new, open an issue first. Small fixes (typos, broken links, unclear
  wording) can go straight to a pull request.
- New plugins do not belong in this repository unless they are part of the preinstalled
  set; publish them through the registry ([distribution](docs/spec/10-distribution.md)).

## Issues

Use the forms: **Bug**, **Feature** or **Design**.

- A **design** issue is for anything that would need an ADR: a new technology, a change to
  a published interface (protocol, WIT, UI SDK, manifest, tokens), or an exception to a rule
  in AGENTS.md. Discuss it there; the pull request that implements the decision adds the
  ADR.
- Work that spans several files or steps keeps its plan as a checklist in the issue body.
  Tick it off as you go; it is the handoff if someone else continues. Bigger work is a
  parent issue with sub-issues.

### Labels

| Group | Labels |
|---|---|
| Type | `type: bug`, `type: feature`, `type: docs`, `type: chore`, `type: design` |
| Area | `area: protocol`, `area: kernel`, `area: plugin-host`, `area: providers`, `area: client`, `area: ui-sdk`, `area: themes`, `area: distribution`, `area: security`, `area: ci` |
| Status | `status: triage`, `status: needs-design`, `status: ready`, `status: blocked` |
| Other | `good first issue`, `help wanted`, `breaking`, `public-api`, `backport: stable` |

New issues start in `status: triage`. A maintainer adds the type, area and milestone, then
moves the issue to `status: ready`.

## Pull requests

1. Branch from `main` (`feat/short-name`, `fix/short-name`, …), or fork.
2. Make one focused change. It ships with tests, and updates the spec when behavior
   changes ([AGENTS.md → How to work](AGENTS.md#how-to-work)).
3. Run the checks that apply. The usual ones:
   ```sh
   sh scripts/check-docs.sh
   # the core workspace (root)
   cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   # the client workspace (the desktop shell), after the core is built
   (cd crates/kumikit-shell && cargo fmt --all --check &&
     cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace)
   npm run check && npm test
   ```
   [AGENTS.md → Verify](AGENTS.md#verify) has the full list, including the end-to-end and
   footprint checks; [Building from source](docs/building.md#tests) has the setup they need.
4. Open the pull request with `Closes #N` in the description.
5. Give it a [conventional commit](https://www.conventionalcommits.org) title, such as
   `feat: add a nightly update channel` or `fix(shell): keep the window size on restore`.
   CI checks it. The pull request is squash-merged, so the title becomes the commit
   message on `main` and a line in the release notes.

`main` only takes changes through pull requests, and the **CI ok** check must pass.
CODEOWNERS asks a maintainer to review changes to published interfaces.

If a fix should also go to the current stable release, add the `backport: stable` label.

Using a coding agent is welcome; you are responsible for what it wrote, so review it and
run the checks.

## Releases

The core and the desktop app are released separately, each on its own train
([ADR 0053](docs/decisions/0053-core-and-client-release-independently.md),
[10-distribution](docs/spec/10-distribution.md#release-channels)). A core fix ships
without new installers; a desktop release bundles a core it names, the **seed core**, which
is installed on first run only.

| | Core | Desktop |
|---|---|---|
| Tag | `vX.Y.Z` | `desktop-vX.Y.Z` |
| Workflow | [release-core.yml](.github/workflows/release-core.yml) | [release-desktop.yml](.github/workflows/release-desktop.yml) |
| Builds | `kumikit` archives, the protocol schema, the conformance kit, the SDKs | installers, with the seed core inside |

Each train has two channels ([ADR 0044](docs/decisions/0044-release-channels.md)):

- **Nightly**: built from `main` every day that the train's sources changed and CI passed,
  as `vX.Y.0-nightly.YYYYMMDD` (core) or `desktop-vX.Y.0-nightly.YYYYMMDD` (desktop),
  appending `.1`, `.2`, … when another nightly is cut the same UTC day,
  where `X.Y` is the next minor version after that train's latest stable release.
  [scripts/release-sources.sh](scripts/release-sources.sh) lists which paths belong to
  which train. A desktop nightly seeds the newest core nightly. The
  [Nightly workflow](.github/workflows/nightly.yml) does this; it can also be started by
  hand, with `force` to build both trains.
- **Stable**: `X.Y.Z`, cut from a release branch a few times a year.

Both trains merge their entry into the same signed `release.json` per channel, on the
`release-manifest` branch; a core release keeps the desktop entry and the other way round.

`main` has to be releasable every day: land unfinished features switched off.

### Cutting a stable core release (maintainers)

When the milestone for `X.Y` is done and recent nightlies have no open release-blocking
bugs:

```sh
git switch main && git pull
git switch -c release/X.Y
git push origin release/X.Y
git tag -s vX.Y.0 -m "Kumikit core vX.Y.0"
git push origin vX.Y.0
```

The tag starts release-core.yml, which builds, signs and publishes the core, publishes
the SDKs, and moves the core entry of the stable manifest to it. Installed cores offer
the update (`kumikit update`, or **Settings → About** for the core a window is connected
to). No installer is built. The next core nightly is automatically `X.(Y+1).0-nightly.*`.

### Cutting a stable desktop release (maintainers)

1. Choose the seed core: a published stable core release that speaks this desktop's
   protocol (usually the newest). Set it in
   [crates/kumikit-shell/seed-core.toml](crates/kumikit-shell/seed-core.toml) through a
   pull request, on `main` and on the release branch.
2. Tag the release branch (the desktop uses the same `release/X.Y` branches; create one
   as above if the core has none for `X.Y`):
   ```sh
   git switch release/X.Y && git pull
   git tag -s desktop-vX.Y.0 -m "Kumikit desktop vX.Y.0"
   git push origin desktop-vX.Y.0
   ```

The tag starts release-desktop.yml. It downloads the seed core's release, checks its
signature, protocol and checksums, bundles it into the installers, publishes them as the
repository's latest release, and moves the desktop entry of the stable manifest to it.

A release that changes the protocol needs both: first the core (so the seed exists), then
the desktop that seeds it.

### Patch releases

1. Merge the fix into `main` as usual, with the `backport: stable` label.
2. Cherry-pick it onto the release branch through a pull request:
   ```sh
   git switch -c backport/short-name origin/release/X.Y
   git cherry-pick -x <commit on main>
   ```
3. Once the backports are merged, tag `vX.Y.Z` (a core fix) or `desktop-vX.Y.Z` (a
   desktop fix) on `release/X.Y` and push the tag. A core patch does not need a desktop
   release: installed cores update themselves, and a new desktop install seeds the older
   core and then offers the update. Bump `seed-core.toml` in the next desktop release.

### Publishing the SDKs

Stable releases also publish the plugin SDKs: the crates `kumikit-plugin`
and `kumikit-provider` on crates.io, and `@kumikit/protocol` and
`@kumikit/ui-sdk` on npm ([ADR 0048](docs/decisions/0048-publishing-the-plugin-sdks.md)).
The core release workflow's `publish-sdks` job publishes each package whose version is not on
its registry yet and skips the rest, so **bump an SDK's version in the change that
changes it** (`version` in `sdk/*/Cargo.toml`, `version` in `web/sdk/package.json`;
`@kumikit/protocol` follows the protocol version by itself).

Check the packages locally with:

```sh
cargo package --locked -p kumikit-plugin -p kumikit-provider
node scripts/npm-packages.mjs check
```

One-time setup, before the first release that publishes them (maintainers):

1. Create the `kumikit` organization on npm.
2. Publish each package once by hand, from a clean checkout of the release tag:
   `sh scripts/publish-crates.sh` with a crates.io token in `CARGO_REGISTRY_TOKEN`, and
   `node scripts/npm-packages.mjs publish` logged in to npm.
3. On crates.io and npm, add `kumikit/kumikit` with the workflow `release-core.yml` as a
   trusted publisher of each package.
4. Set the repository variable `PUBLISH_SDKS` to `true`. Until then the job is skipped.

## License

By contributing you agree that your contribution is licensed under the
[MIT License](LICENSE).

## Security

Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md), not in
public issues.
