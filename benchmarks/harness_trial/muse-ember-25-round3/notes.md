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
