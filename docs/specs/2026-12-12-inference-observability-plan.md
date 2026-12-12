# Inference observability: plan

Date: 2026-12-12. Status: plan only, nothing built yet.

## 1. Goal

Make a run answer three questions with numbers: where did the time go, what did
it cost, and what would a different inference configuration change? The audience
is the user of a run first, and benchmark comparisons second.

## 2. What already exists (checked 2026-12-12)

Do not rebuild these:

- Usage and cost accounting in `pi_agent_core` (token usage, cost calculator,
  reasoning tokens, provider cache-hit fields such as DeepSeek
  `prompt_cache_hit_tokens` mapped to `cache_read`).
- Benchmark cache-hit reporting in
  `packages/pi-agent-cli/pi_agent_cli/benchmarks/` (typical cache hit rate,
  cached-token pricing in the evaluator).
- TTFT measurement in `docs/benchmarks/runtime-speed/bench_cache.py`
  (time to first streamed content byte, total time).
- The runtime-speed investigation (`docs/benchmarks/RUNTIME-SPEED.md`):
  LLM phase share of wall time, agent CPU overhead per call, prompt-cache
  prefix stability as a lever.
- The frontier_30 benchmark set and its eval reports.
- English README and documentation.

## 3. Gaps this plan covers

1. **Per-turn latency decomposition in the product, not only in bench scripts.**
   TTFT exists in a benchmark script; TPOT (time per output token) does not
   exist anywhere. Neither is part of the event contract, so a normal run
   cannot show a latency waterfall.
2. **Configuration-matrix benchmarks.** Current benchmarks compare tasks and
   models, not inference configurations (quantization on/off, prefix caching
   on/off) on the same task set with pass rate, TTFT, TPOT, and cost in one
   table. Quantization comparison needs a local inference server (vLLM);
   without one, compare hosted configurations and label the environment.
3. **KV-cache memory estimator.** No tool or doc section estimates KV-cache
   size from layers, hidden size, KV heads (GQA), context length, and
   precision, or derives how many concurrent sequences fit a memory budget.
4. **Prefix reuse analysis.** Cache-hit rate is reported after the fact, but
   the shared-prefix share of a typical request (system prompt, tool schemas,
   AGENTS.md/CLAUDE.md context) is not measured, so the ceiling of
   prefix-caching gains is unknown.
5. **Trace export.** Events are auditable locally; there is no
   OpenTelemetry-style span export for external tracing tools.
6. **Gateway governance.** `pi-chat-gateway` has no rate limiting,
   idempotency keys, or cost circuit breaker. This is a separate sprint;
   listed here so the boundary is explicit.

## 4. Tasks, in dependency order

### 4.1 Latency events in the core contract

- Extend the event contract with per-turn timing: request start, first chunk
  (TTFT), chunk timestamps or aggregated TPOT, tool-call start/end, input /
  output / reasoning token counts, estimated cost.
- Instrument at the streaming adapter layer (request sent, first chunk, each
  chunk, end). Non-streaming calls degrade to total duration, labelled as
  such.
- Keep instrumentation out of the loop logic: timing rides the existing
  event stream, preserving the no-exception streaming error design.
- Extend Mock Stream to inject fixed TTFT/TPOT so timing logic is unit-tested
  without an API key.
- Acceptance: a real run prints a latency waterfall (TTFT, TPOT, tool share,
  tokens, cost); repeated runs are stable in magnitude; tests pass.

### 4.2 Persist and export run metrics

- Store per-turn metrics with the session, including a configuration snapshot
  (model, temperature, max_tokens, and inference parameters when known).
- Add an export command producing JSON (events + metrics) that the benchmark
  scripts consume. Old sessions without metrics must not break.
- Acceptance: exported file feeds task 4.3 directly.

### 4.3 Configuration-matrix benchmark

- Benchmark runner accepts a configuration matrix: same task set × several
  configurations, bounded concurrency, bounded retries, total cost cap.
- Report as a Markdown table: pass rate, TTFT median/P95, TPOT median,
  average cost, total time, plus a conclusions section and links to outlier
  samples.
- Start with 10 tasks to validate the pipeline, then the full frontier_30.
- Acceptance: one table answers "what did quantization / prefix caching save,
  and what did it cost in pass rate", reproducible from a documented command.

### 4.4 KV-cache estimator

- Small module / CLI subcommand: inputs are layers, hidden size, KV heads,
  context length, precision (FP16/INT8/FP8); outputs per-sequence KV-cache
  memory and concurrent sequences for a given budget.
- Include the derivation and a few model-size presets; note the GQA effect
  on KV head count. Unit-test the formula and boundaries.
- Acceptance: any model size can be estimated on the spot, with the bottleneck
  explained.

### 4.5 Prefix reuse analysis

- Measure shared-prefix share in a typical run: system prompt, tool schemas,
  and context files as token counts and share of total input.
- Where possible, measure TTFT with prefix caching on/off (local vLLM or a
  supporting API); otherwise report the share as an upper-bound estimate and
  label it as an estimate.
- Acceptance: a real share number plus one sentence on when reuse breaks
  (prefix changes, tool-set changes).

### 4.6 Documentation

- README section "Inference observability & benchmarks": metric definitions,
  how to run, latest comparison table, conclusions.
- Acceptance: a new reader can reproduce the benchmark from the README.

## 5. Non-goals

- Training models, kernel optimization, multimodal work.
- Gateway rate limiting / idempotency / circuit breaking (separate sprint).
- Changing loop semantics for the sake of metrics.

## 6. Risks

- No local GPU: quantization comparison falls back to hosted configurations;
  reports must label the environment honestly.
- Benchmark cost: cap total spend in the runner; validate on 10 tasks first.
- Metric overhead: timing must stay negligible next to LLM time (the
  runtime-speed report puts agent overhead at about 5% after warmup; keep it
  there).
