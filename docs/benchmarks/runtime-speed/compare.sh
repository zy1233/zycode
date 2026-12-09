#!/usr/bin/env bash
# Run each benchmark with a baseline checkout and with this checkout, in turn.
#
# Usage:
#   git worktree add --detach /tmp/pi-base <baseline-commit>
#   PYTHON=.venv/bin/python docs/benchmarks/runtime-speed/compare.sh /tmp/pi-base /tmp/compare.jsonl
#
# Each line of the output file is {"bench": ..., "variant": "base" | "new", "result": ...}.
# The scripts run from a temporary folder: PYTHONPATH (set for "base", unset for "new") picks the
# code, not the current folder. The "new" variant is the checkout that the venv has installed.
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
B=$(cd "$1" && pwd)
OUT=$(realpath -m "$2")
PY=$(realpath "$(command -v "${PYTHON:-python}")")
: > "$OUT"
WORK=$(mktemp -d)
cd "$WORK" || exit 1

run() {  # run <label> <script> <args...>
  local label=$1 script=$2
  shift 2
  for variant in base new; do
    if [ "$variant" = base ]; then
      export PYTHONPATH=$B:$B/packages/pi-agent-harness:$B/packages/pi-agent-cli
    else
      unset PYTHONPATH
    fi
    line=$(timeout 900 "$PY" "$HERE/$script" "$@" 2>/dev/null | tail -1)
    echo "{\"bench\": \"$label\", \"variant\": \"$variant\", \"result\": ${line:-null}}" >> "$OUT"
    echo "$label $variant: $line" | cut -c1-200
  done
}

run adapter_stream_2000 bench_inproc.py adapter stream tokens=2000 repeat=5
run adapter_history_1000 bench_inproc.py adapter history history=1000 repeat=5
run adapter_history_3000 bench_inproc.py adapter history history=3000 repeat=5
run harness_tools_20 bench_inproc.py harness tools tool_turns=20 repeat=3
run harness_history_1000 bench_inproc.py harness history history=1000 repeat=3
run acp_stream_2000 bench_acp.py stream tokens=2000 prompts=4 repeat=3
run acp_tools_20 bench_acp.py tools tool_turns=20 prompts=4 repeat=3
run schema bench_schema.py
