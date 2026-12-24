# Sessions

A session is one conversation with the agent. The agent saves each session in a file. You can continue a session later.

## Where sessions are stored

The agent writes one JSON Lines file for each session. The files are in the `sessions` directory of the `zypi` home directory (`~/.zycode/sessions`). Each file name starts with the creation time. Each file name ends with the session id.

To see how much disk space the home directory uses, run `zypi du`.

## Start a session and continue a session

| Task | How |
| --- | --- |
| Start a new session | Run `/new` (alias `/clear`), or press `Ctrl+N` twice. |
| Open the list of past sessions | Run `/resume`, or press `F3`. |
| Continue the latest session of the current directory | Run `zypi -c` or `zypi --resume`. |
| Continue a session by id or by title | Run `zypi --resume <id-or-title>`. |
| Start a new session with an id that you choose | Run `zypi --session-id <uuid>`. |

The list of sessions shows the newest session first. The title of a session is its first message.

When `zypi` starts, it asks the agent for the list of sessions. It does not read the session files. If the session that you name does not exist, `zypi` prints a message and stops with exit status 1. The terminal UI does not start.

The latest session is the session with the latest activity. This is the session that the agent wrote to last. It is not always the session that you created last.

An id that you give to `--resume` is found in every directory. The agent loads the session in the directory where the session started.

A title that you give to `--resume` matches the titles of the sessions of the current directory. The letter case does not matter. Spaces at the two ends of the title do not matter. If two sessions have the same title, `zypi` stops with an error. The error lists the ids and the time of the last activity of these sessions. Use `--resume <id>` then. A value in the form of a UUID is always an id.

A session id that you choose with `--session-id` must be a UUID. No session in any directory can have this id. To check this, `zypi` reads the whole list of sessions. If a session has the id, `zypi` prints `Session ID <id> is already in use.` and stops with exit status 1. Do not use `--session-id` together with `--resume` or `-c`.

The lookup stops after 30 seconds (the limit of `GROK_CONNECT_UI_TIMEOUT_SECS`). The agent lists its sessions page by page, and each page takes longer when you have more sessions. With about 1,000 sessions, `--session-id` takes about 2 seconds. With about 5,000 sessions, it can take about 30 seconds.

The agent writes the file of a session when you send the first message. A session in which you typed nothing has no file. It is not in the list, and `zypi -c` does not take it. Older versions of the agent wrote the file when the session started. A file of that kind is in the list with the title `(no messages)`.

## Attach to a session in zycode-daemon

`zypi attach` runs the session in `zycode-daemon`, the background program that the desktop app also uses. The daemon runs the agent, so the session continues when you quit `zypi`.

| Task | How |
| --- | --- |
| Start a new session in the daemon, in the current directory | Run `zypi attach`. |
| Attach to a session of the daemon again | Run `zypi attach <id>`. |

A new session runs on the same engine as a plain `zypi`: `ZYCODE_ENGINE` or `[agent].engine` in `agent.toml`, and `pi-rust` when you set neither. If you set an agent command, the session runs on the default engine of the daemon.

If the daemon does not run, `zypi` starts it. `zypi` looks for the program `zycode-daemon` in this order: the path in `ZYCODE_DAEMON_BIN`, the directory of `zypi`, then `PATH`. If it cannot find the program, `zypi` prints a message and stops.

When you quit `zypi`, it detaches from the session. A turn that runs continues in the daemon. Other clients, for example the desktop app, can show the same session at the same time. A turn that another client starts shows in `zypi` while it runs. When it ends, `zypi` shows the session again from the daemon.

If the connection to the daemon stops, `zypi` connects again for 60 seconds. If the daemon stopped, `zypi` starts it again and opens the session again. If `zypi` cannot connect, it writes a message in the chat. The session is still in the daemon: run `zypi attach <id>` again.

If another client answers a permission question or a form first, `zypi` closes it.

### Another computer

`zypi` can attach to the daemon of another computer that this one is paired with. The agent, its files and its commands stay on that computer.

| Task | How |
| --- | --- |
| Pair with the computer that made a link | Run `zypi attach --pair '<link>' --cwd <folder on that computer>` one time. |
| Start a new session there | Run `zypi attach --remote <computer> --cwd <folder on that computer>`. |
| Attach to a session there again | Run `zypi attach --remote <computer> <id>`. |

Remote access is off until the other computer turns it on. The page [Use zycode from another computer](https://github.com/zy1233/zycode/blob/main/docs/REMOTE-ACCESS.md) has all the steps: Tailscale, WireGuard or your local network, the firewall, the pairing link, and how to take the access away.

When the network goes away, the session goes on, and `zypi` connects again as long as it runs. `zypi` does not start a daemon on another computer.

## What a session keeps

A session keeps the full history of the conversation. It also keeps the model that you picked with `F4` or `/model`. When you continue the session, the agent uses that model again. The agent restores the model only if the model is still in `agent.toml`.

## The directory of a session

The agent works in the directory that it saved with the session. `zypi` does not read this directory yet. To keep the two the same, start `zypi` in the directory where the session started.

## Export a session

To write a session as Markdown, run:

```
zypi export <session-id> notes.md
```

If you omit the file name, `zypi` writes the Markdown to stdout. To copy the Markdown to the clipboard, add `-c`.

`zypi export` asks the agent for the session. It starts the agent, loads the session and stops the agent when it has the text. This takes about as long as `zypi --resume` takes to show the conversation. The Markdown has what a resumed session shows: your messages, the replies of the agent, and one line for each tool call. If the agent compacted the session, the text starts at the first message that the compaction kept.

If no session has the id, `zypi` shows an error and writes nothing.
