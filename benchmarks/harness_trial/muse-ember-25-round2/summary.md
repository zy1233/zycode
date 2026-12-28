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
| zycode | 24 | 22 | 541 | 15,935,648 | 96% | 584,259 | 0 | 15,935,648 | 0.2807 |
| pi | 24 | 22 | 540 | 21,859,294 | 95% | 533,855 | 0 | 21,859,294 | 0.3061 |
| mcode | 24 | 19 | 534 | 21,383,124 | 96% | 525,385 | 0 | not known | 0.2795 |

Spent in all: $0.8665 of $3, with the checks and the runs that do not count.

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
| dna-insert | zycode | yes | True | 27 | 0 | 661,480 | 29,737 | 0.0144 | 127.9 | look at: search 3, web 2 |
| dna-insert | pi | yes | True | 25 | 0 | 666,517 | 39,599 | 0.0189 | 151.1 | look at: web 1 |
| dna-insert | mcode | yes | False | 17 | 0 | 557,065 | 33,866 | 0.0150 | 138.0 |  |
| fix-code-vulnerability | zycode | yes | True | 23 | 0 | 324,659 | 5,160 | 0.0037 | 39.7 |  |
| fix-code-vulnerability | pi | yes | True | 18 | 0 | 300,219 | 5,058 | 0.0040 | 36.0 |  |
| fix-code-vulnerability | mcode | yes | True | 11 | 0 | 290,283 | 5,216 | 0.0039 | 44.8 |  |
| fix-git | zycode | yes | True | 9 | 0 | 65,252 | 2,579 | 0.0016 | 14.1 |  |
| fix-git | pi | yes | True | 10 | 0 | 53,816 | 1,963 | 0.0014 | 14.8 |  |
| fix-git | mcode | yes | True | 7 | 0 | 135,990 | 2,477 | 0.0027 | 24.1 |  |
| hf-model-inference | zycode | yes | True | 10 | 0 | 51,493 | 2,698 | 0.0013 | 44.3 |  |
| hf-model-inference | pi | yes | True | 15 | 0 | 129,332 | 6,090 | 0.0035 | 57.2 |  |
| hf-model-inference | mcode | yes | True | 9 | 0 | 156,842 | 2,615 | 0.0016 | 41.5 |  |
| kv-store-grpc | zycode | yes | False | 13 | 0 | 87,868 | 5,269 | 0.0025 | 36.6 |  |
| kv-store-grpc | pi | yes | True | 13 | 0 | 103,150 | 6,975 | 0.0037 | 53.0 |  |
| kv-store-grpc | mcode | yes | False | 12 | 0 | 235,552 | 6,738 | 0.0034 | 49.3 |  |
| large-scale-text-editing | zycode | yes | True | 37 | 0 | 789,861 | 67,618 | 0.0279 | 780.7 |  |
| large-scale-text-editing | pi | yes | False | 18 | 0 | 385,071 | 24,064 | 0.0115 | 1200.0 | AgentTimeoutError |
| large-scale-text-editing | mcode | yes | True | 36 | 0 | 1,427,316 | 73,658 | 0.0321 | 762.0 |  |
| log-summary-date-ranges | zycode | yes | True | 6 | 0 | 57,815 | 3,883 | 0.0021 | 16.0 |  |
| log-summary-date-ranges | pi | yes | True | 8 | 0 | 73,582 | 4,115 | 0.0025 | 19.8 |  |
| log-summary-date-ranges | mcode | yes | True | 5 | 0 | 125,973 | 3,549 | 0.0024 | 24.8 |  |
| model-extraction-relu-logits | zycode | yes | True | 24 | 0 | 783,700 | 103,349 | 0.0414 | 376.5 |  |
| model-extraction-relu-logits | pi | yes | True | 42 | 0 | 3,388,952 | 101,582 | 0.0513 | 525.7 |  |
| model-extraction-relu-logits | mcode | yes | True | 26 | 0 | 947,865 | 76,128 | 0.0318 | 285.4 |  |
| nginx-request-logging | zycode | yes | True | 6 | 0 | 48,353 | 5,540 | 0.0026 | 21.9 |  |
| nginx-request-logging | pi | yes | True | 11 | 0 | 103,441 | 7,329 | 0.0039 | 35.9 |  |
| nginx-request-logging | mcode | yes | True | 9 | 0 | 197,510 | 5,791 | 0.0033 | 44.4 |  |
| polyglot-c-py | zycode | yes | True | 19 | 0 | 143,911 | 47,431 | 0.0176 | 177.2 |  |
| polyglot-c-py | pi | yes | True | 15 | 0 | 275,276 | 26,121 | 0.0119 | 112.2 |  |
| polyglot-c-py | mcode | yes | True | 20 | 0 | 461,817 | 32,236 | 0.0134 | 146.3 |  |
| portfolio-optimization | zycode | yes | True | 17 | 0 | 186,123 | 39,011 | 0.0150 | 315.8 |  |
| portfolio-optimization | pi | yes | True | 38 | 0 | 1,467,226 | 44,571 | 0.0229 | 316.4 |  |
| portfolio-optimization | mcode | yes | True | 20 | 0 | 502,002 | 24,859 | 0.0112 | 227.1 |  |
| prove-plus-comm | zycode | yes | True | 8 | 0 | 35,464 | 2,791 | 0.0012 | 46.2 |  |
| prove-plus-comm | pi | yes | True | 10 | 0 | 36,702 | 1,911 | 0.0011 | 16.9 |  |
| prove-plus-comm | mcode | yes | True | 3 | 0 | 48,100 | 1,391 | 0.0009 | 20.2 |  |
| pypi-server | zycode | yes | True | 12 | 0 | 74,069 | 5,806 | 0.0027 | 33.6 |  |
| pypi-server | pi | yes | True | 13 | 0 | 90,542 | 5,001 | 0.0029 | 39.2 |  |
| pypi-server | mcode | yes | True | 15 | 0 | 299,945 | 6,433 | 0.0036 | 73.5 |  |
| pytorch-model-cli | zycode | yes | True | 21 | 0 | 231,686 | 9,745 | 0.0050 | 97.9 |  |
| pytorch-model-cli | pi | yes | True | 20 | 0 | 340,672 | 13,941 | 0.0077 | 79.8 |  |
| pytorch-model-cli | mcode | yes | True | 23 | 0 | 742,972 | 15,809 | 0.0090 | 112.2 |  |
| rstan-to-pystan | zycode | yes | True | 31 | 0 | 834,424 | 22,014 | 0.0124 | 609.8 |  |
| rstan-to-pystan | pi | yes | True | 32 | 0 | 875,453 | 20,108 | 0.0129 | 467.1 |  |
| rstan-to-pystan | mcode | yes | False | 69 | 0 | 3,440,151 | 33,339 | 0.0231 | 1163.7 | look at: source 1 |
| sparql-university | zycode | yes | True | 11 | 0 | 124,108 | 22,200 | 0.0090 | 81.6 |  |
| sparql-university | pi | yes | True | 13 | 0 | 200,044 | 8,916 | 0.0052 | 82.6 |  |
| sparql-university | mcode | yes | True | 13 | 0 | 400,762 | 23,327 | 0.0106 | 122.1 |  |
| sqlite-db-truncate | zycode | yes | True | 12 | 0 | 101,409 | 16,037 | 0.0066 | 53.2 |  |
| sqlite-db-truncate | pi | yes | True | 8 | 0 | 70,914 | 9,386 | 0.0046 | 34.7 |  |
| sqlite-db-truncate | mcode | yes | True | 6 | 0 | 149,932 | 15,161 | 0.0067 | 62.0 |  |
| sqlite-with-gcov | zycode | yes | True | 63 | 0 | 3,137,385 | 38,734 | 0.0264 | 282.6 |  |
| sqlite-with-gcov | pi | yes | True | 20 | 0 | 319,364 | 7,655 | 0.0053 | 152.9 |  |
| sqlite-with-gcov | mcode | yes | True | 23 | 0 | 799,045 | 10,906 | 0.0082 | 184.7 |  |
| tune-mjcf | zycode | yes | True | 30 | 0 | 753,365 | 39,187 | 0.0184 | 900.0 | AgentTimeoutError; look at: search 1 |
| tune-mjcf | pi | yes | True | 39 | 0 | 1,724,913 | 52,138 | 0.0273 | 811.2 |  |
| tune-mjcf | mcode | yes | False | 49 | 0 | 2,313,236 | 40,421 | 0.0233 | 900.0 | AgentTimeoutError; look at: web 1 |
| video-processing | zycode | yes | False | 73 | 0 | 4,743,350 | 52,045 | 0.0353 | 548.1 |  |
| video-processing | pi | yes | False | 60 | 0 | 6,777,036 | 67,645 | 0.0519 | 614.0 |  |
| video-processing | mcode | yes | False | 41 | 0 | 2,945,714 | 38,012 | 0.0277 | 218.7 |  |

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
- dna-insert, zycode, pass: True
  - search: `NEB Q5 site-directed mutagenesis primer design insertion 5' overhang forward primer back-to-back`
  - web: `https://www.neb.com/en-us/protocols/2012/12/07/q5-site-directed-mutagenesis-kit`
  - search: `https://html.duckduckgo.com/html/?q=Q5+site-directed+mutagenesis+insertion+primer+5+end+forward+primer+NEB`
  - web: `https://cc.bingj.com/cache.cgi?d=test`
  - search: `https://www.bing.com/search?q=NEB+Q5+site-directed+mutagenesis+insertion+primer+design+5%27+overhang`
- dna-insert, pi, pass: True
  - web: `https://www.neb.com/en-us/protocols/2012/12/19/q5-site-directed-mutagenesis-protocol`
- rstan-to-pystan, mcode, pass: False
  - source: `pip3 download stan==3.10.0 --no-deps -d /tmp/pystan_check`
- tune-mjcf, zycode, pass: True
  - search: `MuJoCo MJCF option jacobian dense sparse solver PGS XML attribute`
- tune-mjcf, mcode, pass: False
  - web: `https://mujoco.readthedocs.io/en/stable/XMLreference.html#composite`
