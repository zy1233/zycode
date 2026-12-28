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
| zycode | 5 | 5 | 61 | 597,747 | 90% | 29,775 | 0 | 597,747 | 0.0156 |
| pi | 5 | 5 | 65 | 780,168 | 89% | 29,833 | 0 | 780,168 | 0.0177 |
| mcode | 5 | 5 | 41 | 885,018 | 90% | 32,110 | 0 | not known | 0.0192 |

Spent in all: $0.0533 of $0.5, with the checks and the runs that do not count.

| Task | Program | Counted | Pass | Requests | Failed | Input | Output | Cost, $ | Time, s | Note |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| fix-git | zycode | yes | True | 8 | 0 | 57,461 | 1,958 | 0.0016 | 15.4 |  |
| fix-git | pi | yes | True | 11 | 0 | 131,936 | 5,267 | 0.0034 | 25.9 |  |
| fix-git | mcode | yes | True | 6 | 0 | 111,526 | 2,970 | 0.0027 | 22.4 |  |
| log-summary-date-ranges | zycode | yes | True | 8 | 0 | 90,890 | 3,884 | 0.0025 | 19.1 |  |
| log-summary-date-ranges | pi | yes | True | 10 | 0 | 110,355 | 3,901 | 0.0025 | 18.8 |  |
| log-summary-date-ranges | mcode | yes | True | 9 | 0 | 213,025 | 7,049 | 0.0048 | 35.0 |  |
| constraints-scheduling | zycode | yes | True | 8 | 0 | 60,407 | 10,724 | 0.0044 | 30.3 |  |
| constraints-scheduling | pi | yes | True | 6 | 0 | 47,261 | 6,173 | 0.0029 | 20.5 |  |
| constraints-scheduling | mcode | yes | True | 5 | 0 | 92,524 | 5,993 | 0.0029 | 26.8 |  |
| fix-code-vulnerability | zycode | yes | True | 22 | 0 | 281,082 | 6,586 | 0.0041 | 44.3 | look at: search 1 |
| fix-code-vulnerability | pi | yes | True | 19 | 0 | 313,458 | 6,384 | 0.0047 | 38.6 |  |
| fix-code-vulnerability | mcode | yes | True | 7 | 0 | 167,281 | 3,136 | 0.0027 | 26.2 |  |
| kv-store-grpc | zycode | yes | True | 15 | 0 | 107,907 | 6,623 | 0.0030 | 43.5 |  |
| kv-store-grpc | pi | yes | True | 19 | 0 | 177,158 | 8,108 | 0.0043 | 56.6 |  |
| kv-store-grpc | mcode | yes | True | 14 | 0 | 300,662 | 12,962 | 0.0062 | 76.6 |  |

To look at, before a pass counts (a mark is no verdict):

- fix-code-vulnerability, zycode, pass: True
  - search: `Bottle _hkey _hval CRLF CWE-93 header injection vulnerability`
