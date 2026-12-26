# Trial of the harness comparison

A check of the chain with one attempt for each task. It does not compare the programs.

```json
{
 "free_requests_left_today": 1000,
 "free_requests_per_day": 1000,
 "providers": [
  "Recursive"
 ],
 "context": 262144,
 "max_output": 235929,
 "quantization": "bf16",
 "tools": true,
 "model_check": {
  "calls_tools": true,
  "input": [
   5724,
   5724
  ],
  "cached": [
   0,
   5632
  ],
  "seconds": [
   20.2,
   20.3
  ],
  "provider": "Recursive"
 },
 "model": "recursive/flint-v1.1:free",
 "effort": "max",
 "output_limit": 131072,
 "harbor": "0.31.0",
 "tasks": "frontier-harness-eval/frontier-harness-eval-lite@v1.0.0",
 "budget": 950
}
```

| Program | Counted | Passed | Requests | Input | Cached | Output | Not counted by the provider | Own input count |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| zycode | 0 | 0 | 0 | 0 | not known | 0 | 0 | 0 |
| pi | 0 | 0 | 0 | 0 | not known | 0 | 0 | 0 |
| mcode | 0 | 0 | 0 | 0 | not known | 0 | 0 | 0 |

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
