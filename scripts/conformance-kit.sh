#!/bin/sh
# Stages the client conformance kit (docs/conformance-kit.md) into <out dir>, from the
# repository root:
#   sh scripts/conformance-kit.sh <test-hooks kumikit> <fake-acp-agent> <core-plugins dir> <out dir>
# The release (release-core.yml) runs it per target and packs <out dir>. With KK_SMOKE=1 it then
# runs the kit's example client against the kit's core (needs python3).
set -eu
[ $# -eq 4 ] || { echo "usage: sh scripts/conformance-kit.sh <kumikit> <fake-acp-agent> <core-plugins dir> <out dir>" >&2; exit 2; }
kumikit=$1 agent=$2 plugins=$3 out=$4
fixtures=crates/kumikit-protocol/tests/fixtures

mkdir -p "$out/bin" "$out/core-plugins" "$out/protocol/fixtures" "$out/transcripts" "$out/examples"
cp "$kumikit" "$agent" "$out/bin/"
cp "$plugins"/*.kkp "$out/core-plugins/"
cp web/protocol/protocol.schema.json "$out/protocol/"
cp -r "$fixtures/methods" "$fixtures/events" "$fixtures/notifications" "$out/protocol/fixtures/"
cp plugins/provider-acp/tests/transcripts/*.jsonl "$out/transcripts/"
cp scripts/conformance-kit/hello.py "$out/examples/"
cp docs/conformance-kit.md "$out/README.md"
cp LICENSE "$out/"

"$out/bin/$(basename "$kumikit")" --version
if [ "${KK_SMOKE:-0}" = "1" ]; then
  python3 "$out/examples/hello.py" "$out"
fi
