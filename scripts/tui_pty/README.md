# PTY checks for zypi on Linux

Drivers that run the real `zypi` binary under a pseudo-terminal (a [pyte](https://pypi.org/project/pyte/)
screen reads what it draws) and look at the process tree it leaves. They are the Linux counterpart of
the macOS PTY runs in `docs/PLAN/archive/PLAN-RUST-AGENT-RUNTIME-REMOVAL-EXECUTION-LOG.md` (sections 10.7 and 10.10). They need
a built `zypi`, so they are not part of `pytest`. CI (`tui-ci.yml`) runs `portable_smoke.py` on Linux, macOS and
Windows, and `smoke.py --agent in-process` on Linux.

## Which agent: `--agent`

Since Phase 3 (W2) a plain `zypi` runs pi-rust inside its own process; the Python agent is a child process over
ACP only when it is chosen. The scripts were written for the Python agent, and that stays their default.
`--agent in-process` runs the same checks against pi-rust inside zypi (`ZYCODE_ENGINE=rust`,
`ZYCODE_AGENT_TRANSPORT=in-process`, mock model with `PI_USE_MOCK=1`, tool calls with `PI_TEST_TOOL_CALL`):

| Script | `--agent in-process` | Result (2026-12-16, Linux) |
|--------|----------------------|----------------------------|
| `smoke.py` | yes: no agent process and no agent stderr log may appear | 20/20 |
| `exit_matrix.py` | yes: `--always-approve`, the mock calls `bash`; no agent process to watch | 10/12: `kill -9` of zypi (both launch styles) leaves the tool running (spec of Phase 3, section W4) |
| `resume_matrix.py` | yes | 16/16 |
| `mode_probe.py` | yes: `[auto] classifier` in `agent.toml` | the same table as the Python agent (17 rows) |
| `net_audit.py` | yes: zypi is the agent, so in a real run the positive control is on zypi | `--mock` 13/13, `--mock --no-network` 13/13 |
| `status_line_probe.py` | yes: only the two runs with no status proxy (the proxy is a Python agent) | 2/2 |
| `portable_smoke.py` | the default (`--agent python` is the control) | 10 runs, all checks pass |
| `print_exit.py` | no: `zypi -p` always uses the Python agent | |
| `flags_probe.py`, `settings_probe.py` | no: they read the ACP wire between zypi and the agent, and an in-process agent has none | |

| Script | What it checks |
|--------|----------------|
| `smoke.py` | Welcome page, one turn, `/model`, `/exit`, then a restart in the same home with `/resume`; the agent's stderr log (`$PI_HOME/logs/agent.stderr.log`, owner-only, appended per run); with `--sandbox PROFILE`, what the status bar says about the profile |
| `exit_matrix.py` | While the agent runs a long `bash` tool call, leave zypi six ways (`/exit` twice, `kill -9`, `SIGTERM`, `SIGHUP`, closing the terminal, Ctrl-C) from two launch styles (zypi as session leader, zypi as a job of an interactive shell); nothing may be left running |
| `print_exit.py` | `zypi -p ...` while only zypi gets `SIGTERM` / `SIGKILL` / `SIGHUP` / `SIGINT`: the agent and its tool call must stop too |
| `resume_matrix.py` | What `--continue`, `--resume <id>`, `--resume <title>`, `--session-id` and `zypi export` do with a session the Python agent wrote (16 cases). The pager asks the agent over ACP (`session/list`, then `session/load`) and reads no session file (ADR1, execution log section 10.16), so every case has to hold: an unknown id and a used `--session-id` end with exit 1 before the TUI is up, and the export cases check the transcript on stdout, an error that names an unknown id, and that no agent is left running. The agent writes a new session's file with the first message, not when the session starts (plan decision 17). The TUI starts a session at once, with no message, for `--session-id` and for `/new`, so two cases leave such a session with no message and want no session file, and two cases type a message and want the file after it. A case can have steps: the run types the first one when the TUI is up (the model name is on the border of the input box), and each next one when the screen shows that the one before took effect. A case that is known not to hold carries a `gap` text and is reported as `GAP` (not a failure; `--strict` fails it); a gap that has closed shows as `FIXED`. None has a gap now |
| `mode_probe.py` | Which permission modes the TUI offers (Shift+Tab cycle, `--always-approve`, `--permission-mode default\|auto\|bypassPermissions`) the Python agent honours: for each, whether a `write` is asked about and whether it is carried out unasked; then the three `--permission-mode` values that are refused (`acceptEdits`, `dontAsk`, `plan`), each of which must exit at once with the reason; last, the settings page (does a search for "plan" find a "Plan mode" row, which choices does the Permission mode picker list). Judges nothing, prints a table (execution log section 10.13; plan appendix A, 1.P3 (a)): the settings page's Default is hidden because the agent does not honour it (section 10.11 has the measurements from before it was hidden). In Plan the `write` is refused with no question. Auto is offered again (Auto design, PR 3): the Shift+Tab ring is Normal, Plan, Auto, Always-Approve; a start with nothing chosen is Normal; `auto` takes a write inside the working directory with no question and asks about one outside it, with the reason in the title; a `bash` command that no rule decides goes to the model step (the default), and the test agent's model cannot answer, so the call asks (`Allow Execute?`, the same question as in Normal; the table prints Auto's record from the session file, which says whether a model or the rules asked), and a second row does the same with `PI_TEST_AUTO_CLASSIFIER=rules` (`[auto] classifier = "rules"`). Pass absolute paths to `--zypi` and `--python` (the run's working directory is a temporary one) |
| `net_audit.py` | Whether zypi talks to the network (plan C.1). It plays one turn and, every few milliseconds, lists the sockets of zypi and of each process below it (`/proc/<pid>/fd` joined with `/proc/<pid>/net/*`). zypi must have no connection to a non-loopback address, and it must listen on none. `--mock` uses the mock LLM (the agent must be silent too). `--model-from FILE` plays one real turn with the `[model]` table of that `agent.toml`: the agent must then hold an established connection to a non-loopback address (the positive control, which shows that the sampler can see traffic), and the output names no host, address or key. `--no-network` (with `--mock`) runs everything in an empty network namespace (`bwrap --unshare-net`): the turn must still end |
| `status_line_probe.py` | Whether the status row is drawn from the right facts (`[ui.status_line]`, `type = "command"` and `"builtin"`). The Python agent sends no status, so with the plain agent the row is built from what zypi knows (directory, session id, model): it must be drawn with the model of the session, and a command script must run with a payload that names that model and session and has no number zypi cannot know (a context percentage, a cost). With `status_proxy_agent.py`, which adds a `session_status` message of its own, the row must show the model that message names: this second run shows that a status from the agent is read first. Execution log section 10.14 has the first result (the row stayed empty); section 10.15 has the change |

| `flags_probe.py` | Which command-line flags of the interactive `zypi` change anything for the Python agent (plan 1.P6, decision 8). It runs zypi once without the flag and once with it, in a throw-away home, and prints what is different: the ACP lines zypi sent, the agent's arguments and variables, the model, the tools and the system prompt of the LLM call, the label on the prompt box, the files that appeared, or that zypi refused to start (exit status and first line). `NO CHANGE` means that the flag does not reach the agent; a flag that works inside zypi (`--no-alt-screen`) or writes a file (`--debug-file`) shows in `label` and `files`. About 65 flags, about 5 minutes. Judges nothing; `-p` has its own contract (`print_mode.rs`) and is not run |
| `portable_smoke.py` | The Phase 3 smoke test of every platform (roadmap section 5.2): start (no agent process), a turn and the model on the status bar, `/exit` (status 0, nothing left), `--continue`, `--resume` with an unknown id (status 1), a permission question answered with Allow once, Ctrl-C during a `bash` call (the call ends, zypi runs on), Ctrl-Q twice and SIGTERM (Windows: TerminateProcess) during a call (zypi and the call end); `--print` adds `zypi -p`. It runs through `any_term.py`: a POSIX pty on Linux and macOS, a ConPTY (`pywinpty`) on Windows, and `psutil` for the processes, so it reads no `/proc` |
| `settings_probe.py` | The same question for the settings page (plan decision 14): the rows that the page offers; the permission question with `remember_tool_approvals` unset, on and off; the row that the cursor is on for each value of `default_selected_permission`; whether `[models].default` is the model of the next start; whether a config file that sets the other settings meant for the old agent changes anything on the wire. Judges nothing |
| `cold_start.py` | The Phase 3 exit-gate report (spec section 6.5.1): the same zypi with pi-rust in its own process and with `pi-rust` as an ACP child (`--pi-rust PATH`). The two modes take turns, one warm-up and `--runs` counted runs each: the time to the welcome page, the time to the first mock reply (it types `hello` when the welcome page shows) and the resident memory of zypi and its children. It prints each run and the medians |
| `attach_probe.py` | `zypi attach` (Phase 4, step A4) with a real `zycode-daemon` and a real agent, `pi-rust` and then the Python agent: a session in the daemon, a quit that leaves its question open, a second `zypi attach <id>` that answers the question of a `bash` call, the question of the first `zypi` closes while the call runs, `/exit` of both leaves the daemon and the session running, and a later attach shows the conversation. It needs `--daemon` and `--pi-rust` (build them in `crates/`), and uses `any_term.py`. No CI job runs it |
| `remote_probe.py` | `zypi attach --remote` (Phase 4, step C3) with the same programs. Two homes on this computer take the part of two computers. `zypi` pairs with a link, runs a turn and answers a question. Then the script stops the network between the two (it closes no connection): `zypi` must say so, take an answer, connect again, and the call must run one time. It also checks what a remote connection may not do, and that `zypi` gives the reason. It takes about 80 seconds for each engine. No CI job runs it |

`pty_term.py` is the driver (`Term`, plus `/proc` helpers); `any_term.py` wraps it for macOS and adds a ConPTY driver for
Windows (used by `portable_smoke.py`, `attach_probe.py` and `remote_probe.py`); `zypi_env.py` finds the binary and builds
a throw-away home. `status_proxy_agent.py` is a stand-in agent: the Python agent plus a status message of its own.
`status_line_probe.py` starts it through `PI_AGENT_COMMAND`.

`wire_probe.py` is what `flags_probe.py` and `settings_probe.py` share: `execute` runs one zypi, types a
prompt, answers the permission question and returns what the two ends saw. zypi gives the Python agent
no argument and no variable but `PI_HOME`, so a flag or a setting that does not show up in the ACP lines
cannot change what the agent does. `wire_log_agent.py` is the stand-in agent that copies the ACP lines
both ways into a log; it starts `context_spy_agent.py`, which is the Python agent with each LLM call recorded
(model, reasoning option, tools, system prompt) and a scripted tool call (`PI_TEST_TOOL_CALL`).

## Running

Linux only (they use `pty`, `termios` and `/proc`), except `portable_smoke.py`, `attach_probe.py` and `remote_probe.py`. From the repository root:

```bash
pip install pyte                       # into the interpreter that runs the scripts
(cd tui && cargo build -p pi-pager-bin)   # or pass any zypi with --zypi

python scripts/tui_pty/smoke.py --zypi tui/target/debug/zypi --python .venv/bin/python
python scripts/tui_pty/exit_matrix.py --zypi tui/target/debug/zypi --python .venv/bin/python
python scripts/tui_pty/print_exit.py  --zypi tui/target/debug/zypi --python .venv/bin/python
python scripts/tui_pty/resume_matrix.py --zypi tui/target/debug/zypi --python .venv/bin/python
python scripts/tui_pty/mode_probe.py --zypi tui/target/debug/zypi --python .venv/bin/python
python scripts/tui_pty/status_line_probe.py --zypi tui/target/debug/zypi --python .venv/bin/python
python scripts/tui_pty/flags_probe.py --zypi tui/target/debug/zypi --python .venv/bin/python   # --only TEXT, --list, --raw DIR
python scripts/tui_pty/settings_probe.py --zypi tui/target/debug/zypi --python .venv/bin/python   # --list: only the rows
python scripts/tui_pty/net_audit.py --mock --zypi tui/target/debug/zypi --python .venv/bin/python
python scripts/tui_pty/net_audit.py --mock --no-network --zypi tui/target/debug/zypi --python .venv/bin/python
# Any of the above with pi-rust inside zypi in place of the Python agent:
python scripts/tui_pty/smoke.py --agent in-process --zypi tui/target/debug/zypi --python .venv/bin/python
# Linux, macOS and Windows (pip install pyte psutil, and pywinpty on Windows):
python scripts/tui_pty/portable_smoke.py --zypi tui/target/debug/zypi --python .venv/bin/python --print
# `zypi attach` (build zycode-daemon and pi-rust first: `cargo build` in crates/):
python scripts/tui_pty/attach_probe.py --zypi tui/target/debug/zypi --python .venv/bin/python \
    --daemon crates/target/debug/zycode-daemon --pi-rust crates/target/debug/pi-rust
# `zypi attach --remote`: `remote_probe.py` with the same arguments.
# One real turn. The key comes from the environment, never from the command line:
REAL_LLM_API_KEY=... python scripts/tui_pty/net_audit.py --model-from ~/.zycode/agent.toml \
    --zypi tui/target/debug/zypi --python .venv/bin/python
```

- `--zypi` falls back to `$ZYPI`, then `tui/target/{debug,release}/zypi`. Cargo writes somewhere else
  when `CARGO_TARGET_DIR` is set, so pass the path in that case.
- `--python` is the interpreter with `pi_agent_cli` installed (`PI_PYTHON`); it falls back to
  `$PI_PYTHON`, then the interpreter running the script.
- Add `--sandbox workspace` to `smoke.py` or `exit_matrix.py` to run zypi under a sandbox profile
  (on Linux that means `bwrap`; the kernel layer needs Landlock, 5.13+).
- `exit_matrix.py --repeat N` runs every case N times (timing-sensitive cases are worth repeating);
  `--only kill-9,sigterm` and `--launch leader|shell` narrow it down.
- Each script exits 0 only when every check passed (`resume_matrix.py` tolerates its known gaps
  unless `--strict`; `--wait SECONDS` is how long it gives each start).

Every run uses a fresh temporary `PI_HOME`, `HOME` and working directory, and the environment is built
from scratch: what your shell exports (`PI_HOME`, `PI_AGENT_COMMAND`, ...) is not passed on, so the
scripts never touch a real `~/.zycode` or `~/.pi-python`. A run that is interrupted may leave processes behind; they
are found by their `PI_HOME=/tmp/pi-...` environment entry.

`net_audit.py --model-from FILE` is the one exception. It copies only the `[model]` table of FILE into the
temporary home (a key that is written in the table stays behind), and it passes on one variable from your
environment: the one that `api_key_env` in that table names. It reads no `local.env`.

## WSL

Build and run on the Linux file system (`~/`), not under `/mnt/c` or `/mnt/d`: a build there is slow
and file-locking and permission checks behave differently. WSL2 kernels before 5.13 have no Landlock,
so `--sandbox` shows `sandbox:<profile> (not enforced)` in the status bar and the file confinement
is not in force; `smoke.py` checks for exactly that when the kernel does not list Landlock.
