#!/bin/sh
# Runs a heavy command (build, test suite, lint) on half of the physical cores, at low
# priority, so the computer stays usable. Why: docs/agent-reference.md#workspace-and-tooling.
# Usage: sh scripts/limited.sh <command...>
set -eu
[ $# -gt 0 ] || { echo "usage: sh scripts/limited.sh <command...>" >&2; exit 2; }

if command -v taskset >/dev/null && command -v lscpu >/dev/null; then
  # Every hardware thread of the first half of the cores. All child processes inherit the
  # mask, and cargo, rustc, the linker and test runners size their pools by it.
  cpus=$(lscpu -p=CPU,CORE | awk -F, '
    /^#/ { next }
    !($2 in seen) { seen[$2] = ++cores }
    { cpu[++n] = $1; core[n] = seen[$2] }
    END {
      half = int((cores + 1) / 2)
      for (i = 1; i <= n; i++) if (core[i] <= half) { printf "%s%s", sep, cpu[i]; sep = "," }
    }')
  exec taskset -c "$cpus" nice -n 19 "$@"
fi

# No affinity masks (macOS): cap cargo's jobs instead.
all=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 2)
CARGO_BUILD_JOBS=$(((all + 1) / 2))
export CARGO_BUILD_JOBS
exec nice -n 19 "$@"
