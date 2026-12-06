# 0046 — Moving back from nightly to stable

- **Status:** Accepted
- **Date:** 2026-12-06

## Context

[ADR 0044](0044-release-channels.md) lets a nightly user follow the stable channel, but
Kumikit never downgrades: the user keeps the nightly until stable has a newer release. After
a bad nightly, some users want stable back at once.

Installing an older release is safe only if its core can read the data. The kernel's
migrations are forward-only and the schema version is in `PRAGMA user_version`
([03](../spec/03-kernel.md#storage)); a core refuses data with a newer version. A nightly may
have migrated the data past what stable reads, and then the stable core would refuse to start
after the downgrade.

Options considered:

- **Warn only.** Always allow the downgrade after a warning; if the data is too new, the stable
  core refuses to start and the user goes back to nightly. Simple, but it leaves the user with
  an app that does not start, which they find out only after installing.
- **Back up and restore the data.** Copy the data before migrating, restore on downgrade. Loses
  everything done since the backup, and doubles the data on disk.
- **Check before installing.** The release says which data schema it reads, the running core
  says which schema its data has, and the client refuses a downgrade the data does not allow.
  Chosen.

## Decision

1. **The release says what it reads.** The signed release manifest gains an optional
   `dataSchema`: the schema version its core reads and writes. `kumikit-registry
   release-manifest` stamps it from the kernel's migrations, built from the release's commit.
   The manifest stays format 1; manifests without it (before this) allow no downgrade.
2. **The core says what it has.** `core.hello`'s `CoreInfo` gains an optional `dataSchema`
   (protocol 0.19). The CLI reads the schema of the data directory's database directly.
3. **Only nightly → older stable, only on request, only when the data allows.** A nightly
   build moves back to the stable release just checked when that release is older, and its
   `dataSchema` is at least the data's. Nothing does it automatically: Settings → About offers
   **Install stable now** (with a warning) and `kumikit update --channel stable
   --allow-downgrade` does it from the CLI. Otherwise the user sees why not.
4. **A core that cannot start says why.** `kumikit serve` prints `error <message>` on stdout
   instead of `ready` when startup fails, and the desktop app shows it. The error for newer
   data names the data directory and what to do.

## Consequences

- A user can leave a bad nightly for stable at once whenever stable reads the data, which is
  most of the time: schema changes are rare.
- After a nightly migrates the data forward, there is no way back to stable until a stable
  release reads that schema. This is shown before anything is installed.
- `v0.1.0` and other releases from before this have no `dataSchema`, so the first stable
  release a nightly can move back to is the next one.
- Data outside the database (client settings, plugin data) is not versioned; an older release
  ignores what it does not know. The About warning says so.
- [10-distribution](../spec/10-distribution.md#application-updates),
  [02-protocol](../spec/02-protocol.md) and [06-client](../spec/06-client.md#about) describe it.
