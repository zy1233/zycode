# Getting Started

`zypi` is a terminal interface for a coding agent. You type a request. The agent reads your files, runs commands, and edits code. `zypi` shows the work as it happens.

`zypi` does not contain the agent. `zypi` starts the Python agent (`pi_agent_cli`) as a child process. The two programs talk through the Agent Client Protocol (ACP). The agent holds the model settings and runs the tools.

## Before you start

You need:

- Python 3.11 or later, with the agent installed: `pip install pi-agent-cli-lc`.
- A model and an API key for it. See [Set up the model](#set-up-the-model).

## Set up the model

The agent reads `agent.toml` in the `zypi` home directory. The home directory is `~/.zycode`. If you have only `~/.pi-python` from an earlier release, `zypi` keeps using it. To move it, run `zycode migrate-home`: it copies `~/.pi-python` to `~/.zycode` and keeps the old folder. To use a different directory, set the `ZYCODE_HOME` environment variable (`PI_HOME` also works). This guide writes `~/.zycode` for the home directory.

This is a minimum `agent.toml`:

```toml
[model]
provider = "openai"
id = "gpt-4.1"
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
```

`api_key_env` is the name of an environment variable. Do not write the key in `agent.toml`. To keep the key out of your shell profile, write `KEY=VALUE` lines in `~/.zycode/local.env`. The agent loads them when it starts. It does not replace a variable that is already set.

The file `agent.example.toml` in the `pi-agent-cli` package lists every key.

## Start `zypi`

Open a terminal in your project directory. Run:

```
zypi
```

To start with a prompt, give the prompt as an argument:

```
zypi "explain the layout of this project"
```

To run one turn without the screen, use `-p`. `zypi` prints the answer to stdout and exits:

```
zypi -p "list the TODO comments in src"
```

If `zypi` cannot start the agent, it prints the name of the program and the end of the agent log. See [Where the agent comes from](#where-the-agent-comes-from).

## Send the first prompt

Type your request in the prompt at the bottom of the screen. Press `Enter` to send it. The answer streams into the scrollback above the prompt. The scrollback holds the replies, the commands, and the file edits.

The agent asks before it runs a tool that can change something. Read the request, then allow it or reject it. See [Permissions and Safety](22-permissions-and-safety.md).

## Keys to know

| Keys | Action |
| --- | --- |
| `Enter` | Send the prompt. |
| `Esc` | Stop the running turn. |
| `Ctrl+C` | Stop the running turn when the prompt is empty. When the prompt has text, clear the text. |
| `Tab` | Move the focus between the prompt and the scrollback. |
| `Shift+Tab` | Switch between Normal, Plan, Auto and Always-approve. |
| `Ctrl+P` | Open the command palette. |
| `F2` | Open the settings. |
| `F3` | Open the list of sessions. |
| `F4` | Pick a model. |
| `Ctrl+N` | Start a new session. Press the keys twice. |
| `Ctrl+Q` | Quit. Press the keys twice. In a VS Code terminal, use `Ctrl+D`. |

The command palette lists every key and every command. Press `Ctrl+P` when you do not remember a key.

## Where the agent comes from

`zypi` looks for the agent command in this order:

1. The `PI_AGENT_COMMAND` environment variable.
2. `[agent].command` in `agent.toml`.
3. The engine: the `ZYCODE_ENGINE` environment variable (`rust` or `python`), else `engine` in `[agent]` of `agent.toml`, else `python` when the `PI_PYTHON` environment variable is set and not empty, else `rust`.
   - `rust` (the default): `pi-rust` runs inside the `zypi` process (from 1.7.0; no separate program is started). To run the `pi-rust` program as a child process over ACP instead, as up to 1.6.0, set `ZYCODE_AGENT_TRANSPORT=acp`, or write `transport = "acp"` in `[agent]` of `agent.toml` (the variable comes first; `in-process` is the default; another value is an error). The child process is `pi-rust` (`pi-rust.exe` on Windows) next to the `zypi` file (a symlink is followed), and then on `PATH`; `ZYCODE_RUST_AGENT_BIN` names another file.
   - `python`: with `PI_PYTHON`, `zypi` adds `-m pi_agent_cli` to it. Else `zycode-agent` (`zycode-agent.exe` on Windows) next to the `zypi` file, and then on `PATH`.

The bundle has `zypi`, `pi-rust` and `zycode-agent`. `zypi -p` and `zypi --setup` always use the Python agent (`zycode-agent`, or `PI_PYTHON`), because `pi-rust` has no such modes.

When you quit `zypi` (`/exit`, Ctrl+Q, closing the terminal, SIGTERM or SIGHUP), it stops a `bash` command that the agent is running. **Known limit:** if `zypi` is killed by force (`kill -9`, or the system kills it when memory is low) while `pi-rust` runs inside it and a `bash` command is running, on Linux and macOS that command continues until it ends. Stop it yourself if necessary (for example with `ps` and `kill`). On Windows the command stops with `zypi`. With `ZYCODE_AGENT_TRANSPORT=acp` the agent process stops the command.

After 1.12.0, `pi-rust` has code mode, on by default. The model can write one JavaScript script that calls its tools; the tool call shows the calls of the script and the files that it changed. Each call gets the same permission check as a direct call. It is not a sandbox. `/codemode off` turns it off for a session. `enabled = false` in `[codemode]` of `~/.zycode/agent.toml` turns it off for all sessions.

`pi-rust` has no `workflow`, no Python code mode and no Python extensions. To use them, start `zypi` with `ZYCODE_ENGINE=python`, or write this in `~/.zycode/agent.toml`:

```toml
[agent]
engine = "python"
```

There is no fall-back to `python`, and no fall-back from `pi-rust` to `zycode-agent`. If you installed the agent with `pip` and you use a `zypi` that is not in the bundle, set `PI_PYTHON` to the Python that has `pi-agent-cli-lc`.

The agent writes its error output to `~/.zycode/logs/agent.stderr.log`. Read this file when the agent stops or does not answer.

## Next

- [Slash Commands](04-slash-commands.md)
- [Sessions](17-sessions.md)
- [Permissions and Safety](22-permissions-and-safety.md)
- [Theming and Appearance](06-theming.md)
- [Terminal Support and Troubleshooting](21-terminal-support.md)
