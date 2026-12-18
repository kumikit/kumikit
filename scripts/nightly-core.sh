#!/bin/sh
# The latest nightly core, for client jobs that would otherwise build the core only to test
# against it (ADR 0053). CI uses it on pull requests; it needs `git` and an authenticated
# `gh` (GH_TOKEN).
#
#   sh scripts/nightly-core.sh tag
#     Prints the latest nightly tag whose core sources are the same as HEAD's, or nothing
#     when there is no nightly or the core changed since it (then build the core).
#   sh scripts/nightly-core.sh fetch <tag> <dir>
#     Downloads that nightly's `kumikit` CLI archive for this machine, checks it against the
#     release's SHA256SUMS.txt and puts the `kumikit` binary in <dir>.
set -eu

# Everything the `kumikit` binary is built from: the core workspace and what its crates
# embed or read at build time. A change outside these cannot change the core.
core_sources() {
  git diff --quiet "$1" HEAD -- \
    Cargo.toml Cargo.lock rust-toolchain.toml .cargo \
    crates ':(exclude)crates/kumikit-shell' \
    sdk wit contracts docs/plugin-authoring templates themes web/sdk \
    plugins ':(exclude,glob)plugins/ui-*'
}

case "${1:-}" in
  tag)
    tag=$(gh release list --limit 50 --json tagName \
      --jq '[.[].tagName | select(test("^v[0-9]+\\.[0-9]+\\.[0-9]+-nightly\\."))][0] // ""')
    if [ -z "$tag" ]; then
      echo "no nightly release; the core is built" >&2
      exit 0
    fi
    git fetch --quiet --depth 1 origin "refs/tags/$tag:refs/tags/$tag"
    if core_sources "$tag"; then
      echo "$tag"
    else
      echo "the core changed since $tag; the core is built" >&2
    fi
    ;;
  fetch)
    [ $# -eq 3 ] || { echo "usage: sh scripts/nightly-core.sh fetch <tag> <dir>" >&2; exit 2; }
    tag=$2
    mkdir -p "$3"
    dir=$(cd "$3" && pwd)
    triple=$(rustc -vV | sed -n 's/^host: //p')
    case "$triple" in
      *windows*) archive="kumikit-$tag-$triple.zip" bin=kumikit.exe ;;
      *) archive="kumikit-$tag-$triple.tar.gz" bin=kumikit ;;
    esac
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    gh release download "$tag" --pattern "$archive" --pattern SHA256SUMS.txt --dir "$work"
    (cd "$work" && grep " \*\{0,1\}$archive\$" SHA256SUMS.txt | sha256sum -c -)
    mkdir "$work/x"
    case "$archive" in
      *.zip) 7z x -o"$work/x" "$work/$archive" >/dev/null ;;
      *) tar -xzf "$work/$archive" -C "$work/x" ;;
    esac
    cp "$work/x/$bin" "$dir/$bin"
    chmod +x "$dir/$bin"
    "$dir/$bin" --version
    ;;
  *)
    echo "usage: sh scripts/nightly-core.sh tag | fetch <tag> <dir>" >&2
    exit 2
    ;;
esac
