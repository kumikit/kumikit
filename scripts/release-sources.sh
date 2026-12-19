#!/bin/sh
# What each release train is built from (ADR 0053), so a nightly builds only the side that
# changed and client CI can reuse a nightly core.
#
#   sh scripts/release-sources.sh changed core|desktop <tag>
#     Prints `changed` when that side's sources differ between <tag> and HEAD, else
#     `unchanged`. <tag> must be fetched.
set -eu

# Everything the `kumikit` binary and its archive are built from: the core workspace and
# what its crates embed or read at build time.
core_paths() {
  set -- Cargo.toml Cargo.lock rust-toolchain.toml .cargo \
    crates ':(exclude)crates/kumikit-shell' \
    sdk wit contracts docs/plugin-authoring templates themes web/sdk \
    plugins ':(exclude,glob)plugins/ui-*' \
    scripts/core-plugins.mjs
  printf '%s\n' "$@"
}

# Everything the desktop installers are built from, besides the seed core they bundle: the
# client workspace, the crates it shares with the core (the protocol among them), the UI
# and the packaging scripts.
desktop_paths() {
  set -- rust-toolchain.toml .cargo \
    crates/kumikit-shell crates/kumikit-protocol crates/kumikit-assets \
    crates/kumikit-package crates/kumikit-registry \
    web themes plugins/ui-* package.json package-lock.json tsconfig.base.json \
    scripts/bundle.mjs scripts/repack-appimage.mjs scripts/smoke-appimage.sh \
    scripts/package-version.mjs scripts/set-package-versions.sh scripts/check-installer-size.mjs
  printf '%s\n' "$@"
}

case "${1:-}" in
  changed)
    [ $# -eq 3 ] || { echo "usage: sh scripts/release-sources.sh changed core|desktop <tag>" >&2; exit 2; }
    case "$2" in
      core) paths=$(core_paths) ;;
      desktop) paths=$(desktop_paths) ;;
      *) echo "unknown side $2 (core or desktop)" >&2; exit 2 ;;
    esac
    # shellcheck disable=SC2086 # one path per word; none has spaces
    if git diff --quiet "$3" HEAD -- $paths; then
      echo unchanged
    else
      echo changed
    fi
    ;;
  *)
    echo "usage: sh scripts/release-sources.sh changed core|desktop <tag>" >&2
    exit 2
    ;;
esac
