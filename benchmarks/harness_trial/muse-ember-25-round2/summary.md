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
| zycode | 1 | 1 | 63 | 2,510,556 | 97% | 35,162 | 0 | 2,510,556 | 0.0223 |
| pi | 1 | 1 | 58 | 3,477,445 | 97% | 25,742 | 0 | 3,477,445 | 0.0239 |
| mcode | 1 | 1 | 66 | 3,603,618 | 98% | 27,463 | 0 | not known | 0.0221 |

Spent in all: $0.0685 of $3, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | zycode | yes | True | 63 | 0 | 2,510,556 | 35,162 | 0.0223 | 1698.2 | look at: source 3 |
| caffe-cifar-10 | pi | yes | True | 58 | 0 | 3,477,445 | 25,742 | 0.0239 | 769.5 | look at: source 3, web 1 |
| caffe-cifar-10 | mcode | yes | True | 66 | 0 | 3,603,618 | 27,463 | 0.0221 | 902.5 | look at: source 1 |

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
