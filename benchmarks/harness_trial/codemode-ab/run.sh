#!/usr/bin/env bash
# The whole test of RUN.md, one part after the other. Start it again after a stop: it only runs
# what is missing. Each part has its own limit of cost, and the limit holds over all starts.
#   usage: run.sh        (environment for a dry run: MODEL, UPSTREAM, PROVIDER, TASKS, WORK, OUT,
#                         PROGRAM, REPEAT, MORE)
# The program is pi-rust from the code of this commit: no release has code mode yet.
set -u
cd "$(dirname "$0")/../../.." || exit 1
work=${WORK:-$HOME/harness-trial}
out=${OUT:-benchmarks/harness_trial/codemode-ab}
program=${PROGRAM:-$work/pi-rust-$(git rev-parse --short=12 HEAD:crates)}
model=(--model "${MODEL:-meta/muse-ember-1.1}" --paid --provider "${PROVIDER:-Meta}"
  --upstream "${UPSTREAM:-https://openrouter.ai/api/v1}")
# The cheapest task first: a side that is not what it says stops the test there.
read -ra tasks <<<"${TASKS:-fix-git code-from-image prove-plus-comm log-summary-date-ranges hf-model-inference constraints-scheduling pypi-server nginx-request-logging fix-code-vulnerability kv-store-grpc sqlite-db-truncate chess-best-move sparql-university sqlite-with-gcov rstan-to-pystan polyglot-c-py pytorch-model-cli dna-insert large-scale-text-editing caffe-cifar-10 video-processing portfolio-optimization tune-mjcf model-extraction-relu-logits}"
read -ra more <<<"${MORE:-}"
push=()

mkdir -p "$work" "$out"
if [ -z "${UPSTREAM:-}" ]; then
  # The results go to this branch after each task: this computer can be replaced at any time.
  push=(--push)
  case $(git branch --show-current) in
    "" | main) echo "ENDED: this needs a branch of its own, not main"; exit 1 ;;
  esac
  # The environment may add the key to the requests by itself: some do it only when a request has
  # a key already. Ask with a placeholder first, then with none. Nothing is printed.
  if [ -z "${OPENROUTER_API_KEY:-}" ]; then
    code() { curl -s -o /dev/null -w '%{http_code}' -m 30 "$@" https://openrouter.ai/api/v1/key; }
    if [ "$(code -H 'Authorization: Bearer dummy')" = 200 ]; then
      export OPENROUTER_API_KEY=dummy
    elif [ "$(code)" != 200 ]; then
      echo "ENDED: OpenRouter takes no key from this environment"; exit 1
    fi
  fi
fi
[ -z "$(git status --porcelain crates)" ] || { echo "ENDED: crates/ has changes that are in no commit"; exit 1; }
if [ ! -f "$program" ]; then
  # For glibc 2.35, as the released programs: the containers of the tasks can be older than this
  # computer. The build takes a few minutes and costs nothing.
  python3 -m venv "$work/zig" && "$work/zig/bin/pip" -q install cargo-zigbuild==0.25.1 ziglang \
    && (cd crates && PATH="$work/zig/bin:$PATH" CARGO_TARGET_DIR="$work/target" cargo zigbuild \
      --locked --release --bin pi-rust --target x86_64-unknown-linux-gnu.2.35) \
    && cp "$work/target/x86_64-unknown-linux-gnu/release/pi-rust" "$program" \
    || { echo "ENDED: pi-rust was not built"; exit 1; }
fi
sha256sum "$program"

echo "== part 1: scripts and permission"
python3 -u scripts/codemode_check.py live --program "$program" "${model[@]}" --max-cost 0.25 \
  --repeat "${REPEAT:-3}" --work "$work/live" --out "$out/live"
case $? in
  0) ;;
  1) echo "ENDED: a file changed that nobody allowed"; exit 1 ;;
  *) echo "ENDED: part 1 is not complete"; exit 1 ;;
esac
if [ ${#push[@]} -gt 0 ]; then
  git add "$out/live" && git commit -q -m "Code mode with a real model: part 1" -- "$out/live"
  git push -q origin HEAD || echo "the push failed"
fi

one_round() { # number, tasks...
  local n=$1 log; shift
  local sides=(--build "off=$program" --build "on=$program")
  ((n % 2)) || sides=(--build "on=$program" --build "off=$program")
  log=$work/codemode-round$n.log
  python3 -u scripts/harness_trial.py run "${model[@]}" --max-cost 0.85 --budget 4000 \
    --parallel 2 --work "$work" --out "$out/round$n" "${sides[@]}" --set off:codemode=false \
    "${push[@]}" "${more[@]}" --tasks "$@" 2>&1 | tee "$log"
  grep -q '^the trial is complete' "$log" || { echo "ENDED: round $n is not complete"; exit 1; }
  python3 scripts/codemode_check.py sides "$out/round$n" --work "$work" --out "$out/round$n/codemode.json" \
    || { echo "ENDED: round $n is not valid"; exit 1; }
}

for n in 1 2; do
  echo "== part 2: round $n of 2"
  ((n > 1)) || one_round 1 "${tasks[0]}"
  one_round "$n" "${tasks[@]}"
done
python3 scripts/codemode_check.py sides "$out/round1" "$out/round2" --work "$work" --out "$out/codemode.json"
python3 scripts/harness_rounds.py "$out/round1" "$out/round2" --programs on off --json "$out/totals.json"
echo "ENDED: all parts are complete"
