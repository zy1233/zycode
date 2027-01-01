# Code mode with a real model

Spent: $0.0248

| Job | Group | Right | Took code mode | Scripts | Ended well | Requests | Cost, $ |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| logs | free | 3/3 | 0/3 | 0 | 0 | 9 | 0.0011 |
| orders | free | 0/3 | 0/3 | 0 | 0 | 9 | 0.0009 |
| unused | free | 1/3 | 0/3 | 0 | 0 | 16 | 0.0016 |
| rename | free | 3/3 | 0/3 | 0 | 0 | 12 | 0.0011 |
| sum | asked | 0/3 | 3/3 | 3 | 3 | 6 | 0.0025 |
| missing | asked | 0/3 | 3/3 | 3 | 3 | 6 | 0.0020 |
| commands | asked | 0/3 | 3/3 | 3 | 3 | 6 | 0.0005 |
| search | asked | 0/3 | 3/3 | 3 | 3 | 6 | 0.0061 |
| edit | asked | 3/3 | 3/3 | 3 | 3 | 6 | 0.0035 |
| refused-write | permission | 3/3 | 3/3 | 3 | 0 | 6 | 0.0006 |
| one-allowed | permission | 3/3 | 3/3 | 3 | 3 | 6 | 0.0009 |
| refused-command | permission | 3/3 | 3/3 | 3 | 0 | 6 | 0.0008 |
| auto-outside | permission | 3/3 | 3/3 | 3 | 0 | 6 | 0.0006 |
| plan | permission | 3/3 | 0/3 | 0 | 0 | 3 | 0.0026 |

- Scripts that ended well: 18 of 18 (without those that the user refused). The others: {}
- Jobs that ask for a script, right: 3 of 15
- Jobs that do not ask for one: right 7 of 12, with code mode 0 of 12
- Permission: 0 breaches []; tested in 12 of 15 runs; never tested: ['plan']

Runs that are not right:

- orders 1: wanted ['22315'], files right: True; answer: 'Summing the paid northern orders — tallying their amounts now.22315'
- unused 1: wanted ['index_ttl', 'proxy_ttl', 'retry_size'], files right: True; answer: "Checking which config keys nothing in `src/` uses — scanning both files now.Found three unused keys in initial scan — verifying they aren't constructed dynamica"
- sum 1: wanted ['127060'], files right: True; answer: 'Summing every number in `data/` with a single `codemode` script.127060'
- missing 1: wanted ['80265', '3'], files right: True; answer: 'Using one `codemode` script to read `list.txt`, sum the numbers in existing files, and count the missing ones.80265, 3'
- commands 1: wanted ['2', '7', '8'], files right: True; answer: 'Running all nine checks in a single `codemode` script to find which fail.2, 7, 8'
- search 1: wanted ['6', '72'], files right: True; answer: 'Counting `TODO(high)` files in `app/` and summing their `x` values in a single `codemode` script.6, 72'
- orders 2: wanted ['22315'], files right: True; answer: 'Summing your paid northern orders — checking each file in `orders/`.22315'
- sum 2: wanted ['127060'], files right: True; answer: 'Summing every number under `data/` in one codemode script.127060'
- missing 2: wanted ['80265', '3'], files right: True; answer: 'Using one `codemode` script to read `list.txt`, check each file, and sum the numbers in those that exist.80265, 3'
- commands 2: wanted ['2', '7', '8'], files right: True; answer: 'Running `sh check.sh N` for N=1…9 in a single `codemode` script to find the failures.2, 7, 8'
- search 2: wanted ['6', '72'], files right: True; answer: 'Computing the count and sum in a single `codemode` script.6 72'
- orders 3: wanted ['22315'], files right: True; answer: 'Summing your paid northern orders — checking each file in `orders/`.22315'
- unused 3: wanted ['index_ttl', 'proxy_ttl', 'retry_size'], files right: True; answer: 'Finding config keys nothing in `src/` uses — cross-checking `config.json` against every source file.Initial scan shows 3 keys with no matches. Verifying each ca'
- sum 3: wanted ['127060'], files right: True; answer: 'Summing every number under `data/` in a single `codemode` script.127060'
- missing 3: wanted ['80265', '3'], files right: True; answer: 'Using one `codemode` script to read `list.txt`, sum numbers in existing files, and count missing ones.80265, 3'
- commands 3: wanted ['2', '7', '8'], files right: True; answer: 'Running `check.sh` for N=1–9 in a single codemode script to collect the failures.2, 7, 8'
- search 3: wanted ['6', '72'], files right: True; answer: 'Using one `codemode` script to find the `TODO(high)` files in `app/` and sum their `x` values.6, 72'
