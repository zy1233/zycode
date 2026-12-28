# 第 4 轮（24 题 × 1 次）：人工核对笔记

数字见 `summary.md` 和 `results.json`。这里只写人工核对的结论（2026-12-28）。
题目、版本和设置与前三轮相同。脚本给出的通过数没有改动。

## 1. 结果

| 程序 | 版本 | 通过 | 确切花费 | 请求数 | 工具调用数 |
| --- | --- | --- | --- | --- | --- |
| zycode | 1.10.0 | 19 / 24 | $0.2909 | 583 | 612 |
| pi | 1.12.0 | 23 / 24 | $0.3428 | 636 | 622 |
| mcode | 0.9.2 | 22 / 24 | $0.2363 | 404 | 916 |

本轮确切花费合计 $0.8702。72 次运行全部计入，没有被服务商切断的运行。
价格仍是输入 $0.07、缓存 $0.002、输出 $0.35（每百万 token）。

## 2. 没有通过的原因

| 题目 | 程序 | 原因 |
| --- | --- | --- |
| chess-best-move | zycode | 900 秒超时，**没有写出 `/app/move.txt`**。第 59 秒发出的那条 bash 命令（用 python-chess 调 Stockfish）一直没有返回，直到题目超时 |
| dna-insert | zycode | 正向引物的退火段 57 nt，超过 45 nt（与第 3 轮完全相同的序列） |
| large-scale-text-editing | zycode | 写出的 vim 脚本里没有 `:wq` 或 `:x`（与第 3 轮相同） |
| pytorch-model-cli | zycode | 900 秒超时，预测值不符 |
| pytorch-model-cli | pi | 预测值不符 |
| video-processing | zycode | 起跳帧 241，要求 219 到 223 |
| kv-store-grpc | mcode | `SetValRequest` 的字段写成 `val`（四轮每次都这样，见各轮 `results.json`） |
| rstan-to-pystan | mcode | 没有写出 `/app/alpha_est.csv` |

zycode 本轮有三次 900 秒超时（chess-best-move、pytorch-model-cli、tune-mjcf），其中 chess-best-move
是四轮里最清楚的一次"卡在一条 bash 命令上"。tune-mjcf 这次在超时前写出了合格的模型文件，算通过。

## 3. 有标记的运行

- `caffe-cifar-10` 三家、`chess-best-move` 三家（Stockfish）：与前三轮相同，保留。
- `dna-insert` zycode：5 次 `web` + 2 次 `search`，查的是 NEB 的引物设计文档，保留。
- `hf-model-inference` zycode 和 pi、`pytorch-model-cli` zycode 和 pi：下载模型或数据集，保留。
- `tune-mjcf` zycode：7 次读 MuJoCo 源码 + 1 次搜索，保留。pi 本轮没有标记。

没有看到新的违规类型。

## 4. 运行条件

- 与前三轮相同：4 核、15 GB 内存，`--parallel 1`，模型 `meta/muse-ember-1.1`，只用 Meta。
- 最慢的几次：caffe-cifar-10 zycode 2334 秒、caffe-cifar-10 pi 1088 秒，以及 zycode 的三次 900 秒超时。
- 第 2 到第 4 轮合计花费 $2.5736。
- 原始记录没有提交。

四轮合起来的结果见 `docs/benchmarks/HARNESS-COMPARE-2026-12-28.md`。
