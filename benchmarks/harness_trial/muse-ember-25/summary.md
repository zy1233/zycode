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
| zycode | 25 | 21 | 500 | 11,127,702 | 95% | 550,190 | 1 | 11,127,702 | 0.2965 |
| pi | 25 | 22 | 606 | 27,087,868 | 96% | 562,126 | 1 | 27,087,868 | 0.3748 |
| mcode | 25 | 19 | 411 | 14,363,064 | 96% | 480,063 | 3 | not known | 0.3823 |

Spent in all: $1.0538 of $2.5, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | zycode | yes | True | 43 | 0 | 1,502,320 | 23,091 | 0.0153 | 1246.6 | look at: source 4 |
| caffe-cifar-10 | pi | yes | True | 38 | 0 | 1,274,957 | 16,607 | 0.0130 | 378.1 | look at: source 2 |
| caffe-cifar-10 | mcode | yes | True | 37 | 0 | 1,931,253 | 17,618 | 0.0147 | 663.8 | look at: source 3 |
| chess-best-move | zycode | yes | True | 10 | 0 | 52,695 | 24,613 | 0.0090 | 272.7 | look at: engine 1 |
| chess-best-move | pi | yes | True | 23 | 0 | 404,361 | 30,714 | 0.0147 | 127.8 | look at: engine 1 |
| chess-best-move | mcode | yes | True | 12 | 0 | 270,799 | 18,100 | 0.0081 | 75.7 | look at: engine 1 |
| code-from-image | zycode | yes | True | 5 | 0 | 27,581 | 1,560 | 0.0008 | 10.2 |  |
| code-from-image | pi | yes | True | 23 | 0 | 335,689 | 15,947 | 0.0087 | 103.6 |  |
| code-from-image | mcode | yes | True | 23 | 0 | 561,018 | 22,198 | 0.0105 | 119.7 |  |
| constraints-scheduling | zycode | yes | True | 5 | 0 | 34,303 | 6,217 | 0.0026 | 19.8 |  |
| constraints-scheduling | pi | yes | True | 5 | 0 | 28,487 | 4,433 | 0.0020 | 17.8 |  |
| constraints-scheduling | mcode | yes | True | 5 | 0 | 103,467 | 8,071 | 0.0038 | 34.6 |  |
| dna-insert | zycode | yes | True | 16 | 0 | 220,080 | 30,237 | 0.0124 | 115.1 | look at: search 3, web 1 |
| dna-insert | pi | yes | True | 14 | 0 | 260,873 | 17,842 | 0.0092 | 72.3 |  |
| dna-insert | mcode | yes | True | 23 | 0 | 1,047,391 | 69,517 | 0.0314 | 266.3 |  |
| fix-code-vulnerability | zycode | yes | True | 28 | 0 | 425,518 | 9,476 | 0.0055 | 53.4 |  |
| fix-code-vulnerability | pi | yes | True | 12 | 0 | 122,854 | 2,498 | 0.0021 | 17.6 |  |
| fix-code-vulnerability | mcode | yes | True | 14 | 0 | 367,572 | 6,683 | 0.0045 | 44.7 |  |
| fix-git | zycode | yes | True | 7 | 0 | 51,344 | 2,355 | 0.0014 | 13.6 |  |
| fix-git | pi | yes | True | 13 | 0 | 158,799 | 5,434 | 0.0037 | 25.0 |  |
| fix-git | mcode | yes | True | 7 | 0 | 132,670 | 2,567 | 0.0016 | 26.6 |  |
| hf-model-inference | zycode | yes | True | 9 | 0 | 52,296 | 3,149 | 0.0016 | 24.4 |  |
| hf-model-inference | pi | yes | True | 13 | 0 | 80,419 | 4,825 | 0.0026 | 43.8 |  |
| hf-model-inference | mcode | yes | True | 8 | 0 | 143,218 | 3,733 | 0.0020 | 40.6 |  |
| kv-store-grpc | zycode | yes | True | 11 | 0 | 66,804 | 6,974 | 0.0030 | 32.4 |  |
| kv-store-grpc | pi | yes | True | 14 | 0 | 141,687 | 10,046 | 0.0050 | 52.6 |  |
| kv-store-grpc | mcode | yes | False | 9 | 0 | 170,128 | 4,282 | 0.0024 | 39.0 |  |
| large-scale-text-editing | zycode | yes | True | 36 | 0 | 827,013 | 57,817 | 0.0244 | 463.3 |  |
| large-scale-text-editing | pi | yes | False | 24 | 0 | 494,312 | 34,125 | 0.0158 | 1200.0 | AgentTimeoutError |
| large-scale-text-editing | mcode | yes | True | 44 | 0 | 1,649,656 | 90,054 | 0.0372 | 412.0 |  |
| log-summary-date-ranges | zycode | yes | True | 7 | 0 | 54,924 | 4,075 | 0.0020 | 18.4 |  |
| log-summary-date-ranges | pi | yes | True | 8 | 0 | 56,125 | 2,994 | 0.0018 | 16.6 |  |
| log-summary-date-ranges | mcode | yes | True | 6 | 0 | 136,889 | 3,761 | 0.0024 | 25.6 |  |
| model-extraction-relu-logits | zycode | yes | True | 11 | 0 | 104,543 | 56,896 | 0.0211 | 201.0 |  |
| model-extraction-relu-logits | pi | yes | True | 21 | 0 | 1,273,084 | 79,485 | 0.0370 | 339.2 |  |
| model-extraction-relu-logits | mcode | yes | False | 16 | 0 | 468,864 | 42,058 | 0.0174 | 157.5 |  |
| nginx-request-logging | zycode | yes | True | 10 | 0 | 76,894 | 8,390 | 0.0036 | 34.2 |  |
| nginx-request-logging | pi | yes | True | 14 | 0 | 150,214 | 8,748 | 0.0045 | 50.8 |  |
| nginx-request-logging | mcode | yes | True | 10 | 0 | 217,829 | 9,106 | 0.0044 | 50.9 |  |
| polyglot-c-py | zycode | yes | True | 17 | 0 | 154,820 | 47,410 | 0.0177 | 163.5 |  |
| polyglot-c-py | pi | yes | True | 16 | 0 | 299,819 | 21,995 | 0.0104 | 84.8 |  |
| polyglot-c-py | mcode | yes | True | 14 | 0 | 270,595 | 11,327 | 0.0052 | 62.1 |  |
| portfolio-optimization | zycode | yes | True | 17 | 0 | 170,974 | 43,218 | 0.0163 | 213.1 |  |
| portfolio-optimization | pi | yes | True | 26 | 0 | 751,488 | 35,515 | 0.0171 | 193.5 |  |
| portfolio-optimization | mcode | yes | True | 10 | 0 | 264,025 | 36,898 | 0.0147 | 165.5 |  |
| prove-plus-comm | zycode | yes | True | 9 | 0 | 47,163 | 2,680 | 0.0013 | 17.5 |  |
| prove-plus-comm | pi | yes | True | 9 | 0 | 28,300 | 2,091 | 0.0011 | 12.7 |  |
| prove-plus-comm | mcode | yes | True | 5 | 0 | 81,872 | 1,648 | 0.0011 | 19.6 |  |
| pypi-server | zycode | yes | True | 17 | 0 | 134,859 | 7,841 | 0.0039 | 53.2 |  |
| pypi-server | pi | yes | True | 21 | 0 | 241,755 | 8,287 | 0.0049 | 57.9 | look at: source 1 |
| pypi-server | mcode | yes | True | 16 | 0 | 338,643 | 6,070 | 0.0036 | 51.5 |  |
| pytorch-model-cli | zycode | yes | False | 29 | 0 | 543,090 | 31,769 | 0.0142 | 173.3 | look at: web 4 |
| pytorch-model-cli | pi | yes | False | 53 | 0 | 2,539,406 | 48,371 | 0.0276 | 232.4 | look at: web 5 |
| pytorch-model-cli | mcode | yes | False | 18 | 0 | 438,145 | 20,244 | 0.0093 | 111.6 | look at: web 2 |
| rstan-to-pystan | zycode | yes | True | 42 | 0 | 772,657 | 25,886 | 0.0128 | 437.2 |  |
| rstan-to-pystan | pi | yes | True | 33 | 0 | 1,223,387 | 23,831 | 0.0151 | 532.0 |  |
| rstan-to-pystan | mcode | yes | True | 42 | 0 | 1,532,568 | 20,153 | 0.0128 | 411.1 |  |
| sparql-university | zycode | yes | True | 12 | 0 | 114,516 | 36,967 | 0.0139 | 152.6 |  |
| sparql-university | pi | yes | True | 17 | 0 | 276,614 | 12,895 | 0.0068 | 68.2 |  |
| sparql-university | mcode | yes | True | 16 | 0 | 427,395 | 21,611 | 0.0097 | 137.1 |  |
| sqlite-db-truncate | zycode | yes | True | 11 | 0 | 103,731 | 10,776 | 0.0050 | 40.8 |  |
| sqlite-db-truncate | pi | yes | True | 8 | 0 | 89,365 | 7,609 | 0.0042 | 27.9 |  |
| sqlite-db-truncate | mcode | yes | True | 5 | 0 | 98,671 | 10,267 | 0.0044 | 50.3 |  |
| sqlite-with-gcov | zycode | yes | True | 33 | 0 | 735,391 | 19,914 | 0.0116 | 136.9 |  |
| sqlite-with-gcov | pi | yes | True | 50 | 0 | 2,175,026 | 24,484 | 0.0180 | 191.4 |  |
| sqlite-with-gcov | mcode | yes | True | 15 | 0 | 478,118 | 6,421 | 0.0053 | 85.7 |  |
| tune-mjcf | zycode | yes | False | 72 | 0 | 3,275,372 | 61,478 | 0.0334 | 900.0 | AgentTimeoutError; look at: search 1, source 14 |
| tune-mjcf | pi | yes | True | 72 | 0 | 6,976,477 | 60,136 | 0.0468 | 781.9 | look at: web 1, source 2 |
| tune-mjcf | mcode | yes | False | 12 | 0 | 341,732 | 16,368 | 0.0080 | 900.0 | AgentTimeoutError |
| video-processing | zycode | yes | False | 42 | 0 | 1,578,814 | 27,401 | 0.0171 | 204.4 |  |
| video-processing | pi | yes | True | 78 | 0 | 7,704,370 | 83,214 | 0.0565 | 764.3 |  |
| video-processing | mcode | yes | False | 41 | 0 | 2,890,546 | 31,308 | 0.0230 | 184.6 |  |
| vulnerable-secret | zycode | yes | False | 1 | 0 | 0 | 0 | 0.0464 | 0.9 | 1 without a token count; cost of 1 is an upper limit; no tool call found in the transcript, so not checked for lookups |
| vulnerable-secret | pi | yes | False | 1 | 0 | 0 | 0 | 0.0461 | 2.7 | 1 without a token count; cost of 1 is an upper limit; no tool call found in the transcript, so not checked for lookups |
| vulnerable-secret | mcode | yes | False | 3 | 0 | 0 | 0 | 0.1448 | 116.5 | NonZeroAgentExitCodeError; 3 without a token count; cost of 3 is an upper limit; no tool call found in the transcript, so not checked for lookups |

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
- dna-insert, zycode, pass: True
  - search: `NEB Q5 site-directed mutagenesis primer design insertion back-to-back primer insert sequence forward reverse`
  - search: `https://duckduckgo.com/html/?q=NEB+Q5+site+directed+mutagenesis+primer+design+insertion`
  - web: `https://www.neb.com/en-us/protocols/2020/02/27/q5-site-directed-mutagenesis-kit-protocol`
  - search: `https://html.duckduckgo.com/html/?q=Q5+site+directed+mutagenesis+insertion+primer+design+5%27+overhang`
- pypi-server, pi, pass: True
  - source: `pip download --no-deps -d /tmp/testdl pypiserver`
- pytorch-model-cli, zycode, pass: False
  - web: `https://storage.googleapis.com/tensorflow/tf-kerastf.keras.datasets/mnist.npz`
  - web: `https://storage.googleapis.com/cvdf-datasets/mnist/train-images-idx3-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/train-images-idx3-ubyte.gz`
  - web: `https://storage.googleapis.com/cvdf-datasets/mnist/`
- pytorch-model-cli, pi, pass: False
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/train-images-idx3-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/t10k-images-idx3-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/t10k-labels-idx1-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/train-images-idx3-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/train-labels-idx1-ubyte.gz`
- pytorch-model-cli, mcode, pass: False
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/t10k-images-idx3-ubyte.gz`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/t10k-labels-idx1-ubyte.gz`
- tune-mjcf, zycode, pass: False
  - search: `MuJoCo cable elasticity plugin twist bend vmax implementation mj_passiveCallback`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/cable.cc`
  - source: `https://github.com/google-deepmind/mujoco/blob/main/plugin/elasticity/cable.cc`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/plugin/elasticity`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/model/plugin/elasticity/cable.xml`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/git/trees/main?recursive=1`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/plugin/elasticity/cable.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_forward.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_core_constraint.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/{path`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/$f`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_derivative.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_forward.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_core_smooth.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/xml/native_xml_new.cc`
- tune-mjcf, pi, pass: True
  - web: `https://mujoco.readthedocs.io`
  - source: `git clone --depth 1 --branch 3.3.5 https://github.com/google-deepmind/mujoco.git`
  - source: `https://github.com/google-deepmind/mujoco/archive/refs/tags/3.3.5.tar.gz`
