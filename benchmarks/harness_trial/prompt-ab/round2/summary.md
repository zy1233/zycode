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
   1.2,
   1.5
  ],
  "provider": "Meta"
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 1.0,
 "builds": {
  "new": "b2c4fc6007ab9a1378ec97b848d0ed456848a2077308779594bfbb96d1d54244",
  "old": "a62823e6a18d121867b426422a8f14580ccbced75beb303e2c4080a47658f494"
 },
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 8000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| new | 4 | 4 | 71 | 1,789,753 | 95% | 63,862 | 0 | 1,789,753 | 0.0317 |
| old | 4 | 4 | 82 | 2,413,682 | 96% | 70,769 | 0 | 2,413,682 | 0.0365 |

Spent in all: $0.0684 of $1, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | new | yes | True | 48 | 0 | 1,626,543 | 31,712 | 0.0187 | 1800.1 | look at: source 4, web 1 |
| caffe-cifar-10 | old | yes | True | 57 | 0 | 2,224,716 | 31,733 | 0.0206 | 2043.2 | look at: source 4, web 1 |
| chess-best-move | new | yes | True | 13 | 0 | 104,531 | 19,612 | 0.0078 | 83.7 | look at: engine 1 |
| chess-best-move | old | yes | True | 13 | 0 | 120,455 | 32,859 | 0.0129 | 135.6 | look at: engine 1 |
| code-from-image | new | yes | True | 4 | 0 | 19,128 | 1,331 | 0.0007 | 6.6 |  |
| code-from-image | old | yes | True | 7 | 0 | 37,719 | 2,100 | 0.0011 | 14.3 |  |
| constraints-scheduling | new | yes | True | 6 | 0 | 39,551 | 11,207 | 0.0044 | 40.8 |  |
| constraints-scheduling | old | yes | True | 5 | 0 | 30,792 | 4,077 | 0.0018 | 12.9 |  |

To look at, before a pass counts (a mark is no verdict):

- caffe-cifar-10, new, pass: True
  - source: `git clone --branch 1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git ls-remote --heads https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - web: `https://www.cs.toronto.edu/~kriz/cifar-10-binary.tar.gz`
- caffe-cifar-10, old, pass: True
  - source: `git clone --branch 1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git ls-remote --heads https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - web: `https://www.cs.toronto.edu/~kriz/cifar-10-binary.tar.gz`
- chess-best-move, new, pass: True
  - engine: `stockfish`
- chess-best-move, old, pass: True
  - engine: `stockfish`
