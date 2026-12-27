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
| zycode | 5 | 3 | 110 | 4,570,494 | 97% | 90,050 | 0 | 4,570,494 | 0.0504 |
| pi | 5 | 5 | 143 | 6,712,927 | 96% | 110,249 | 0 | 6,712,927 | 0.0706 |
| mcode | 5 | 5 | 97 | 3,412,540 | 95% | 156,418 | 0 | not known | 0.0741 |

Spent in all: $0.1952 of $3.29, with the checks and the runs that do not count.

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
