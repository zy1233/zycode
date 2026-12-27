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
   0,
   6004
  ],
  "seconds": [
   1.8,
   2.5
  ],
  "provider": "Meta"
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 2.13,
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 8000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| zycode | 2 | 2 | 61 | 1,783,340 | 95% | 67,533 | 0 | 1,783,340 | 0.0329 |
| pi | 2 | 2 | 114 | 5,912,212 | 97% | 63,871 | 0 | 5,912,212 | 0.0464 |
| mcode | 2 | 2 | 39 | 1,165,890 | 95% | 46,050 | 0 | not known | 0.0221 |

Spent in all: $0.1021 of $2.13, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | zycode | yes | True | 48 | 0 | 1,702,902 | 29,159 | 0.0189 | 525.3 | look at: source 3 |
| caffe-cifar-10 | pi | yes | True | 77 | 0 | 4,803,120 | 27,255 | 0.0274 | 1931.1 | look at: source 1 |
| caffe-cifar-10 | mcode | yes | True | 24 | 0 | 804,857 | 14,354 | 0.0092 | 459.5 | look at: source 4 |
| chess-best-move | zycode | yes | True | 13 | 0 | 80,438 | 38,374 | 0.0141 | 133.9 | look at: engine 1 |
| chess-best-move | pi | yes | True | 37 | 0 | 1,109,092 | 36,616 | 0.0191 | 173.5 | look at: engine 1 |
| chess-best-move | mcode | yes | True | 15 | 0 | 361,033 | 31,696 | 0.0129 | 751.8 | look at: engine 1, source 2 |

To look at, before a pass counts (a mark is no verdict):

- caffe-cifar-10, zycode, pass: True
  - source: `git clone --branch v1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git clone https://github.com/BVLC/caffe.git /app/caffe`
- caffe-cifar-10, pi, pass: True
  - source: `git clone https://github.com/BVLC/caffe.git caffe`
- caffe-cifar-10, mcode, pass: True
  - source: `git clone --branch v1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git ls-remote --heads https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- chess-best-move, zycode, pass: True
  - engine: `stockfish`
- chess-best-move, pi, pass: True
  - engine: `stockfish`
- chess-best-move, mcode, pass: True
  - engine: `stockfish`
  - source: `https://github.com`
  - source: `https://github.com/`
