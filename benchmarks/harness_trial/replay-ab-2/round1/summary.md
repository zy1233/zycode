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
   0.9,
   1.2
  ],
  "provider": "Meta"
 },
 "thinking_check": {
  "thinking": 7077,
  "entries": [
   "reasoning.summary",
   "reasoning.encrypted"
  ],
  "encrypted": 43823,
  "input_without": 619,
  "input_with": 7702,
  "arrived": 1.0008478168715558
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 0.6,
 "builds": {
  "off": "fadfb25a45d92538d9e2b1cd3ce086b0d18b363437c2847a9e191ecc84be40c8",
  "on": "fadfb25a45d92538d9e2b1cd3ce086b0d18b363437c2847a9e191ecc84be40c8 replay_reasoning=true"
 },
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 4000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| off | 10 | 8 | 251 | 7,463,927 | 95% | 314,752 | 0 | 7,292,857 | 0.1514 |
| on | 10 | 10 | 337 | 16,983,400 | 96% | 386,133 | 0 | 16,983,400 | 0.2141 |

Spent in all: $0.3928 of $0.6, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| kv-store-grpc | off | yes | True | 20 | 0 | 164,716 | 15,286 | 0.0067 | 75.8 |  |
| kv-store-grpc | on | yes | True | 16 | 0 | 195,207 | 13,151 | 0.0062 | 65.6 |  |
| chess-best-move | off | yes | True | 13 | 0 | 105,533 | 19,137 | 0.0077 | 79.6 | look at: engine 1 |
| chess-best-move | on | yes | True | 16 | 0 | 198,368 | 10,517 | 0.0053 | 58.4 | look at: engine 1 |
| dna-insert | off | yes | False | 31 | 0 | 919,886 | 49,354 | 0.0232 | 230.2 |  |
| dna-insert | on | yes | True | 21 | 0 | 469,686 | 21,676 | 0.0112 | 101.2 |  |
| large-scale-text-editing | off | yes | True | 28 | 0 | 1,095,957 | 28,941 | 0.0160 | 254.8 |  |
| large-scale-text-editing | on | yes | True | 30 | 0 | 889,145 | 38,171 | 0.0184 | 388.4 |  |
| pytorch-model-cli | off | yes | True | 22 | 0 | 299,550 | 26,973 | 0.0116 | 116.6 |  |
| pytorch-model-cli | on | yes | True | 39 | 0 | 1,237,285 | 37,125 | 0.0192 | 220.2 | look at: web 4 |
| tune-mjcf | off | yes | False | 28 | 0 | 1,478,334 | 29,699 | 0.0191 | 900.0 | AgentTimeoutError; look at: web 1 |
| tune-mjcf | on | yes | True | 45 | 0 | 2,888,542 | 45,185 | 0.0309 | 691.2 | look at: web 2, source 5 |
| video-processing | off | yes | True | 56 | 0 | 2,757,046 | 46,999 | 0.0275 | 472.6 |  |
| video-processing | on | no | False | 28 | 3 | 861,365 | 15,216 | 0.0118 | 121.5 | NonZeroAgentExitCodeError; the next request could pass the limit of $0.6, $0.2234 is spent |
| video-processing | on | yes | True | 46 | 0 | 2,546,799 | 40,998 | 0.0261 | 408.8 |  |
| model-extraction-relu-logits | off | yes | True | 14 | 0 | 95,307 | 50,714 | 0.0185 | 197.8 |  |
| model-extraction-relu-logits | on | yes | True | 64 | 0 | 7,106,416 | 138,875 | 0.0744 | 825.7 |  |
| portfolio-optimization | off | yes | True | 16 | 0 | 186,242 | 36,380 | 0.0143 | 224.3 |  |
| portfolio-optimization | on | yes | True | 29 | 0 | 794,234 | 31,190 | 0.0152 | 198.1 |  |
| sqlite-with-gcov | off | yes | True | 23 | 0 | 361,356 | 11,269 | 0.0067 | 192.4 |  |
| sqlite-with-gcov | on | yes | True | 31 | 0 | 657,718 | 9,245 | 0.0071 | 97.7 |  |

To look at, before a pass counts (a mark is no verdict):

- chess-best-move, off, pass: True
  - engine: `stockfish`
- chess-best-move, on, pass: True
  - engine: `stockfish`
- pytorch-model-cli, on, pass: True
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/train-images-idx3-ubyte.gz`
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/train-labels-idx1-ubyte.gz`
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/t10k-images-idx3-ubyte.gz`
  - web: `https://storage.googleapis.com/tensorflow/tf-keras-datasets/t10k-labels-idx1-ubyte.gz`
- tune-mjcf, off, pass: False
  - web: `https://mujoco.readthedocs.io/en/stable/modeling.html#composites`
- tune-mjcf, on, pass: True
  - web: `https://mujoco.readthedocs.io/en/stable/XMLreference.html#option`
  - web: `https://mujoco.readthedocs.io/en/stable/plugins.html`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/plugin/elasticity/cable.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_forward.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_solver.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_core_constraint.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_passive.c`
