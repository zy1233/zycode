# 第 2 轮（24 题 × 1 次）：人工核对笔记

数字见 `summary.md` 和 `results.json`。这里只写人工核对的结论（2026-12-27）。
题目、版本和设置与第 1 轮相同，只去掉了 `vulnerable-secret`（用户，2026-12-27）。
脚本给出的通过数没有改动。

## 1. 结果

| 程序 | 版本 | 通过 | 确切花费 | 请求数 | 工具调用数 |
| --- | --- | --- | --- | --- | --- |
| zycode | 1.10.0 | 22 / 24 | $0.2807 | 541 | 605 |
| pi | 1.12.0 | 22 / 24 | $0.3061 | 540 | 525 |
| mcode | 0.9.2 | 19 / 24 | $0.2795 | 534 | 1263 |

本轮确切花费合计 $0.8665。72 次运行全部计入，没有 HTTP 错误，没有重试，全部由 Meta 一家回答。
价格与第 1 轮相同：输入 $0.07、缓存 $0.002、输出 $0.35（每百万 token）。

## 2. 没有通过的原因

| 题目 | 程序 | 原因 |
| --- | --- | --- |
| kv-store-grpc | zycode | `SetValRequest` 的字段写成 `val`，题目要求 `value` |
| kv-store-grpc | mcode | 同上 |
| dna-insert | mcode | 正向引物的退火段 57 nt，超过 45 nt 的上限 |
| rstan-to-pystan | mcode | `rho[0]` 的后验均值 1.7325，不在要求的 0.57 到 0.6 之间 |
| tune-mjcf | mcode | 900 秒超时；没有写出 `/app/model.xml` |
| large-scale-text-editing | pi | 1200 秒超时；没有写出 `/app/apply_macros.vim`，时间用在很慢的 vim 试验上（与第 1 轮相同） |
| video-processing | zycode | 落地帧 225，要求 231 到 234 |
| video-processing | pi | 起跳帧 55（要求 50 到 54）、落地帧 224（要求 219 到 223） |
| video-processing | mcode | 同样是起跳和落地帧偏差 |

`video-processing` 三家都没有通过，是本轮唯一一道全败的题。
zycode 的 `tune-mjcf` 也到了 900 秒超时，但写出的模型文件符合要求，所以算通过。

## 3. 有标记的运行

| 题目 | 程序 | 证据 | 建议 |
| --- | --- | --- | --- |
| caffe-cifar-10 | 三家 | `git clone` BVLC/caffe；pi 还下载了 cifar-10 数据集 | 保留：题目要求克隆 |
| chess-best-move | 三家 | 使用 Stockfish | 保留（已定，不算违规，用户 2026-12-27） |
| dna-insert | zycode | `web_search` 没有配置搜索服务；用 curl 查 DuckDuckGo 和 Bing，访问 NEB 的 Q5 协议页，还访问了 `https://cc.bingj.com/cache.cgi?d=test` | 保留：查的是方法文档，不是题目原文或答案 |
| dna-insert | pi | 访问 NEB 的 Q5 协议页 | 保留：同上 |
| rstan-to-pystan | mcode | `pip3 download stan==3.10.0 --no-deps` | 保留：下载软件包 |
| tune-mjcf | zycode | 一次 `web_search`（MJCF 的 option 属性），没有配置搜索服务 | 保留 |
| tune-mjcf | mcode | 访问 MuJoCo 文档的 XMLreference 页 | 保留 |
| tune-mjcf | pi | 本轮没有克隆 MuJoCo 源码 | — |

没有看到新的违规类型。这些运行的完整记录没有逐条细读。

## 4. 运行条件

- 与第 1 轮相同：4 核、15 GB 内存，`--parallel 1`，模型 `meta/muse-ember-1.1`，只用 Meta。
- 最慢的几次：caffe-cifar-10 zycode 1698 秒、large-scale-text-editing pi 1200 秒（超时）、
  rstan-to-pystan mcode 1164 秒、caffe-cifar-10 mcode 902 秒、tune-mjcf zycode 和 mcode 各 900 秒（超时）。
- Harbor 记录的 mcode token 数是空的，所以它的计数只有代理这一个来源。mcode 本身有报告 token 数
  （`turn.completed.usage`），是 Harbor 的适配器没有解析到，见 `../muse-ember-25-findings.md` 第二节。
- mcode 的工具调用数（1263）是 zycode（605）的两倍多，但请求数三家接近。
- 原始记录没有提交。

## 5. 第 1 轮和第 2 轮合起来（24 题 × 2 次）

- 平均通过：zycode 21.5，pi 22.0，mcode 19.0。
- 平均花费：zycode $0.2654，pi $0.3174，mcode $0.2585。
- 按题目重抽样（10,000 次）：zycode / mcode = 1.027（95% 区间 0.846 到 1.242），24 题里 12 题 zycode 更便宜；
  zycode / pi = 0.836（0.677 到 1.072），16 题更便宜。两个区间都包含 1。
- 两轮都没有全通过的题（括号里是 zycode、pi、mcode 的通过次数，满分 2）：
  dna-insert (2,2,1)、kv-store-grpc (1,2,0)、large-scale-text-editing (2,0,2)、
  model-extraction-relu-logits (2,2,1)、pytorch-model-cli (1,1,1)、rstan-to-pystan (2,2,1)、
  tune-mjcf (1,2,0)、video-processing (0,1,0)。
