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
| zycode | 2 | 1 | 74 | 3,820,714 | 98% | 50,559 | 0 | 3,820,714 | 0.0318 |
| pi | 2 | 2 | 97 | 5,906,104 | 97% | 58,873 | 0 | 5,906,104 | 0.0446 |
| mcode | 2 | 2 | 45 | 1,522,313 | 96% | 58,018 | 0 | not known | 0.0279 |

Spent in all: $0.1045 of $3.29, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | zycode | yes | True | 69 | 0 | 3,798,051 | 39,781 | 0.0278 | 2333.7 | look at: source 1 |
| caffe-cifar-10 | pi | yes | True | 72 | 0 | 5,264,266 | 32,985 | 0.0309 | 1088.3 | look at: source 3 |
| caffe-cifar-10 | mcode | yes | True | 32 | 0 | 1,195,745 | 19,631 | 0.0124 | 433.7 | look at: source 1 |
| chess-best-move | zycode | yes | False | 5 | 0 | 22,663 | 10,778 | 0.0040 | 900.0 | AgentTimeoutError; look at: engine 1 |
| chess-best-move | pi | yes | True | 25 | 0 | 641,838 | 25,888 | 0.0137 | 180.6 | look at: engine 1 |
| chess-best-move | mcode | yes | True | 13 | 0 | 326,568 | 38,387 | 0.0155 | 202.8 | look at: engine 1 |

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
