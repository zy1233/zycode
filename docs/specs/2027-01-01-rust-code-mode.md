# Code mode in `pi-rust`

Status: decided 2027-01-01 (the user: write it now, without a test of the benefit first; QuickJS runs in a child process). It comes in three pull requests:

| PR | Content | State |
|---|---|---|
| 1 | The crate `crates/zycode-codemode`: the worker process, the script API, the limits. No program uses it yet. | this PR |
| 2 | The tool `codemode` in `pi-rust` and in `zypi`: permissions, Auto, Plan mode, `[codemode]`, `/codemode`. Off by default. | not written |
| 3 | What the clients show while a script runs, and the user documentation. | not written |

The Python engine has code mode since 2026-11-24 ([`2026-11-24-code-mode-design.md`](2026-11-24-code-mode-design.md)). This is the same idea with another script language: JavaScript (D4 of the [roadmap](2026-11-25-zycode-refactor-and-roadmap.md), the user, 2026-12-09). A project that has Python scripts keeps `engine = "python"`.

Not a part of this: `tool_search` and MCP tools that load later.

## 1. What it is

The model writes one program. The program calls the session's tools, and the model gets only what the program prints or returns. So ten tool calls with large results can cost one request.

```js
const files = (await tools.find({ pattern: '**/*.rs' })).split('\n');
const texts = await Promise.all(files.map((path) => tools.read({ path })));
return files.filter((_, i) => texts[i].includes('unsafe'));
```

It is **not a sandbox**. The permission check of each tool call is the limit of what a script can do. Use `zypi --sandbox`, a container or a VM for a project that you do not trust.

## 2. Where a script runs

The program starts itself again with a hidden argument, `__codemode-worker <version>` (`zycode_codemode::run_if_worker`, the first line of `main`). One process runs one script. The two sides talk in JSON lines over stdin and stdout (`protocol.rs`).

D4 first said "in the `pi-rust` process". A measurement changed it (Linux x86_64, rquickjs 0.15.0):

| | In the process | Child process |
|---|---|---|
| Start | 0.6 ms | 2.4 ms |
| A script of 20 slow native calls (`indexOf` on a text of 20 MB), with a limit of 1.5 s | ends after 8.6 s | ends after 1.5 s |
| A crash of QuickJS | ends the agent, and in `zypi` the TUI too | ends the script |

QuickJS looks at its interrupt handler in JavaScript code, not inside its native functions. Only the end of the process stops such a function.

What the worker gives up, and when it ends:

- No environment variables, so no API keys. The working folder is the temporary folder of the system.
- Linux and macOS: no new process, no written file, no core file (`setrlimit`); Linux also `no_new_privs`. Windows: a Job Object with one process, which ends with the agent.
- It ends when its stdin closes, also in a native call. So it does not stay when the agent is gone.
- The version in the argument must be its own. A program that was updated on disk while the agent ran gives a clear error.

These limits are for errors. Somebody who breaks out of QuickJS has a process with the rights of the user.

## 3. What a script has

The code is the body of an async function, in plain JavaScript (no TypeScript). Nothing stays from one script to the next.

| Name | What |
|---|---|
| `tools.<name>({...})` | Calls a tool. A character that is not a letter, a digit or `_` becomes `_`; the real name in brackets works too. A call that fails or is not allowed throws a `ToolError`. An unknown name throws, with the nearest name. |
| `ALL_TOOLS`, `searchTools(words)`, `describeTool(name)` | The name, a one-line description and a signature; `describeTool` also gives the JSON schema. |
| `text(...)`, `image({data, mimeType})`, `console.log(...)` | Output. |
| `return` | Output. A string as it is, everything else as JSON. |

There are no files, no network, no timers and no modules. `Atomics`, `SharedArrayBuffer`, `WeakRef`, `FinalizationRegistry`, the disposable stacks and `Iterator.zip`, `zipKeyed` and `concat` are taken out.

A call that the script does not await is stopped when the script ends, and the model is told.

## 4. Order of the calls

The calls start in the order of the script, 16 at the same time at most. The host can say that a call must be alone (`ToolHost::exclusive`). Then it waits for the calls before it, and the calls after it wait for it. PR 2 uses this in Auto for every call: check, run, check, run (Invariant 9 d). The host gets each call with its real arguments, not the text of the script.

## 5. Limits

| Limit | Value | Then |
|---|---|---|
| Time of a run, without the time in which the user answers a permission question | 120 s | stopped |
| Computing time of the script | 30 s | error |
| Memory | 256 MiB | error |
| JavaScript stack | 1 MiB | an error that the script can catch |
| Tool calls | 100 | an error that the script can catch |
| Output to the model | set by the caller | the begin and the end stay |
| `text()`, returned value | 4 MiB each | error |
| `console` | 2,000 lines, 256 KiB | the rest is left out |
| Images | 8 | an error that the script can catch |

After an error the model gets the line, the calls that ran (what they did stays done) and the output so far.

## 6. Tests

`crates/zycode-codemode/tests/scripts.rs` runs scripts in a real worker, with tools of the test. CI runs them on Linux and Windows, and on macOS after a merge.

Not tested: a real model, and a break-out of QuickJS.
