#!/bin/sh
# Starts the AppImage under Xvfb and checks that it works end to end: the shell installs
# its bundled seed core (and core plugins) for the user and starts that installed core
# only when the UI kernel's JavaScript asks for a connection, so a core that comes up with
# the bundled provider-acp enabled means WebKit loaded and ran the UI, the AppImage's
# resources were found and the seed install worked (ADR 0053). Needs xvfb-run and a
# kumikit binary for the check (any build; it only talks to the core).
# Usage: sh scripts/smoke-appimage.sh <file.AppImage> <kumikit binary>
set -eu
app=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
kumikit=$2
# Fail at once if the core cannot run: otherwise every poll below fails silently and the
# script only reports a timeout.
test -x "$kumikit" || { echo "$kumikit is not executable" >&2; exit 1; }
work=$(mktemp -d /tmp/kkaXXXX)
chmod 700 "$work"
cleanup() {
  [ -n "${pid:-}" ] && kill "$pid" 2>/dev/null || true
  pkill -f "serve --socket $work/s.sock" 2>/dev/null || true
  for _ in $(seq 1 100); do
    pgrep -f "serve --socket $work/s.sock" >/dev/null || break
    sleep 0.1
  done
  rm -rf "$work"
}
trap cleanup EXIT
export KUMIKIT_SOCKET="$work/s.sock" KUMIKIT_CORE_DATA_DIR="$work/core" KUMIKIT_CLIENT_DATA_DIR="$work/client"
# Where the seed core is installed: a bin/ directory, so its plugins go to share/kumikit.
export KUMIKIT_CORE_INSTALL_DIR="$work/bin"
# No FUSE needed: the runtime extracts itself.
export APPIMAGE_EXTRACT_AND_RUN=1
# CLI arguments forward directly to the bundled kumikit binary without needing a display.
"$app" --help | grep -q "Usage: kumikit"
"$app" --version | grep -q "^kumikit "
xvfb-run -a "$app" > "$work/app.log" 2>&1 &
pid=$!
i=0
until "$kumikit" plugin list --socket "$KUMIKIT_SOCKET" --data-dir "$work/none" 2>/dev/null | grep -q "kumikit.provider-acp .* enabled"; do
  i=$((i + 1))
  if [ "$i" -gt 120 ]; then
    echo "the AppImage did not start its core with provider-acp within 60 s; its output:" >&2
    cat "$work/app.log" >&2
    exit 1
  fi
  sleep 0.5
done
# The core runs from its install, with its plugins next to it, not from the AppImage.
test -x "$work/bin/kumikit"
ls "$work/share/kumikit/core-plugins/"*.kkp >/dev/null
"$work/bin/kumikit" --version | grep -q "^kumikit "
# Verify the AppImage CLI itself can also talk to the running core.
"$app" plugin list --socket "$KUMIKIT_SOCKET" --data-dir "$work/none" | grep -q "kumikit.provider-acp .* enabled"
echo "AppImage smoke test ok: the UI connected, the seed core was installed and runs, CLI forwarding works"
