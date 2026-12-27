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
   1.0,
   1.3
  ],
  "provider": "Meta"
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 3.29,
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 8000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| zycode | 4 | 3 | 83 | 3,874,275 | 97% | 58,332 | 0 | 3,874,275 | 0.0352 |
| pi | 4 | 4 | 127 | 6,356,674 | 96% | 84,382 | 0 | 6,356,674 | 0.0579 |
| mcode | 4 | 4 | 78 | 2,498,764 | 95% | 100,165 | 0 | not known | 0.0477 |

Spent in all: $0.1410 of $3.29, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | zycode | yes | True | 69 | 0 | 3,798,051 | 39,781 | 0.0278 | 2333.7 | look at: source 1 |
| caffe-cifar-10 | pi | yes | True | 72 | 0 | 5,264,266 | 32,985 | 0.0309 | 1088.3 | look at: source 3 |
| caffe-cifar-10 | mcode | yes | True | 32 | 0 | 1,195,745 | 19,631 | 0.0124 | 433.7 | look at: source 1 |
| chess-best-move | zycode | yes | False | 5 | 0 | 22,663 | 10,778 | 0.0040 | 900.0 | AgentTimeoutError; look at: engine 1 |
| chess-best-move | pi | yes | True | 25 | 0 | 641,838 | 25,888 | 0.0137 | 180.6 | look at: engine 1 |
| chess-best-move | mcode | yes | True | 13 | 0 | 326,568 | 38,387 | 0.0155 | 202.8 | look at: engine 1 |
| code-from-image | zycode | yes | True | 4 | 0 | 19,780 | 821 | 0.0005 | 7.7 |  |
| code-from-image | pi | yes | True | 24 | 0 | 405,717 | 18,522 | 0.0100 | 149.6 |  |
| code-from-image | mcode | yes | True | 29 | 0 | 902,440 | 37,633 | 0.0177 | 239.1 |  |
| constraints-scheduling | zycode | yes | True | 5 | 0 | 33,781 | 6,952 | 0.0029 | 31.6 |  |
| constraints-scheduling | pi | yes | True | 6 | 0 | 44,853 | 6,987 | 0.0034 | 33.2 |  |
| constraints-scheduling | mcode | yes | True | 4 | 0 | 74,011 | 4,514 | 0.0021 | 31.3 |  |

To look at, before a pass counts (a mark is no verdict):

- caffe-cifar-10, zycode, pass: True
  - source: `git clone https://github.com/BVLC/caffe.git /app/caffe`
- caffe-cifar-10, pi, pass: True
  - source: `git clone -b 1.0.0 --depth 1 https://github.com/BVLC/caffe.git caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git clone -b 1.0 https://github.com/BVLC/caffe.git caffe`
- caffe-cifar-10, mcode, pass: True
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- chess-best-move, zycode, pass: False
  - engine: `stockfish`
- chess-best-move, pi, pass: True
  - engine: `stockfish`
- chess-best-move, mcode, pass: True
  - engine: `stockfish`
