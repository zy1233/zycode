# Inference observability: plan

Date: 2026-12-12. Status: plan only, nothing built yet. Updated 2026-12-12:
4.3 split into a hosted part (now) and a GPU part (deferred); 4.4 gets
zycode model presets and the session context length; 4.4 and 4.5 reuse the
context breakdown request `pi/session/context`.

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
   models, not inference configurations (prefix caching on/off,
   quantization) on the same task set with pass rate, TTFT, TPOT, and cost in
   one table. Prefix caching can be compared now on hosted APIs. Quantization
   needs a self-hosted inference server (vLLM on a rented GPU), so it is
   deferred (4.3, part B).
3. **KV-cache memory estimator.** No tool or doc section estimates KV-cache
   size from layers, hidden size, KV heads (GQA), context length, and
   precision, or derives how many concurrent sequences fit a memory budget.
   Purpose: cover LLM inference fundamentals (KV cache, GQA, MLA, precision)
   with a tool that uses zycode's own models and sessions as input.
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

Common to both parts:

- Benchmark runner accepts a configuration matrix: same task set × several
  configurations, bounded concurrency, bounded retries, total cost cap.
- Report as a Markdown table: pass rate, TTFT median/P95, TPOT median,
  average cost, total time, plus a conclusions section and links to outlier
  samples.
- Every report states its environment: provider or server, model, date,
  region when known, and (part B) GPU type, vLLM version, and quantization
  method.
- Start with 10 tasks to validate the pipeline, then the full frontier_30.

#### Part A (now): prefix caching on/off on hosted APIs

No GPU is needed. Use the provider-side caches of hosted APIs, for example
DeepSeek and Anthropic.

- **On:** the normal request with a stable prefix (system prompt, tool
  schemas, context files). For Anthropic, set cache breakpoints
  (`cache_control`) on the prefix.
- **Off:** for Anthropic, send no cache breakpoints. For a provider that
  caches automatically (for example DeepSeek), put a per-request nonce at the
  start of the prompt, so no request shares a prefix with an earlier one.
  Check that `cache_read` is about 0 in the "off" runs; if it is not, the
  "off" run is not valid.
- Measure TTFT, cost, and the `cache_read` share of input tokens from the
  provider usage fields that `pi_agent_core` already maps. Pass rate is a
  control: caching must not change it beyond run-to-run noise.
- Hosted latency is noisy. Interleave on/off requests in the same time window
  and repeat; report median and P95, not single runs.
- Check each provider's minimum cacheable prefix length; a prefix shorter
  than that never caches, and the report must say so.
- Acceptance: one table answers "what did prefix caching save in TTFT and
  cost, and did it change pass rate", for at least two providers,
  reproducible from a documented command.

#### Part B (deferred): quantization on a rented GPU

Deferred until the user rents a GPU with Google Cloud free credit.

- Serve one open-weight model with vLLM in BF16/FP16 and in at least one
  quantized form (for example FP8 or INT8/AWQ), same task set, same prompts.
- The same server also gives a local prefix caching on/off run (vLLM
  automatic prefix caching), which can be compared with the part A results.
- Acceptance: one table answers "what did quantization save in memory,
  TTFT, and TPOT, and what did it cost in pass rate", with the environment
  stated.

### 4.4 KV-cache estimator

Purpose: cover LLM inference fundamentals, and connect them to zycode's own
models and sessions.

- Small module / CLI subcommand. Generic inputs: layers, hidden size,
  attention heads, KV heads, head dimension, context length, precision
  (FP16/BF16/FP8/INT8), batch size. Outputs: KV-cache bytes per token,
  per-sequence KV-cache memory, and concurrent sequences for a given memory
  budget.
- **Model presets.** Presets for the open-weight models that zycode
  documents and benchmarks (DeepSeek and Qwen families first). Take each
  preset's architecture numbers from the model's published `config.json`;
  do not guess them, and record the source and date in the preset.
  Closed models (for example Claude, GPT) publish no architecture: the
  estimator says "not estimable" for them and does not guess.
- **Attention variants.** Standard MHA/GQA:
  `2 × layers × kv_heads × head_dim × bytes` per token. DeepSeek models use
  MLA, which caches a compressed latent per layer
  (`layers × (kv_lora_rank + qk_rope_head_dim) × bytes`), not per-head K and
  V; the estimator must use the formula of the preset's attention type and
  show which one it used. Sliding-window or hybrid layers, where a preset
  has them, cap the cached length of those layers.
- **Session context length as input.** Accept "context length = the
  current session". The number comes from the context breakdown request
  `pi/session/context` (added by the context heatmap work): use `used`, the
  provider's count, when it exists; otherwise use the estimated total and
  label the result as an estimate. Also show the result at the full
  configured `context_window` of the model.
- Include the derivation and a short explanation of the GQA and MLA
  effects. Unit-test each formula against hand-computed values and the
  boundaries (zero length, length over the window, unknown model).
- Acceptance: any preset or generic model size can be estimated on the
  spot, including for the current session, with the bottleneck explained.

### 4.5 Prefix reuse analysis

- Measure shared-prefix share in a typical run: system prompt, tool schemas,
  and context files as token counts and share of total input.
- Reuse the context breakdown request `pi/session/context` (the same data
  as the context heatmap): its `prefixTokens` field is the stable prefix
  (system prompt, project instruction files, skills, tool definitions). Do
  not build a second counter. The counts are estimates (4 characters ≈ 1
  token); say so in the report.
- For the measured effect, link to the 4.3 part A results (hosted prefix
  caching on/off). Without them, report the share as an upper-bound
  estimate and label it as an estimate.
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

- No GPU now: quantization comparison (4.3 part B) waits for a rented GPU.
  Hosted comparisons (4.3 part A) go first, and every report states its
  environment.
- Google Cloud free credit: free-trial accounts may not allow GPUs until the
  billing account is upgraded. Check GPU quota and the credit end date
  before planning part B, and stop the VM after each run.
- Hosted cache behaviour is controlled by the provider (automatic caching,
  minimum prefix length, cache lifetime) and can change. Verify the "off"
  runs with `cache_read`, and date each report.
- KV-cache presets can be wrong if a model's architecture is guessed. Use
  published configs only, and record the source.
- Benchmark cost: cap total spend in the runner; validate on 10 tasks first.
- Metric overhead: timing must stay negligible next to LLM time (the
  runtime-speed report puts agent overhead at about 5% after warmup; keep it
  there).
