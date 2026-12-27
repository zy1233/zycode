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
   1.0
  ],
  "provider": "Meta"
 },
 "model": "meta/muse-ember-1.1",
 "effort": "max",
 "output_limit": 131072,
 "one_provider": true,
 "max_cost": 0.5,
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 950
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Requests without a token count | Own input count | Cost, $ |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| zycode | 1 | 1 | 8 | 57,461 | 81% | 1,958 | 0 | 57,461 | 0.0016 |
| pi | 1 | 1 | 11 | 131,936 | 86% | 5,267 | 0 | 131,936 | 0.0034 |
| mcode | 1 | 1 | 6 | 111,526 | 81% | 2,970 | 0 | not known | 0.0027 |

Spent in all: $0.0084 of $0.5, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| fix-git | zycode | yes | True | 8 | 0 | 57,461 | 1,958 | 0.0016 | 15.4 |  |
| fix-git | pi | yes | True | 11 | 0 | 131,936 | 5,267 | 0.0034 | 25.9 |  |
| fix-git | mcode | yes | True | 6 | 0 | 111,526 | 2,970 | 0.0027 | 22.4 |  |
