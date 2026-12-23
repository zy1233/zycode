# Permissions and Safety

The agent can run commands and change files on your computer. This page tells you when the agent asks first, how to change that, and what the agent sends to the model provider.

## Permission modes

`zypi` has three permission modes, and Plan mode on top of them.

| Mode | What happens |
| --- | --- |
| Normal | The agent asks before a tool call, unless the tool is harmless (see below). |
| Auto | The agent runs the calls that are clearly in scope, and asks about the rest. |
| Always-approve | The agent runs every tool call without asking. |
| Plan | The agent reads and plans. It writes no code until you approve the plan (see below). |

Normal is the default. To change the mode:

- Press `Shift+Tab` to go through Normal, Plan, Auto and Always-approve.
- Press `Ctrl+O` to switch Always-approve on or off directly.
- Start `zypi` with `--always-approve`, or with `--permission-mode bypassPermissions`, for Always-approve from the start.
- Start `zypi` with `--permission-mode default` for Normal, or with `--permission-mode auto` for Auto. `zypi` rejects every other value of `--permission-mode`.

## Plan mode

In Plan mode the agent plans first. Use it for a change that touches several files, or when you want to see the design before the code.

1. Press `Shift+Tab` until the status line shows `plan`, or type `/plan <task>`. The agent can also turn Plan mode on by itself. Then it shows the reason.
2. The agent reads the project and asks its questions. It cannot use `edit` or `write`.
3. The agent gives you the plan. Press `a` to approve it. In Normal mode, `A` approves it and also turns on Auto. Press `c` to write a comment, and `s` to send your comments back. Press `q` to leave Plan mode with no approval.
4. After you approve, the agent is in the mode that it had before Plan mode, and it writes the code.

`/plan off` also leaves Plan mode. A session that was in Plan mode is still in Plan mode when you open it again. `zypi` keeps a copy of each plan in `~/.zycode/plans/`.

Plan mode also applies when the mode under it is Always-approve. It is not a sandbox: the agent asks before a shell command that can change something, and a command that you allow can write files.

`zypi attach` has Plan mode too. A session that a chat opened (`zycode-chat`) does not have it.

## When the agent asks

In Normal mode, the agent asks before a tool call. You can allow the call once, or reject it. If you reject a call, the tool does not run.

The agent does not ask for a tool that declares itself harmless. These tools are harmless:

- `read`, `grep`, `find`, and `ls`.
- `web_search` and `fetch_url`.
- `goal_update` and `goal_complete`. They only keep notes in the session.

The agent always asks for `bash`, `edit`, `write`, and `workflow`. The agent also asks for a tool that declares nothing. Extension tools are in this group unless the extension says that a tool is harmless.

In headless mode (`zypi -p`), the agent runs one turn without a screen. It cannot ask, so it runs every tool call. Use `-p` only in a directory where this is safe.

## Project trust

A project can carry files that change what the agent does. The agent uses these files only after you trust the project:

- Extensions in `<project>/.pi-python/extensions`. The agent runs their Python code when a session opens.
- Saved workflows in `<project>/.pi-python/workflows`. Each workflow becomes a slash command.
- The prompt files `<project>/.pi/SYSTEM.md` and `<project>/.pi/APPEND_SYSTEM.md`.
- Skills in a project path, for example `.pi/skills`.

If a project has such files, the agent asks you once for each directory. The choices are **Don't trust** and **Trust and remember**. A saved answer is in `~/.zycode/agent/trust.json`. The agent asks again when one of the files changes. To take the trust back, delete the entry of the project from `trust.json`.

You can also set the trust in the `agent.toml` file of your home directory:

```toml
[extensions]
default_project_trust = "ask"        # "ask", "never", or "always"
trusted_projects = ["~/work/my-repo"] # the agent does not ask about these
```

A file inside the project cannot set the trust. This stops a repository from trusting itself.

The agent always reads `AGENTS.md` and `CLAUDE.md` in your project. These files do not need trust.

## What the agent sends to the model provider

- Your prompts, the replies, and the output of the tools that the agent runs. This is how the agent works.
- A snapshot of `git status`: the branch name and the paths of changed and untracked files. The agent sends it with every request. To stop this, set `enabled = false` under `[git]` in `agent.toml`.

## Keys and secrets

Keep API keys in environment variables. `agent.toml` has only the name of the variable (`api_key_env`). To avoid a shell profile, write `KEY=VALUE` lines in `~/.zycode/local.env`.

The agent writes error output to `~/.zycode/logs/agent.stderr.log`. A traceback in this file can quote prompts, paths, and keys. Do not share the file without a check.
