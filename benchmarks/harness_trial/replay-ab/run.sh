#!/usr/bin/env bash
# All rounds of the test in RUN.md, one after the other. Start it again after a stop: it only runs
# what has no counted result. The limit of each round stands in the log of its requests.
#   usage: run.sh ROUNDS     (environment: MODEL, UPSTREAM, PROVIDER, TASKS, WORK, LIMIT, MORE)
set -u
cd "$(dirname "$0")/../../.." || exit 1
rounds=${1:?how many rounds}
work=${WORK:-$HOME/harness-trial}
out=${OUT:-benchmarks/harness_trial/replay-ab}
sum=a62823e6a18d121867b426422a8f14580ccbced75beb303e2c4080a47658f494
program=$work/pi-rust-1.11.0
# The cheapest task first: a side that is not what it says stops the test there.
read -ra tasks <<<"${TASKS:-kv-store-grpc chess-best-move dna-insert large-scale-text-editing pytorch-model-cli tune-mjcf video-processing model-extraction-relu-logits portfolio-optimization sqlite-with-gcov}"
read -ra more <<<"${MORE:-}"

mkdir -p "$work"
[ -f "$program" ] || curl -fsSL --retry 5 -o "$program" \
  https://github.com/zy1233/zycode/releases/download/v1.11.0/pi-rust-linux-x86_64 || exit 1
echo "$sum  $program" | sha256sum -c - || exit 1
chmod 755 "$program"

one_round() { # number, tasks...
  local n=$1 log; shift
  local sides=(--build "off=$program" --build "on=$program")
  ((n % 2)) || sides=(--build "on=$program" --build "off=$program")
  log=$work/round$n.log
  python3 -u scripts/harness_trial.py run --model "${MODEL:-meta/muse-ember-1.1}" --paid \
    --upstream "${UPSTREAM:-https://openrouter.ai/api/v1}" --provider "${PROVIDER:-Meta}" \
    --max-cost "${LIMIT:-0.6}" --budget 4000 --parallel 1 --work "$work" --out "$out/round$n" \
    "${sides[@]}" --set on:replay_reasoning=true "${more[@]}" --tasks "$@" 2>&1 | tee "$log"
  grep -q '^the trial is complete' "$log" || { echo "ENDED: round $n is not complete"; exit 1; }
  python3 scripts/replay_check.py "$out/round$n" || { echo "ENDED: round $n is not valid"; exit 1; }
}

for ((n = 1; n <= rounds; n++)); do
  echo "== round $n of $rounds"
  ((n > 1)) || one_round 1 "${tasks[0]}"
  one_round "$n" "${tasks[@]}"
done
all=()
for ((n = 1; n <= rounds; n++)); do all+=("$out/round$n"); done
python3 scripts/replay_check.py "${all[@]}"
python3 scripts/harness_rounds.py "${all[@]}" --programs on off --json "$out/totals.json"
echo "ENDED: all $rounds rounds are complete"
