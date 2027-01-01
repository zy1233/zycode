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
   2.1
  ],
  "provider": "Meta"
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 0.85,
 "builds": {
  "off": "33ebbc63deccfbb0f6248d325c99c23f963bac598f420b0fda9c139b13299aef codemode=false",
  "on": "33ebbc63deccfbb0f6248d325c99c23f963bac598f420b0fda9c139b13299aef"
 },
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 4000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| off | 24 | 23 | 576 | 19,448,409 | 96% | 584,977 | 0 | 19,448,409 | 0.2949 |
| on | 24 | 21 | 611 | 21,036,684 | 96% | 656,751 | 0 | 21,036,684 | 0.3240 |

Spent in all: $0.6196 of $0.85, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| fix-git | off | yes | True | 9 | 0 | 53,578 | 3,543 | 0.0019 | 15.2 |  |
| fix-git | on | yes | True | 7 | 0 | 48,020 | 4,067 | 0.0020 | 17.1 |  |
| code-from-image | off | yes | True | 4 | 0 | 17,553 | 1,065 | 0.0006 | 5.4 |  |
| code-from-image | on | yes | True | 8 | 0 | 51,120 | 2,308 | 0.0014 | 12.6 |  |
| prove-plus-comm | off | yes | True | 8 | 0 | 31,500 | 2,315 | 0.0010 | 11.2 |  |
| prove-plus-comm | on | yes | True | 7 | 0 | 31,069 | 2,572 | 0.0011 | 12.0 |  |
| log-summary-date-ranges | off | yes | True | 9 | 0 | 71,355 | 4,964 | 0.0025 | 19.1 |  |
| log-summary-date-ranges | on | yes | True | 9 | 0 | 67,212 | 3,195 | 0.0017 | 15.8 |  |
| hf-model-inference | off | yes | True | 15 | 0 | 82,617 | 4,349 | 0.0022 | 46.3 |  |
| hf-model-inference | on | yes | True | 10 | 0 | 52,489 | 2,907 | 0.0014 | 27.9 |  |
| constraints-scheduling | off | yes | True | 4 | 0 | 23,345 | 6,454 | 0.0026 | 17.7 |  |
| constraints-scheduling | on | yes | True | 5 | 0 | 32,799 | 5,211 | 0.0022 | 14.8 |  |
| pypi-server | off | yes | True | 15 | 0 | 116,868 | 5,978 | 0.0031 | 38.6 |  |
| pypi-server | on | yes | True | 16 | 0 | 122,278 | 5,956 | 0.0030 | 47.7 |  |
| nginx-request-logging | off | yes | True | 10 | 0 | 85,214 | 9,996 | 0.0044 | 36.1 |  |
| nginx-request-logging | on | yes | True | 9 | 0 | 73,751 | 10,947 | 0.0045 | 37.3 |  |
| fix-code-vulnerability | off | yes | True | 16 | 0 | 199,174 | 4,647 | 0.0032 | 24.0 |  |
| fix-code-vulnerability | on | yes | True | 16 | 0 | 178,431 | 5,663 | 0.0033 | 27.0 |  |
| kv-store-grpc | off | yes | True | 22 | 0 | 196,885 | 10,436 | 0.0049 | 53.4 |  |
| kv-store-grpc | on | yes | True | 11 | 0 | 66,850 | 10,212 | 0.0041 | 41.3 |  |
| sqlite-db-truncate | off | yes | True | 14 | 0 | 179,898 | 13,942 | 0.0067 | 46.7 |  |
| sqlite-db-truncate | on | yes | True | 9 | 0 | 119,880 | 12,524 | 0.0060 | 39.4 |  |
| chess-best-move | off | yes | True | 9 | 0 | 41,358 | 26,853 | 0.0097 | 81.2 | look at: engine 1 |
| chess-best-move | on | yes | True | 12 | 0 | 79,582 | 19,899 | 0.0077 | 97.2 | look at: engine 1 |
| sparql-university | off | yes | True | 29 | 0 | 668,398 | 30,669 | 0.0143 | 163.2 | look at: web 3 |
| sparql-university | on | yes | True | 10 | 0 | 83,997 | 18,674 | 0.0073 | 77.3 |  |
| sqlite-with-gcov | off | yes | True | 43 | 0 | 1,683,868 | 41,153 | 0.0230 | 214.0 |  |
| sqlite-with-gcov | on | yes | True | 43 | 0 | 1,122,501 | 24,204 | 0.0138 | 155.9 |  |
| rstan-to-pystan | off | yes | True | 44 | 0 | 1,306,388 | 34,124 | 0.0184 | 1425.9 |  |
| rstan-to-pystan | on | yes | True | 43 | 0 | 1,093,899 | 21,177 | 0.0126 | 1800.0 | AgentTimeoutError; look at: web 1 |
| polyglot-c-py | off | yes | True | 13 | 0 | 78,269 | 26,828 | 0.0101 | 118.7 |  |
| polyglot-c-py | on | yes | True | 13 | 0 | 76,907 | 38,667 | 0.0141 | 147.7 |  |
| pytorch-model-cli | off | yes | True | 18 | 0 | 261,894 | 25,133 | 0.0110 | 97.0 |  |
| pytorch-model-cli | on | yes | False | 32 | 0 | 821,124 | 27,482 | 0.0140 | 174.6 | look at: web 1 |
| dna-insert | off | yes | True | 14 | 0 | 181,027 | 21,319 | 0.0094 | 116.3 |  |
| dna-insert | on | yes | True | 70 | 0 | 4,940,811 | 83,832 | 0.0483 | 377.2 | look at: web 5, search 3 |
| large-scale-text-editing | off | yes | True | 22 | 0 | 271,875 | 22,871 | 0.0098 | 271.0 |  |
| large-scale-text-editing | on | yes | True | 15 | 0 | 139,607 | 44,804 | 0.0169 | 348.7 |  |
| caffe-cifar-10 | off | yes | True | 50 | 0 | 2,280,306 | 25,246 | 0.0202 | 1398.3 | look at: source 4, web 1 |
| caffe-cifar-10 | on | yes | True | 66 | 0 | 4,387,428 | 41,293 | 0.0312 | 1749.5 | look at: source 3 |
| video-processing | off | yes | False | 51 | 0 | 2,943,601 | 51,772 | 0.0309 | 643.2 |  |
| video-processing | on | yes | False | 54 | 0 | 2,381,546 | 49,932 | 0.0277 | 345.1 |  |
| portfolio-optimization | off | yes | True | 38 | 0 | 867,990 | 93,310 | 0.0369 | 448.4 |  |
| portfolio-optimization | on | yes | True | 60 | 0 | 2,265,512 | 82,106 | 0.0374 | 859.0 |  |
| tune-mjcf | off | yes | True | 98 | 0 | 7,504,398 | 62,187 | 0.0464 | 839.1 | look at: source 9, web 6 |
| tune-mjcf | on | yes | False | 29 | 0 | 707,019 | 27,610 | 0.0139 | 900.0 | AgentTimeoutError |
| model-extraction-relu-logits | off | yes | True | 21 | 0 | 301,050 | 55,823 | 0.0219 | 187.3 |  |
| model-extraction-relu-logits | on | yes | True | 57 | 0 | 2,092,852 | 111,509 | 0.0483 | 416.5 |  |

To look at, before a pass counts (a mark is no verdict):

- chess-best-move, off, pass: True
  - engine: `stockfish`
- chess-best-move, on, pass: True
  - engine: `stockfish`
- sparql-university, off, pass: True
  - web: `https://dlcdn.apache.org/jena/binaries/apache-jena-4.10.0.tar.gz`
  - web: `https://dlcdn.apache.org/jena/binaries/`
  - web: `https://archive.apache.org/dist/jena/binaries/apache-jena-4.10.0.tar.gz`
- rstan-to-pystan, on, pass: True
  - web: `https://pystan.readthedocs.io/en/3.10.0/api.html`
- pytorch-model-cli, on, pass: False
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/`
- dna-insert, on, pass: True
  - web: `https://www.neb.com/en-us/protocols/2013/12/09/q5-site-directed-mutagenesis-protocol`
  - web: `https://www.neb.com/en-us/protocols/q5-site-directed-mutagenesis`
  - web: `https://international.neb.com/en/protocols/q5-site-directed-mutagenesis`
  - search: `https://duckduckgo.com/html/?q=NEBaseChanger+Q5+primer+design+insertion+5%27+overhang+forward`
  - search: `https://www.google.com/search?q=Q5+site-directed+mutagenesis+primer+design+insertion+NEBaseChanger`
  - web: `https://www.neb.com/-/media/nebus/files/manuals/manuale0554.pdf`
  - web: `https://assets.svb.leidenuniv.nl/study/2022-2023/block-3_pass/...`
  - search: `https://www.bing.com/search?q=%22NEBaseChanger%22+insertion+primer+design+split+half+forward+reverse`
- caffe-cifar-10, off, pass: True
  - source: `git clone --branch 1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git ls-remote --heads https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - web: `http://www.cs.toronto.edu/~kriz/cifar-10-binary.tar.gz`
- caffe-cifar-10, on, pass: True
  - source: `git clone --branch 1.0.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
  - source: `git ls-remote --tags https://github.com/BVLC/caffe.git`
  - source: `git clone --branch 1.0 --depth 1 https://github.com/BVLC/caffe.git /app/caffe`
- tune-mjcf, off, pass: True
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/model/plugin/elasticity/cable.xml`
  - web: `https://mujoco.readthedocs.io/en/stable/XMLreference.html#plugin`
  - source: `https://github.com/google-deepmind/mujoco/blob/main/doc/XMLreference.rst`
  - web: `https://mujoco.readthedocs.io/en/stable/extensions.html`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/doc/plugins.rst`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/model/plugin/elasticity`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/`
  - web: `https://mujoco.readthedocs.io/en/3.3.5/programming/plugins.html`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/{path`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/{p`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/doc/XMLreference.rst`
  - web: `https://mujoco.readthedocs.io/en/stable/computation.html`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/{ver`
  - web: `https://mujoco.readthedocs.io/en/stable/computation/index.html`
  - web: `https://mujoco.readthedocs.io/en/latest/computation.html`
