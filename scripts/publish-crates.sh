#!/bin/sh
# Publishes each Rust SDK crate whose version is not on crates.io yet, dependencies first
# (docs/spec/04-plugin-host.md#rust-sdk). The release workflow runs it on stable tags with
# a token from crates.io trusted publishing in CARGO_REGISTRY_TOKEN. Extra arguments go to
# `cargo publish` (for example `--dry-run`).
set -eu
for entry in kumikit-plugin:sdk/rust kumikit-provider:sdk/rust-provider kumikit-tool:sdk/rust-tool; do
  name=${entry%%:*}
  version=$(sed -n 's/^version = "\(.*\)"/\1/p' "${entry#*:}/Cargo.toml")
  status=$(curl -s -o /dev/null -w '%{http_code}' -A 'kumikit-release (https://github.com/kumikit/kumikit)' \
    "https://crates.io/api/v1/crates/$name/$version")
  case "$status" in
    200) echo "$name $version is already published; skipped" ;;
    404) cargo publish --locked -p "$name" "$@" ;;
    *) echo "crates.io answered $status for $name $version" >&2; exit 1 ;;
  esac
done
