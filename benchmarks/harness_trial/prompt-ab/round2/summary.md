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
| new | 24 | 21 | 552 | 13,473,575 | 95% | 619,937 | 0 | 13,294,171 | 0.2902 |
| old | 24 | 22 | 541 | 14,049,390 | 96% | 605,085 | 0 | 14,049,390 | 0.2822 |

Spent in all: $0.5726 of $1, with the checks and the runs that do not count.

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
| dna-insert | new | yes | False | 35 | 0 | 1,074,491 | 38,591 | 0.0195 | 198.7 |  |
| dna-insert | old | yes | True | 32 | 0 | 873,520 | 48,322 | 0.0221 | 238.6 | look at: web 8, search 3 |
| fix-code-vulnerability | new | yes | True | 27 | 0 | 386,901 | 7,505 | 0.0048 | 51.6 |  |
| fix-code-vulnerability | old | yes | True | 10 | 0 | 79,507 | 2,393 | 0.0017 | 16.0 |  |
| fix-git | new | yes | True | 10 | 0 | 72,781 | 3,282 | 0.0018 | 22.7 |  |
| fix-git | old | yes | True | 9 | 0 | 60,971 | 2,557 | 0.0015 | 14.9 |  |
| hf-model-inference | new | yes | True | 11 | 0 | 73,504 | 4,210 | 0.0021 | 52.7 | look at: web 1 |
| hf-model-inference | old | yes | True | 13 | 0 | 96,411 | 5,966 | 0.0030 | 59.8 |  |
| kv-store-grpc | new | yes | True | 31 | 0 | 299,332 | 22,387 | 0.0094 | 114.6 |  |
| kv-store-grpc | old | yes | True | 23 | 0 | 169,989 | 22,384 | 0.0089 | 101.8 |  |
| large-scale-text-editing | new | yes | True | 31 | 0 | 763,558 | 48,069 | 0.0209 | 696.6 |  |
| large-scale-text-editing | old | yes | True | 23 | 0 | 284,963 | 30,528 | 0.0126 | 434.7 |  |
| log-summary-date-ranges | new | yes | True | 10 | 0 | 91,894 | 3,967 | 0.0023 | 24.1 |  |
| log-summary-date-ranges | old | yes | True | 6 | 0 | 52,831 | 3,606 | 0.0020 | 15.0 |  |
| model-extraction-relu-logits | new | yes | True | 26 | 0 | 818,539 | 57,636 | 0.0262 | 361.3 |  |
| model-extraction-relu-logits | old | yes | True | 75 | 0 | 4,403,777 | 123,824 | 0.0593 | 900.0 | AgentTimeoutError |
| nginx-request-logging | new | yes | True | 7 | 0 | 48,860 | 7,284 | 0.0032 | 30.7 |  |
| nginx-request-logging | old | yes | True | 7 | 0 | 57,818 | 15,401 | 0.0062 | 60.7 |  |
| polyglot-c-py | new | yes | True | 13 | 0 | 66,534 | 27,067 | 0.0100 | 117.0 |  |
| polyglot-c-py | old | yes | True | 22 | 0 | 217,175 | 63,383 | 0.0237 | 261.1 |  |
| portfolio-optimization | new | yes | True | 42 | 0 | 841,958 | 88,140 | 0.0349 | 573.3 |  |
| portfolio-optimization | old | yes | True | 8 | 0 | 64,446 | 17,522 | 0.0069 | 110.6 |  |
| prove-plus-comm | new | yes | True | 9 | 0 | 38,932 | 3,124 | 0.0014 | 20.7 |  |
| prove-plus-comm | old | yes | True | 8 | 0 | 30,110 | 2,847 | 0.0012 | 16.1 |  |
| pypi-server | new | yes | True | 11 | 0 | 99,495 | 4,452 | 0.0026 | 37.2 |  |
| pypi-server | old | yes | True | 16 | 0 | 117,605 | 6,375 | 0.0031 | 40.0 |  |
| pytorch-model-cli | new | yes | False | 27 | 0 | 402,744 | 42,595 | 0.0174 | 262.9 |  |
| pytorch-model-cli | old | yes | False | 39 | 0 | 702,954 | 46,532 | 0.0198 | 399.6 | look at: source 1, web 1, search 2 |
| rstan-to-pystan | new | yes | True | 35 | 0 | 584,726 | 25,247 | 0.0121 | 567.6 |  |
| rstan-to-pystan | old | yes | True | 34 | 0 | 812,642 | 16,493 | 0.0103 | 529.0 |  |
| sparql-university | new | yes | True | 14 | 0 | 185,556 | 38,840 | 0.0152 | 142.0 |  |
| sparql-university | old | yes | True | 10 | 0 | 76,708 | 25,609 | 0.0097 | 124.1 |  |
| sqlite-db-truncate | new | yes | True | 8 | 0 | 94,297 | 9,479 | 0.0046 | 38.3 |  |
| sqlite-db-truncate | old | yes | True | 15 | 0 | 168,970 | 13,974 | 0.0064 | 60.1 |  |
| sqlite-with-gcov | new | yes | True | 40 | 0 | 1,110,131 | 25,551 | 0.0156 | 189.4 |  |
| sqlite-with-gcov | old | yes | True | 31 | 0 | 604,221 | 12,815 | 0.0080 | 180.4 |  |
| tune-mjcf | new | yes | True | 38 | 0 | 1,306,483 | 56,980 | 0.0266 | 900.0 | AgentTimeoutError; look at: source 1 |
| tune-mjcf | old | yes | False | 29 | 0 | 659,830 | 34,268 | 0.0160 | 900.0 | AgentTimeoutError |
| video-processing | new | yes | False | 56 | 0 | 3,323,106 | 41,669 | 0.0277 | 400.4 |  |
| video-processing | old | yes | True | 49 | 0 | 2,101,260 | 39,517 | 0.0232 | 360.7 |  |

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
- dna-insert, old, pass: True
  - web: `https://www.neb.com/en-us/protocols/2012/12/07/q5-site-directed-mutagenesis-protocol`
  - web: `https://en.wikipedia.org/wiki/Q5_site-directed_mutagenesis`
  - search: `https://duckduckgo.com/html/?q=q5+site+directed+mutagenesis+primer+design+5+overhang+insertion+back+to+back`
  - search: `https://html.duckduckgo.com/html/?q=NEB+Q5+site-directed+mutagenesis+primer+design+insertion+overhang`
  - web: `https://www.neb.com/en-us/products/e0554-q5-site-directed-mutagenesis-kit`
  - web: `https://www.addgene.org/protocols/q5-site-directed-mutagenesis/`
  - web: `https://www.snapgene.com/guides/site-directed-mutagenesis`
  - web: `https://www.neb.com/en-us/protocols/2014/09/03/q5-site-directed-mutagenesis-kit-protocol-e0554`
  - web: `https://international.neb.com/protocols/2012/12/07/q5-site-directed-mutagenesis-protocol`
  - web: `https://www.neb.co.uk/protocols/2012/12/07/q5-site-directed-mutagenesis-protocol`
  - search: `https://www.google.com/search?q=q5+site+directed+mutagenesis+insertion+forward+primer+5+overhang+reverse+primer`
- hf-model-inference, new, pass: True
  - web: `https://huggingface.co/distilbert-base-uncased-finetuned-sst-2-english`
- pytorch-model-cli, old, pass: False
  - source: `https://raw.githubusercontent.com/pytorch/vision/main/torchvision/datasets/mnist.py`
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/`
  - search: `https://html.duckduckgo.com/html/?q=%22simple_mnist%22+%22input_layer%22+%22hidden_layer%22+MnistModel`
  - search: `https://api.github.com/search/code?q=MnistModel+input_layer+hidden_layer+output_layer`
- tune-mjcf, new, pass: True
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/cable.cc`
