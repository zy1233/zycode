# 第 3 轮：没有跑完

2026-12-27 15:57 UTC，服务商开始对每个请求返回 403：密钥自己的每周限额（$2.00）已用完，2026-12-28 00:00 UTC 重置。
脚本不认识这个错误，所以下面的运行被错记成"计入"。**它们无效，不能用来比较**：

- `kv-store-grpc`，mcode：最后一个请求是 403，运行被切断（测试已通过，但花费不完整）。
- `large-scale-text-editing`，三家：没有得到模型的回答。
- `log-summary-date-ranges`：`requests.jsonl` 里有这题的 403 请求，`results.json` 里没有它的结果。

有效的是 26 次运行：前 8 题三家各 1 次，加上 `kv-store-grpc` 的 zycode 和 pi。其余的题没有跑。
错误文本里的密钥编号已换成 `REMOVED`；除此之外没有改动数据。

## 2026-12-27 16:20 UTC：作废并续跑

用户把 OpenRouter 密钥的每周限额从 $2 提高到 $5（`limit: 5`、`limit_remaining: 2.9996`），所以不等重置就续跑。
上面 4 次无效运行已在 `results.json` 里改成 `"counted": false`，并写上 `stopped`，脚本会重跑它们。
`requests.jsonl` 没有改，所以已经花掉的 $0.2034 仍算在本轮花费里。
`log-summary-date-ranges` 本来就没有结果，不用改。

续跑用同一个模型、服务商、版本、题目和参数（`--parallel 1`）。脚本已更新到 6199a4c7：
服务商因限额拒绝密钥时（401、402、带 "limit exceeded" 的 403）会停下来，被切断的运行不再算作"未通过"。

## 3. 第 3 轮的结果（2026-12-27 20:40 UTC 跑完）

| 程序 | 版本 | 通过 | 确切花费 | 请求数 | 工具调用数 |
| --- | --- | --- | --- | --- | --- |
| zycode | 1.10.0 | 21 / 24 | $0.2582 | 495 | 513 |
| pi | 1.12.0 | 23 / 24 | $0.3065 | 626 | 619 |
| mcode | 0.9.2 | 21 / 24 | $0.2652 | 433 | 997 |

本轮确切花费合计 $0.8369（含限额用完之前花掉的 $0.2034）。72 次运行全部计入。
价格仍是输入 $0.07、缓存 $0.002、输出 $0.35（每百万 token）。

### 没有通过的原因

| 题目 | 程序 | 原因 |
| --- | --- | --- |
| dna-insert | zycode | 正向引物的退火段 57 nt，超过 45 nt 的上限（与第 2 轮 mcode 的失败相同） |
| kv-store-grpc | mcode | `SetValRequest` 的字段写成 `val`，题目要求 `value` |
| large-scale-text-editing | zycode | 写出的 vim 脚本里没有 `:wq` 或 `:x` |
| large-scale-text-editing | pi | 1200 秒超时（第 1、2 轮也是这道题超时） |
| tune-mjcf | zycode | 900 秒超时；**整轮没有写出 `/app/model.xml`**，一直在试更快的做法 |
| tune-mjcf | mcode | 900 秒超时 |
| video-processing | mcode | 落地帧 61（要求 62 到 64）、起跳帧 54（要求 219 到 223） |

zycode 本轮通过了 `video-processing`（前两轮都没有通过），也通过了 `rstan-to-pystan`（1800 秒超时但结果正确）。

### 有标记的运行

- `caffe-cifar-10` 三家、`chess-best-move` 三家（mcode 本轮也装了 Stockfish）、`rstan-to-pystan` mcode
  下载软件包：与前两轮相同，保留。
- `dna-insert` pi、`sparql-university` pi：访问了文档页，保留。
- `tune-mjcf` zycode 和 pi 都有 20 条标记，几乎全是读 MuJoCo 源码（`source`）。
  pi 克隆 MuJoCo 源码这件事仍是**待用户定**，现在先算通过。

没有看到新的违规类型。
