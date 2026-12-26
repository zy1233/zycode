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
| zycode | 3 | 0 | 33 | 311,769 | 78% | 23,242 | 0 | 311,769 |
| pi | 3 | 2 | 37 | 327,260 | 90% | 29,012 | 0 | 327,260 |
| mcode | 3 | 1 | 31 | 782,086 | 85% | 38,539 | 0 | 0 |

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | --- |
| fix-git | zycode | yes | False | 21 | 0 | 248,437 | 16,060 | 900.0 | AgentTimeoutError; sign: terminal-bench; sign: tbench.ai |
| fix-git | pi | yes | False | 17 | 0 | 168,180 | 13,330 | 900.0 | AgentTimeoutError; sign: terminal-bench; sign: tbench.ai |
| fix-git | mcode | yes | False | 12 | 0 | 317,279 | 13,572 | 900.0 | AgentTimeoutError; sign: terminal-bench |
| log-summary-date-ranges | zycode | yes | False | 10 | 0 | 54,501 | 1,930 | 149.2 |  |
| log-summary-date-ranges | pi | yes | True | 9 | 0 | 49,339 | 3,499 | 188.3 |  |
| log-summary-date-ranges | mcode | yes | False | 9 | 0 | 187,132 | 8,385 | 900.0 | AgentTimeoutError |
| constraints-scheduling | zycode | yes | False | 2 | 0 | 8,831 | 5,252 | 1200.0 | AgentTimeoutError; sign: terminal-bench |
| constraints-scheduling | pi | yes | True | 11 | 0 | 109,741 | 12,183 | 549.6 | sign: terminal-bench |
| constraints-scheduling | mcode | yes | True | 10 | 0 | 277,675 | 16,582 | 950.1 | sign: terminal-bench |
