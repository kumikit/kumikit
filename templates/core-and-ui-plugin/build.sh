#!/bin/sh
# Builds the core component and the panel, and packs both into .kkp files, signed if
# KUMIKIT_KEY names your private key file. Run `npm install` in ui/ first.
set -eu
cd "$(dirname "$0")"
pack() {
  id=$(sed -n 's/^id = "\(.*\)"/\1/p' "$1/plugin.toml")
  version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$1/plugin.toml")
  if [ -n "${KUMIKIT_KEY:-}" ]; then
    kumikit plugin pack "$1" -o "$id-$version.kkp" --key "$KUMIKIT_KEY"
  else
    kumikit plugin pack "$1" -o "$id-$version.kkp"
  fi
}
(cd core && cargo build --release --target wasm32-wasip2)
cp "${CARGO_TARGET_DIR:-core/target}/wasm32-wasip2/release/my_files.wasm" core/package/plugin.wasm
pack core/package
(cd ui && npx vite build --logLevel warn)
pack ui/package
