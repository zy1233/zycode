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
   1.5,
   1.1
  ],
  "provider": "Meta"
 },
 "thinking_check": {
  "thinking": 4202,
  "entries": [
   "reasoning.summary",
   "reasoning.encrypted"
  ],
  "encrypted": 21978,
  "input_without": 595,
  "input_with": 4803,
  "arrived": 1.0014278914802475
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
| off | 7 | 5 | 198 | 6,821,022 | 95% | 216,389 | 0 | 6,649,952 | 0.1119 |
| on | 6 | 6 | 167 | 5,878,233 | 95% | 165,825 | 0 | 5,878,233 | 0.0912 |

Spent in all: $0.2234 of $0.6, with the checks and the runs that do not count.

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
