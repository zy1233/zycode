# pi-chat-gateway-py

Use the [zycode](https://github.com/zy1233/zycode) coding agent from a chat app: **Feishu / Lark**,
**Slack** and **WeCom (企业微信)**. Version 0.1 is for one person: the owner of the bot.

The gateway (`zycode-chat`) is one more standard [ACP](https://agentclientprotocol.com) client,
like the VS Code extension and `zypi`. It keeps a long connection to each platform (Feishu's
long connection, Slack's Socket Mode, WeCom's smart-bot long connection: it connects out, so no
public port is needed), turns your messages into prompts, and starts one `zycode-agent` per
project on your machine. The agent does the work there; the chat shows it and asks you to approve.

Design: [docs/specs/2026-11-28-chat-gateway-design.md](https://github.com/zy1233/zycode/blob/main/docs/specs/2026-11-28-chat-gateway-design.md).

Status: alpha, on PyPI from 1.3.0 (`pi-chat-gateway-py`, released with the agent). It is tested against the real agent with a fake chat
platform, and each adapter is tested with hand-built events and a fake SDK client. Feishu was run
against a live tenant on macOS on 2026-11-29 (see [Live check](#live-check-2026-11-29)). Slack has
not met a live workspace yet. WeCom met a live tenant on 2026-12-08 (Windows). The sign-in,
incoming messages, and the loss and recovery of the connection were tried. The project owner also
used the bot in the WeCom client and reported that the turn cards, the buttons and the approvals
look normal. One small fault: the approval of a file change showed the whole text. An `edit` now
shows a diff (not yet seen in the WeCom client). What stays open is under
[Not verified](#not-verified).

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
  This needs an agent that takes the lock (1.3.0 or later); an older agent in VS Code does not.
- **Approvals on your phone.** When the agent asks before a tool call, a card shows the whole
  command, path, code or script, with **Allow once** and **Reject**. For an `edit`, the card
  shows a diff of its replacements: every line that changes, with three lines of context, and a
  count for the unchanged lines it does not show. The diff comes from the request alone; the
  gateway reads no file. `write` shows its whole text. A text too long for one card follows in
  full in more cards; nothing is cut silently. Only the owner (and, in a bound group, the listed
  `approvers`) can approve. An approval nobody answers in 30 minutes is rejected.
- **The result is the last message.** The turn card changes in place, but an approval, a notice
  or the answer to a command is a new message. It stands below the card, and the answer would be
  above it, so you would scroll up for the result. When that happens, the gateway posts the
  whole card again at the bottom, and the old card becomes one line that points down ("↓ The
  progress and the result are in the new message below"; it follows `language`). Feishu, Slack
  and WeCom do this. A message that you write yourself is not counted. If the platform refuses
  the new message, the turn goes on in the old card, and the last update asks once more.
- **Steer.** A message sent while a turn runs is added to it (`pi/session/steer`): ⏳ when it is
  queued, ✅ when the model read it, ❌ with a note when the turn ended first.
- **`/btw`.** A side question answered in its own card from a copy of the session, never saved
  in it (`pi/session/btw`).
- **Commands.** `/help` lists them, with a button for each command that needs no argument. A
  tap runs the command in that chat. Sessions: `/new`, `/sessions` (the sessions of the
  project, newest first, with a **Resume** button for each; `/resume` alone shows the same list),
  `/resume <number>` (a number of that list), `/stop`, `/status`. Projects: `/projects`,
  `/project <name>` (switch), `/project new <name>` and `/project remove <name>` (see
  [Projects from the chat](#projects-from-the-chat)). Others: `/btw <question>` (`/btw end`),
  `/mode ask|auto|always-approve` (the last two need a switch in `chat.toml`: see
  [Safety rules](#safety-rules)), `/model`, `/thinking`. Any other `/command` goes to the agent (its
  `/skill:<name>` commands, say). Slack reads a message that starts with `/` as a command of its
  own: see [Slack](#slack).
- **Groups (optional).** A group listed under `[[channels]]` is bound to one project. Mention the
  bot to start; each mention starts a thread with its own session. Approvals of group sessions
  go to the owner's direct chat.

## Safety rules

Rule 1 has a switch that only you can turn on. The other rules are fixed, not options:

1. **No approval-free mode, unless you turn it on.** `start_mode` is `ask` (default), `auto`
   (only with `allow_auto = true`) or `always-approve` (only with
   `allow_always_approve = true`). In `always-approve` no tool call asks you: the agent runs
   every command that the model writes, `bash` included, on your machine with your permissions.
   The gateway is not a sandbox, and a prompt injection can use this path. Use it when the
   questions cost more than they protect (the model writes a different `bash` command each
   time, and you tap dozens of times in one turn). Then:
   - **Groups.** In a group where only you talk (`users` is empty, or names you only), the mode
     works as in a direct chat: you send `/mode always-approve` with the mention. In a group
     where `users` names other people, they give the agent tasks too, and your approval of each
     call is what stands between them and your machine. So there:
     - A session starts in `ask`, also when `start_mode` says `always-approve`. `/mode
       always-approve` (yours: a member's is refused) is the only way in.
     - The session is a **new** one, because an older session may hold what a member wrote, and
       that would run with no question. The old one stays: find it with `/sessions` after
       `/mode ask`. The session that the mode opened is kept: it comes back as it is after the
       agent stopped for being idle, and when you send `/mode ask` and `/mode always-approve`
       again, as long as no member has written in it. The gateway knows that only while it
       runs: after a restart, `/mode always-approve` opens a new session again.
     - Until `/mode ask`, the chat takes **your messages only**. A member gets a notice, and
       nothing of the message reaches the agent (`/status`, `/help`, `/stop` and `/btw` still
       work for them: none of them runs a tool). `/resume` is refused too.
     - Where each session is a thread (Feishu, Slack), the mode is for that thread; a thread
       that someone else starts is a new session in `ask`. On WeCom, a group has one session, so
       it is the whole group.
   - **One session at a time.** `/mode always-approve` (owner only) puts the session of that
     chat in the mode, when it is idle and nothing waits in its queue; `/mode ask` takes it
     out. `start_mode = "always-approve"` starts each new session of a direct chat, or of a
     group where only you talk, in it, and survives a restart of the gateway (the `/mode`
     command does not). The gateway opens the session with
     `_meta.yoloMode` (X7). It never sends `pi/yolo_mode_changed` (X8), which would move every
     session of an agent process, those of the groups too. A session with messages is opened
     again (the same session, the history stays). A session with no message gets a new session
     id: the agent takes a request to open it again as "open already", and drops the flag. The
     model and the thinking level that you chose in that session (`/model`, `/thinking`) go to
     the new one. The gateway knows that a session has no message only when it made the session
     itself. After a restart of the gateway, a session with no message is taken for one with
     messages: `/mode always-approve` then ends with the notice that the agent did not go into
     the mode, and nothing else changes. Send `/new` and then `/mode always-approve`, or set
     `start_mode`.
   - The project trust question (rule 2) is not a tool call. It is still answered no.
   - The audit log has an `always_approve` line for each session that runs in it.
   - If the agent does not take the mode (an old one), the session stays in a stricter mode, the
     gateway tells you, and the chat goes back to `ask`.

   If `agent.toml` puts a session in `always-approve` and the chat does not want that mode, the
   gateway puts it back to `ask` and says so; a session it cannot put back is not used.
2. **No project trust from the chat.** When the agent asks whether to trust the project (its
   extensions, saved workflows, prompt files or skills), the gateway answers no and tells you to
   trust the project on the machine (in `zypi` or VS Code). Trusting runs the project's code.
   The agents of the chat never get `PI_TRUST_PROJECT_EXTENSIONS` (it trusts every project with
   no question): the gateway drops it from their environment and logs a warning, and
   `[gateway.agent_env]` may not set it. With the daemon backend this holds for a daemon that
   the gateway starts; a daemon that runs already has the environment it was started with.
   With the daemon backend the gateway does not answer at all, and a client on the machine
   answers (see "The daemon backend").
3. **Only the owner is heard**, and in a bound group the `users` listed there. Messages from
   anyone else, or from another tenant, are dropped without an answer. `/pair` is answered only
   in a direct chat, and only while the platform has no owner (after that, only the owner gets
   an answer). The owner pairs with a one-time code printed in the machine's terminal. Five wrong
   tries burn the code; run `zycode-chat pair` again for a new one.
4. **The credentials are in the system's credential manager, not in a file.** macOS Keychain,
   Windows Credential Manager, or the Secret Service on Linux (GNOME Keyring, KWallet), through
   `keyring`: service `zycode-chat`, account `<platform id>@<home>`. Not in `local.env`, which
   the agent loads into its own environment, and the agents start without any variable that
   holds a platform credential. The agent's file tools (`read`, `grep`, `find`) cannot reach an
   entry of the credential manager; a `bash` call can (`security`, `secret-tool`, the `keyring`
   command, a line of Python), and `ask` asks about every `bash` call, so read what you approve.
   In `auto`, the rules ask for the programs they know; for one they do not decide (the
   `keyring` command, say), the model step decides when it is on (`classifier = "rules"` asks). That is the
   boundary this gives, and no more: for a process of the same user, the boundary is a sandbox
   (`zypi --sandbox`, a container or a VM).
   Only the managers above count: a `keyring` backend that writes a file (the plaintext ones of
   `keyrings.alt`) counts as none.
   **A machine with no credential manager** (a server with no desktop session, a container)
   keeps them in `<home>/chat/credentials.toml` (mode 600; a looser file is refused), and
   `setup`, `status` and `run` say so. The agent's `read` declares itself harmless, so `ask` and
   `auto` run it with no question, and the file is in the agent's own home: a prompt that makes
   the model read it (from you, from a listed `users` member, or from text the agent read) puts
   the platform secrets into the model's context, the session file and the request to the model
   provider (the posted text is redacted, so the plain value does not reach the chat). Run the
   agents in a sandbox there, and keep `users` to people you would give those secrets to.
   `credential_store` in `[gateway]` chooses: `auto` (default), `keyring` (refuse to start
   without one) or `file`. `zycode-chat credentials --to-keyring` moves a file of an earlier
   setup into the credential manager, drops the copies the manager already holds, and deletes
   the file when nothing is left; `status` and `run` name every table that the file still
   holds and nothing reads.
5. **Nothing the platform could fetch.** Links in answers are shown as code and Markdown images
   as text, so the platform's servers do not fetch a URL the model wrote (a link preview would
   send whatever the URL carries). After that, a CommonMark parser reads the text: if it still
   finds a link, an image or HTML, every link opener and tag of the text gets a zero-width
   space. Card tags such as `<at id=all>` and the mention forms of Slack and WeCom
   (`<!channel>`, `<@U...>`) are shown as text, in the card and in its notification line. Known
   secret values and common token formats are redacted (best effort); while a card still
   changes, an end that could be the start of a secret waits for the next piece.
6. **Tool output is not posted.** A tool call shows as one line; its output stays on the machine. In a group whose
   approvals go to your direct chat (`approvals_in_dm = true`, the default), the line names the
   tool only (`bash`, `edit`), not its command, path or code.

What is posted to the chat (answers, commands, paths, code) is stored on Feishu's servers. The
gateway is not a sandbox: the agent runs on your machine with your permissions, and Auto mode
does not guard what a call reads.

## Set up

1. Install it next to the agent (Python 3.11+):

   ```bash
   pip install "pi-chat-gateway-py[feishu]"   # or [slack], [wecom], or several
   # In a checkout of the repository:
   pip install -e "./packages/pi-chat-gateway[feishu]"
   ```

   Each platform's SDK is an extra: `lark-oapi` (Feishu), `slack-sdk` and `aiohttp` (Slack),
   and the official `wecom-aibot-python-sdk` (WeCom).

   The agent must be 1.2.0 or later (steer and `/btw`). The gateway uses `zycode-agent` if it
   finds one next to itself or on `PATH`, else `python -m pi_agent_cli` of its own environment;
   `agent_command` in `chat.toml` overrides both. The agent needs a model in
   `agent.toml` of its home as usual (`zycode-agent --setup`). The home is `~/.zycode`, or
   `~/.pi-python` for an install that has only that folder; `ZYCODE_HOME` or `PI_HOME` overrides it.
   Below, `~/.zycode` names the home.

2. Make the bot on the platform's side ([Feishu / Lark](#feishu--lark), [Slack](#slack),
   [WeCom](#wecom-企业微信) below).

3. Run `zycode-chat setup`. It asks for the project and the platform, writes
   `~/.zycode/chat.toml` (the first time), stores the credentials in the system's credential
   manager (or, on a machine without one, in `~/.zycode/chat/credentials.toml`), then tests
   the credentials (Feishu and Slack: it reads the bot's identity; WeCom: not until `run`, because
   connecting would take the bot's one long connection from a gateway that runs). It prints the
   platform's steps again.

4. Run `zycode-chat run`, then `zycode-chat pair` in another terminal and send the code it prints
   to the bot in a direct chat: `/pair ABCD-EFGH`. The code is good for 10 minutes and one use.
   On Slack, send `/zycode-pair ABCD-EFGH` (see [Slack](#slack)).

To run it as a service, start `zycode-chat run` from a systemd user unit, a launchd agent or a
Windows scheduled task. With `env = "login-shell"` (the default on Linux and macOS) the agents get
the environment of your login shell, so `bash` finds the same programs as in a terminal.

### Feishu / Lark

In the Feishu (or Lark) developer console, create an app in your tenant:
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

Images: the Feishu SDK hands the gateway the whole file. The gateway copies out at most the
limit (10 MiB) and one byte more, and refuses a larger image.

### Slack

On https://api.slack.com/apps, **Create New App > From a manifest**, pick the workspace, paste
this manifest and install the app:

```json
{
  "display_information": {"name": "zycode"},
  "features": {
    "bot_user": {"display_name": "zycode", "always_online": true},
    "app_home": {"messages_tab_enabled": true, "messages_tab_read_only_enabled": false},
    "slash_commands": [
      {"command": "/zycode-pair", "description": "Pair this chat with the gateway (the code of zycode-chat pair)", "should_escape": false, "usage_hint": "<code>"},
      {"command": "/zycode-new", "description": "Start a new session in the current project", "should_escape": false},
      {"command": "/zycode-sessions", "description": "List the sessions of the current project", "should_escape": false},
      {"command": "/zycode-resume", "description": "Resume a session of the list", "should_escape": false, "usage_hint": "[number]"},
      {"command": "/zycode-project", "description": "Pick a project, or create or remove one", "should_escape": false, "usage_hint": "[name | new <name> | remove <name>]"},
      {"command": "/zycode-projects", "description": "List the projects", "should_escape": false},
      {"command": "/zycode-stop", "description": "Stop the task that runs", "should_escape": false},
      {"command": "/zycode-btw", "description": "Ask a side question that the session does not keep", "should_escape": false, "usage_hint": "<question> | end"},
      {"command": "/zycode-mode", "description": "Show or change the permission mode", "should_escape": false, "usage_hint": "[ask | auto]"},
      {"command": "/zycode-model", "description": "Show or change the model", "should_escape": false, "usage_hint": "[value]"},
      {"command": "/zycode-thinking", "description": "Show or change the thinking level", "should_escape": false, "usage_hint": "[value]"},
      {"command": "/zycode-status", "description": "Show the project, the session, the mode and the state", "should_escape": false},
      {"command": "/zycode-help", "description": "List the commands", "should_escape": false}
    ]
  },
  "oauth_config": {"scopes": {"bot": ["app_mentions:read", "chat:write", "commands", "im:history",
    "im:write", "reactions:write", "files:read"]}},
  "settings": {
    "event_subscriptions": {"bot_events": ["app_mention", "message.im"]},
    "interactivity": {"is_enabled": true},
    "socket_mode_enabled": true,
    "token_rotation_enabled": false
  }
}
```

Then **Basic Information > App-Level Tokens**: generate one with the scope `connections:write`
(`xapp-...`); **OAuth & Permissions**: the Bot User OAuth Token (`xoxb-...`). `setup` asks for
both. Invite the app to a channel that you list under `[[channels]]` (its id starts with `C`).

**An app that you made with an earlier manifest** has no slash commands. Add the bot scope
`commands` (**OAuth & Permissions**), add the commands (**Slash Commands**, or paste the manifest
above again in **App Manifest**), and install the app to the workspace again: Slack asks for that
after a change of scopes. The gateway works without the commands, but then a command needs a
space before the slash (below).

**Commands in Slack.** Slack reads a message that starts with `/` as a command of its own. A
command that no app has gets an error from Slack, and the text does not reach the gateway. So a
plain `/new` in a direct message does not work. There are two ways:

- Use the command of the app: type `/`, and Slack lists `/zycode-new`, `/zycode-status` and the
  others as you type. The gateway takes these in the direct message with the app only. Slack
  allows no command in a thread, and the session of a channel is a thread. In a channel,
  mention the app and write the command in the text: `@zycode /status`. A command of the app that
  someone types in a channel gets a hint that only that person sees.
- Put a space before the slash: ` /new`. Slack then sends it as a plain message.

How the gateway uses Slack: a direct message to the app, or an @mention in a bound channel,
which starts a thread (the thread is the session). Cards are Block Kit messages (a header,
sections of at most 3,000 characters, a context line, buttons), posted with link and media
unfurls off; a turn card is updated with `chat.update` every 1.5 s at most. The streaming API
(`chat.startStream`) is not used yet. The adapter counts the messages that it posts in each
channel and thread. When one stands below a turn card (an approval, say), the next update posts
the card again below it with `chat.postMessage`, and the old card becomes one line that points
down. A warning for the person who tapped a button (a stranger, a closed request) is an
ephemeral message. Images are downloaded with the bot token from Slack's own hosts only, and
an image larger than the limit (10 MiB) is refused from its `Content-Length` or after the first
part past the limit.

### WeCom (企业微信)

In the WeCom admin console, create a smart bot (智能机器人) in API mode with the **long
connection** (长连接), copy its Bot ID and Secret, set who may use it (可见范围), and add it to a
group that you list under `[[channels]]` (the group's `chatid`). Send the bot a message first: it
can write only to a chat that wrote to it. One bot keeps one long connection, so run one gateway
per bot (a second one takes the connection over; the first logs an error and stops using WeCom
until it is restarted, so that the two do not push each other off for ever).

How the gateway uses WeCom, by the platform's rules (its long-connection docs, read 2026-11-29):

- A reply goes to the last message of the chat (for 24 hours); without one the gateway sends
  proactively. A turn card is a stream reply (the whole text in each frame, 20,000 bytes at
  most), updated every 4 s: replies and proactive messages share 30 a minute per chat. The doc
  says a stream ends after 10 minutes (other sources say about 6), so the gateway ends it after
  5 minutes, and a longer turn goes on in a new message.
- The result is the last message. A stream changes its own message in place, so a message that
  the gateway sends after it (an approval, the line of a queued steer, the line of a closed
  approval, a command's answer) stands below it, and the answer would be above the approvals.
  So after such a message the next update opens a new stream below it, with the whole card, and
  the old message becomes one line that points down ("↓ The progress and the result are in the
  new message below"; it follows `language`). A new stream does not count as such a message, so
  two live cards in one chat (a turn and a `/btw`) do not move below each other without end. Each
  move costs two frames of the 30 a minute. WeCom moves its streams in its own adapter, because
  a stream is tied to a callback; Feishu and Slack move in the session runner (see
  [What it does](#what-it-does)). If the platform refuses the new message, the turn
  goes on in the old one, as before (the answer is then above the approvals), and the last update
  tries once more. The docs (read 2026-12-08) say that the first frame with a new `stream.id`
  makes a new message, that a message is changed until a frame has `finish`, and that all replies
  to one callback use its `req_id`. (Seen on the real platform, 2026-12-08: the answer was far
  above the approval.)
- An approval is the whole request as Markdown (an `edit` as a diff), then a button card (its
  subtitle holds 112 characters). A tap changes the card in place (the platform allows that
  within 5 seconds of the tap only); an approval that times out or is cancelled gets a line of
  its own instead.
- No reactions: a steer that is queued gets a line. No threads: a group has one current session,
  as a direct chat has (`/new` starts the next one).
- No list of commands: WeCom has none. `/help` answers with the commands as Markdown, then a
  card with six buttons (new session, stop, status, sessions, projects, model). A tap runs the
  command as if you had typed it, and the card is not changed afterwards.
- Images in direct chats are downloaded and decrypted by the SDK; WeCom sends none from groups.
  The SDK reads a whole file with no limit: the gateway checks the size (10 MiB) only after
  that.

The adapter keeps the connection, not the SDK. SDK 1.0.2 does not connect again after a normal
close (code 1000 or 1001), and its receive loop ends at its first failed reconnect when nothing
listens to its `error` event: the process then lives on and the bot hears nothing. So the adapter
listens to all the SDK's events, turns the SDK's own reconnect off, looks at the socket every 2
seconds, and connects again with a new client after 1 s, then 2, 4 ... 30 s. A Bot ID or Secret
that the platform refuses (code 853000) is an error line that says to run `zycode-chat setup`
again; the next attempt comes 60 s later at the earliest. When another connection of the bot takes
this one over, the adapter does not connect again. A frame that the adapter cannot handle is
logged and dropped: it does not end the connection. `run` starts also when WeCom cannot be
reached yet: it waits at most 20 seconds for the first attempt, then goes on.

The SDK connects with `websockets` 15. It uses the proxy of the system by default (the proxy
variables of the environment and, on Windows, the proxy in the system settings), unless
`NO_PROXY` names the host. With a proxy in the path, a lost link can show as a close with no
close frame, and each new attempt as a reset: the heartbeat timeout of the SDK is not then the
first sign. For a proxy that resets the connection during the TLS handshake, `websockets` 15.0.1
also logs an asyncio ERROR with a traceback (`'ClientConnection' object has no attribute
'recv_messages'`, python-websockets issue 1629). The adapter makes that one error a DEBUG line;
any other error of a callback is logged as before.

## `chat.toml`

```toml
[gateway]
start_mode = "ask"               # ask | auto (needs allow_auto = true) | always-approve (needs
                                 # allow_always_approve = true; rule 1 says where it applies)
allow_auto = false
allow_always_approve = false     # true: /mode always-approve works, and no call asks you then
approval_timeout_minutes = 30
approvals_in_dm = true
idle_agent_minutes = 20          # an idle agent process is stopped, and started again when needed
max_active_turns = 3
show_thinking = false
env = "login-shell"              # login-shell | inherit
language = "zh"                  # zh | en
credential_store = "auto"        # auto | keyring | file (rule 4)
# projects_root = "/home/me/work/chat-projects"   # a folder that exists; see "Projects from the chat"
backend = "agents"               # agents | daemon (see "The daemon backend")
# daemon_command = ["zycode-daemon"]  # empty: ZYCODE_DAEMON_BIN, then next to this program or on PATH
# daemon_engine = "python"       # python | rust; empty: the daemon's default

[[projects]]
name = "zycode"
path = "/home/me/work/zycode"    # absolute; the chat picks projects by name only

[[platforms]]
id = "feishu"
type = "feishu"
domain = "feishu"                # feishu (open.feishu.cn) | lark (open.larksuite.com)
# tenant = "..."                 # empty: the tenant of the owner, learned at pairing
cardkit = true                   # streaming turn cards (scope cardkit:card:write); false: plain

# [[platforms]]                  # Slack: credentials bot_token (xoxb-) and app_token (xapp-)
# id = "slack"
# type = "slack"
# tenant = "T..."                # the workspace; empty: the owner's, learned at pairing

# [[platforms]]                  # WeCom: credentials bot_id and secret
# id = "wecom"
# type = "wecom"

[[channels]]                     # optional
platform = "feishu"
chat_id = "oc_..."               # Slack: C...; WeCom: the group's chatid
project = "zycode"
users = []                       # besides the owner, who may talk to the agent there
approvers = []                   # besides the owner, who may approve there
```

The gateway keeps its own state in `~/.zycode/chat/`: `state.sqlite` (the owner, the pairing
codes as hashes, which chat maps to which session, the ids of handled events, the ids of the
cards that still change, and the projects that the chat made; no message text), `audit.log`
(pairings, approvals, refusals, projects made and forgotten; one `ignored` line per stranger
and chat an hour; at most 10 MiB, then it becomes `audit.log.1`, and one older file is kept)
and `logs/` (the gateway's log and
each agent's stderr, all mode 600). The conversations stay in the agent's session files. If the gateway stops while a turn runs or an approval waits (a crash, a
killed process, a reboot), the turn and the request end with it; when it starts again, it marks
those cards **interrupted**, so that no card asks for an answer that nothing waits for.

`zycode-chat run --verbose` logs the gateway's own debug messages. The libraries that log whole
requests stay at INFO, and every line, tracebacks included, passes a filter that removes the
credentials and the `access_key`, `ticket` and token parameters of a URL. The WeCom SDK logs
through it too, without its DEBUG lines (which print every frame it receives).

## The daemon backend

With `backend = "daemon"` the gateway does not start agents. It connects to the local
`zycode-daemon` (and starts it when none runs, with the environment that an agent gets: the gateway's credentials taken out), and it is one
of the daemon's clients, as the desktop app is. A session can start on the desktop and go on in
the chat (`/sessions`, `/resume`), and the other way round:

- A turn that the desktop starts in a chat's session shows in that chat, in a turn card that
  says where it came from. The desktop's message text is not posted.
- An approval shows in every client. The first answer that the daemon takes wins. When the
  desktop answers first, the chat's card changes to "answered in another client".
- When the connection breaks, the turn goes on in the daemon. The gateway connects again and
  takes the events that it missed, or a snapshot. If the daemon restarted, the turn is lost
  and the chat says so.

The gateway connects as a **remote client** (`client_scope: "remote"`), and the daemon keeps
these rules on that connection, whatever the gateway does (design doc, section 13.6):

1. A remote client cannot trust a project. In this backend the chat does not answer the trust
   question at all, not even "no": it says that the project waits for trust, and the desktop
   app or `zypi` on this machine answers it.
2. A remote client cannot choose "always allow", and it cannot call the daemon's configuration,
   workspace (git) and hand-off methods.
3. A remote client cannot turn on `always-approve`, unless `agent.toml` (in the home folder,
   not in a project) has `[daemon] remote_always_approve = true`. The chat cannot set that. The
   gateway's own `allow_always_approve` and the group rules (rule 1) still apply, and the
   daemon also wants the folder to be trusted. Without this key, a session that a remote client
   opens also asks when `always-approve` is the default of `agent.toml`.
4. A remote client cannot turn on Plan mode, and a session that it opens has none
   ([design](https://github.com/zy1233/zycode/blob/main/docs/specs/2026-12-23-plan-mode.md)). When you turn it on in another client
   of a session that the chat uses too, the chat does not turn it off: until the plan is
   approved the session is in Plan mode, and the question of the plan comes to the chat as any
   other question does. `/mode ask` or `/mode auto` in the chat ends it.

These rules stop a fault in the gateway and requests that come through the chat. They are not
a wall against another program of the same user: any program that can read `daemon.token` can
connect as a local client.

## Projects from the chat

By default the chat can only pick a project that `chat.toml` lists. To let the owner make
projects from the chat, set `projects_root` under `[gateway]` to an absolute path of a folder that
exists, and restart the gateway. Use a folder that you made for this. Then, in a direct chat with
the bot:

- `/project new <name>` makes the folder `<name>` inside the root (or takes a folder of that
  name that is there already), registers it as a project, and switches to it.
- `/project remove <name>` forgets a project that the chat made.
- `/projects` lists all the projects, and marks the current one and the ones that the chat made.

The rules:

- The chat gives a name and never a path. A name has letters, digits, `_` and `-`, starts with a
  letter or a digit, and has 40 characters at most. The words `new`, `remove` and the like, and
  the names of devices on Windows (`con`, `nul` and so on), are not allowed.
- Only in a direct chat, where only the owner is heard. The gateway checks the owner once more
  before it makes or forgets a project (a failed check is a `refused` line in the audit log). A
  group keeps the project of its channel: `/project` there only names it.
- The folder must be a plain folder directly inside the root. A file and a symbolic link are
  refused (also a link to another folder of the root). So is any other link that leads out of
  the root, a Windows junction say. The gateway looks at the folder again each time it uses the
  project: one that is gone, or that a link now replaces, is no project.
- `remove` forgets the project only. It never deletes the folder or a file. It does not remove a
  project of `chat.toml` (edit that file on the machine), and it does not remove a project in
  which a task runs.
- The chat makes no trust decision for a project. A folder that you had there already may hold
  extensions, skills or prompt files: they wait for trust on the machine (rule 2).
- The audit log has a `project_created` line and a `project_removed` line. The projects that the
  chat made are in `state.sqlite`, not in `chat.toml`.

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

What the two reviews of PR 158 left open (none of it blocks personal mode) is kept in
[`docs/AUDIT/REVIEW-PR158-FOLLOWUPS-2026-11-30.md`](https://github.com/zy1233/zycode/blob/main/docs/AUDIT/REVIEW-PR158-FOLLOWUPS-2026-11-30.md).

- **Slack has not run against a live workspace. WeCom has run against a live tenant for its
  connection and for what its client shows** (see the two WeCom bullets below). The adapters
  follow the platforms' docs as read on 2026-11-29, and are tested with hand-built events and fake
  clients. Open: the manifest above, the Socket Mode envelopes, Block Kit and `mrkdwn` as Slack
  shows them, `chat.update` limits in a busy workspace; for WeCom, whether stream updates count
  against the 30 a minute, and a group's `chatid` and @mention text.
- The commands that were added on 2026-12-08 (`/sessions`, `/resume <number>`, `/projects`,
  `/project new`, `/project remove`, the `/help` card and its buttons, and the Slack slash
  commands). They are tested with a fake platform, real agents and hand-built events. Not tried
  on a live platform: any of them; a tap on a button of the `/help` card on Feishu, Slack and
  WeCom; on WeCom, whether the buttons of that card stay tappable after one tap (the docs do not
  say); on Slack, that the workspace lists the commands of the manifest, that a plain `/new` does
  not reach the app, and that a space before the slash makes it a message. The checks of a
  project folder ran on Windows (symbolic links and a junction) and on Linux (symbolic links).
  They did not run on macOS.
- `always-approve` from the chat (added on 2026-12-09, for groups the same day). It is tested
  with a fake platform, real agents (one that calls `write`, and one with the mock model), and
  the wire requests of the gateway, on Windows and in WSL (Linux). Not tried: on a live
  platform (a group that has other users, the notices that a member gets, and a thread of
  Feishu or Slack beside the thread of the owner included), with a real model that runs many
  `bash` commands in one turn, on macOS, and with an agent that is not this tree's (a bundled
  one that is older may drop the flag; the gateway then says so and keeps `ask`). The rules
  for a group with other users (a new session, your messages only, no `/resume`) are the
  choice of the author and not yet confirmed by you.
- The credential manager on a real machine: the tests use one in memory (none of them may touch
  the runner's own). Credential Manager on Windows was tried by hand on 2026-12-03: `setup`
  stores, `status` and `run` read, a delete removes, and several entries under the service
  `zycode-chat` work. Not tried: it from a scheduled task or a service, the Keychain prompt on
  macOS, a locked Secret Service collection on Linux.
- Lark (the international domain), Feishu on Linux or Windows, and the Feishu mobile apps.
- Groups: a bound channel, threads, @mentions and approvals sent to the owner's direct chat.
- Images in messages, the ❌ reaction (`CrossMark`), the approval timeout, `/new`, `/project`,
  `/resume`, `/mode`, `/model`, `/thinking`, and an answer or a request too long for one card.
- Whether Feishu previews links inside a card; the gateway neutralizes links either way.
- CardKit: the 10-minute end of streaming mode and turning it on again (no turn ran that
  long), a refused sequence (`300317`), the scope name `cardkit:card:write` on Lark, and how the
  mobile apps show the typing.
- Windows: the credentials file is not checked for permissions there (ACLs), and the login-shell
  environment is not read (the gateway's own environment is used). The tests of the gateway and
  of the session lock run in CI on Windows and macOS since the review of PR 158.
- WeCom: a stream is closed and a new one begins after 5 minutes (the doc says 10; two other
  sources say about 6); `from.userid` may be an encrypted id unless the bot's creator is a super
  admin, so `users` and `approvers` would need that form; the tenant check never refuses there
  (the tenant is the bot id).
- WeCom, the order of the messages: tested with a fake client, and end to end with a real agent
  (`tests/test_chat_wecom.py`; Windows and Linux): a turn that asks for an approval has two
  stream messages, and the one with the answer first shows up after the approval; and a refused
  new message leaves the answer in the old one. Not seen in a WeCom client: that the new stream
  is a message at the bottom of the chat (the docs say so), that the old message takes the
  pointer line (the docs allow it until `finish`; the close after 5 minutes has the same open
  question), and that a second stream may open on the callback of a later message (the new
  stream answers the newest callback of the chat, as the approval does).
- Feishu and Slack, the order of the messages (2026-12-09): the same fault as on WeCom, found by
  reading the code, because the turn card changes in place there too. The adapter counts the
  messages that it posts in each chat and thread (`platforms/postlog.py`), and the session
  runner posts the card again below a later message. Tested with a fake tenant and a fake
  workspace that keep the messages in order (the Feishu one also keeps the `sequence` rule of
  CardKit), and end to end with a real agent that asks to write a file
  (`tests/test_chat_feishu.py`, `tests/test_chat_slack.py`, `tests/test_chat_result_last.py`).
  Not seen on a live tenant or workspace: that the new card is a message at the bottom (a
  CardKit entity or a plain card on Feishu; `chat.postMessage` on Slack), that the old card takes
  the pointer line, how a turn with many approvals looks (each move leaves one pointer line),
  and the limits of the platforms for the extra messages and entities. A message that a person
  writes after the card is not counted, so it can stand below the card. In a group, the approval
  goes to the owner's direct chat and a line about it stands in the thread: the card of the
  thread moves below that line, and a turn card in the direct chat moves below the approval.
  Both are tested with fakes only.
- WeCom, the connection: the adapter's reconnection was tried with the real SDK against a fake
  server on the same machine (`tests/test_chat_wecom_server.py`; Windows and Linux; one test has
  a fake HTTP proxy that resets the connection). The platform's answer to a wrong Secret was
  probed with fake credentials (2026-12-03: code 853000, and the socket stays open). It was
  tried on the real platform on 2026-12-08 (Windows; a live tenant; the system HTTP proxy in the
  path; the agent with a real model): a wrong Secret (code 853000, one ERROR line), the right
  Secret, no loss of the connection for 2 h 36 min, and a cut by a firewall rule. The
  connection ended at once, each new attempt failed in about 1 s, the waits grew from 1 s to
  30 s, and the adapter connected again after the block ended (97 s after the cut), with no
  restart; the next message started the agent. That run showed the asyncio ERROR that the
  section on WeCom describes. The change that makes it a DEBUG line, and the change that names
  the error of a failed attempt in the log line, were made after the run: they are tested with the
  fake proxy only. Not tried: the heartbeat timeout of the SDK (a silent drop: the proxy in the
  path ended the connection at once), a close with code 1000 or 1001 from the real platform, an
  outage of hours, a take-over by a second gateway, and a start with no network. The steps to
  try them by hand are in
  [docs/handoff/2026-12-07-wecom-connection-manual-test.md](https://github.com/zy1233/zycode/blob/main/docs/handoff/2026-12-07-wecom-connection-manual-test.md).
- WeCom, what the client shows: after the run above, the project owner reported that the turn
  cards, the buttons and the approvals look normal in the WeCom client (Windows gateway; a live
  tenant; a real model). That is the owner's report: the steps were not recorded. It does not
  say which app was used (desktop or phone), and it does not name the button colours (the styles
  are taken as 1 primary, 2 plain, 3 danger). One fault was found: the approval of a file change
  showed the whole text. By the code, that was the new text of `write`, and the old and new text
  of `edit` as JSON. The design asks for the path and a diff summary (design doc, section 6.1).
  The owner chose a first step (2026-12-08): an `edit` shows a diff made from its own request,
  with no file read; `write` still shows its whole text. A diff of `write` against the file on
  disk is not built: it would send the old lines that change to the chat. The new display of
  `edit` is tested with unit tests only. It has not been seen in the WeCom client, in Feishu or
  in Slack.
- One writer per session (X11) is tested with real agent processes on Linux and macOS, and live
  on macOS with VS Code (extension 1.14.0 with the agent of this tree) against the gateway, both
  ways. Not with `zypi`, and not on Windows (the lock is `msvcrt.locking` there). An
  agent of 1.2.0 or older (the one in VS Code extension 1.14.0) does not take the lock: with it
  on the other side, do not continue one session in two places at once.

- **The daemon backend (`backend = "daemon"`, added on 2026-12-10).** The owner ran it on
  Windows against a live WeCom tenant (2026-12-12) and reported that it mostly works; one fault
  was found: a session that the gateway opened did not show in the desktop app until Refresh
  (fixed: the daemon now sends `zycode/daemon/sessions_changed`, and the desktop app refreshes
  its lists). That run is the owner's report; the parts it covered were not named. Not run
  against Feishu or Slack. The automated tests run on Linux only, with the fake platform and the
  real `zycode-daemon` binary with its mock engine (no model, no real agent): a turn, an approval
  answered in the chat, one answered first by a second (local) client, a turn that the second
  client starts, the trust question, a broken connection, and `always-approve` with and without
  the daemon's switch. Not tested by a test: Windows (the owner's run is the only one) and macOS;
  the daemon with the real Python or Rust agent behind the gateway; a daemon restart in the
  middle of a turn; a gap snapshot after the daemon's buffer dropped events (the code asks for
  one, but no test makes the daemon drop them); images sent to the daemon.

## Tests

```bash
pytest packages/pi-chat-gateway/tests
```

The tests start real agents with the mock LLM and with the scripted tool agent of
`packages/pi-agent-cli/tests`; nothing goes to the network. The Feishu, Slack and WeCom tests
need their SDKs (`lark-oapi`, `slack-sdk`, `wecom-aibot-python-sdk`) and are skipped without
them. The WeCom connection tests (`test_chat_wecom_server.py`) also need `websockets` 13 or later
(the test with the proxy needs 15 or later, and is skipped with an older one), and they start a
fake WeCom server and a fake HTTP proxy on `127.0.0.1`. The daemon backend tests
(`test_chat_daemon.py`) start the `zycode-daemon` binary of `ZYCODE_DAEMON_BIN`, else
`crates/target/debug/zycode-daemon` (`cargo build --bin zycode-daemon` in `crates/`), with its
mock engine; they are skipped when neither is there.
