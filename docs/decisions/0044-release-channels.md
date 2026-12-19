# 0044 — Stable and nightly release channels

- **Status:** Accepted; partly superseded by [0053](0053-core-and-client-release-independently.md)
- **Date:** 2026-12-06

## Context

Until `v0.1.0` every release was a milestone pre-release (`v0.1.0-m8.1`, `v0.1.0-m10.4`)
tagged by hand from `main`, and every client followed the one signed manifest at the root of
the `release-manifest` branch ([ADR 0031](0031-signed-release-manifest-and-updates.md)).
That gives one speed for everyone: users who want stability get every change as soon as it
is tagged, and people who want to try new work have to wait for the next tag.

Options considered:

- **One channel** (as before). Simple, but stability and speed pull against each other.
- **Three trains** (nightly, beta, stable, as in Rust and Firefox). Gives release candidates
  a soak period, but needs a third manifest, branch juggling and more releases than a small
  team can test.
- **Two channels**: nightly from `main`, stable from release branches. Chosen. Release
  candidates can be added later as a third channel if stable releases need more soak time
  than nightly gives.

## Decision

1. **Channels.** `stable` gets tested releases a few times a year plus patch releases.
   `nightly` gets a build of `main` every day that `main` changed and its CI passed.
2. **Versions.** Stable releases are `X.Y.Z` (tag `vX.Y.Z`). Nightlies are
   `X.Y.0-nightly.YYYYMMDD` (tag `vX.Y.0-nightly.YYYYMMDD`), where `X.Y` is the minor after
   the latest stable release. The version alone tells the channel. Versions order as before
   (ADR 0031), so a series of nightlies sorts by date, `0.2.0` is newer than every
   `0.2.0-nightly.*`, and the next series (`0.3.0-nightly.*`) is newer than `0.2.x`. Older
   `-mN` milestone versions count as stable.
3. **Branches.** A stable release is cut from `main` into `release/X.Y` and tagged `vX.Y.0`
   there. Patch releases (`vX.Y.Z`) come from fixes merged into `main` first and
   cherry-picked into the release branch (`git cherry-pick -x`). There are no release
   candidates.
4. **Manifests.** The signed manifest gains an optional `channel` field (`stable` or
   `nightly`; absent means stable, which keeps manifest format 1). Stable stays at the root
   `release.json` of the `release-manifest` branch, the URL every earlier release checks;
   nightly is at `nightly/release.json`. A client refuses a manifest signed for another
   channel than the one it follows, so a nightly manifest cannot be served as stable. Fetching
   an exact version (SSH remote sync) accepts either channel. One signing key serves both.
5. **Choosing a channel.** A build follows its own channel by default. Settings → About has an
   **Update channel** choice, and `kumikit update --channel stable|nightly` picks one for the
   CLI. There are no downgrades: a nightly user who moves to stable keeps the nightly until
   stable has a newer release (the next stable release always is). A downloaded update from
   the other channel is forgotten.
6. **Publishing.** `release.yml` builds any `v*` tag. A scheduled `nightly.yml` computes the
   version, skips the day when `main` has not changed since the last nightly or its CI has not
   passed, tags `main` and calls `release.yml`. Nightlies are GitHub pre-releases and are never
   marked latest; the 30 newest are kept. Stable releases are marked latest.
7. **Interfaces.** New protocol, WIT, UI SDK and manifest versions may change while they are
   only in nightlies. They become published, under the rules in AGENTS.md, when a stable
   release ships them.

## Consequences

- Users choose between stability and speed; contributors get feedback a day after merging.
- `main` must stay releasable every day: unfinished work lands off by default.
- A nightly older than 30 days cannot sync an SSH remote to its exact version, because its
  release was deleted; updating the client first fixes it.
- Moving from nightly back to stable right away (a real downgrade) is not supported yet. It
  would need the core to refuse data migrated by a newer version first.
- Installer package metadata (`.deb`, `.rpm`) still carries the crate version, not the
  stamped release version.
- [10-distribution](../spec/10-distribution.md#release-channels), [06-client](../spec/06-client.md)
  and the README privacy section describe the channels.
