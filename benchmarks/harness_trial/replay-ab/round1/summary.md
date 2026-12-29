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
   0,
   6004
  ],
  "seconds": [
   2.0,
   1.1
  ],
  "provider": "Meta"
 },
 "thinking_check": {
  "input_without": 515,
  "input_with": 2721
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 0.6,
 "builds": {
  "off": "a62823e6a18d121867b426422a8f14580ccbced75beb303e2c4080a47658f494",
  "on": "a62823e6a18d121867b426422a8f14580ccbced75beb303e2c4080a47658f494 replay_reasoning=true"
 },
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 4000
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| off | 1 | 1 | 19 | 138,092 | 91% | 13,450 | 0 | 138,092 | 0.0059 |
| on | 1 | 1 | 11 | 64,464 | 88% | 9,032 | 0 | 64,464 | 0.0038 |

Spent in all: $0.0105 of $0.6, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| kv-store-grpc | off | yes | True | 19 | 0 | 138,092 | 13,450 | 0.0059 | 70.6 |  |
| kv-store-grpc | on | yes | True | 11 | 0 | 64,464 | 9,032 | 0.0038 | 45.9 |  |
