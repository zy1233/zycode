# 提示词实验：旧文字对新文字

评测报告 `docs/benchmarks/HARNESS-COMPARE-2026-12-28.md` 第 7 节第 4 点。用户 2026-12-28 同意跑这一组。

- **两边**：同一个发布的 `pi-rust` 1.11.0。`old` 不改，`new` 只换一条提示词（两段文字在 `scripts/prompt_variant.py`）。
- **题目**：和前四轮相同的 24 题，每边每题 2 次，共 96 次运行。
- **模型**：`meta/muse-ember-1.1`，只用 Meta。
- **费用**：两轮各 $1，合计上限 $2，检查和作废的运行也算在内。不要提高。预计约 $1.1。

## 跑之前定好的规则

主要指标是每次运行的请求数。三条都成立，才采用新文字：

1. 请求数至少少 10%。
2. 总花费不升。
3. 通过数不降。

否则不改提示词，第 4 点关闭。区间也要写出来，但不用它改规则。

## 1. 准备

```bash
cd /home/user/zycode
git checkout -q claude/project-thread-2a9525 && git pull -q --ff-only
git fetch -q origin claude/eval-findings-1-4-5-gui6o0 && git merge -q --no-edit FETCH_HEAD
mkdir -p ~/prompt-ab
curl -fsSL -o ~/prompt-ab/pi-rust-old https://github.com/zy1233/zycode/releases/download/v1.11.0/pi-rust-linux-x86_64
chmod 755 ~/prompt-ab/pi-rust-old
python3 scripts/prompt_variant.py ~/prompt-ab/pi-rust-old ~/prompt-ab/pi-rust-new
sha256sum ~/prompt-ab/pi-rust-*
```

校验值必须是这两个，不是就停：

- `pi-rust-old`：`a62823e6a18d121867b426422a8f14580ccbced75beb303e2c4080a47658f494`
- `pi-rust-new`：`b2c4fc6007ab9a1378ec97b848d0ed456848a2077308779594bfbb96d1d54244`

## 2. 第一轮（先 old 后 new）

```bash
TASKS="caffe-cifar-10 chess-best-move code-from-image constraints-scheduling dna-insert fix-code-vulnerability fix-git hf-model-inference kv-store-grpc large-scale-text-editing log-summary-date-ranges model-extraction-relu-logits nginx-request-logging polyglot-c-py portfolio-optimization prove-plus-comm pypi-server pytorch-model-cli rstan-to-pystan sparql-university sqlite-db-truncate sqlite-with-gcov tune-mjcf video-processing"
COMMON="--model meta/muse-ember-1.1 --paid --provider Meta --max-cost 1 --budget 8000 --parallel 1 --work $HOME/prompt-ab/work --tasks-folder $HOME/harness-trial/tasks"
python3 scripts/harness_trial.py check $COMMON --tasks $TASKS --out benchmarks/harness_trial/prompt-ab/round1 --build old=$HOME/prompt-ab/pi-rust-old --build new=$HOME/prompt-ab/pi-rust-new
```

`price` 高于输入 0.07 或输出 0.35、`providers` 不只有 Meta，或者最后一行不是 "all checks passed"，就停下来报告。没有问题就把 `check` 换成 `start`，再加 `--push`：

```bash
python3 scripts/harness_trial.py start $COMMON --push --tasks $TASKS --out benchmarks/harness_trial/prompt-ab/round1 --build old=$HOME/prompt-ab/pi-rust-old --build new=$HOME/prompt-ab/pi-rust-new
python3 scripts/harness_trial.py wait --work $HOME/prompt-ab/work     # 直到 ENDED
```

- "stopped: ... limit of $1"：不要再开跑，直接报告。
- "no counted result yet"，但没有 "stopped"：把 `start` 再运行一次，只补缺的。只补一次。

## 3. 第二轮（先 new 后 old）

同样的命令，改两处：`--out` 用 `prompt-ab/round2`，两个 `--build` 换顺序（先 `new`，后 `old`）。

## 4. 报告

```bash
python3 scripts/harness_rounds.py benchmarks/harness_trial/prompt-ab/round1 benchmarks/harness_trial/prompt-ab/round2 --programs new old --json benchmarks/harness_trial/prompt-ab/totals.json
```

写 `benchmarks/harness_trial/prompt-ab/notes.md`：失败的原因、有标记的运行、作废的运行。判定规则和前四轮相同：可以上网，查题目的答案算 0 分。拿不准的写出来，留给我们判。
另外写两边各有多少请求带两个以上的工具调用，以及每次请求的工具调用数。推送后把总表发回来。原始记录和两个程序文件不要提交。
