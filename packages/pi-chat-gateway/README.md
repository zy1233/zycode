# pi-chat-gateway-py

Use the [zycode](https://github.com/zy1233/zycode) coding agent from a chat app. Version 0.1 speaks
to **Feishu / Lark** and is for one person: the owner of the bot.

The gateway (`zycode-chat`) is one more standard [ACP](https://agentclientprotocol.com) client,
like the VS Code extension and `zypi`. It keeps a long connection to Feishu (it connects out, so
no public port is needed), turns your messages into prompts, and starts one `zycode-agent` per
project on your machine. The agent does the work there; the chat shows it and asks you to approve.

Design: [docs/specs/2026-11-28-chat-gateway-design.md](https://github.com/zy1233/zycode/blob/main/docs/specs/2026-11-28-chat-gateway-design.md).

Status: alpha, not published on PyPI yet. It is tested against the real agent with a fake chat
platform, and the Feishu adapter is tested with hand-built events and a fake SDK client. It was
run once against a live Feishu tenant on macOS, on 2026-11-29 (see [Live check](#live-check-2026-11-29));
what that run did not cover is under [Not verified](#not-verified).

## What it does

- **Tasks from the chat.** Send the bot a direct message. The answer is a card that the gateway
  updates while the agent works (status, one line per tool call, the answer). On Feishu the card
  streams: it is a CardKit card entity, and the client types the answer as it grows (an update
  every 0.5 s). Without CardKit (the scope `cardkit:card:write` is missing, or `cardkit = false`)
  it is a plain card updated at most once a second.
- **One writer per session.** A session that VS Code or `zypi` is writing (a turn there) is not
  written from the chat: the gateway says which program holds it. What they wrote meanwhile is
  in the context of the next turn, and the next turn card opens with one line that says so
  (register item X11).
  This needs an agent that takes the lock (after 1.2.0); an older agent in VS Code does not.
- **Approvals on your phone.** When the agent asks before a tool call, a card shows the whole
  command, path, code or script, with **Allow once** and **Reject**. A text too long for one card
  follows in full in more cards; nothing is cut silently. Only the owner (and, in a bound group,
  the listed `approvers`) can approve. An approval nobody answers in 30 minutes is rejected.
- **Steer.** A message sent while a turn runs is added to it (`pi/session/steer`): ⏳ when it is
  queued, ✅ when the model read it, ❌ with a note when the turn ended first.
- **`/btw`.** A side question answered in its own card from a copy of the session, never saved
  in it (`pi/session/btw`).
- **Commands:** `/new`, `/project <name>`, `/resume`, `/stop`, `/btw <question>` (`/btw end`),
  `/mode ask|auto`, `/model`, `/thinking`, `/status`, `/help`. Any other `/command` goes to the
  agent (its `/skill:<name>` commands, say).
- **Groups (optional).** A group listed under `[[channels]]` is bound to one project. Mention the
  bot to start; each mention starts a thread with its own session. Approvals of group sessions
  go to the owner's direct chat.

## Safety rules

These are fixed, not options:

1. **Never `always-approve`.** `start_mode` is `ask` (default) or `auto` (only with
   `allow_auto = true`). If `agent.toml` puts a session in `always-approve`, the gateway puts it
   back to `ask` and says so; a session it cannot put back is not used. The gateway never sends
   `pi/yolo_mode_changed`, which would move every session of an agent process.
2. **No project trust from the chat.** When the agent asks whether to trust the project (its
   extensions, saved workflows, prompt files or skills), the gateway answers no and tells you to
   trust the project on the machine (in `zypi` or VS Code). Trusting runs the project's code.
3. **Only the owner is heard.** Messages from anyone else, or from another tenant, are dropped
   without an answer. The owner pairs with a one-time code printed in the machine's terminal.
4. **The credentials stay out of the agent.** They live in `<home>/chat/credentials.toml`
   (mode 600; a looser file is refused), not in `local.env`, which the agent loads into its own
   environment. The agents start without any variable that holds a credential.
5. **Nothing the platform could fetch.** Links in answers are shown as code and Markdown images
   as text, so the platform's servers never fetch a URL the model wrote (a link preview would
   send whatever the URL carries). Card tags such as `<at id=all>` are shown as text. Known
   secret values and common token formats are redacted (best effort).
6. **Tool output is not posted.** A tool call shows as one line; its output stays on the machine.

What is posted to the chat (answers, commands, paths, code) is stored on Feishu's servers. The
gateway is not a sandbox: the agent runs on your machine with your permissions, and Auto mode
does not guard what a call reads.

## Set up

1. Install it next to the agent (Python 3.11+). In a checkout of the repository:

   ```bash
   pip install -e "./packages/pi-chat-gateway[feishu]"
   ```

   The agent must be 1.2.0 or later (steer and `/btw`). The gateway uses `zycode-agent` if it
   finds one next to itself or on `PATH`, else `python -m pi_agent_cli` of its own environment;
   `agent_command` in `chat.toml` overrides both. The agent needs a model in
   `~/.pi-python/agent.toml` as usual (`zycode-agent --setup`).

2. In the Feishu (or Lark) developer console, create an app in your tenant:
   - add the **Bot** capability;
   - grant the permissions to receive the messages users send to the bot (direct chats and
     @mentions in groups), to send messages as the app, to read message resources (images), to
     add and remove reactions, and to create and update cards (CardKit, for the streaming turn
     card). On Feishu these are the app scopes below; the console's **batch import** takes them
     as JSON:

     ```json
     {"scopes": {"tenant": ["im:message.p2p_msg:readonly", "im:message.group_at_msg:readonly",
       "im:message:send_as_bot", "im:message.reactions:write_only", "im:resource",
       "cardkit:card:write"], "user": []}}
     ```

     The first live check of 2026-11-29 used the first five; the second added
     `cardkit:card:write` (no review: the console published the change by itself). Without it
     the gateway logs a warning and posts plain cards.

   - under events and callbacks, choose **receive through a long connection**, subscribe to
     `im.message.receive_v1`, and add the callback `card.action.trigger` (the new one, not
     `card.action.trigger_v1`). The console saves the long connection only while it sees one,
     so run `zycode-chat setup` and `zycode-chat run` (steps 3 and 4) before this step;
   - publish a version and have it approved in your tenant (with only you, or up to 5 more
     members, in its availability, Feishu publishes it with no review).

3. Run `zycode-chat setup`. It writes `~/.pi-python/chat.toml` (the first time) and
   `~/.pi-python/chat/credentials.toml`, then reads the bot's identity to test the credentials.

4. Run `zycode-chat run`, then `zycode-chat pair` in another terminal and send the code it prints
   to the bot in a direct chat: `/pair ABCD-EFGH`. The code is good for 10 minutes and one use.

To run it as a service, start `zycode-chat run` from a systemd user unit, a launchd agent or a
Windows scheduled task. With `env = "login-shell"` (the default on Linux and macOS) the agents get
the environment of your login shell, so `bash` finds the same programs as in a terminal.

## `chat.toml`

```toml
[gateway]
start_mode = "ask"               # ask | auto (needs allow_auto = true)
allow_auto = false
approval_timeout_minutes = 30
approvals_in_dm = true
idle_agent_minutes = 20          # an idle agent process is stopped, and started again when needed
max_active_turns = 3
show_thinking = false
env = "login-shell"              # login-shell | inherit
language = "zh"                  # zh | en

[[projects]]
name = "zycode"
path = "/home/me/work/zycode"    # absolute; the chat picks projects by name only

[[platforms]]
id = "feishu"
type = "feishu"
domain = "feishu"                # feishu (open.feishu.cn) | lark (open.larksuite.com)
# tenant = "..."                 # empty: the tenant of the owner, learned at pairing
cardkit = true                   # streaming turn cards (scope cardkit:card:write); false: plain

[[channels]]                     # optional
platform = "feishu"
chat_id = "oc_..."
project = "zycode"
users = []                       # besides the owner, who may talk to the agent there
approvers = []                   # besides the owner, who may approve there
```

The gateway keeps its own state in `~/.pi-python/chat/`: `state.sqlite` (the owner, the pairing
codes as hashes, which chat maps to which session, the ids of handled events, and the ids of the
cards that still change; no message text), `audit.log` (pairings, approvals, refusals) and
`logs/` (the gateway's log and each agent's stderr, all mode 600). The conversations stay in the
agent's session files. If the gateway stops while a turn runs or an approval waits (a crash, a
killed process, a reboot), the turn and the request end with it; when it starts again, it marks
those cards **interrupted**, so that no card asks for an answer that nothing waits for.

`zycode-chat run --verbose` logs the gateway's own debug messages. The libraries that log whole
requests stay at INFO, and every line passes a filter that removes the credentials and the
`access_key`, `ticket` and token parameters of a URL.

## Live check (2026-11-29)

One run on macOS against a Feishu tenant, with an app made as in [Set up](#set-up) (the scopes
above, long connection, version 0.1.0 available to the owner only) and a real model behind the
agent. The chat was driven in the Feishu desktop client.

Seen working: the bot's identity and the long connection (the console's check of the long
connection said "connected"); pairing with `/pair`; a turn card that updates while the agent
works and ends with the answer; an approval card with the whole command and its arguments, where
**Allow once** ran the command and closed the card ("allowed · owner"), and the audit log has
`allowed`; the `card.action.trigger` callback over the long connection, also for a card of a
previous process ("this request is closed"); a steer while a turn ran (⏳ `OnIt` when it was
queued, ✅ `DONE` when the model read it, and the model followed it); `/btw` (its own card, a
right answer from the session); `/status`; `/stop` while an approval waited (the approval card
says cancelled, the command never ran, the audit log has `cancelled`); and no credential in the
environment of the agent process.

Found in that run and fixed the same day (each one was checked again in the tenant):

1. `--verbose` wrote the request line of the long connection to `logs/gateway.log`, with its
   `access_key` and `ticket`, and the file was mode 644. The log is now private and filtered (see
   above).
2. The turn card showed the raw ACP stop reason (`end_turn`, `cancelled`) under the answer. It
   now shows a stop reason only when it says something (the length limit, the limit of model
   calls, a refusal).
3. A closed approval card kept the title "approval needed". The title now names the outcome.
4. A steer message kept ⏳ beside ✅. The hourglass is now taken off.
5. A gateway that was killed while an approval waited left a turn card that said "waiting for
   approval" for good. Such cards are now marked interrupted at the next start.

### Second live check: CardKit and one writer per session (2026-11-29, evening)

The same tenant and app on macOS, with agent 1.2.0 of this tree and the gateway of
`197d170`.

- **Streaming card.** Without the scope, creating an entity failed with `99991672` and the
  gateway logged one warning and posted plain cards. With `cardkit:card:write` added (a scope
  that needs no review; the console published the change itself), a turn of about 2000
  characters went: create the entity, one full update (status and first text), six stream-text
  calls 0.5 s apart, streaming off, the final card; all answered 200. The client typed the
  answer, the chat list showed "[生成中...]" while it streamed and the start of the answer after.
  A short answer that the model sends in one burst (this one thinks for about 9 s, then sends
  400 characters within 1 s) goes out as the final update alone, which is right. A `/btw` card
  is an entity too and closed the same way.
- **A streaming card of a killed process.** `kill -9` after nine stream-text calls, then a new
  start: the gateway turned streaming off and put the interrupted card in place, on the first
  try (the sequence from the clock was larger than the dead process's).
- **One writer per session.** A process that held the chat's lock (`client = x11-live-check`):
  a message from Feishu got "this session is being written by another zycode process
  (x11-live-check, pid …)" and no turn ran. After it let go, a second agent process loaded the
  chat over ACP and took turns on it; the next Feishu turn knew what was said there.

- **One writer per session, with VS Code.** The VS Code extension 1.14.0, pointed at the agent of
  this tree (`zycode.agentPath`; its bundled agent does not announce `singleWriter` and takes no
  lock), on the same chat as the gateway. A Feishu turn that waited for an approval held the
  lock: a message in VS Code failed with "This chat is in use in another zycode process
  (zycode-chat 0.1.0, pid …)". A VS Code turn that waited for an approval held it: a message
  from Feishu got the same in the chat's words, naming `zycode-vscode 1.14.0`. Neither refused
  message reached the file. After each side's turn the other side's next turn had it (the Feishu
  card opened with "1 turn taken in"; VS Code showed the Feishu turn), and the chat file stayed
  one line of entries with no fork (60 entries). A turn that ends within seconds is hard to hit
  by hand; a turn waiting for an approval holds the lock as long as it waits.

Found and fixed: the line that says what another process wrote came as a notice of its own, 0.8 s
after the turn card was posted, so it stood below the answer; and it counted turns but said
"messages". The line now opens the turn card and says "turns".

## Not verified

- Lark (the international domain), Feishu on Linux or Windows, and the Feishu mobile apps.
- Groups: a bound channel, threads, @mentions and approvals sent to the owner's direct chat.
- Images in messages, the ❌ reaction (`CrossMark`), the approval timeout, `/new`, `/project`,
  `/resume`, `/mode`, `/model`, `/thinking`, and an answer or a request too long for one card.
- Whether Feishu previews links inside a card; the gateway neutralizes links either way.
- CardKit: the 10-minute end of streaming mode and turning it on again (no turn ran that
  long), a refused sequence (`300317`), the scope name `cardkit:card:write` on Lark, and how the
  mobile apps show the typing.
- Windows: the credentials file is not checked for permissions there (ACLs), and the login-shell
  environment is not read (the gateway's own environment is used).
- One writer per session (X11) is tested with real agent processes on Linux and macOS, and live
  on macOS with VS Code (extension 1.14.0 with the agent of this tree) against the gateway, both
  ways. Not with `zypi`, and not on Windows (the lock is `msvcrt.locking` there). An
  agent of 1.2.0 or older (the one in VS Code extension 1.14.0) does not take the lock: with it
  on the other side, do not continue one session in two places at once.

## Tests

```bash
pytest packages/pi-chat-gateway/tests
```

The tests start real agents with the mock LLM and with the scripted tool agent of
`packages/pi-agent-cli/tests`; nothing goes to the network. The Feishu tests need `lark-oapi`.
