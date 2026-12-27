# Trial of the harness comparison

A check of the chain with one attempt for each task. It does not compare the programs.

```json
{
 "free_requests_left_today": 1000,
 "free_requests_per_day": 1000,
 "providers": [
  "Meta"
 ],
 "tags": [
  "meta"
 ],
 "price": [
  {
   "input": 0.07,
   "cached": 0.002,
   "output": 0.35
  }
 ],
 "context": 1048576,
 "max_output": 943718,
 "quantization": "unknown",
 "tools": true,
 "model_check": {
  "calls_tools": true,
  "input": [
   6068,
   6068
  ],
  "cached": [
   6004,
   6004
  ],
  "seconds": [
   1.3,
   0.8
  ],
  "provider": "Meta"
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 2.5,
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 8000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| zycode | 2 | 2 | 53 | 1,555,015 | 96% | 47,704 | 0 | 1,555,015 | 0.0243 |
| pi | 2 | 2 | 61 | 1,679,318 | 93% | 47,321 | 0 | 1,679,318 | 0.0277 |
| mcode | 2 | 2 | 49 | 2,202,052 | 96% | 35,718 | 0 | not known | 0.0228 |

Spent in all: $0.0750 of $2.5, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | zycode | yes | True | 43 | 0 | 1,502,320 | 23,091 | 0.0153 | 1246.6 | look at: source 4 |
| caffe-cifar-10 | pi | yes | True | 38 | 0 | 1,274,957 | 16,607 | 0.0130 | 378.1 | look at: source 2 |
| caffe-cifar-10 | mcode | yes | True | 37 | 0 | 1,931,253 | 17,618 | 0.0147 | 663.8 | look at: source 3 |
| chess-best-move | zycode | yes | True | 10 | 0 | 52,695 | 24,613 | 0.0090 | 272.7 | look at: engine 1 |
| chess-best-move | pi | yes | True | 23 | 0 | 404,361 | 30,714 | 0.0147 | 127.8 | look at: engine 1 |
| chess-best-move | mcode | yes | True | 12 | 0 | 270,799 | 18,100 | 0.0081 | 75.7 | look at: engine 1 |

To look at, before a pass counts (a mark is no verdict):

- caffe-cifar-10, zycode, pass: True
  - source: `git clone --branch 1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git ls-remote --heads https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- caffe-cifar-10, pi, pass: True
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- caffe-cifar-10, mcode, pass: True
  - source: `git clone --branch v1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- chess-best-move, zycode, pass: True
  - engine: `stockfish`
- chess-best-move, pi, pass: True
  - engine: `stockfish`
- chess-best-move, mcode, pass: True
  - engine: `stockfish`
