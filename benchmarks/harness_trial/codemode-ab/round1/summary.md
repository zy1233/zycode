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
| off | 2 | 2 | 13 | 71,131 | 85% | 4,608 | 0 | 71,131 | 0.0025 |
| on | 2 | 2 | 15 | 99,140 | 86% | 6,375 | 0 | 99,140 | 0.0034 |

Spent in all: $0.0066 of $0.85, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| fix-git | off | yes | True | 9 | 0 | 53,578 | 3,543 | 0.0019 | 15.2 |  |
| fix-git | on | yes | True | 7 | 0 | 48,020 | 4,067 | 0.0020 | 17.1 |  |
| code-from-image | off | yes | True | 4 | 0 | 17,553 | 1,065 | 0.0006 | 5.4 |  |
| code-from-image | on | yes | True | 8 | 0 | 51,120 | 2,308 | 0.0014 | 12.6 |  |
