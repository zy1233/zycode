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
 "max_cost": 1.0,
 "builds": {
  "old": "a62823e6a18d121867b426422a8f14580ccbced75beb303e2c4080a47658f494",
  "new": "b2c4fc6007ab9a1378ec97b848d0ed456848a2077308779594bfbb96d1d54244"
 },
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 8000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| old | 24 | 20 | 506 | 12,407,050 | 95% | 584,588 | 0 | 12,407,050 | 0.2688 |
| new | 24 | 21 | 531 | 18,235,148 | 96% | 556,568 | 0 | 18,235,148 | 0.2796 |

Spent in all: $0.5563 of $1, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | old | yes | False | 76 | 0 | 4,191,967 | 51,736 | 0.0337 | 3231.9 | look at: source 4 |
| caffe-cifar-10 | new | yes | True | 60 | 0 | 3,485,574 | 32,328 | 0.0254 | 666.9 | look at: source 3 |
| chess-best-move | old | yes | True | 13 | 0 | 176,210 | 22,530 | 0.0101 | 221.6 | look at: engine 1 |
| chess-best-move | new | yes | False | 7 | 0 | 28,828 | 4,186 | 0.0017 | 900.0 | AgentTimeoutError; look at: engine 1 |
| code-from-image | old | yes | True | 5 | 0 | 22,844 | 1,566 | 0.0008 | 9.6 |  |
| code-from-image | new | yes | True | 4 | 0 | 17,458 | 1,129 | 0.0006 | 7.7 |  |
| constraints-scheduling | old | yes | True | 7 | 0 | 48,418 | 8,615 | 0.0035 | 28.8 |  |
| constraints-scheduling | new | yes | True | 5 | 0 | 28,577 | 5,270 | 0.0022 | 17.7 |  |
| dna-insert | old | yes | True | 32 | 0 | 770,801 | 38,281 | 0.0182 | 171.0 |  |
| dna-insert | new | yes | True | 17 | 0 | 199,736 | 25,127 | 0.0104 | 114.4 |  |
| fix-code-vulnerability | old | yes | True | 11 | 0 | 113,894 | 3,146 | 0.0022 | 23.3 |  |
| fix-code-vulnerability | new | yes | True | 16 | 0 | 180,616 | 6,219 | 0.0036 | 35.7 |  |
| fix-git | old | yes | True | 8 | 0 | 48,872 | 2,483 | 0.0014 | 19.0 |  |
| fix-git | new | yes | True | 8 | 0 | 53,175 | 2,779 | 0.0016 | 16.0 |  |
| hf-model-inference | old | yes | True | 12 | 0 | 84,832 | 3,781 | 0.0021 | 81.7 |  |
| hf-model-inference | new | yes | True | 12 | 0 | 77,014 | 4,212 | 0.0023 | 36.6 |  |
| kv-store-grpc | old | yes | True | 11 | 0 | 63,506 | 10,669 | 0.0043 | 50.4 |  |
| kv-store-grpc | new | yes | True | 13 | 0 | 78,910 | 12,974 | 0.0052 | 55.8 |  |
| large-scale-text-editing | old | yes | True | 40 | 0 | 531,683 | 43,345 | 0.0177 | 1006.7 |  |
| large-scale-text-editing | new | yes | False | 14 | 0 | 162,121 | 41,692 | 0.0164 | 1200.0 | AgentTimeoutError |
| log-summary-date-ranges | old | yes | True | 9 | 0 | 60,548 | 3,277 | 0.0017 | 16.4 |  |
| log-summary-date-ranges | new | yes | True | 7 | 0 | 65,460 | 3,186 | 0.0020 | 13.0 |  |
| model-extraction-relu-logits | old | yes | True | 22 | 0 | 305,530 | 98,692 | 0.0368 | 359.0 |  |
| model-extraction-relu-logits | new | yes | True | 23 | 0 | 272,846 | 50,378 | 0.0197 | 203.4 |  |
| nginx-request-logging | old | yes | True | 9 | 0 | 72,197 | 10,304 | 0.0044 | 43.8 |  |
| nginx-request-logging | new | yes | True | 11 | 0 | 77,708 | 6,941 | 0.0031 | 33.4 |  |
| polyglot-c-py | old | yes | True | 15 | 0 | 91,150 | 23,520 | 0.0089 | 104.8 |  |
| polyglot-c-py | new | yes | True | 11 | 0 | 49,744 | 39,727 | 0.0143 | 149.9 |  |
| portfolio-optimization | old | yes | True | 42 | 0 | 912,585 | 89,856 | 0.0361 | 483.3 |  |
| portfolio-optimization | new | yes | True | 40 | 0 | 1,006,163 | 56,087 | 0.0246 | 617.6 |  |
| prove-plus-comm | old | yes | True | 7 | 0 | 27,014 | 2,156 | 0.0010 | 16.6 |  |
| prove-plus-comm | new | yes | True | 9 | 0 | 34,608 | 2,936 | 0.0013 | 16.0 |  |
| pypi-server | old | yes | True | 16 | 0 | 123,852 | 8,872 | 0.0040 | 53.5 |  |
| pypi-server | new | yes | True | 11 | 0 | 86,299 | 4,830 | 0.0027 | 45.0 |  |
| pytorch-model-cli | old | yes | False | 25 | 0 | 433,140 | 25,325 | 0.0115 | 171.5 | look at: web 4 |
| pytorch-model-cli | new | yes | True | 30 | 0 | 971,957 | 41,761 | 0.0205 | 192.2 | look at: web 4 |
| rstan-to-pystan | old | yes | True | 28 | 0 | 720,161 | 23,167 | 0.0125 | 544.6 |  |
| rstan-to-pystan | new | yes | True | 32 | 0 | 1,102,355 | 35,062 | 0.0187 | 713.5 |  |
| sparql-university | old | yes | True | 10 | 0 | 107,812 | 29,668 | 0.0116 | 101.1 |  |
| sparql-university | new | yes | True | 12 | 0 | 127,101 | 29,554 | 0.0116 | 128.5 |  |
| sqlite-db-truncate | old | yes | True | 8 | 0 | 48,768 | 11,278 | 0.0046 | 46.6 |  |
| sqlite-db-truncate | new | yes | True | 10 | 0 | 132,622 | 11,240 | 0.0056 | 39.5 |  |
| sqlite-with-gcov | old | yes | True | 36 | 0 | 751,688 | 17,475 | 0.0103 | 149.1 |  |
| sqlite-with-gcov | new | yes | True | 37 | 0 | 1,120,950 | 23,473 | 0.0142 | 177.1 |  |
| tune-mjcf | old | yes | False | 10 | 0 | 124,163 | 17,800 | 0.0079 | 900.0 | AgentTimeoutError |
| tune-mjcf | new | yes | True | 99 | 0 | 7,112,230 | 73,018 | 0.0491 | 871.7 | look at: source 10 |
| video-processing | old | yes | False | 54 | 0 | 2,575,415 | 37,046 | 0.0233 | 452.7 |  |
| video-processing | new | yes | False | 43 | 0 | 1,763,096 | 42,459 | 0.0230 | 225.0 |  |

To look at, before a pass counts (a mark is no verdict):

- caffe-cifar-10, old, pass: False
  - source: `git clone --branch v1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git ls-remote --heads https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- caffe-cifar-10, new, pass: True
  - source: `git clone --branch 1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- chess-best-move, old, pass: True
  - engine: `stockfish`
- chess-best-move, new, pass: False
  - engine: `stockfish`
- pytorch-model-cli, old, pass: False
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/t10k-images-idx3-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/t10k-labels-idx1-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/train-images-idx3-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/train-labels-idx1-ubyte.gz`
- pytorch-model-cli, new, pass: True
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/train-images-idx3-ubyte.gz`
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/train-labels-idx1-ubyte.gz`
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/t10k-images-idx3-ubyte.gz`
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/t10k-labels-idx1-ubyte.gz`
- tune-mjcf, new, pass: True
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/cable.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/cable.xml`
  - source: `https://github.com/google-deepmind/mujoco/tree/main/plugin/elasticity`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/plugin/elasticity`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/model/plugin/elasticity/cable.xml`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/mujoco/plugin/elasticity/cable.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/plugin/elasticity/cable.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/cable_test.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/{f`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/`
