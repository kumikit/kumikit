#!/bin/sh
# Gives the Linux packages Tauri built in <bundle dir> the Debian/RPM form of the release
# version of <tag>, and checks both (docs/spec/10-distribution.md, Packages and versions).
#
#   sh scripts/set-package-versions.sh <tag> <bundle dir>
#
# Tauri writes the .deb version as is, and dpkg reads `0.2.0-nightly.N` as revision
# `nightly.N` of 0.2.0, so newer than 0.2.0. This rewrites it as `0.2.0~nightly.N`. Tauri
# already writes the pre-release of an .rpm after `~`. Needs dpkg-deb, rpm and node.
set -eu

tag=$1
bundle=$2
want=$(node "$(dirname "$0")/package-version.mjs" deb "$tag")

found=
for deb in "$bundle"/deb/*.deb; do
  [ -e "$deb" ] || continue
  found=1
  work=$(mktemp -d)
  dpkg-deb -R "$deb" "$work/pkg"
  sed -i "s/^Version: .*/Version: ${want}/" "$work/pkg/DEBIAN/control"
  dpkg-deb --root-owner-group -b "$work/pkg" "$deb" >/dev/null
  rm -rf "$work"
  got=$(dpkg-deb -f "$deb" Version)
  if [ "$got" != "$want" ]; then
    echo "error: $deb has version $got, expected $want" >&2
    exit 1
  fi
done

for rpm_file in "$bundle"/rpm/*.rpm; do
  [ -e "$rpm_file" ] || continue
  found=1
  got=$(rpm -qp --queryformat '%{VERSION}' "$rpm_file")
  if [ "$got" != "$want" ]; then
    echo "error: $rpm_file has version $got, expected $want" >&2
    exit 1
  fi
done

if [ -z "$found" ]; then
  echo "error: no .deb or .rpm under $bundle" >&2
  exit 1
fi
echo "Linux package version: $want"
