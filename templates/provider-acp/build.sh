#!/bin/sh
# Packs package/ into a .kkp, signed if KUMIKIT_KEY names your private key file (make one
# with `kumikit plugin keygen`; never commit it). There is nothing to compile.
set -eu
cd "$(dirname "$0")"
id=$(sed -n 's/^id = "\(.*\)"/\1/p' package/plugin.toml)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' package/plugin.toml)
if [ -n "${KUMIKIT_KEY:-}" ]; then
  kumikit plugin pack package -o "$id-$version.kkp" --key "$KUMIKIT_KEY"
else
  kumikit plugin pack package -o "$id-$version.kkp"
fi
