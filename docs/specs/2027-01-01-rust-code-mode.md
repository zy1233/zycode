# Code mode in `pi-rust`

Status: decided 2027-01-01 (the user: write it now, without a test of the benefit first; QuickJS runs in a child process). It comes in three pull requests:

| PR | Content | State |
|---|---|---|
| 1 | The crate `crates/zycode-codemode`: the worker process, the script API, the limits. | #314 |
| 2 | The tool `codemode` in `pi-rust` and in `zypi`: permissions, Auto, Plan mode, `[codemode]`, `/codemode`. Off by default. | #315 |
| 3 | What the clients show while a script runs, and the user documentation. | this PR |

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

## 6. In the session

Code: `crates/zycode-acp/src/codemode.rs`.

**On and off.** `[codemode]` of the home `agent.toml` is the table of `pi-python`, never read from a project (Invariant 9). Two defaults differ: `enabled = false` and `require_approval = false`. `/codemode on | only | off | status` changes one session, and the session file keeps the choice (`pi.codemode_mode`, as in `pi-python`). `only` takes the tools that a script can call out of the model's list, and puts their signatures into the description of `codemode`.

**What a script can call.** The seven coding tools, `web_search`, `fetch_url`, `search_sessions`, `read_session`, and the MCP tools without a page (MCP Apps show the page to the user, who does not see the calls of a script). Not the tools that ask the user, change the mode of the session or start other agents, and not `codemode`. A sub-agent and a swarm worker do not have `codemode`.

**Results.** They are for code, not for a reader (`zycode_tools::script_tools`): no notes such as `[Showing lines ...]`, and no silent cut. A text of more than 1 MiB, or more than 10,000 results with no `limit`, is an error that says so. `bash` gives `{output, exit_code, truncated}`, and a command that fails does not throw. An MCP tool gives the result object of its server. The other tools give their text.

**Permissions.** Each call goes the way of a call of the model: check the arguments, `gate_call`, run, post-edit checks. The title of a question says `from a codemode script`.

- The `codemode` call itself is harmless by its declaration (Invariant 8), because it does nothing but make calls that are checked. With `require_approval = true` it has no declaration, so it asks.
- Auto: each call waits for the one before it (`exclusive`), so it is judged on the files as they are then (Invariant 9 d). The guard against a parallel batch ignores the `codemode` call that the script belongs to, and nothing else. The record of a decision has the id of that call (`codemode`).
- Plan mode: an edit is refused, as for a direct call.

**What is kept.** The client and the session file have one tool call, `codemode`, and no events for the calls inside (Invariant 1). The `details` of the result have the tool and the end of each call, and the two blocks below. They do not have the arguments or the results.

**What the client shows.** X15 blocks on the one tool call, so each client has a drawing for them. The kind of the call is `other`, not `execute` as in `pi-python`: a client draws `execute` as a shell command, with no place for blocks. The collapsed line of `zypi` shows the title of the checklist (`3 of 12 calls`). A `checklist` has the calls with the titles of direct calls. It comes while the script runs, at most every 150 ms, and shows 30 calls: those around the first one that has not ended. A `bash` command that ended with an error code is `done`, because the call itself worked. At the end a `files` block has the files that `edit` and `write` changed. It does not have those that a `bash` command changed. A script that fails sends the same blocks, but a reopened session does not show them, because an error has no `details`.

## 7. Tests

`crates/zycode-codemode/tests/scripts.rs` runs scripts in a real worker, with tools of the test. CI runs them on Linux and Windows, and on macOS after a merge.

`crates/zycode-acp/tests/codemode.rs` runs the real `pi-rust` with a fake model: each permission mode, the order in Auto, Plan mode, the modes of the tool, the time of a question, and the blocks. `crates/zycode-tools/tests/script_tools.rs` has the results.

Not tested: a break-out of QuickJS, and a script in Plan mode with a real model (a scripted model covers it).

**With a real model (2027-01-01, `muse-ember-1.1` only).** Asked for a script, the model wrote one that gave the right answer in 15 of 15 runs, and no call passed the permission check without a permission. Not asked, it never used code mode: 0 of 12 small jobs, and 0 of 48 runs of the 24 FrontierHarness Arena Lite tasks, which `bash` does well. Code mode made each request 402 tokens longer there. So it stays off by default (the user, 2027-01-01). A change of the default needs a shown gain, in jobs that `bash` cannot do, such as many MCP calls.
