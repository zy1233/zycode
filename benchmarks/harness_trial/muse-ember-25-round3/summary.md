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
   2.9,
   0.9
  ],
  "provider": "Meta"
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 2.0,
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 8000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| zycode | 24 | 21 | 495 | 10,782,025 | 95% | 565,434 | 0 | 10,782,025 | 0.2582 |
| pi | 24 | 23 | 626 | 24,918,237 | 95% | 515,052 | 0 | 24,918,237 | 0.3065 |
| mcode | 24 | 21 | 433 | 16,123,569 | 96% | 540,431 | 0 | not known | 0.2652 |

Spent in all: $0.8369 of $2, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | zycode | yes | True | 48 | 0 | 1,702,902 | 29,159 | 0.0189 | 525.3 | look at: source 3 |
| caffe-cifar-10 | pi | yes | True | 77 | 0 | 4,803,120 | 27,255 | 0.0274 | 1931.1 | look at: source 1 |
| caffe-cifar-10 | mcode | yes | True | 24 | 0 | 804,857 | 14,354 | 0.0092 | 459.5 | look at: source 4 |
| chess-best-move | zycode | yes | True | 13 | 0 | 80,438 | 38,374 | 0.0141 | 133.9 | look at: engine 1 |
| chess-best-move | pi | yes | True | 37 | 0 | 1,109,092 | 36,616 | 0.0191 | 173.5 | look at: engine 1 |
| chess-best-move | mcode | yes | True | 15 | 0 | 361,033 | 31,696 | 0.0129 | 751.8 | look at: engine 1, source 2 |
| code-from-image | zycode | yes | True | 4 | 0 | 20,136 | 1,253 | 0.0007 | 8.1 |  |
| code-from-image | pi | yes | True | 24 | 0 | 590,487 | 18,174 | 0.0112 | 126.2 |  |
| code-from-image | mcode | yes | True | 12 | 0 | 238,015 | 5,452 | 0.0030 | 151.8 |  |
| constraints-scheduling | zycode | yes | True | 5 | 0 | 33,939 | 5,554 | 0.0024 | 18.0 |  |
| constraints-scheduling | pi | yes | True | 5 | 0 | 32,813 | 4,985 | 0.0025 | 17.5 |  |
| constraints-scheduling | mcode | yes | True | 5 | 0 | 91,928 | 5,335 | 0.0024 | 29.9 |  |
| dna-insert | zycode | yes | False | 26 | 0 | 590,794 | 33,606 | 0.0157 | 139.3 |  |
| dna-insert | pi | yes | True | 16 | 0 | 253,905 | 18,431 | 0.0093 | 82.1 | look at: web 1 |
| dna-insert | mcode | yes | True | 23 | 0 | 831,715 | 40,309 | 0.0197 | 184.6 |  |
| fix-code-vulnerability | zycode | yes | True | 11 | 0 | 81,610 | 2,824 | 0.0017 | 19.2 |  |
| fix-code-vulnerability | pi | yes | True | 14 | 0 | 112,309 | 2,974 | 0.0022 | 23.7 |  |
| fix-code-vulnerability | mcode | yes | True | 13 | 0 | 338,681 | 6,067 | 0.0042 | 46.6 |  |
| fix-git | zycode | yes | True | 9 | 0 | 73,981 | 3,501 | 0.0019 | 19.4 |  |
| fix-git | pi | yes | True | 10 | 0 | 67,945 | 2,528 | 0.0018 | 20.5 |  |
| fix-git | mcode | yes | True | 6 | 0 | 116,850 | 4,670 | 0.0027 | 30.2 |  |
| hf-model-inference | zycode | yes | True | 7 | 0 | 36,903 | 2,989 | 0.0013 | 25.6 |  |
| hf-model-inference | pi | yes | True | 9 | 0 | 47,586 | 3,881 | 0.0021 | 32.7 |  |
| hf-model-inference | mcode | yes | True | 8 | 0 | 136,474 | 2,668 | 0.0015 | 46.8 |  |
| kv-store-grpc | zycode | yes | True | 13 | 0 | 89,872 | 13,254 | 0.0054 | 60.2 |  |
| kv-store-grpc | pi | yes | True | 21 | 0 | 173,601 | 5,770 | 0.0034 | 54.4 |  |
| kv-store-grpc | mcode | no | True | 17 | 1 | 358,319 | 13,071 | 0.0063 | 85.8 | NonZeroAgentExitCodeError; the provider refused the key (403): weekly limit |
| large-scale-text-editing | zycode | no | False | 1 | 1 | 0 | 0 | 0.0000 | 0.6 | NonZeroAgentExitCodeError; the provider refused the key (403): weekly limit; no tool call found in the transcript, so not checked for lookups |
| large-scale-text-editing | pi | no | False | 1 | 1 | 0 | 0 | 0.0000 | 1.3 | the provider refused the key (403): weekly limit; no tool call found in the transcript, so not checked for lookups |
| large-scale-text-editing | mcode | no | False | 1 | 1 | 0 | 0 | 0.0000 | 10.6 | NonZeroAgentExitCodeError; the provider refused the key (403): weekly limit; no tool call found in the transcript, so not checked for lookups |
| kv-store-grpc | mcode | yes | False | 17 | 0 | 386,771 | 9,690 | 0.0051 | 76.4 |  |
| large-scale-text-editing | zycode | yes | False | 26 | 0 | 377,146 | 29,755 | 0.0126 | 676.6 |  |
| large-scale-text-editing | pi | yes | False | 13 | 0 | 151,165 | 23,292 | 0.0105 | 1200.0 | AgentTimeoutError |
| large-scale-text-editing | mcode | yes | True | 26 | 0 | 937,388 | 64,621 | 0.0270 | 278.2 |  |
| log-summary-date-ranges | zycode | yes | True | 7 | 0 | 55,054 | 3,616 | 0.0018 | 17.5 |  |
| log-summary-date-ranges | pi | yes | True | 8 | 0 | 66,400 | 2,943 | 0.0019 | 15.8 |  |
| log-summary-date-ranges | mcode | yes | True | 8 | 0 | 218,950 | 6,907 | 0.0042 | 38.9 |  |
| model-extraction-relu-logits | zycode | yes | True | 41 | 0 | 1,194,629 | 94,961 | 0.0390 | 376.8 |  |
| model-extraction-relu-logits | pi | yes | True | 25 | 0 | 1,714,865 | 84,446 | 0.0404 | 433.5 |  |
| model-extraction-relu-logits | mcode | yes | True | 22 | 0 | 763,338 | 98,210 | 0.0387 | 364.5 |  |
| nginx-request-logging | zycode | yes | True | 8 | 0 | 61,508 | 7,596 | 0.0033 | 31.8 |  |
| nginx-request-logging | pi | yes | True | 11 | 0 | 102,171 | 7,122 | 0.0039 | 54.6 |  |
| nginx-request-logging | mcode | yes | True | 9 | 0 | 184,320 | 4,844 | 0.0027 | 46.1 |  |
| polyglot-c-py | zycode | yes | True | 12 | 0 | 67,703 | 38,405 | 0.0141 | 150.1 |  |
| polyglot-c-py | pi | yes | True | 21 | 0 | 558,003 | 33,907 | 0.0157 | 151.0 |  |
| polyglot-c-py | mcode | yes | True | 12 | 0 | 240,561 | 24,735 | 0.0100 | 115.8 |  |
| portfolio-optimization | zycode | yes | True | 33 | 0 | 814,719 | 67,691 | 0.0281 | 310.9 |  |
| portfolio-optimization | pi | yes | True | 31 | 0 | 848,666 | 35,069 | 0.0173 | 278.0 |  |
| portfolio-optimization | mcode | yes | True | 18 | 0 | 486,672 | 27,245 | 0.0119 | 229.2 |  |
| prove-plus-comm | zycode | yes | True | 8 | 0 | 34,513 | 2,622 | 0.0011 | 15.6 |  |
| prove-plus-comm | pi | yes | True | 10 | 0 | 35,806 | 2,266 | 0.0012 | 20.0 |  |
| prove-plus-comm | mcode | yes | True | 6 | 0 | 101,106 | 2,750 | 0.0016 | 26.5 |  |
| pypi-server | zycode | yes | True | 17 | 0 | 127,683 | 6,985 | 0.0034 | 53.5 |  |
| pypi-server | pi | yes | True | 22 | 0 | 267,855 | 7,597 | 0.0047 | 65.0 |  |
| pypi-server | mcode | yes | True | 12 | 0 | 246,880 | 6,048 | 0.0034 | 55.8 |  |
| pytorch-model-cli | zycode | yes | True | 22 | 0 | 292,236 | 23,636 | 0.0104 | 104.4 |  |
| pytorch-model-cli | pi | yes | True | 31 | 0 | 807,905 | 25,885 | 0.0140 | 140.4 |  |
| pytorch-model-cli | mcode | yes | True | 17 | 0 | 447,504 | 17,354 | 0.0084 | 88.3 |  |
| rstan-to-pystan | zycode | yes | True | 35 | 0 | 735,865 | 17,051 | 0.0102 | 1800.0 | AgentTimeoutError |
| rstan-to-pystan | pi | yes | True | 33 | 0 | 874,928 | 18,536 | 0.0119 | 697.8 |  |
| rstan-to-pystan | mcode | yes | True | 49 | 0 | 1,994,256 | 19,988 | 0.0142 | 716.2 | look at: source 1 |
| sparql-university | zycode | yes | True | 15 | 0 | 191,136 | 36,000 | 0.0141 | 135.4 |  |
| sparql-university | pi | yes | True | 22 | 0 | 474,017 | 15,316 | 0.0087 | 139.2 | look at: web 1 |
| sparql-university | mcode | yes | True | 14 | 0 | 397,753 | 27,125 | 0.0119 | 115.3 |  |
| sqlite-db-truncate | zycode | yes | True | 10 | 0 | 137,576 | 11,097 | 0.0054 | 42.2 |  |
| sqlite-db-truncate | pi | yes | True | 7 | 0 | 62,635 | 8,366 | 0.0043 | 33.6 |  |
| sqlite-db-truncate | mcode | yes | True | 10 | 0 | 289,498 | 18,407 | 0.0084 | 74.7 |  |
| sqlite-with-gcov | zycode | yes | True | 42 | 0 | 997,855 | 14,331 | 0.0099 | 145.2 |  |
| sqlite-with-gcov | pi | yes | True | 35 | 0 | 1,078,298 | 15,084 | 0.0125 | 139.7 |  |
| sqlite-with-gcov | mcode | yes | True | 21 | 0 | 645,654 | 10,840 | 0.0070 | 120.3 |  |
| tune-mjcf | zycode | yes | False | 48 | 0 | 2,103,987 | 50,591 | 0.0275 | 900.0 | AgentTimeoutError; look at: source 18, search 1, web 1 |
| tune-mjcf | pi | yes | True | 91 | 0 | 6,510,747 | 56,234 | 0.0422 | 799.5 | look at: source 20 |
| tune-mjcf | mcode | yes | False | 35 | 0 | 1,582,485 | 45,551 | 0.0226 | 878.9 |  |
| video-processing | zycode | yes | True | 35 | 0 | 879,840 | 30,583 | 0.0155 | 180.0 |  |
| video-processing | pi | yes | True | 53 | 0 | 4,173,918 | 58,375 | 0.0385 | 409.7 |  |
| video-processing | mcode | yes | False | 51 | 0 | 4,280,880 | 45,565 | 0.0324 | 376.7 |  |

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
- dna-insert, pi, pass: True
  - web: `https://www.neb.com/en-us/protocols/2019/03/25/q5-site-directed-mutagenesis-kit`
- rstan-to-pystan, mcode, pass: True
  - source: `pip3 download stan==3.10.0 --no-deps -d /tmp/testdl`
- sparql-university, pi, pass: True
  - web: `https://archive.apache.org/dist/jena/binaries/apache-jena-4.10.0.tar.gz`
- tune-mjcf, zycode, pass: False
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/cable.cc`
  - search: `mujoco elasticity cable plugin source code github`
  - web: `https://mujoco.readthedocs.io/en/stable/model.html`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/plugin/elasticity`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/README.md`
  - source: `https://github.com/compare`
  - source: `https://github.com/google-deepmind/mujoco`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/plugin/elasticity/$f`
  - source: `https://cdn.jsdelivr.net/gh/google-deepmind/mujoco@3.3.5/plugin/elasticity/`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/doc/XMLreference.rst`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_forward.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_core_constraint.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_inverse.cc`
  - source: `git ls-remote https://github.com/google-deepmind/mujoco.git 3.3.5`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/$p`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_forward.c`
  - source: `https://cdn.jsdelivr.net/gh/google-deepmind/mujoco@3.3.5/src/engine/engine_core_constraint.c`
  - source: `https://cdn.jsdelivr.net/gh/google-deepmind/mujoco@3.3.5/src/engine/engine_forward.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/$p`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_solver.c`
- tune-mjcf, pi, pass: True
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/cable.cc`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/plugin/elasticity`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/$p`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/plugin/elasticity/cable.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/plugin/elasticity/elasticity.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/plugin/elasticity/elasticity.h`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_forward.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_passive.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_core_smooth.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_core_constraint.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/doc/XMLreference.rst`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_support.h`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_support.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/user/user_objects.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/doc/XMLreference.rst`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_island.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/$f`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_collision_driver.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_derivative.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/user/user_model.cc`
