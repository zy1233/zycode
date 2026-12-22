# ACP extensions: the register

> Scope: every item on the ACP wire that is not standard ACP, between a client (`zypi`, `vscode/`, Zed, or another client) and `pi_agent_cli`. For each item the register gives the name, the direction, the schema, who sends it, who reads it, the tests, and the status. It also says how to add, change or remove an item.
> Decided: 2026-11-05, in round r44 of the plan `docs/PLAN/PLAN-RUST-AGENT-RUNTIME-REMOVAL.md`. After round r43 the user asked to move the register out of `packages/pi-agent-cli/AGENTS.md`. This document is the register that rule 3 of `docs/DESIGN.md` section 8.5 asks for. No item is new and no behaviour changes: each item was on the wire before this document. (Updated 2026-11-15 after the second audit to record the `vscode/` callers and the full list of client-only `_meta` keys in section 5.)
> Status: **Written.** It lists eight items (X1 to X8) and points to one more spec. Section 4 says which of the five admission rules each item meets. Section 7 has one question for the owner. The owner answered it on 2026-11-05: rules 4 and 5 apply to new items only.
> Base of the facts: `origin/main` at `2235210` (updated against `3431699` on 2026-11-15). Python SDK `agent-client-protocol` 0.12.1, with the ACP schema `schema-v1.19.0`. The facts were read in the tree. The tests that section 3 names run in CI.
> Code: `packages/pi-agent-cli/pi_agent_cli/{agent,events,permission_modes,auth_methods}.py`. In the pager: `tui/crates/codegen/pi-pager/src/app/effects/{mod,helpers}.rs`, `tui/crates/codegen/pi-pager/src/acp/meta.rs`, and `tui/crates/codegen/pi-pager-render/src/prompt_images.rs`. In the VS Code extension: `vscode/src/core/{acp-connection,chat-controller}.ts`.
> Tests: the files in `packages/pi-agent-cli/tests/` that section 3 names, `vscode/test/`, and `tui/crates/codegen/pi-pager/tests/python_agent_e2e.rs`.

---

## 0. Summary

- **What is here.** Eight items. Four have a standard equivalent and stay as legacy items: X1, X4, X7 and X8. Four have none: X2, X3, X5 and X6.
- **Who reads what.** The agent reads X1, X2, X7 and X8. The pager reads X4 and X5. The VS Code extension (`vscode/`) sends X1 and X8, and reads X3 and X5. The chat gateway sends X7 (one session, when the owner asks for `always-approve`) and never X8. Zed reads X6; in this repository the VS Code extension and the daemon `zycode-daemon` read it too.
- **The gap.** No item is negotiated in `initialize` (rule 5). No item that has a Rust party has its type in `pi-acp-lib` (rule 4). Section 4 has the facts. The owner decided on 2026-11-05 that rules 4 and 5 apply to new items only (section 7), so the eight items stay as they are. This document changes no behaviour.
- **Not in the register.** The pager sends and reads keys that the agent does not use (section 5). They are not part of the contract.

## 1. The rules

### 1.1 What an extension is

An extension is anything on the wire that is not in standard ACP. Standard ACP is the schema `schema-v1.19.0`. An extension has one of two forms:

- A method or a notification with a name that starts with `pi/`.
- A key in the `_meta` object of a standard message. ACP reserves `_meta` for this use.

On the wire, the name of an extension method or notification has a leading underscore, for example `_pi/session/delete`. The ACP libraries add it when they send and remove it when they receive (Python SDK: `acp/router.py` and `acp/agent/connection.py`; the notification of the pager reaches the agent in `python_agent_e2e.rs`). This document uses the names without the underscore, as the code does.

### 1.2 The five admission rules

A new extension must meet all five rules (`docs/DESIGN.md` section 8.5; principle P2 of the plan):

| Rule | Text |
|------|------|
| 1 | No standard equivalent. The current ACP schema and the RFDs decide. |
| 2 | The Python side has a producer or a consumer, with a test. |
| 3 | The item is in this register: the name, the direction, the schema and the capability key. |
| 4 | The wire type is defined once, in `pi-acp-lib` or in a protocol crate next to it. It is not in a runtime crate. |
| 5 | The item is negotiated in `initialize`, and it does no harm to a third-party client such as Zed. |

For an item that is in use and fails a rule, `docs/DESIGN.md` section 8.5 says: lower it, hide it or delete it (plan ADR3). This register records each such item and the decision that keeps it. Rules 4 and 5 apply to new items only (the owner, 2026-11-05; section 7).

## 2. The register

| ID | Item | Kind | Direction | Status |
|----|------|------|-----------|--------|
| X1 | `pi/session/delete` | request | client to agent | legacy, kept (ADR4); the standard method exists, the SDK has no route |
| X2 | `_meta.sessionId` | key in the `session/new` request | client to agent | in use (decision 3) |
| X3 | `_meta["pi/cwd"]` | key in the session responses | agent to client | in use |
| X4 | `_meta["pi/currentModelId"]`, `_meta["pi/currentModelDisplayName"]`, `_meta["pi/provider"]` | keys in the session responses | agent to client | legacy, kept (ADR4); the standard `model` config option is the equivalent |
| X5 | `_meta.isReplay` | key in `session/update` | agent to client | in use |
| X6 | `_meta.terminal_info`, `_meta.terminal_output`, `_meta.terminal_exit` | keys in `tool_call` and `tool_call_update` | agent to client | in use; the convention is Zed's |
| X7 | `_meta.yoloMode`, `_meta.autoMode` | keys in the `session/new` and `session/load` requests | client to agent | legacy, kept (D5; the user, 2026-11-04) |
| X8 | `pi/yolo_mode_changed` | notification | client to agent | legacy, kept (D5; the user, 2026-11-04) |
| X9 | `pi/session/steer` (with `pi/queue_update`, `_meta["pi/steered"]`, `_meta["pi/steerId"]`) | request + notifications | bidirectional | in use (Pre-Refactor spec 2026-11-26) |
| X10 | `pi/session/btw`, `pi/session/btw_cancel`, `pi/btw_update` | requests + notification | bidirectional | in use (Pre-Refactor spec 2026-11-26) |
| X11 | One writer per chat: the error `session_in_use`, and `_meta["pi/synced"]` on the replay of what another process wrote | error data + key in `session/update` | agent to client | in use (2026-11-29; audit item RM-12) |
| X12 | `_meta["pi/toolName"]`: the tool's own name | key in `tool_call` and in the `toolCall` of each tool `session/request_permission` (not the project-trust question) | agent to client | in use (2026-12-05; AHP host, phase H0) |
| X13 | `pi/session/context`: the context of the next model call, part by part | request | client to agent | in use (2026-12-12; `docs/specs/2026-12-12-context-breakdown.md`) |
| X14 | `_meta["pi/progress"]`: the card of a sub-agent tool (`task`, `swarm`) | key in `tool_call_update` | agent to client | in use (2026-12-21; first structured result block, `docs/specs/2026-12-21-structured-result-blocks.md`) |
| X15 | `_meta["pi/blocks"]`: structured result blocks of a tool call (`facts`, `table`) | key in `tool_call_update` | agent to client | in use (2026-12-22; `docs/specs/2026-12-21-structured-result-blocks.md`) |

Registered in another spec: the terminal login (`clientCapabilities.auth.terminal`, `_meta["terminal-auth"]`, the authentication method `pi-setup`). Zed defines the first two. The spec `docs/specs/2026-10-28-acp-terminal-auth-setup-design.md` (section 3.2) describes all three. They are not repeated here.

Do not reuse an ID. A new item gets the next number.

## 3. The items

Paths of the pager are relative to `tui/crates/codegen/pi-pager/src/`. Paths of Python tests are relative to `packages/pi-agent-cli/tests/`.

### X1. `pi/session/delete`

- **Wire.** Request, client to agent. Wire name `_pi/session/delete`.
- **Params.** `{"sessionId": string}`. The agent also reads `session_id`. The pager adds `cwd` and `source` (`local`, `remote`, `both` or `current`). The agent ignores both.
- **Result.** `{"sessionId": string, "deleted": true}`. The result is the same when the session does not exist, so the call is idempotent. The pager takes any success as done and ignores the body.
- **Error.** `sessionId` missing, not a string, or blank: `invalid_params` with the data `{"reason": "sessionId is required", "method": "pi/session/delete"}`.
- **Effect.** If the agent holds the session, it stops the turn and closes the harness, as `session/close` does. It forgets the state of the session and its reserved id. Then it deletes the session file.
- **Sent by.** The pager: `Effect::DeleteSession` in `app/effects/mod.rs`. Two actions start it: the delete action of the session picker (`app/dispatch/router.rs`) and the command that deletes the current session (`app/dispatch/session/lifecycle.rs`). The VS Code extension: `AcpConnection.deleteSession` in `vscode/src/core/acp-connection.ts` (called by `ChatController.deleteSession` in `vscode/src/core/chat-controller.ts`).
- **Read by.** `PiAcpAgent.ext_method` in `agent.py`. Any other extension method gets `method_not_found`.
- **Tests.** `test_acp_agent.py` (`test_ext_method_pi_session_delete_removes_repo_session`, `test_ext_method_pi_session_delete_requires_session_id`), `test_session_lifecycle.py`, `test_session_chosen_id.py`.
- **Status.** Legacy, kept. The plan keeps it and registers it (ADR4). The standard method exists: schema `schema-v1.19.0` has `session/delete` (param `sessionId`) and the capability `sessionCapabilities.delete`. SDK 0.12.1 has the types and the method name, but no route in `acp/agent/router.py`. A standard request therefore gets `method_not_found`, and the agent cannot serve it. When the SDK has the route, the agent must serve and announce the method, the pager must send it, and X1 goes away.

### X2. `_meta.sessionId` in `session/new`

- **Wire.** Key in the `_meta` of the `session/new` request, client to agent.
- **Schema.** A string. It must be a UUID in any form that Python `uuid.UUID` reads. The agent gives it back in the canonical form (lower case, with hyphens) as `sessionId` of the response.
- **Error.** A value that is not a string, or not a UUID, gets `invalid_params`, because the id becomes a file name. An id that is in use gets `invalid_params` too, in any directory, and also when the session has no file yet. Requests with the same id at the same time make one session.
- **Without the key.** The agent chooses the id.
- **Sent by.** The pager: `Effect::CreateSession` in `app/effects/mod.rs` (the flag `--session-id`). Before that, `resolve_startup` reads all pages of `session/list` and refuses an id that is listed.
- **Read by.** `_chosen_session_id` in `agent.py`.
- **Tests.** `test_session_chosen_id.py`; `test_acp_stdio_contract.py` (`test_a_client_can_choose_the_id_of_a_new_session_and_a_taken_id_is_refused`, with a live process); `python_agent_e2e.rs` (the id is used, and a taken id is refused).
- **Status.** In use. Plan decision 3: the agent uses the id and refuses a duplicate. ACP v1 has no field for it: `NewSessionRequest` has `cwd`, `additionalDirectories`, `mcpServers` and `_meta`.
- **More.** The checks that the agent makes, and what they cost: `packages/pi-agent-cli/AGENTS.md`, section "Extensions beyond ACP v1".

### X3. `_meta["pi/cwd"]` in the response that opens a session

- **Wire.** Key in the `_meta` of the `session/new`, `session/load` and `session/resume` responses, agent to client.
- **Schema.** A string: the directory in which the session works. For `load` and `resume`, the directory saved with the session wins over the `cwd` of the request. The key is absent when the agent does not know the directory.
- **Sent by.** `PiAcpAgent._session_response_meta` in `agent.py`.
- **Read by.** The VS Code extension: `ChatController.loadSessionInto` in `vscode/src/core/chat-controller.ts` (reads `response._meta["pi/cwd"]` after `session/load`). The pager does not read it. A client that knows only where it was started can also use it (`zypi --resume <id>` from another directory).
- **Tests.** `test_session_chosen_id.py`, `test_blank_session_reopen.py`, `test_acp_stdio_contract.py` (`test_loading_a_session_says_which_directory_it_works_in`).
- **Status.** In use. Added in round r10 with ADR1 (PR 1). The responses have no `cwd` field in schema `schema-v1.19.0`.

### X4. The model hints `pi/currentModelId`, `pi/currentModelDisplayName` and `pi/provider`

- **Wire.** Three keys in the `_meta` of the same three responses as X3, agent to client.
- **Schema.** Strings. `pi/currentModelId` is the id of the current model choice. `pi/currentModelDisplayName` is its name, or its id when it has no name. `pi/provider` is its provider; it is absent when the choice has none. All three keys are absent when the id is empty.
- **Sent by.** `_session_response_meta` in `agent.py`.
- **Read by.** The pager, as the last fallback: `parse_session_response_models` in `app/effects/helpers.rs` uses the keys only when the response has no `models` and no `model` config option. The agent always sends the `model` option, so the pager does not use these keys with this agent.
- **Tests.** `test_acp_agent.py` (`test_session_responses_include_model_meta`), `test_blank_session_reopen.py`, `test_session_chosen_id.py`.
- **Status.** Legacy, kept for clients that do not know config options (`packages/pi-agent-cli/AGENTS.md`, section "Model selection"). The plan keeps and registers them (ADR4). The standard equivalent is the `model` config option (category `model`). No decision gives a date for their removal.

### X5. `_meta.isReplay` on replayed updates

- **Wire.** Key in the `_meta` of `session/update` notifications, agent to client.
- **Schema.** The boolean `true`. A live update does not have the key. `session/resume` does not replay.
- **Where.** The agent sets it on each update that `session/load` replays: `user_message_chunk`, `agent_thought_chunk`, `agent_message_chunk`, `tool_call` and `tool_call_update` (`project_message_replay` in `events.py`). Since 2026-11-29 also on the replay, at the start of a turn, of the messages that another process wrote to the chat meanwhile; those updates have `_meta["pi/synced"]` as well (X11).
- **Read by.** The pager: `NotificationMeta::from_json` in `acp/meta.rs` (a missing key is `false`) and `export_cmd/replay.rs` (`zypi export`). The pager needs the flag because a replayed update can arrive after the response to `session/load` (`late_replay_until` in `app/agent_view/mod.rs`), and it must not show that update as live. The VS Code extension: `ChatController.onUpdate` in `vscode/src/core/chat-controller.ts` (reads `update._meta.isReplay`).
- **Tests.** `test_acp_agent.py` (`test_load_session_replays_history`, `test_resume_session_does_not_replay_history`); `python_agent_e2e.rs` (`a_session_is_listed_with_a_title_and_replayed_by_a_later_agent`).
- **Status.** In use. The plan keeps the replay of `session/load` (appendix A.1, row "历史回放"). `SessionNotification` has no replay field in schema `schema-v1.19.0`.

### X6. The terminal keys on the tool calls of `bash`

- **Wire.** Keys in the `_meta` of `tool_call` and `tool_call_update` notifications, agent to client. Only the `bash` tool has them. The convention is Zed's. It is not ACP's and not ours. Zed reads the keys in `crates/agent_servers/src/acp.rs` (repository `zed-industries/zed`) and shows a read-only terminal.
- **Schema, live.**
  - `tool_call`, status `pending`: `terminal_info = {"terminal_id": <tool call id>, "cwd": <string>}`. `cwd` is present when the agent knows it. The `content` has a `terminal` item with the same id.
  - `tool_call_update`, status `in_progress`: `terminal_output = {"terminal_id": <id>, "data": <text that is new since the last update>}`. The agent sends it only when there is new text. Limit: the `bash` tool's running updates are a window of the last 2000 lines or 50 KiB of the output. While the output fits in the window, `data` is exactly the new text. After the window starts to move, the agent cannot know where the new text starts, so `data` is not exact: a client that appends the parts shows a garbled middle. The final `content` (and `terminal_output` on replay) has the tool's final text, which is correct. A fix in the agent needs a design of its own (the window can drop the last newline, so the size of the new text is not known to one character).
  - `tool_call_update`, status `completed` or `failed`: `terminal_exit = {"terminal_id": <id>, "exit_code": <integer>}`, and `terminal_output` when some text is not sent yet.
- **Schema, replay.** The replayed `tool_call` has `terminal_info` with no `cwd`. The replayed result has `terminal_output` with the whole text, and `terminal_exit`. All of them also have `isReplay` (X5).
- **`exit_code`.** It is 0 when the call is not an error. Otherwise it is the `exit_code` that the tool gives, or else the number in the text `Command exited with code N`, or else 1. The fallback 1 also covers a command that the tool stopped (a timeout, an abort): such a command has no exit code, but the agent sends 1 because Zed reads an integer and how Zed reads `null` was not checked. The agent never sends `signal`. The Rust agent (`pi-rust`, `crates/zycode-acp/src/projection.rs`) uses the same rule.
- **Text.** Each update also has the output text in `content`. A client that ignores the keys shows the same output.
- **Capability.** Zed sends `clientCapabilities._meta.terminal_output = true`. The agent does not read it. It sends the keys to every client.
- **Sent by.** `project_event` and `project_message_replay` in `events.py`.
- **Read by.** Zed, which is outside this repository. The VS Code extension (`vscode/src/core/tool-calls.ts`: it appends `terminal_output.data` and reads `exit_code` when it is a number). The daemon `zycode-daemon` (`engine.rs`: `terminal_output.data` becomes its `tool_update` event, `terminal_exit.exit_code` the `exit_code` of `tool_end`; the final text of a call with a terminal goes to the `output` of `tool_end`, so the AHP result does not depend on the parts). The pager does not.
- **Tests.** `test_acp_agent.py` (`test_project_event_bash_lifecycle_terminal_meta`, `test_project_message_replay_bash`, `test_the_bash_exit_code_is_the_tools_or_1`); `crates/zycode-acp/src/projection.rs` (`the_bash_exit_code_is_the_tools_or_1`); the daemon's `shell_output_and_exit_code_come_from_the_terminal_meta` (`engine.rs`).
- **Status.** In use. ACP has the `terminal/*` methods, but with them the client runs the command. Here the agent runs it, so there is no standard equivalent. No decision in the plan names this item.

### X7. `_meta.yoloMode` and `_meta.autoMode`

- **Wire.** Two keys in the `_meta` of the `session/new` and `session/load` requests, client to agent. The agent reads them in `session/resume` too.
- **Schema.** Booleans. The pager sends both keys in each `session/new` and `session/load`, and a key is `false` when its mode is off. A key counts only when its value is the JSON `true`. `yoloMode: true` means `always-approve`. `autoMode: true` means `auto`. When both are true, `yoloMode` wins. A key that is `false` or missing says nothing: the start mode of the agent (`agent.toml`) stays.
- **Sent by.** The pager: `SessionFlags::to_meta` in `app/effects/helpers.rs` and `apply_permission_mode_override` in `app/effects/mod.rs`. The chat gateway (`packages/pi-chat-gateway`, 2026-12-09): `_mode_meta` in `backend.py`. It sends `yoloMode: true` and nothing else, in `session/new` and `session/resume`, and only for a session whose owner set `allow_always_approve` and asked for the mode: with `/mode always-approve` (a direct chat or a group), or with `start_mode` (a direct chat, or a group where only the owner talks). For a group with other users it also opens a new session (an older one may hold what they wrote), and the chat takes the owner's messages only while the mode is on (design 2026-11-28, section 6.2, item 3). It sends no key at all for any other session.
- **Read by.** `mode_from_session_meta` in `permission_modes.py`, called from `agent.py`. Rust agent (`pi-rust`, 2026-12-08): `start_mode` in `crates/zycode-acp/src/agent.rs` (`yoloMode` wins, then `autoMode`).
- **Tests.** `test_permission_mode_wire.py` (the table of values), `test_acp_stdio_tools.py` (over the wire), `python_agent_e2e.rs` (`new_session_launched_in`); for the chat gateway, `test_chat_always_approve.py` (which requests carry the flag).
- **Status.** Legacy, kept. The Auto design registered it as a legacy item (decision D5; `docs/specs/2026-11-02-auto-mode-design.md` section 4.2). The user decided on 2026-11-04 that the pager keeps it (plan item 1.P3 is closed). The standard equivalent is the `mode` config option and `session/set_mode`, which the agent also serves.

### X8. `pi/yolo_mode_changed`

- **Wire.** Notification, client to agent. Wire name `_pi/yolo_mode_changed`. Nothing answers it.
- **Params.** `{"yolo_mode": boolean, "auto_mode": boolean, "permission_mode": string}`. The agent reads only `permission_mode` (it also reads `permissionMode`). The value must be `ask`, `auto` or `always-approve`. The agent ignores letter case and spaces at the ends. It ignores any other value. The agent takes any method whose last part is `yolo_mode_changed` or `permission_mode_changed`; only the first has a sender.
- **Effect.** The notification has no session id. The agent sets the mode of every open session. The mode is also the start mode of the sessions that open later.
- **Sent by.** The pager: `persist_permission_mode_and_notify` in `app/effects/helpers.rs`. It sends the notification when the user changes the mode, and only when a session exists. In the variant with rollback, it sends the notification only when the write of the config file succeeded. The VS Code extension: `AcpConnection.notifyPermissionMode` in `vscode/src/core/acp-connection.ts` (moves the agent into or out of `always-approve` without writing `always-approve` through `session/set_config_option`). The chat gateway does not send it, on purpose: it has no session id, so it moves every open session of the agent process, those of groups too (the gateway uses X7, which is per session).
- **Read by.** `PiAcpAgent.ext_notification` in `agent.py`, with `mode_from_notification` in `permission_modes.py`. Rust agent (`pi-rust`, 2026-12-08): `handle_notification` in `crates/zycode-acp/src/agent.rs`; it switches each open session that is in another mode and sends that session a standard `config_option_update`, as the Python agent does.
- **Tests.** `test_permission_mode_wire.py`, `test_acp_stdio_tools.py` (over the wire), `test_acp_agent.py` (`test_permission_mode_notification_updates_live_session_policy`, `test_invalid_permission_mode_notification_is_ignored`), `python_agent_e2e.rs` (`announce_mode`).
- **Status.** Legacy, kept, with the same decisions as X7. The standard equivalent is `session/set_config_option` (`mode`) or `session/set_mode`. The standard way is per session. This notification moves all sessions.

### X9. `pi/session/steer` (mid-turn steering)

- **Capability.** Announced by the agent in `initialize` response `_meta["pi/capabilities"]["steer"] = true`. Opt-in clients (`zypi`, `zycode` VS Code extension) also declare `clientCapabilities._meta["pi/capabilities"]["steer"] = true`.
- **Wire.**
  - Request, client to agent: `pi/session/steer` (wire `_pi/session/steer`). Params: `{"sessionId": string, "steerId"?: string, "prompt": ContentBlock[]}`. Result: `{"sessionId": string, "steerId": string, "queued": true, "queueLength": number}` or `{"sessionId": string, "steerId": string, "queued": false, "reason": "idle" | "aborting" | "waiting_for_trust" | "waiting_for_barriers"}`.
  - Notification, agent to client: `pi/queue_update` (wire `_pi/queue_update`). Params: `{"sessionId": string, "steer": [{"steerId": string, "preview": string}], "clearedByAbort": boolean, "clearedSteerIds"?: string[]}`.
  - Live injection confirmation: standard `session/update` `user_message_chunk` with `_meta["pi/steered"] = true` and optional `_meta["pi/steerId"]`. Persisted steered user messages also carry `_meta["pi/steered"] = true` and optional `_meta["pi/steerId"]` on X5 `session/load` replay.
- **Effect.** Enqueues a user steering message onto `AgentHarness.steer_queue` to be drained at the next turn boundary without interrupting in-flight tools. Steers arriving after `session/cancel` are rejected with `reason: "aborting"`. `waiting_for_barriers` is the answer only while a prompt is in flight and its run has not started; after the run has ended, but before `prompt()` returns, the answer is `idle`, and the client sends the text as a normal prompt. Any steered message that the model has not seen when a run ends (stream error, `max_turns`, stop hook, or abort) is cleared before `prompt()` returns and announced via `pi/queue_update` with `clearedByAbort: true` and `clearedSteerIds` so clients can restore drafts and nothing leaks into a later unrelated `session/prompt`. This includes a message that the agent loop already took out of `steer_queue` at the end of a turn, when the run ends before the loop injects it. The steers that `abort()` takes out of the queue are announced by the `abort` event, once. `AutoSession.note_user_message` is called only when the steered message is actually injected (`message_start`), never if cleared.
- **Sent by / Read by.** Agent: `PiAcpAgent._handle_steer` and `_emit_queue_update` in `agent.py`, `project_steered_user_message` in `events.py`. VS Code: `AcpConnection.steerSession` and `ChatController`. Rust types: `pi-acp-lib/src/extensions/steer.rs`. Rust agent (`pi-rust`, 2026-12-08): `steer`, `send_queue_update`, `clear_undelivered_steers`, `abort_steers`, and the steered `user_message_chunk` in `TurnSink`, in `crates/zycode-acp/src/agent.rs`. Chat gateway (`packages/pi-chat-gateway`, 2026-11-28): `AgentProcess.steer` in `backend.py`, `SessionRunner._steer`, `on_update` (the `pi/steered` message) and `on_queue_update` in `runner.py`; it opts in with `clientCapabilities._meta["pi/capabilities"]`.
- **Tests.** `test_steer_and_btw.py`, `vscode/test/steer-and-btw.test.ts`, `pi-acp-lib` unit tests, `python_agent_e2e.rs`, `tests/conformance/acp` (also against `pi-rust`), `crates/zycode-acp/tests/stdio_tools.rs`.
- **Status.** In use (`docs/specs/2026-11-26-pre-refactor-steer-and-btw-design.md`). Meets all five admission rules.

### X10. `pi/session/btw` (ephemeral side chat)

- **Capability.** Announced by the agent in `initialize` response `_meta["pi/capabilities"]["btw"] = true`. Advertised as `/btw` in `available_commands_update` **only** to clients that opt in via `clientCapabilities._meta["pi/capabilities"]["btw"] = true` (`zypi`, `zycode` VS Code extension), so third-party ACP clients without a `pi/session/btw` handler are not shown a slash command they cannot route. If a client sends literal `/btw ...` over `session/prompt` (and no extension registered a `btw` command), the agent replies with a short notice and runs no LLM turn and writes nothing to JSONL.
- **Wire.**
  - Request, client to agent: `pi/session/btw` (wire `_pi/session/btw`). Params: `{"sessionId": string, "btwId": string, "prompt": ContentBlock[], "history"?: [{"role": "user"|"assistant", "text": string}]}`. Result: `{"sessionId": string, "btwId": string, "stopReason": "end_turn" | "cancelled" | "error", "error": string | null}`.
  - Notification, agent to client: `pi/btw_update` (wire `_pi/btw_update`). Params: `{"sessionId": string, "btwId": string, "kind": "thought_delta" | "text_delta" | "done" | "error", "delta": string, "error": string | null, "stopReason"?: string}`.
  - Request, client to agent: `pi/session/btw_cancel` (wire `_pi/session/btw_cancel`). Params: `{"sessionId": string, "btwId": string}`. Result: `{"sessionId": string, "btwId": string, "cancelled": true}` (idempotent).
- **Effect.** Takes a lock-free read-only snapshot (`AgentHarness.snapshot_context_for_btw`), repairs dangling in-flight tool calls, projects tool history into tool-free text, and streams a side answer with `tools=[]` in parallel with any active main turn without modifying the main session JSONL. Note that `/btw` sends the full session context (system prompt, user/assistant text, and tool results truncated to 4,000 characters) to `[btw].model`, which may point at a separate provider and API key.
- **Sent by / Read by.** Agent: `PiAcpAgent._handle_btw` / `_handle_btw_cancel` in `agent.py`, `btw.py`. VS Code: `AcpConnection.askBtw` / `cancelBtw` and `ChatController`. Rust types: `pi-acp-lib/src/extensions/btw.rs`. Rust agent (`pi-rust`, 2026-12-08): `start_btw`, `run_btw`, `btw_cancel` in `crates/zycode-acp/src/agent.rs`, and `crates/zycode-acp/src/btw.rs`. Chat gateway: `AgentProcess.btw` / `btw_cancel` in `backend.py`, `SessionRunner.btw` and `on_btw_update` in `runner.py`.
- **Tests.** `test_steer_and_btw.py`, `vscode/test/steer-and-btw.test.ts`, `pi-acp-lib` unit tests, `python_agent_e2e.rs`, `tests/conformance/acp` (also against `pi-rust`), `crates/zycode-acp/tests/stdio_tools.rs`.
- **Status.** In use (`docs/specs/2026-11-26-pre-refactor-steer-and-btw-design.md`). Meets all five admission rules.

### X11. One writer per chat

- **Capability.** Announced by the agent in the `initialize` response: `_meta["pi/capabilities"]["singleWriter"] = true`. The client sends nothing for it.
- **What it guards.** One process writes a chat file at a time (`pi_agent_harness/session/file_lock.py`). A process holds an operating-system lock on `<home>/sessions/.locks/<file name>.lock` for a whole turn, a compaction or a move in the tree, and for a moment around each single write outside them. Before it writes, it takes in what another process appended, so it continues the newest leaf. Before 2026-11-29 the second writer's entries hung off the parent it had in memory, and the tree forked without a word (audit `docs/AUDIT/AUDIT-ROADMAP-2026-11-28.md`, RM-12, reproduced in its §8.4). Reading (`session/load`, `session/resume`, `session/list`) takes no lock, and it reads whole lines only.
- **Wire, the error.** `session/prompt`, `session/set_config_option` and `pi/session/delete` of a chat that another process holds are answered with the JSON-RPC error code `-32602` (the code of the agent's own `busy`), a `message` for a person (`This chat is in use in another zycode process (<client>, pid <pid>, since <time>): one process writes a chat at a time. Try again when its turn there has ended.`), and `data = {"reason": "session_in_use", "message": string, "holder"?: {"client"?: string, "pid"?: number, "since"?: string}}`. `data.message` repeats the `message` (the pager reads an error's text from there). `holder` is what the lock file says: `client` is the `clientInfo` name and version of the holder's client (printable characters, 64 at most), and `since` an ISO time in UTC. A single write waits up to 2 seconds for another process's single write, and a turn waits up to 1 second.
- **Wire, the replay.** When a turn (or a compaction, or a move in the tree) starts and another process has written to the chat since this process read it, the agent sends the messages it took in, before the turn's own updates, as X5 replays with one more key: `_meta = {"isReplay": true, "pi/synced": true}`.
- **Sent by / Read by.** Agent: `session_in_use_error`, `_in_use_as_acp_error` and `_replay_synced` in `agent.py`; the harness: `Session.writing` (`session.py`), `JsonlSessionStorage.hold` / `sync` (`jsonl_storage.py`), `AgentHarness._run_turn`, `compact` and `navigate_tree`, and the event `session_sync`. Chat gateway: `SessionRunner._in_use_text` (the chat's own words for the error) and `on_update` (a replay is not drawn into the turn card as messages; one line at the top of the next turn card says how many turns were taken in) in `runner.py`. VS Code and the pager read the replay as X5 history and have no code for X11. The pager shows an error's `data.message`, which the agent sets for this reason. VS Code shows the error as any other, and it leaves the refused message in the transcript (it does not go back to the composer). The gateway and VS Code were run against each other on macOS on 2026-11-29, both ways; the pager was not tried with it.
- **Tests.** `packages/pi-agent-harness/tests/test_session_single_writer.py` (two storages on one file, a child process that holds the lock, a killed holder, a turn that takes in what another wrote); `test_acp_single_writer.py` (over the wire: the error with its holder, the replay before the turn, two agent processes that take turns on one chat, a refused delete); `packages/pi-chat-gateway/tests/test_chat_agent.py` (`test_a_session_that_another_process_writes_*`, `test_what_another_process_wrote_*`).
- **Limits.** The lock is advisory: an agent of an older version does not take it. Such an agent can still fork a chat that this one writes too; this agent never appends to a file that grew under it. A chat that has no file yet (a new session before its first message) has no lock file either: the first message that is written takes the lock, and a turn that began before it holds it to its end (`DeferredJsonlSessionStorage.hold`). Before that fix (review of PR 158, finding 7), the first turn of a new chat held the file only around each single write.
- **Status.** In use. Rule 1: ACP has no notion of a writer of a session. Rule 4: no Rust party (the pager reads the message only). Rule 5: announced in `initialize`; a client that knows nothing of it sees an error with a readable message, and history marked as X5 history.

### X12. `_meta["pi/toolName"]` (the tool's own name)

- **Wire.** A key in the `_meta` of each `tool_call` notification (live and replayed), and in the `_meta` of the `toolCall` of each tool permission request (`session/request_permission`; not the project-trust question, which has no tool), agent to client. The value is the tool's name as the agent knows it, for example `bash`, `edit` or `read`. The other `_meta` keys of the message stay (X5, X6).
- **Why.** ACP's `ToolCall` has `title` (for people, for example `ls -la`) and `kind` (a coarse group), but no tool name. A client that maps a call to its own tool UI needs the name: the AHP host gives it to VS Code as `toolName` (`docs/specs/2026-12-05-ahp-host-design.md` section 4.4).
- **Capability.** Announced by the agent in the `initialize` response: `_meta["pi/capabilities"]["toolName"] = true`. The client sends nothing for it.
- **Type.** The key is the constant `ACP_TOOL_NAME_META` in `crates/zycode-protocol/src/snapshot.rs`, and `TOOL_NAME_META` in `events.py`.
- **Sent by.** Python agent: `project_event` and `project_message_replay` in `events.py`, `permission_tool_call` in `permissions.py`. Rust agent: `tool_call_start` in `crates/zycode-acp/src/projection.rs`, `ask_permission` in `crates/zycode-acp/src/agent.rs`.
- **Read by.** `zycode-daemon` (`engine.rs`: `SessionEventKind::ToolStart.tool_name`), and through it `zycode-ahp` (`projection.rs`), which also reads it from the permission request. With no key, both fall back to the `title`. The pager, VS Code and Zed do not read it.
- **Tests.** `test_acp_agent.py` (`test_tool_calls_carry_the_tool_name_in_meta`, `test_project_event_bash_lifecycle_terminal_meta`, `test_project_message_replay_bash`), `test_steer_and_btw.py` (the capability), `crates/zycode-acp/tests/stdio_tools.rs`, `crates/zycode-ahp` unit tests, `crates/zycode-daemon/tests/ahp_endpoint.rs`.
- **Status.** In use. Rule 1: ACP v1 has no tool-name field. Rule 4: one constant in `zycode-protocol`, next to the daemon's wire types. Rule 5: announced in `initialize`; a client that does not know the key ignores it.

### X13. `pi/session/context` (the context, part by part)

- **Capability.** Announced by the agent in the `initialize` response: `_meta["pi/capabilities"]["contextBreakdown"] = true`. The client sends nothing for it.
- **Wire.** Request, client to agent: `pi/session/context` (wire `_pi/session/context`). Params: `{"sessionId": string, "count"?: "local" | "provider"}` (`local` when absent). Result: `{"sessionId": string, "estimator": "chars/4", "counter": {"method": "estimate" | "tokenizer" | "provider", "tokenizer"?: string, "note"?: string, "detail"?: string}, "parts": [{"kind": string, "tokens": number, "count"?: number, "method": "estimate" | "tokenizer" | "provider"}], "estimatedTokens": number, "prefixTokens": number, "used"?: number, "size"?: number, "contextFiles"?: [{"path": string, "bytes": number}], "contextFilesHint"?: string}`. `count` and `method` and `counter` were added on 2026-12-12; a client that does not know them reads the rest as before. `contextFiles` and `contextFilesHint` were added on 2026-12-18 (Zycode rule U3): `contextFiles` lists the project instruction files of the system prompt in its order, each with the UTF-8 size of the text that the model gets; it is absent when there are none. `contextFilesHint` is a line for the user when the files together are larger than `[prompt] context_files_hint_bytes` of `agent.toml` (8192 by default, `0` for never); the client shows it as it is. `parts` has the ten kinds in this order: `system_prompt`, `context_files`, `skills`, `tool_definitions`, `user_messages`, `assistant_text`, `reasoning`, `tool_calls`, `tool_results`, `summaries`. `count` is there for `context_files`, `skills`, `tool_definitions`, `user_messages`, `tool_calls`, `tool_results` and `summaries`. `method` says how the agent counted a part, and `counter` what counted the whole; `counter.note` is one of `no_tokenizer`, `downloading`, `download_off`, `download_failed`, `library_missing`, `provider_unsupported`, `provider_failed` (`docs/specs/2026-12-12-context-breakdown.md`, section 7). `estimatedTokens` is the sum of the parts, whatever counted them; `prefixTokens` is the sum of the first four (the stable prefix). `used` is the count of the last `usage_update` (absent before the first reply); `size` is the declared context window (absent when the model has none). A request with no `sessionId`, with a session the agent does not know, or with another `count`, is answered with the error `-32602`.
- **Effect.** None in the session. The agent reads what its next model call would carry (the system prompt as the turn would build it, the active tools, the messages of the session's current branch). With `count: "local"` it counts the text with the published tokenizer of the model (downloaded once to `<home>/cache/tokenizers`), else with the 4-characters-per-token estimate that compaction uses. With `count: "provider"` it asks the provider's count endpoint (Anthropic `count_tokens`, part by part), and falls back to the local count. It writes nothing in the session and sends no `session/update`. A client may send it while a turn runs.
- **Sent by / Read by.** Python agent: `_handle_context_breakdown` in `agent.py`, `context_texts`, `count_context` and `split_system_prompt` in `context_usage.py`, `token_count.py`, `AgentHarness.snapshot_request_context`. Rust agent (`pi-rust`): `context_breakdown` in `crates/zycode-acp/src/agent.rs`, `crates/zycode-acp/src/context_usage.rs` and `crates/zycode-acp/src/token_count.rs`. Rust types: `pi-acp-lib/src/extensions/context.rs`. Pager: `/context`, `/context exact` and a click on the context chip (`Effect::FetchContextBreakdown`), drawn by `scrollback/blocks/context_breakdown.rs`. VS Code: `AcpConnection.contextBreakdown` and `ChatController.showContext` (`/context`, `/context exact`, a click on the Context row), drawn by `core/context-breakdown.ts` and the webview. `zycode-daemon`: `PythonAcpWorker::context_breakdown` sends it for the daemon method `zycode/session/context` (both engines); the desktop app (`store.showContext`) and the Agents window (`ahp.rs` `answer_context`, `zycode-ahp` `context_card.rs`) use that method.
- **Tests.** `packages/pi-agent-cli/tests/test_context_breakdown.py`, `test_token_count.py`, `test_steer_and_btw.py` (the capability), `crates/zycode-acp/tests/token_count.rs`, `crates/zycode-acp/src/context_usage.rs` unit tests (the same numbers as the Python tests), `crates/zycode-acp/tests/stdio_tools.rs`, `tests/conformance/acp` (also against `pi-rust`), `pi-acp-lib` unit tests, the pager's `app/acp_handler/tests/context_breakdown.rs` and the block's unit tests, `vscode/test/context-breakdown.test.ts` and the `/context` tests of `steer-and-btw.test.ts`, `composer.test.ts` and `webview.test.ts`, `crates/zycode-client/tests/client_daemon_e2e.rs` and `pi_rust_engine_e2e.rs` (through the daemon), `crates/zycode-daemon/tests/ahp_endpoint.rs`, `crates/zycode-ahp/src/context_card.rs` unit tests, and ADE E2E 12 of `apps/zycode-app/App.test.tsx`.
- **Status.** In use. Meets all five admission rules.

### X14. `_meta["pi/progress"]` (the card of a sub-agent tool)

- **Capability.** Announced by the agent in the `initialize` response: `_meta["pi/capabilities"]["progress"] = true`. The client sends nothing for it.
- **Wire.** A key in the `_meta` of a `tool_call_update`, agent to client: in each partial update of `task` and `swarm` while the call runs, and in the final update of `swarm`. The other `_meta` keys of the update stay. The value is one of two objects. `{"kind": "swarm", "goal": string, "counts": {status: number}, "tasks": [{"id": string, "title": string, "status": string, "worker"?: string}], "more"?: number}`: `status` is `todo`, `doing`, `done`, `failed` or `skipped`; `counts` has a key only for a status with tasks; `tasks` is in board order and has at most 30 items, and `more` counts the others; `goal` has at most 200 characters. `{"kind": "task", "description": string, "toolCalls": number, "last": string}`: `toolCalls` is the number of tool calls of the sub-agent so far, and `last` is the line of the last one (as the text lines). The `content` text of the update stays as before, so a client that does not know the key loses nothing. A new card replaces the last one of the call; an update with no card keeps it. A client ignores a card of a `kind` that it does not know.
- **Why.** The text lines say what each worker does, but not where the board stands: which task waits, which runs, which failed. The card gives that as data, and each client draws it with its own controls (research `OpenAI Intelligent UI 调研与 zycode 借鉴`, 2026-12-21, item A).
- **Type.** The key is `ACP_PROGRESS_META` and the value `ToolProgress` in `crates/zycode-protocol/src/progress.rs` (with `summary` and `rows`), for the agents and the daemon. The pager has a copy in `pi-acp-lib/src/extensions/progress.rs`, because only its backend modules may use the `zycode_*` crates (gate `agent_crates`); the tests of both copies use the same values. `PROGRESS_META` in `events.py`. The VS Code extension reads it in `vscode/src/core/tool-progress.ts`, the desktop app in `apps/zycode-app/src/ade/toolProgress.ts`; both write the same summary line as `ToolProgress::summary`.
- **Sent by.** Python agent: `details["progress"]` of the results of `task_tool.py` and `swarm.py` (`Board.progress`), put in `_meta` by `_progress_meta` in `events.py`. Rust agent (`pi-rust`): `details["progress"]` of `task.rs` and `swarm.rs` (`Board::progress`), put in `_meta` by `progress_meta` in `crates/zycode-acp/src/projection.rs`.
- **Read by.** The pager (`carry_progress_meta` and `tool_call_to_block` in `acp/tracker.rs`; `OtherToolCallBlock::set_progress` draws the summary on the collapsed line and the rows under the title; with `zypi attach`, `backend/daemon_map.rs` turns the daemon's `ToolProgress` event back into the key). The VS Code extension (`ToolCallStore.apply` keeps it in `ToolCallView.progress`; the webview draws `.tool-progress`). `zycode-daemon` (`engine.rs`: the event `SessionEventKind::ToolProgress`, kept in `ToolCallRecord.progress` of the snapshot), and through it the desktop app (`ToolCallCard`). `zycode-ahp` (`on_tool_progress` in `projection.rs`, since 2026-12-22): the Agents window shows the summary and the rows before the text lines of the running call.
- **Tests.** `test_acp_agent.py` (`test_project_event_sends_a_sub_agent_tools_card_in_meta`), `test_steer_and_btw.py` (the capability), `test_task_tool.py` and `test_swarm.py` (`test_each_update_and_the_result_carry_the_board_card`), `crates/zycode-acp/tests/multi_agent.rs` (a task and a swarm over stdio), `projection::tests::a_sub_agent_tools_progress_goes_out_in_meta`, `stdio_tools.rs` (the capability), `zycode-protocol` `progress::tests`, `zycode-daemon` (`a_progress_card_in_meta_goes_out_as_a_tool_progress_event`, `the_last_progress_card_of_a_call_is_on_its_record`), `vscode/test/tool-progress.test.ts`, `tool-calls.test.ts` and `webview.test.ts`, `apps/zycode-app/Optimizations.test.tsx`, and the pager's `other.rs` `progress_tests` and `tracker` tests.
- **Status.** In use. Rule 1: ACP v1 has no structured progress of a tool call (`content` is text, diff or terminal). Rule 4: one type in `zycode-protocol`, next to X12. Rule 5: announced in `initialize`; a client that does not know the key shows the text as before.

### X15. `_meta["pi/blocks"]` (structured result blocks)

- **Capability.** Announced by the agent in the `initialize` response: `_meta["pi/capabilities"]["blocks"] = ["facts", "table"]`, the kinds that the agent can send. The client sends nothing for it.
- **Wire.** A key in the `_meta` of a `tool_call_update`, agent to client. The value is a list of blocks in order, each an object with a `kind`. `{"kind": "facts", "title"?: string, "items": [{"label": string, "value": string}]}`: at most 12 items. `{"kind": "table", "title"?: string, "columns": [{"name": string, "align"?: "right"}], "rows": [[string]], "more"?: number}`: at most 50 rows, and `more` counts the others; a cell is one line of at most 80 characters. A new list replaces the last one of the call; an update with no list keeps it. A client leaves out a block of a `kind` that it does not know. The `content` text of the update stays as before, so a client that does not know the key loses nothing. The progress card keeps its own key (X14); the owner decided on 2026-12-22 that it stays as the alias of a `progress` block until a release removes it.
- **Sent by.** The final result of `task` has one `facts` block, title `Sub-agent`: `Agent`, `Model` (when known), `Tool calls` (when known), `Tokens`, `Cost` (`$0.0123`, only above 0) and `Time` (`12.3 s`). The final result of `swarm` has one `table` block, title `Board`: `Task` (`<id> <title>`), `Status`, `Worker` (`-` for none), `Time` and `Tokens` (input plus output; both right-aligned). Python agent: `details["blocks"]` of `task_tool.py` (`task_facts`) and `swarm.py` (`SwarmRun.table`), put in `_meta` by `_progress_meta` in `events.py`. Rust agent (`pi-rust`): `details["blocks"]` of `task.rs` (`task_facts`) and `swarm.rs` (`Board::table`), put in `_meta` by `progress_meta` in `crates/zycode-acp/src/projection.rs`. Both engines make the same values.
- **Type.** The key is `ACP_BLOCKS_META` and the value a list of `ResultBlock` in `crates/zycode-protocol/src/blocks.rs` (`blocks_from_meta`, `text_lines`). The pager has a copy in `pi-acp-lib/src/extensions/blocks.rs` (gate `agent_crates`); the tests of both copies use the same values. `BLOCKS_META` in `events.py`. VS Code: `vscode/src/core/tool-blocks.ts`. Desktop app: `apps/zycode-app/src/ade/resultBlocks.ts`.
- **Read by.** All clients draw the blocks in place of the X14 card. The pager (`carry_progress_meta` and `tool_call_to_block` in `acp/tracker.rs`; `OtherToolCallBlock::set_blocks` draws the text lines under the title of the open block; with `zypi attach`, `backend/daemon_map.rs` turns the daemon's `ToolBlocks` event back into the key). The VS Code extension (`ToolCallStore.apply` keeps them in `ToolCallView.blocks`; the webview draws facts as label/value rows and a table as a `<table>`, with `textContent` only). `zycode-daemon` (`engine.rs`: the event `SessionEventKind::ToolBlocks`, kept in `ToolCallRecord.blocks`), and through it the desktop app (`ToolCallCard`: facts as rows, a table as aligned lines in the code font) and the Agents window (`zycode-ahp` `projection.rs`: the text lines before the output text; it shows the X14 card the same way while the call runs).
- **Tests.** `zycode-protocol` `blocks::tests`, `pi-acp-lib` `blocks::tests`, `projection::tests::a_sub_agent_tools_progress_goes_out_in_meta` and `project_replay_sends_the_card_and_the_blocks_again`, `test_project_message_replay_sends_the_card_and_the_blocks_again`, the daemon's `replay_reconstructs_tool_cards_steered_badge_and_image_attachments`, the pager's `a_replayed_call_draws_its_result_blocks`, `crates/zycode-acp/tests/multi_agent.rs` (a task and a swarm over stdio), `stdio_tools.rs` and `test_steer_and_btw.py` (the capability), `test_acp_agent.py`, `test_task_tool.py` (`test_the_task_facts_block`), `test_swarm.py`, `zycode-daemon` (`result_blocks_in_meta_go_out_as_a_tool_blocks_event`), `zycode-ahp` (`the_progress_card_and_the_result_blocks_show_in_the_tool_text`), the pager's `other.rs` `progress_tests`, `tracker` and `daemon_map` tests, `vscode/test/tool-blocks.test.ts`, `tool-calls.test.ts` and `webview.test.ts`, `apps/zycode-app/Optimizations.test.tsx`.
- **Status.** In use. Rule 1: ACP v1 has no structured result of a tool call. Rule 4: one type in `zycode-protocol`. Rule 5: announced in `initialize` with its kinds; a client that does not know the key shows the text as before. A session that is opened again sends the card and the blocks again (owner's decision Q3, 2026-12-22): the replay of a stored tool result copies `details["progress"]` and `details["blocks"]` to its `_meta`, beside `isReplay` (`project_message_replay` in `events.py`, `project_replay` in `projection.rs`). The pager puts them on the replayed call's block, and the daemon keeps them on the replayed `ToolCallRecord`, so the desktop app shows them. The Agents window shows no tool calls in the history of a reopened chat, so it shows no blocks there.

## 4. The admission check

Each cell says how the item stands against the five rules. "Harmless" means: a client that does not know the item ignores it, and the agent works without it.

| Item | Rule 1: no standard equivalent | Rule 2: Python side and test | Rule 3: registered | Rule 4: type in `pi-acp-lib` | Rule 5: negotiated, harmless |
|------|------|------|------|------|------|
| X1 | **fails**: `session/delete` is in the schema; the SDK has no route | yes | yes | no: the pager builds the JSON in `app/effects/mod.rs` | not negotiated; harmless |
| X2 | meets: `NewSessionRequest` has no id field | yes | yes | no: the pager builds it in `app/effects/mod.rs` | not negotiated; harmless |
| X3 | meets: the responses have no `cwd` field | yes (producer) | yes | no Rust party | not negotiated; harmless |
| X4 | **fails**: the `model` config option | yes | yes | no: the pager decodes it in `app/effects/helpers.rs` | not negotiated; harmless |
| X5 | meets: `SessionNotification` has no replay field | yes | yes | no: the pager decodes it in `acp/meta.rs` | not negotiated; harmless |
| X6 | meets: with `terminal/*` the client runs the command | yes (producer) | yes | no Rust party | not negotiated (the agent ignores the capability of Zed); harmless |
| X7 | **fails**: the `mode` config option | yes | yes | no: the pager builds it in `app/effects/helpers.rs` | not negotiated; harmless |
| X8 | **fails**: `session/set_config_option` and `session/set_mode` | yes | yes | no: the pager builds it in `app/effects/helpers.rs` | not negotiated; harmless |
| X9 | meets: ACP v1 has no mid-turn steer or queue notification | yes | yes | yes (`extensions/steer.rs`) | negotiated (`_meta["pi/capabilities"]["steer"]`); harmless |
| X10 | meets: ACP v1 has no ephemeral read-only side-chat channel | yes | yes | yes (`extensions/btw.rs`) | negotiated (`_meta["pi/capabilities"]["btw"]`); harmless |
| X11 | meets: ACP has no notion of a writer of a session | yes | yes | no Rust party | announced (`_meta["pi/capabilities"]["singleWriter"]`); harmless (a readable error; replays are X5 history) |
| X12 | meets: ACP v1 has no tool-name field | yes | yes | yes (`ACP_TOOL_NAME_META` in `zycode-protocol`) | announced (`_meta["pi/capabilities"]["toolName"]`); harmless |
| X13 | meets: ACP's `usage_update` carries one total (`used`, `size`), with no parts | yes | yes | yes (`extensions/context.rs`) | announced (`_meta["pi/capabilities"]["contextBreakdown"]`); harmless (a request only the client sends) |
| X14 | meets: ACP's tool call `content` is text, a diff or a terminal, with no structured progress | yes | yes | yes (`ToolProgress` in `zycode-protocol`, the pager's copy in `pi-acp-lib/src/extensions/progress.rs`) | announced (`_meta["pi/capabilities"]["progress"]`); harmless (a client that does not know the key shows the text) |
| X15 | meets: ACP's tool call `content` is text, a diff or a terminal, with no structured result | yes | yes | yes (`ResultBlock` in `zycode-protocol`, the pager's copy in `pi-acp-lib/src/extensions/blocks.rs`) | announced (`_meta["pi/capabilities"]["blocks"]`, with the kinds); harmless (a client that does not know the key shows the text) |

Result. Four items fail rule 1 (X1, X4, X7, X8). Each of them has a decision that keeps it (section 3). Six items have a Rust party (X1, X2, X4, X5, X7, X8) and none of them has its type in `pi-acp-lib`. No item is negotiated in `initialize`: the `initialize` response of the agent has no `_meta` (plan item 1.P5). Rule 3 is met by this document. The owner decided on 2026-11-05 that rules 4 and 5 apply to new items only (section 7), so the gap in rules 4 and 5 does not change any item.

## 5. What is not in the register

The pager sends and reads more keys than the agent uses. The agent neither reads these keys nor sends them. They are not part of the contract. The plan decides each one when it comes up (ADR4: implement it, lower it, or delete its UI).

| Key | Where | State |
|-----|-------|-------|
| `initialize` request `_meta`: `clientType`, `clientVersion`; also `systemPromptOverride` and `rules` when the flags are set | pager, `acp/mod.rs` | The agent reads none. Interactive mode refuses the two flags (plan decision 8). |
| `session/new` request `_meta`: `agentProfile`, `askUserQuestion` (`false`), `modelId` | pager, `app/effects/helpers.rs` and `app/effects/mod.rs` | The agent reads none. |
| `session/prompt` request `_meta`: `screenMode` (telemetry), `promptId` | pager, `app/effects/mod.rs` | The agent reads none. |
| `session/prompt` `ContentBlock::Text._meta`: `skillTokenRanges`, `bash_command` | pager, `pi-pager-render/src/prompt_images.rs` and `app/effects/mod.rs` | The agent reads none (`content_to_pi_blocks` in `events.py` extracts `.text` only). |
| `session/prompt` `ContentBlock::Image._meta`: `pi.dev/imageDisplayNumber` | pager, `pi-pager-render/src/prompt_images.rs` | The agent reads none (`content_to_pi_blocks` in `events.py` extracts `.data` and `.mime_type` only). |
| `session/cancel` notification `_meta`: `cancelTrigger`, `rewindIfNoOutput`, `rewindIfPristine`, `promptId` | pager, `app/effects/mod.rs` | The agent reads none (`cancel` in `agent.py` takes `session_id` only). |
| `session/request_permission` response `_meta`: `command_parts`, `is_glob` (`BashCommandSelectedTerms`), `followup_message` | pager, `app/effects/mod.rs` | The agent reads none (`request_permission` in `agent.py` inspects `outcome` and `option_id` only). |
| `initialize` response `_meta`: `modelState`, `grokShell`, `availableCommands`, `cancelRewind`, `sessionRecap`, `feedbackTraceOffer` | pager decoders | The response of the agent has no `_meta`, so the pager uses its defaults. The user decided to keep the decoders (plan item 1.R5). |
| `session/update` `_meta`: `totalTokens`, `agentTimestampMs`, `streamStartMs`, `turnStartMs`, `promptId`, `eventId` | pager, `acp/meta.rs` | The agent sends none. |
| Methods and notifications with a name that starts with `x.ai/` or `_x.ai/` | pager, at the entry (`docs/DESIGN.md` section 8.3; `pi-acp-lib/src/channel.rs`) | The pager drops them. |

## 6. How to add, change or remove an item

1. Check the five rules (section 1.2). If rule 1 fails, use the standard item.
2. Put the item in this register in the same pull request as the code: a row in section 2, an entry in section 3, and a row in section 4.
3. Write the Python side with a test. If the pager is a party, write its side with a test too. `python_agent_e2e.rs` tests the wire.
4. Give a new method or notification the prefix `pi/`. Give a new `_meta` key the prefix `pi/` too, unless another client defines the key (the keys of X6 are such keys).
5. Define the Rust type once, in `pi-acp-lib`.
6. Announce the item in `initialize` with a capability key. A client that does not know the key must be able to ignore the item.
7. To change the schema of an item, change its entry in the same pull request. To remove an item, set its status to `removed` and write the date and the pull request. Do not delete its entry.

## 7. Question and facts not checked

**Question for the owner.** The owner answered on 2026-11-05 and chose the proposal. All eight items stay as they are.

| # | Question | Answer (the owner, 2026-11-05) |
|---|----------|----------|
| Q1 | Rules 4 and 5 are written for a new item. For an item that is in use, `docs/DESIGN.md` section 8.5 says: if it fails a rule, lower it, hide it or delete it. No item meets rule 5, and six items fail rule 4. Do rules 4 and 5 apply to these eight items? | No. Rules 4 and 5 apply to new items only. The eight items stay, and this register is the record of the gap (section 4). |

**Facts not checked.**

- The Rust libraries of the pager (`agent-client-protocol` 0.10.4, schema 0.11.4) were not checked for `session/delete`. If they lack it, the pager cannot send the standard request, and X1 cannot go away until they are upgraded.
- The reading of the X6 keys by Zed comes from the source of Zed, not from a run in Zed. Zed reads `exit_code` as an unsigned integer. The agent sends a negative number only if the `bash` tool reports one. That was not checked.
- It is not known whether an external client reads X3 or X4 (`vscode/` reads X3).
- Section 5 lists the keys that `zypi` sends or reads and `pi_agent_cli` ignores, as checked in the 2026-11-15 audit.
