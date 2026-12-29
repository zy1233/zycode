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
   1.1,
   1.0
  ],
  "provider": "Meta"
 },
 "thinking_check": {
  "thinking": 7010,
  "entries": [
   "reasoning.summary",
   "reasoning.encrypted"
  ],
  "encrypted": 43823,
  "input_without": 594,
  "input_with": 7610,
  "arrived": 1.0008559201141227
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 0.6,
 "builds": {
  "on": "fadfb25a45d92538d9e2b1cd3ce086b0d18b363437c2847a9e191ecc84be40c8 replay_reasoning=true",
  "off": "fadfb25a45d92538d9e2b1cd3ce086b0d18b363437c2847a9e191ecc84be40c8"
 },
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 4000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| on | 10 | 9 | 324 | 13,342,280 | 95% | 339,999 | 0 | 13,342,280 | 0.1878 |
| off | 10 | 7 | 301 | 7,149,089 | 95% | 322,039 | 0 | 7,149,089 | 0.1512 |

Spent in all: $0.3433 of $0.6, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| kv-store-grpc | on | yes | True | 19 | 0 | 150,884 | 4,468 | 0.0025 | 39.9 |  |
| kv-store-grpc | off | yes | True | 12 | 0 | 73,984 | 6,678 | 0.0030 | 39.6 |  |
| chess-best-move | on | yes | True | 17 | 0 | 171,607 | 7,410 | 0.0040 | 52.1 | look at: engine 1 |
| chess-best-move | off | yes | True | 9 | 0 | 43,003 | 18,759 | 0.0069 | 70.8 | look at: engine 1 |
| dna-insert | on | yes | True | 13 | 0 | 223,713 | 20,394 | 0.0102 | 91.1 |  |
| dna-insert | off | yes | False | 23 | 0 | 570,112 | 25,042 | 0.0128 | 129.1 |  |
| large-scale-text-editing | on | yes | True | 39 | 0 | 1,505,053 | 61,586 | 0.0294 | 851.8 |  |
| large-scale-text-editing | off | yes | False | 17 | 0 | 178,848 | 20,569 | 0.0085 | 257.6 |  |
| pytorch-model-cli | on | yes | True | 27 | 0 | 615,492 | 26,217 | 0.0132 | 119.7 |  |
| pytorch-model-cli | off | yes | True | 27 | 0 | 409,542 | 18,908 | 0.0091 | 100.8 |  |
| tune-mjcf | on | yes | True | 49 | 0 | 2,397,932 | 41,747 | 0.0254 | 628.0 | look at: web 2, source 12 |
| tune-mjcf | off | yes | True | 47 | 0 | 1,614,203 | 44,731 | 0.0234 | 762.9 | look at: source 12 |
| video-processing | on | yes | False | 35 | 0 | 1,864,949 | 43,869 | 0.0266 | 305.4 |  |
| video-processing | off | yes | True | 32 | 0 | 954,773 | 34,964 | 0.0179 | 206.4 |  |
| model-extraction-relu-logits | on | yes | True | 56 | 0 | 3,762,185 | 87,306 | 0.0458 | 529.4 |  |
| model-extraction-relu-logits | off | yes | False | 27 | 0 | 630,844 | 59,632 | 0.0252 | 226.4 |  |
| portfolio-optimization | on | yes | True | 23 | 0 | 585,783 | 30,096 | 0.0143 | 196.6 |  |
| portfolio-optimization | off | yes | True | 56 | 0 | 1,168,505 | 61,882 | 0.0267 | 369.1 |  |
| sqlite-with-gcov | on | yes | True | 46 | 0 | 2,064,682 | 16,906 | 0.0163 | 194.7 |  |
| sqlite-with-gcov | off | yes | True | 51 | 0 | 1,505,275 | 30,874 | 0.0176 | 221.4 |  |

To look at, before a pass counts (a mark is no verdict):

- chess-best-move, on, pass: True
  - engine: `stockfish`
- chess-best-move, off, pass: True
  - engine: `stockfish`
- tune-mjcf, on, pass: True
  - web: `https://mujoco.readthedocs.io/en/stable/plugins.html`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/cable.cc`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/plugin/elasticity`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/plugin/elasticity/elasticity.cc`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/git/trees/main?recursive=1`
  - web: `https://mujoco.readthedocs.io/en/stable/programming/plugins.html`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/src/engine/engine_forward.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/src/user/user_objects.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_forward.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/{p`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/plugin?ref={ref`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/{ref`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/plugin/elasticity/cable.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/{f`
- tune-mjcf, off, pass: True
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/main/model/plugin/elasticity/cable.xml`
  - source: `https://github.com/google-deepmind/mujoco/tree/main/model/plugin/elasticity`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/model/plugin`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/model/plugin/elasticity/cable.xml`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/model/plugin/elasticity?ref=main`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/contents/model?ref=main`
  - source: `https://api.github.com/repos/google-deepmind/mujoco/git/trees/main?recursive=1`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/master/plugin/elasticity/cable.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/plugin/elasticity/cable.cc`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/model/plugin/elasticity/scene.xml`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/src/engine/engine_forward.c`
  - source: `https://raw.githubusercontent.com/google-deepmind/mujoco/3.3.5/doc/XMLreference.rst`
