#!/bin/sh
# Merges a release's own signed release.json into its channel's manifest on the
# `release-manifest` branch and pushes it (docs/spec/10-distribution.md#release-channels,
# ADR 0053). The channel's manifest keeps the other product's latest release: a core
# release leaves the desktop entry alone and the other way round.
#
#   sh scripts/publish-manifest.sh <kumikit-registry> <release.json> <version>
#
# Needs KUMIKIT_SIGNING_KEY (the merge re-signs the manifest), GH_TOKEN and
# GITHUB_REPOSITORY. Stable versions (X.Y.Z) update release.json at the branch root,
# nightlies (X.Y.Z-nightly.N) nightly/release.json; other pre-releases publish nothing.
set -eu
[ $# -eq 3 ] || { echo "usage: sh scripts/publish-manifest.sh <kumikit-registry> <release.json> <version>" >&2; exit 2; }
tool=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
release=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
version=$3
case "$version" in
  [0-9]*.[0-9]*.[0-9]*-nightly.*) dir=nightly ;;
  [0-9]*.[0-9]*.[0-9]*-*) echo "No channel for $version; manifest branch unchanged"; exit 0 ;;
  [0-9]*.[0-9]*.[0-9]*) dir=. ;;
  *) echo "unexpected version $version" >&2; exit 1 ;;
esac
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
remote="https://x-access-token:${GH_TOKEN}@github.com/${GITHUB_REPOSITORY}.git"
for attempt in 1 2 3 4 5; do
  rm -rf "$work/m"
  git clone --quiet --depth 1 --branch release-manifest "$remote" "$work/m"
  (
    cd "$work/m"
    git config user.name "github-actions[bot]"
    git config user.email "41898282+github-actions[bot]@users.noreply.github.com"
    mkdir -p "$dir"
    "$tool" release-merge --base "$dir/release.json" --release "$release" --out-dir "$dir"
    git add "$dir/release.json" "$dir/release.json.sig"
    if git diff --cached --quiet; then
      echo "Manifest already published"
      exit 0
    fi
    git commit --quiet -m "chore: publish signed release manifest for $version"
    git push --quiet origin release-manifest
  ) && exit 0
  echo "Push raced another release; retrying ($attempt)"
  sleep $((attempt * 5))
done
echo "::error::Could not publish the release manifest"
exit 1
