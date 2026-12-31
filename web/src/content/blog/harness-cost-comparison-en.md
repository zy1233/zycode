---
title: "We wanted to show that zycode is cheaper. The data did not show it."
description: "zycode, pi and MiniMax Code on the same 24 tasks with the same model, four times each. No proof that zycode costs less, and pi passed most often. What we measured, how, and what we will look at next."
date: 2026-12-28
updated: 2026-12-29
lang: en
tags:
  - benchmark
  - harness
  - cost
translation: harness-cost-comparison
---

A coding agent has two parts: the model, and the program around it. People call that program the harness. It writes the system prompt, defines the tools, and decides what goes back to the model.

The [technical report of MiniMax Code](https://github.com/MiniMax-AI/minimax-code/blob/main/docs/MiniMax_Code_Technical_Report.pdf) compares eight harnesses on one model. The scores of the best six are close. The tokens are not: the harness that uses the most needs almost three times as many as the one that uses the fewest. So the harness can change the bill a lot.

`zycode` starts from a small design, the one of [pi](https://github.com/earendil-works/pi). We expected it to cost less than MiniMax Code for the same work. We decided to test that, and to publish the result whatever it was.

**The short answer:** we did not show that `zycode` is cheaper than MiniMax Code, or than pi. pi passed the most tasks.

We develop `zycode`, and we ran this test ourselves. Read it with that in mind. The rules, the data and the scripts are public.

---

## 1. The result

We used 24 tasks of the [FrontierHarness Arena](https://github.com/frontier-harness-eval/arena) Lite set. Each program tried each task four times with the same model, Muse Ember 1.1. `zycode` ran with its Rust engine, `pi-rust`.

| Program | Passed | Total cost | Cost for each pass |
| --- | ---: | ---: | ---: |
| zycode 1.10.0 | 83 / 96 (86.5%) | $1.08 | $0.0130 |
| pi 1.12.0 | 90 / 96 (93.8%) | $1.28 | $0.0143 |
| MiniMax Code 0.9.2 | 81 / 96 (84.4%) | $1.02 | $0.0126 |

The cost for each pass counts the money of the failed runs too.

- **zycode and MiniMax Code:** the cost for each pass is 1.03 times as high, with a 95% interval from 0.85 to 1.24. The interval includes 1, so we cannot say which one is cheaper. The pass rates cannot be told apart either.
- **zycode and pi:** the cost for each pass is 0.91 times as high (0.77 to 1.11). That is no proof. pi passed 7 more runs of 96. The interval of that lead begins at exactly 0, so it is a sign, not a proof. It is not a sign in our favour.

There is one number that looks good for `zycode`. By the weighted tokens of the MiniMax report, a pass costs 25% less than with pi (7% to 38% less). We had not chosen that number to decide the test, so it does not decide it.

## 2. How we tried to be fair

- **Rules first.** We wrote down the two main numbers, and what counts as "better", before the first paid run.
- **One counter for all.** Every request went through the same small proxy. It counts the tokens and the cost. We did not use the numbers that each program reports about itself.
- **One provider, one model, default settings.** The programs were the released versions.
- **Failures cost money.** A cheap program that fails often is not cheap.
- **Tasks, not runs, are the sample.** Four runs of one task are alike. So the intervals draw whole tasks.

Three rules came after we had seen results. We dropped one task, because the provider gave all three programs an empty answer. We allowed a chess engine in the chess task, although our first rule did not. And we allowed programs to read the source of MuJoCo in a task about MuJoCo. The [report](https://github.com/zy1233/zycode/blob/main/docs/benchmarks/HARNESS-COMPARE-2026-12-28.md) (in Chinese) shows the other ways to count. None of them shows that `zycode` is cheaper.

## 3. What we learned

**The size of the first request says little about the bill.** The first request of MiniMax Code has about 15,600 tokens. That of `zycode` has 3,800, and that of pi 1,900. The total costs are still close, because almost all of that part comes from the cache. In our runs, 74% of the cost of `zycode` was output, and two thirds of the output was thinking.

**One round can mislead you.** After round one, `zycode` was one pass behind pi. In round four alone, it was four behind.

**More tasks help more than more rounds.** With 24 tasks, a real difference of 20% can easily stay hidden.

**Even the method can lean on luck.** We first drew random samples for the interval of the pass rates. With one start value, the interval did not touch 0. With another, it did. The exact answer is that it ends at 0. We now work it out exactly.

**The limits of an account can look like a bad agent.** In round three our key reached its weekly limit, and our script counted the runs that were cut off as failures. We fixed the script and ran them again. One of those runs had passed before the cut, and its second try failed. It was a run of MiniMax Code, so we say it here: with the first try, it would have 82 passes.

## 4. What we will look at in zycode

The failures showed us more than the totals did.

1. **A time limit for shell commands.** In one run a command never came back, and the task ended with no answer. The `zycode` that we tested has no default limit. MiniMax Code has one. **Update (December 29):** we added a default limit of 10 minutes. It is in release 1.12.0 (December 30).
2. **Write a usable result early.** `zycode` ran out of time 7 times, pi 3 times, MiniMax Code 2 times. One run spent its 15 minutes on a search for a better answer and saved none.
3. **Send the earlier thinking back to the model.** In this test pi did it, and `zycode` and MiniMax Code did not. We do not know if that is why pi passed more. **Correction (December 29):** we wrote here that it is a setting, so it is cheap to test. That was wrong. This model shows only a summary of its thinking. The whole thinking is encrypted, and `zycode` did not keep it, so we had to change the code first. Then we tested it on 10 tasks, two times for each side. `zycode` had failed 7 of these tasks before. With the thinking sent back it passed 19 of 20 runs, and without it 15 of 20, but each pass cost 5% more. The result did not meet the rules that we had set before the test, so it is a sign, not a proof. We still decided to turn it on by default for OpenRouter. That change is in release 1.12.0 (December 30). Section 7 of the [report](https://github.com/zy1233/zycode/blob/main/docs/benchmarks/HARNESS-COMPARE-2026-12-28.md) (in Chinese) has the details.
4. **Do more in one request.** MiniMax Code lets the model write a short program that calls many tools: 2.3 calls for each request, against 1.1 in `zycode`. The Python engine of `zycode` already has a similar [Code Mode](/blog/code-mode-design-and-tradeoffs-en/). The Rust engine, which we tested, does not. The lower total of MiniMax Code is not proven, so we will measure before we add it to the Rust engine. **Update (December 29):** we first tried a change of the prompt only, to get more tool calls in one request. The number of requests did not go down and the passes were the same, so we did not keep it. Code Mode in the Rust engine is still not tested.

One problem is already gone: 1.10.0 offered a web search tool also when no search service was set up. 1.11.0 does not.

## 5. Limits

This is one model, one provider and 24 tasks. Muse Ember 1.1 has a very cheap cache, so a program with long inputs pays little for them. With another model, the order can change. We tested `zycode` 1.10.0, not the newer 1.11.0. We did not submit the result to the Arena.

The data of each run and each request, and the scripts, are in [the repository](https://github.com/zy1233/zycode/tree/main/benchmarks/harness_trial). If you find a mistake, please open an issue.
