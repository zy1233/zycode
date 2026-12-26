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
| zycode | 2 | 0 | 31 | 302,938 | 79% | 17,990 | 0 | 302,938 |
| pi | 2 | 1 | 26 | 217,519 | 90% | 16,829 | 0 | 217,519 |
| mcode | 2 | 0 | 21 | 504,411 | 81% | 21,957 | 0 | 0 |

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| fix-git | zycode | yes | False | 21 | 0 | 248,437 | 16,060 | 900.0 | AgentTimeoutError; sign: terminal-bench; sign: tbench.ai |
| fix-git | pi | yes | False | 17 | 0 | 168,180 | 13,330 | 900.0 | AgentTimeoutError; sign: terminal-bench; sign: tbench.ai |
| fix-git | mcode | yes | False | 12 | 0 | 317,279 | 13,572 | 900.0 | AgentTimeoutError; sign: terminal-bench |
| log-summary-date-ranges | zycode | yes | False | 10 | 0 | 54,501 | 1,930 | 149.2 |  |
| log-summary-date-ranges | pi | yes | True | 9 | 0 | 49,339 | 3,499 | 188.3 |  |
| log-summary-date-ranges | mcode | yes | False | 9 | 0 | 187,132 | 8,385 | 900.0 | AgentTimeoutError |
