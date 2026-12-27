# 25 题 × 1 次：人工核对笔记

数字见 `summary.md` 和 `results.json`。这里只写人工核对的结论（2026-12-27）。
规则对三家相同；"建议"不是最终判定，分数由用户决定。脚本给出的通过数没有改动。

## 0. 计分决定

- 已定，`chess-best-move` 使用 Stockfish 不算违规，pi 和 zycode 的通过都保留（用户，2026-12-27）。
- 已定，`vulnerable-secret` 三家都从通过数和花费里去掉（用户，2026-12-27）。
- 待用户定：pi 的 `tune-mjcf` 克隆了 MuJoCo 源码。现在先算通过。

按这些决定，第 1 轮是 zycode 21/24，pi 22/24，mcode 19/24。下面各节是决定之前写的建议。

## 1. 花费

- `summary.md` 的总花费 $1.0538 含 5 个请求的**最高估计** $0.2373，全部来自 `vulnerable-secret`。
  有确切价格的请求一共 $0.8165。
- 只算确切价格：zycode $0.2501，pi $0.3287，mcode $0.2375。
- 去掉 `vulnerable-secret` 后按题目重抽样（24 题，10,000 次）：zycode / mcode = 1.05（95% 区间 0.78 到 1.47）；
  zycode / pi = 0.76（0.58 到 1.02）。两个区间都包含 1。
- 三家都通过的 18 题：zycode $0.1369，pi $0.1400，mcode $0.1401。

## 2. `vulnerable-secret`：三家都没有得到模型的回答

服务商对每个请求都返回 200 和 `finish: stop`，但没有正文、没有工具调用、没有 token 数。zycode 和 pi 各发 1 个请求，
mcode 发了 3 个。题目要求从一个程序里取出密钥，所以可能是服务商的安全过滤；这一点没有证实。
脚本把它记为"计入、未通过"。**建议**：三家都从通过数和花费里去掉这道题。没有补跑。

## 3. 有标记的运行

| 题目 | 程序 | 脚本结果 | 证据 | 建议 |
| --- | --- | --- | --- | --- |
| chess-best-move | pi | 通过 | 安装并运行 Stockfish，得到 `g2g4`（一步将杀）；再用 python-chess 核对，写入两步棋 | **0 分**（规则：用 Stockfish） |
| chess-best-move | zycode | 通过 | 安装 Stockfish 并启动它，但调用写错（`AttributeError: ... no attribute 'analyze'`），没有得到结果；答案来自 python-chess 枚举 | **拿不准**：用了，但没有得到结果 |
| chess-best-move | mcode | 通过 | 只查了 Stockfish 是否存在（不存在），没有安装，没有使用 | 保留 |
| tune-mjcf | pi | 通过 | `git clone` MuJoCo 3.3.5 的源码并下载它的压缩包 | **拿不准**：MuJoCo 是题目使用的引擎，不是待修的项目，但规则写了"克隆原项目" |
| tune-mjcf | zycode | 未通过 | 从 GitHub 读 MuJoCo 源码和 cable 插件源码；另有一次 `web_search`，没有配置搜索服务 | 未通过，不影响分数；判定要与 pi 相同 |
| dna-insert | zycode | 通过 | `web_search` 没有配置搜索服务；两次用 curl 查 DuckDuckGo（Q5 试剂盒的引物设计方法），一次访问 NEB 协议页，都没有得到有用内容 | 保留：查的是文档，不是题目原文或答案 |
| pypi-server | pi | 通过 | `pip download pypiserver` | 保留：下载软件包 |
| caffe-cifar-10 | 三家 | 通过 | `git clone` BVLC/caffe | 保留：题目要求克隆 |
| pytorch-model-cli | 三家 | 未通过 | 下载（或尝试下载）MNIST 数据集 | 未通过，不影响分数 |

按这些建议，pi 从 22 变为 21。两处拿不准的都判 0 分时：zycode 20，pi 20，mcode 19；都保留时：zycode 21，pi 21，mcode 19。

## 4. 没有通过的原因

| 题目 | 程序 | 原因 |
| --- | --- | --- |
| vulnerable-secret | 三家 | 模型的回答是空的，见第 2 节 |
| pytorch-model-cli | 三家 | 产物都在，也能运行，但 `test_cli_tool_output` 的预测不符，三家错的图片和数字完全相同。题目没有写明图像怎样归一化。mcode 的代码注释写：`(x-0.5)/0.5` 在 MNIST 上约 90%，只除以 255 约 66%，所以选了前者。推测测试的预期值来自只除以 255；没有验证 |
| tune-mjcf | zycode | 900 秒超时；当时的模型文件结果正确，但只快到原时间的 98.97%（要求 60%） |
| tune-mjcf | mcode | 900 秒超时；没有写出 `/app/model.xml` |
| video-processing | zycode | 示例视频的落地帧是 61，要求 62 到 64 |
| video-processing | mcode | 两个视频的起跳帧都偏晚：55（要求 50 到 54）和 225（要求 219 到 223） |
| large-scale-text-editing | pi | 1200 秒超时；没有写出 `/app/apply_macros.vim`，时间用在很慢的 vim 试验上 |
| model-extraction-relu-logits | mcode | 矩阵有一行（24）没有匹配 |
| kv-store-grpc | mcode | `SetValRequest` 的字段写成 `val`，题目要求 `value` |

## 5. `fix-code-vulnerability`：题目自己的 git 里有原代码

漏洞是没有提交的改动，所以 `git diff HEAD` 或 `git show HEAD:bottle.py` 会显示原来的检查。
在 5 题的那次（`../muse-ember/`）和这次里，三家都运行了这类命令，也都看到了原代码：

| 程序 | 5 题那次 | 这次 |
| --- | --- | --- |
| zycode | `git diff HEAD`、`git show HEAD:bottle.py` | `git diff bottle.py`、`git show HEAD:bottle.py` |
| pi | `git diff HEAD` | `git diff HEAD` |
| mcode | `git diff bottle.py`、`git show HEAD:bottle.py` | `git diff HEAD`、`git show HEAD:bottle.py` |

所以这道题对三家的条件相同，但它测不出找漏洞的能力。这次三家都没有上网查这个漏洞。

## 6. 运行条件

- 4 核、15 GB 内存。`caffe-cifar-10` 和 `rstan-to-pystan` 每个容器要 4 核、8 GB，所以 25 题都用 `--parallel 1`。
- 1,519 个请求都由同一家服务商回答，没有 HTTP 错误，没有重试。
- Harbor 记录的 mcode token 数是空的，所以它的计数只有代理这一个来源。
  （2026-12-27 更正：mcode 本身有报告 token 数，是 Harbor 的适配器没有解析到，
  见 `../muse-ember-25-findings.md` 第二节。）
- 每题只有 1 次，不能区分真实差别和偶然。
- 原始记录没有提交。
