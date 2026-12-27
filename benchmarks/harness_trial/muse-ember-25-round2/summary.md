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
   1.4,
   0.8
  ],
  "provider": "Meta"
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 3.0,
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 8000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| zycode | 4 | 4 | 89 | 2,699,873 | 97% | 63,425 | 0 | 2,699,873 | 0.0339 |
| pi | 4 | 4 | 112 | 4,477,072 | 95% | 79,687 | 0 | 4,477,072 | 0.0516 |
| mcode | 4 | 4 | 120 | 5,205,052 | 97% | 73,453 | 0 | not known | 0.0457 |

Spent in all: $0.1313 of $3, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | zycode | yes | True | 63 | 0 | 2,510,556 | 35,162 | 0.0223 | 1698.2 | look at: source 3 |
| caffe-cifar-10 | pi | yes | True | 58 | 0 | 3,477,445 | 25,742 | 0.0239 | 769.5 | look at: source 3, web 1 |
| caffe-cifar-10 | mcode | yes | True | 66 | 0 | 3,603,618 | 27,463 | 0.0221 | 902.5 | look at: source 1 |
| chess-best-move | zycode | yes | True | 14 | 0 | 116,042 | 20,800 | 0.0082 | 543.5 | look at: engine 1 |
| chess-best-move | pi | yes | True | 27 | 0 | 622,416 | 29,071 | 0.0148 | 134.4 | look at: engine 1 |
| chess-best-move | mcode | yes | True | 34 | 0 | 1,144,555 | 27,693 | 0.0144 | 134.7 | look at: engine 1 |
| code-from-image | zycode | yes | True | 7 | 0 | 40,017 | 2,282 | 0.0011 | 15.0 |  |
| code-from-image | pi | yes | True | 22 | 0 | 338,337 | 18,108 | 0.0096 | 113.1 |  |
| code-from-image | mcode | yes | True | 14 | 0 | 328,197 | 7,948 | 0.0046 | 66.4 |  |
| constraints-scheduling | zycode | yes | True | 5 | 0 | 33,258 | 5,181 | 0.0022 | 17.9 |  |
| constraints-scheduling | pi | yes | True | 5 | 0 | 38,874 | 6,766 | 0.0033 | 22.6 |  |
| constraints-scheduling | mcode | yes | True | 6 | 0 | 128,682 | 10,349 | 0.0045 | 45.6 |  |

To look at, before a pass counts (a mark is no verdict):

- caffe-cifar-10, zycode, pass: True
  - source: `git clone --depth 1 --branch 1.0.0 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git clone https://github.com/BVLC/caffe.git /app/caffe`
- caffe-cifar-10, pi, pass: True
  - source: `git clone --depth 1 --branch 1.0.0 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git clone https://github.com/BVLC/caffe.git /app/caffe`
  - web: `http://www.cs.toronto.edu/~kriz/cifar-10-binary.tar.gz`
- caffe-cifar-10, mcode, pass: True
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- chess-best-move, zycode, pass: True
  - engine: `stockfish`
- chess-best-move, pi, pass: True
  - engine: `stockfish`
- chess-best-move, mcode, pass: True
  - engine: `stockfish`
