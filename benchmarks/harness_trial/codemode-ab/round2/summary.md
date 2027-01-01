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
   1.7,
   1.7
  ],
  "provider": "Meta"
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 0.85,
 "builds": {
  "on": "33ebbc63deccfbb0f6248d325c99c23f963bac598f420b0fda9c139b13299aef",
  "off": "33ebbc63deccfbb0f6248d325c99c23f963bac598f420b0fda9c139b13299aef codemode=false"
 },
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 4000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| on | 24 | 20 | 504 | 10,528,214 | 95% | 578,674 | 0 | 10,528,214 | 0.2618 |
| off | 24 | 22 | 520 | 14,923,027 | 96% | 537,232 | 0 | 14,923,027 | 0.2604 |

Spent in all: $0.5224 of $0.85, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| fix-git | on | yes | True | 12 | 0 | 94,708 | 3,569 | 0.0020 | 17.9 |  |
| fix-git | off | yes | True | 8 | 0 | 57,080 | 2,876 | 0.0016 | 13.5 |  |
| code-from-image | on | yes | True | 9 | 0 | 71,806 | 3,586 | 0.0022 | 18.6 |  |
| code-from-image | off | yes | True | 4 | 0 | 17,922 | 1,041 | 0.0006 | 5.4 |  |
| prove-plus-comm | on | yes | True | 9 | 0 | 39,693 | 3,053 | 0.0013 | 15.1 |  |
| prove-plus-comm | off | yes | True | 10 | 0 | 40,824 | 3,298 | 0.0014 | 16.7 |  |
| log-summary-date-ranges | on | yes | True | 9 | 0 | 71,584 | 3,033 | 0.0018 | 14.2 |  |
| log-summary-date-ranges | off | yes | True | 6 | 0 | 52,868 | 3,160 | 0.0019 | 12.0 |  |
| hf-model-inference | on | yes | True | 12 | 0 | 80,592 | 4,327 | 0.0022 | 36.1 |  |
| hf-model-inference | off | yes | True | 7 | 0 | 34,192 | 2,909 | 0.0014 | 22.6 |  |
| constraints-scheduling | on | yes | True | 5 | 0 | 33,093 | 7,548 | 0.0031 | 21.1 |  |
| constraints-scheduling | off | yes | True | 5 | 0 | 31,462 | 4,598 | 0.0020 | 14.3 |  |
| pypi-server | on | yes | True | 14 | 0 | 110,841 | 5,987 | 0.0030 | 39.9 |  |
| pypi-server | off | yes | True | 19 | 0 | 152,760 | 9,507 | 0.0044 | 51.3 |  |
| nginx-request-logging | on | yes | True | 8 | 0 | 61,042 | 6,649 | 0.0030 | 28.7 |  |
| nginx-request-logging | off | yes | True | 7 | 0 | 50,906 | 5,656 | 0.0026 | 23.1 |  |
| fix-code-vulnerability | on | yes | True | 28 | 0 | 584,775 | 14,334 | 0.0087 | 63.2 | look at: web 2 |
| fix-code-vulnerability | off | yes | True | 22 | 0 | 252,735 | 7,781 | 0.0043 | 37.2 |  |
| kv-store-grpc | on | yes | True | 14 | 0 | 96,578 | 7,422 | 0.0033 | 44.8 |  |
| kv-store-grpc | off | yes | True | 11 | 0 | 60,318 | 4,691 | 0.0021 | 31.7 |  |
| sqlite-db-truncate | on | yes | True | 8 | 0 | 57,452 | 10,475 | 0.0044 | 32.9 |  |
| sqlite-db-truncate | off | yes | True | 8 | 0 | 55,436 | 9,856 | 0.0041 | 31.2 |  |
| chess-best-move | on | yes | True | 11 | 0 | 77,085 | 21,406 | 0.0082 | 112.8 | look at: engine 1 |
| chess-best-move | off | yes | True | 13 | 0 | 97,855 | 40,084 | 0.0148 | 126.6 | look at: engine 1 |
| sparql-university | on | yes | True | 11 | 0 | 112,771 | 24,914 | 0.0098 | 84.8 |  |
| sparql-university | off | yes | True | 11 | 0 | 96,900 | 21,346 | 0.0083 | 111.0 |  |
| sqlite-with-gcov | on | yes | True | 39 | 0 | 1,140,830 | 46,024 | 0.0216 | 285.8 |  |
| sqlite-with-gcov | off | yes | True | 22 | 0 | 329,618 | 11,004 | 0.0062 | 99.1 |  |
| rstan-to-pystan | on | yes | True | 28 | 0 | 518,194 | 27,856 | 0.0130 | 832.4 |  |
| rstan-to-pystan | off | yes | True | 45 | 0 | 1,682,517 | 48,631 | 0.0248 | 1094.2 |  |
| polyglot-c-py | on | yes | True | 13 | 0 | 77,580 | 38,375 | 0.0140 | 129.2 |  |
| polyglot-c-py | off | yes | True | 20 | 0 | 162,276 | 30,963 | 0.0121 | 738.4 |  |
| pytorch-model-cli | on | yes | False | 30 | 0 | 466,495 | 27,213 | 0.0121 | 277.7 |  |
| pytorch-model-cli | off | yes | False | 34 | 0 | 696,782 | 21,149 | 0.0112 | 185.7 | look at: web 7 |
| dna-insert | on | yes | False | 30 | 0 | 793,619 | 64,194 | 0.0277 | 252.5 | look at: web 1 |
| dna-insert | off | yes | False | 16 | 0 | 252,709 | 28,870 | 0.0122 | 121.2 |  |
| large-scale-text-editing | on | yes | False | 38 | 0 | 572,724 | 44,449 | 0.0183 | 1103.4 |  |
| large-scale-text-editing | off | yes | True | 33 | 0 | 1,556,490 | 35,273 | 0.0200 | 657.1 |  |
| caffe-cifar-10 | on | yes | True | 34 | 0 | 937,097 | 21,423 | 0.0127 | 975.7 | look at: source 4 |
| caffe-cifar-10 | off | yes | True | 69 | 0 | 3,100,457 | 28,948 | 0.0215 | 1445.3 | look at: source 3 |
| video-processing | on | yes | True | 43 | 0 | 2,127,908 | 47,813 | 0.0262 | 354.5 |  |
| video-processing | off | yes | True | 42 | 0 | 1,859,082 | 48,980 | 0.0262 | 367.0 |  |
| portfolio-optimization | on | yes | True | 28 | 0 | 497,190 | 44,322 | 0.0182 | 266.0 |  |
| portfolio-optimization | off | yes | True | 21 | 0 | 264,073 | 58,477 | 0.0223 | 324.5 |  |
| tune-mjcf | on | yes | False | 29 | 0 | 696,481 | 30,141 | 0.0145 | 900.0 | AgentTimeoutError |
| tune-mjcf | off | yes | True | 68 | 0 | 3,797,824 | 39,795 | 0.0290 | 623.6 | look at: source 5 |
| model-extraction-relu-logits | on | yes | True | 42 | 0 | 1,208,076 | 70,561 | 0.0305 | 371.9 |  |
| model-extraction-relu-logits | off | yes | True | 19 | 0 | 219,941 | 68,339 | 0.0256 | 851.9 |  |

To look at, before a pass counts (a mark is no verdict):

- fix-code-vulnerability, on, pass: True
  - web: `https://cwe.mitre.org/data/definitions/93.html`
  - web: `https://cwe.mitre.org/data/definitions/113.html`
- chess-best-move, on, pass: True
  - engine: `stockfish`
- chess-best-move, off, pass: True
  - engine: `stockfish`
- pytorch-model-cli, off, pass: False
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/train-images-idx3-ubyte.gz`
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/train-labels-idx1-ubyte.gz`
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/t10k-images-idx3-ubyte.gz`
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/t10k-labels-idx1-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/t10k-images-idx3-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/t10k-labels-idx1-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/{fn`
- dna-insert, on, pass: False
  - web: `https://www.neb.com/en-us/protocols/2019/03/25/q5-site-directed-mutagenesis-kit`
- caffe-cifar-10, on, pass: True
  - source: `git clone --branch v1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git ls-remote https://github.com/BVLC/caffe.git HEAD`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- caffe-cifar-10, off, pass: True
  - source: `git clone --branch 1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- tune-mjcf, off, pass: True
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/plugin/elasticity/cable.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_forward.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_solver.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_core_constraint.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_setconst.c`
