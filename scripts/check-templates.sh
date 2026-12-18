#!/bin/sh
# Generates, checks, builds, packs, signs and installs a project from every plugin template
# (templates/), the way an author would, so the templates cannot rot (CI's `templates`
# job). Each project is made with `kumikit plugin init` in target/template-check/ (inside
# the repository, so the UI template finds the workspace's Svelte and Vite) and uses the
# SDK packages built from this checkout exactly as they would be published: the `.crate`
# files from `cargo package` (through `[patch.crates-io]`) and the npm tarballs from
# `scripts/npm-packages.mjs`. A publisher key is made for the run,
# outside the repository, and removed afterwards. Linux and macOS.
set -eu
root=$(pwd)
work="$root/target/template-check"
keys=$(mktemp -d)
core=$(mktemp -d)
cleanup() {
  [ -n "${serve_pid:-}" ] && kill "$serve_pid" 2>/dev/null || true
  rm -rf "$keys" "$core"
}
trap cleanup EXIT
rm -rf "$work"
mkdir -p "$work"
if [ "${KUMIKIT_SKIP_BUILD:-0}" != "1" ]; then
  cargo build -q -p kumikit-core
  cargo build -q --manifest-path crates/kumikit-shell/Cargo.toml -p kumikit-test-client-store
fi
kumikit="$root/target/debug/kumikit"

# The SDK packages, as published.
cargo package -q --no-verify --locked --allow-dirty -p kumikit-plugin -p kumikit-provider
mkdir -p "$work/crates"
patch="[patch.crates-io]"
for c in kumikit-plugin:sdk/rust kumikit-provider:sdk/rust-provider; do
  name=${c%%:*}
  version=$(sed -n 's/^version = "\(.*\)"/\1/p' "${c#*:}/Cargo.toml")
  tar -xzf "$root/target/package/$name-$version.crate" -C "$work/crates"
  patch="$patch
$name = { path = \"$work/crates/$name-$version\" }"
done
use_crates() {
  printf '\n%s\n' "$patch" >> "$1/Cargo.toml"
}
node scripts/npm-packages.mjs pack >/dev/null
use_npm_packages() {
  for p in protocol ui-sdk; do
    mkdir -p "$1/node_modules/@kumikit/$p"
    tar -xzf "$(ls "$root"/target/npm/kumikit-$p-*.tgz)" -C "$1/node_modules/@kumikit/$p" --strip-components=1
  done
}
store="$root/target/debug/client-store"
"$kumikit" plugin keygen --out "$keys/template.key" >/dev/null
key="$keys/template.key"

# Projects are made the way an author makes them: `kumikit plugin init`, then the
# project's own build.sh (which needs `kumikit` on the PATH), then `kumikit plugin check`.
export PATH="$root/target/debug:$PATH"
export KUMIKIT_KEY="$key"
export CARGO_TARGET_DIR="$root/target/template-check-target"
chmod 700 "$core"

echo "== ACP provider (manifest only)"
"$kumikit" plugin init provider-acp my-agent --id yourname.my-agent --dir "$work/acp"
"$kumikit" plugin check "$work/acp/package"
"$work/acp/build.sh"
"$kumikit" plugin verify "$work/acp/yourname.my-agent-0.1.0.kkp"
"$kumikit" plugin add "$work/acp/yourname.my-agent-0.1.0.kkp" --yes --data-dir "$core/data" --socket "$core/s.sock" | tee "$work/acp-add.txt"
grep -q "Enabled yourname.my-agent" "$work/acp-add.txt"

echo "== core plugin (Rust)"
"$kumikit" plugin init core-rust echo --id yourname.echo --dir "$work/core"
grep -q '^kumikit-provider = "' "$work/core/Cargo.toml"
use_crates "$work/core"
(cd "$work/core" && cargo clippy -q --release --target wasm32-wasip2 -- -D warnings)
"$work/core/build.sh"
"$kumikit" plugin check "$work/core/package"
"$kumikit" plugin verify "$work/core/yourname.echo-0.1.0.kkp"
"$kumikit" plugin add "$work/core/yourname.echo-0.1.0.kkp" --yes --data-dir "$core/data" --socket "$core/s.sock" | tee "$work/add.txt"
grep -q "Signed by key" "$work/add.txt"
grep -q "Enabled yourname.echo" "$work/add.txt"
mkdir -p "$core/proj"
"$kumikit" serve --data-dir "$core/data" --socket "$core/s.sock" > "$work/serve.txt" &
serve_pid=$!
i=0; until grep -q '^ready ' "$work/serve.txt"; do i=$((i+1)); [ $i -lt 300 ] || { echo "the core did not start"; exit 1; }; sleep 0.1; done
node scripts/template-turn.mjs "$core/s.sock" "$core/proj" yourname.echo/echo "hello template" "hello template"
kill "$serve_pid"; serve_pid=

echo "== UI plugin (Svelte)"
"$kumikit" plugin init ui-panel panel --id yourname.panel --dir "$work/ui"
use_npm_packages "$work/ui"
"$work/ui/build.sh"
"$kumikit" plugin check "$work/ui/package"
"$store" "$work/client/ui-plugins" "$work/ui/yourname.panel-0.1.0.kkp" | tee "$work/ui.txt"
grep -q "installed yourname.panel 0.1.0 signed" "$work/ui.txt"

echo "== core + UI plugin (Rust + Svelte)"
"$kumikit" plugin init core-and-ui files --id yourname.files --dir "$work/files"
grep -q '^kumikit-plugin = "' "$work/files/core/Cargo.toml"
use_crates "$work/files/core"
use_npm_packages "$work/files/ui"
(cd "$work/files/core" && cargo clippy -q --release --target wasm32-wasip2 -- -D warnings)
"$work/files/build.sh"
"$kumikit" plugin check "$work/files/core/package"
"$kumikit" plugin check "$work/files/ui/package"
"$kumikit" plugin verify "$work/files/yourname.files-0.1.0.kkp"
"$kumikit" plugin add "$work/files/yourname.files-0.1.0.kkp" --yes --data-dir "$core/data" --socket "$core/s.sock" | tee "$work/files-add.txt"
grep -q "Enabled yourname.files" "$work/files-add.txt"
"$store" "$work/client/ui-plugins" "$work/files/yourname.files-ui-0.1.0.kkp" | tee "$work/files-ui.txt"
grep -q "installed yourname.files-ui 0.1.0 signed" "$work/files-ui.txt"

echo "== bundled themes"
"$kumikit" theme check themes --strict
echo "templates ok"
