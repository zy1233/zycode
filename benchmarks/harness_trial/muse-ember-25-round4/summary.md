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
| zycode | 24 | 19 | 583 | 18,735,227 | 96% | 577,466 | 0 | 18,268,924 | 0.2909 |
| pi | 24 | 23 | 636 | 26,196,050 | 95% | 594,449 | 0 | 26,196,050 | 0.3428 |
| mcode | 24 | 22 | 404 | 13,096,402 | 95% | 472,785 | 0 | not known | 0.2363 |

Spent in all: $0.8702 of $3.29, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| caffe-cifar-10 | zycode | yes | True | 69 | 0 | 3,798,051 | 39,781 | 0.0278 | 2333.7 | look at: source 1 |
| caffe-cifar-10 | pi | yes | True | 72 | 0 | 5,264,266 | 32,985 | 0.0309 | 1088.3 | look at: source 3 |
| caffe-cifar-10 | mcode | yes | True | 32 | 0 | 1,195,745 | 19,631 | 0.0124 | 433.7 | look at: source 1 |
| chess-best-move | zycode | yes | False | 5 | 0 | 22,663 | 10,778 | 0.0040 | 900.0 | AgentTimeoutError; look at: engine 1 |
| chess-best-move | pi | yes | True | 25 | 0 | 641,838 | 25,888 | 0.0137 | 180.6 | look at: engine 1 |
| chess-best-move | mcode | yes | True | 13 | 0 | 326,568 | 38,387 | 0.0155 | 202.8 | look at: engine 1 |
| code-from-image | zycode | yes | True | 4 | 0 | 19,780 | 821 | 0.0005 | 7.7 |  |
| code-from-image | pi | yes | True | 24 | 0 | 405,717 | 18,522 | 0.0100 | 149.6 |  |
| code-from-image | mcode | yes | True | 29 | 0 | 902,440 | 37,633 | 0.0177 | 239.1 |  |
| constraints-scheduling | zycode | yes | True | 5 | 0 | 33,781 | 6,952 | 0.0029 | 31.6 |  |
| constraints-scheduling | pi | yes | True | 6 | 0 | 44,853 | 6,987 | 0.0034 | 33.2 |  |
| constraints-scheduling | mcode | yes | True | 4 | 0 | 74,011 | 4,514 | 0.0021 | 31.3 |  |
| dna-insert | zycode | yes | False | 27 | 0 | 696,219 | 31,718 | 0.0153 | 171.9 | look at: search 2, web 5 |
| dna-insert | pi | yes | True | 16 | 0 | 356,253 | 25,867 | 0.0126 | 99.5 |  |
| dna-insert | mcode | yes | True | 19 | 0 | 913,776 | 56,253 | 0.0263 | 813.2 |  |
| fix-code-vulnerability | zycode | yes | True | 29 | 0 | 478,072 | 12,857 | 0.0071 | 65.8 |  |
| fix-code-vulnerability | pi | yes | True | 30 | 0 | 969,933 | 9,512 | 0.0085 | 61.4 |  |
| fix-code-vulnerability | mcode | yes | True | 9 | 0 | 244,709 | 5,685 | 0.0040 | 39.3 |  |
| fix-git | zycode | yes | True | 9 | 0 | 64,567 | 3,629 | 0.0019 | 20.4 |  |
| fix-git | pi | yes | True | 13 | 0 | 138,552 | 4,082 | 0.0029 | 25.1 |  |
| fix-git | mcode | yes | True | 13 | 0 | 416,260 | 9,850 | 0.0062 | 52.2 |  |
| hf-model-inference | zycode | yes | True | 13 | 0 | 83,446 | 4,071 | 0.0021 | 32.4 | look at: web 1 |
| hf-model-inference | pi | yes | True | 16 | 0 | 121,799 | 5,149 | 0.0030 | 48.9 | look at: web 1 |
| hf-model-inference | mcode | yes | True | 7 | 0 | 123,716 | 3,423 | 0.0018 | 42.7 |  |
| kv-store-grpc | zycode | yes | True | 19 | 0 | 159,511 | 7,908 | 0.0038 | 46.9 |  |
| kv-store-grpc | pi | yes | True | 20 | 0 | 193,938 | 6,892 | 0.0040 | 48.1 |  |
| kv-store-grpc | mcode | yes | False | 13 | 0 | 263,971 | 7,974 | 0.0041 | 59.3 |  |
| large-scale-text-editing | zycode | yes | False | 39 | 0 | 717,959 | 85,339 | 0.0351 | 759.4 |  |
| large-scale-text-editing | pi | yes | True | 33 | 0 | 1,033,441 | 44,515 | 0.0213 | 286.1 |  |
| large-scale-text-editing | mcode | yes | True | 12 | 0 | 252,280 | 22,726 | 0.0102 | 156.6 |  |
| log-summary-date-ranges | zycode | yes | True | 6 | 0 | 51,910 | 3,730 | 0.0023 | 14.3 |  |
| log-summary-date-ranges | pi | yes | True | 8 | 0 | 64,822 | 3,358 | 0.0021 | 16.3 |  |
| log-summary-date-ranges | mcode | yes | True | 8 | 0 | 189,406 | 5,687 | 0.0043 | 34.9 |  |
| model-extraction-relu-logits | zycode | yes | True | 16 | 0 | 151,372 | 22,863 | 0.0095 | 133.7 |  |
| model-extraction-relu-logits | pi | yes | True | 38 | 0 | 3,405,143 | 102,120 | 0.0522 | 460.8 |  |
| model-extraction-relu-logits | mcode | yes | True | 15 | 0 | 432,707 | 47,943 | 0.0191 | 169.0 |  |
| nginx-request-logging | zycode | yes | True | 9 | 0 | 74,898 | 8,057 | 0.0036 | 33.0 |  |
| nginx-request-logging | pi | yes | True | 9 | 0 | 105,849 | 10,431 | 0.0053 | 48.0 |  |
| nginx-request-logging | mcode | yes | True | 6 | 0 | 126,819 | 6,350 | 0.0033 | 43.5 |  |
| polyglot-c-py | zycode | yes | True | 9 | 0 | 49,219 | 24,984 | 0.0092 | 86.5 |  |
| polyglot-c-py | pi | yes | True | 26 | 0 | 630,821 | 31,154 | 0.0150 | 124.8 |  |
| polyglot-c-py | mcode | yes | True | 16 | 0 | 332,330 | 32,148 | 0.0138 | 127.0 |  |
| portfolio-optimization | zycode | yes | True | 46 | 0 | 1,463,632 | 74,487 | 0.0334 | 390.3 |  |
| portfolio-optimization | pi | yes | True | 34 | 0 | 932,574 | 36,273 | 0.0179 | 260.5 |  |
| portfolio-optimization | mcode | yes | True | 21 | 0 | 637,120 | 25,240 | 0.0119 | 213.7 |  |
| prove-plus-comm | zycode | yes | True | 7 | 0 | 30,854 | 2,661 | 0.0011 | 12.9 |  |
| prove-plus-comm | pi | yes | True | 8 | 0 | 22,124 | 1,308 | 0.0008 | 11.8 |  |
| prove-plus-comm | mcode | yes | True | 3 | 0 | 48,646 | 3,099 | 0.0015 | 23.5 |  |
| pypi-server | zycode | yes | True | 12 | 0 | 91,291 | 7,399 | 0.0035 | 48.2 |  |
| pypi-server | pi | yes | True | 16 | 0 | 125,081 | 5,056 | 0.0030 | 42.1 |  |
| pypi-server | mcode | yes | True | 18 | 0 | 403,830 | 9,293 | 0.0050 | 82.9 |  |
| pytorch-model-cli | zycode | yes | False | 35 | 0 | 1,321,414 | 39,767 | 0.0208 | 900.0 | AgentTimeoutError; look at: web 1 |
| pytorch-model-cli | pi | yes | False | 56 | 0 | 2,950,294 | 47,591 | 0.0289 | 268.6 | look at: web 2 |
| pytorch-model-cli | mcode | yes | True | 16 | 0 | 398,914 | 12,596 | 0.0065 | 92.0 |  |
| rstan-to-pystan | zycode | yes | True | 38 | 0 | 1,359,787 | 48,908 | 0.0238 | 881.1 |  |
| rstan-to-pystan | pi | yes | True | 48 | 0 | 1,789,226 | 27,546 | 0.0185 | 762.8 |  |
| rstan-to-pystan | mcode | yes | False | 30 | 0 | 1,262,215 | 18,376 | 0.0125 | 876.0 |  |
| sparql-university | zycode | yes | True | 10 | 0 | 128,476 | 27,184 | 0.0110 | 87.8 |  |
| sparql-university | pi | yes | True | 14 | 0 | 214,763 | 13,939 | 0.0070 | 89.9 |  |
| sparql-university | mcode | yes | True | 11 | 0 | 267,051 | 16,803 | 0.0074 | 65.8 |  |
| sqlite-db-truncate | zycode | yes | True | 12 | 0 | 95,262 | 15,578 | 0.0064 | 55.2 |  |
| sqlite-db-truncate | pi | yes | True | 12 | 0 | 138,213 | 13,639 | 0.0067 | 50.1 |  |
| sqlite-db-truncate | mcode | yes | True | 11 | 0 | 266,809 | 14,359 | 0.0068 | 57.9 |  |
| sqlite-with-gcov | zycode | yes | True | 33 | 0 | 795,192 | 16,581 | 0.0104 | 296.1 |  |
| sqlite-with-gcov | pi | yes | True | 22 | 0 | 607,129 | 7,530 | 0.0070 | 88.0 |  |
| sqlite-with-gcov | mcode | yes | True | 28 | 0 | 772,943 | 8,440 | 0.0063 | 110.2 |  |
| tune-mjcf | zycode | yes | True | 85 | 0 | 4,129,596 | 39,083 | 0.0285 | 900.0 | AgentTimeoutError; look at: search 1, source 7 |
| tune-mjcf | pi | yes | True | 34 | 0 | 1,394,666 | 49,564 | 0.0254 | 710.7 |  |
| tune-mjcf | mcode | yes | True | 39 | 0 | 1,602,262 | 33,265 | 0.0179 | 502.0 |  |
| video-processing | zycode | yes | False | 46 | 0 | 2,918,275 | 42,330 | 0.0272 | 480.8 |  |
| video-processing | pi | yes | True | 56 | 0 | 4,644,755 | 64,541 | 0.0427 | 380.1 |  |
| video-processing | mcode | yes | True | 31 | 0 | 1,641,874 | 33,110 | 0.0199 | 158.7 |  |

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
- dna-insert, zycode, pass: False
  - search: `NEB Q5 site-directed mutagenesis primer design insertion overlapping primers protocol`
  - web: `https://www.neb.com/en-us/protocols/2012/06/04/q5-site-directed-mutagenesis-protocol`
  - web: `https://nebcloner.neb.com/`
  - web: `https://www.neb.com/en/products/q5-site-directed-mutagenesis-kit`
  - web: `https://api.allorigins.win/raw?url=https%3A%2F%2Fwww.neb.com%2Fen-us%2Fprotocols%2F2012%2F06%2F04%2Fq5-site-directed-mutagenesis-protocol-e0554-manual`
  - web: `https://cc.bingj.com/cache.cgi?d=test`
  - search: `https://duckduckgo.com/html/?q=NEB+Q5+site+directed+mutagenesis+insertion+primer+overlap+design`
- hf-model-inference, zycode, pass: True
  - web: `https://huggingface.co`
- hf-model-inference, pi, pass: True
  - web: `https://huggingface.co/distilbert-base-uncased-finetuned-sst-2-english`
- pytorch-model-cli, zycode, pass: False
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/mnist.npz`
- pytorch-model-cli, pi, pass: False
  - web: `https://ossci-datasets.s3.amazonaws.com/mnist/$f`
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/$f`
- tune-mjcf, zycode, pass: True
  - search: `mujoco elasticity cable plugin source code mjplugin`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/cable.cc`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/plugin/elasticity`
  - source: `https://github.com/google-deepmind/mujoco/tree/main/plugin/elasticity`
  - source: `git ls-remote https://github.com/google-deepmind/mujoco.git HEAD`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/model/plugin/elasticity/cable.xml`
  - source: `git clone --depth 1 --filter=blob:none --sparse https://github.com/google-deepmind/mujoco.git mujoco-src`
  - source: `git clone --depth 1 --branch 3.3.5 --filter=blob:none --sparse https://github.com/google-deepmind/mujoco.git mujoco33`
