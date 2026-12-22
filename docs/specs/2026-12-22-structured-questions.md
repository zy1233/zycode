# Structured questions: the `ask_user_question` tool

Status: decided 2026-12-22. Item D of the Intelligent UI research (artifact NWzZYx4YbpTGMAQPEKUVn6). The owner accepted the four proposals of section 7.

## 0. Why

Today the model asks the user a question in plain text, and the user types the answer. A question with options (which of two designs, which file, yes or no) is faster to answer with a tap or a key. It also gives the model a clean answer that it does not have to parse.

## 1. What exists now (code on main 4577073, not run)

| Part | State |
|---|---|
| Both engines | No tool that asks the user. Only the permission question (`session/request_permission`). |
| ACP | The schema crate that the repository pins (0.11.4, feature `unstable`) has `session/elicitation`: the agent sends a form (an object schema with string, enum, multi-select, number and boolean fields), the client answers `accept` with the values, `decline` or `cancel`. The client announces `clientCapabilities.elicitation.form`. Not part of the stable spec yet. The Python SDK (`acp`) has `create_elicitation`. |
| `zypi` | The question view (`views/question_view.rs`) is complete: 1 to several questions in tabs, options with a description, multi-select, an "Other" line for free text. It is used only for local questions (`/new` in a worktree, a model that needs a new session). Its link to the agent was removed with the Grok code: the pager answers every request from the agent that is not a permission question with "method not found". |
| VS Code extension | Only the permission card. |
| Desktop app (daemon) | Only the approval card (`PendingApproval`). |
| Agents window (AHP) | AHP has `chat/inputRequested`: a carousel of questions (text, single choice, multiple choice) that VS Code draws. |

## 2. The tool

`ask_user_question(questions)`, as in Claude Code:

- `questions`: 1 to 4 items. Each item has `question` (the full question), `header` (a label of at most 12 characters), `options` (2 to 4 items of `label` and `description`) and `multiSelect` (false by default).
- The user can always type another answer ("Other"). The tool does not offer an "Other" option itself.
- The result to the model: one line for each question, `"<question>" = "<answer>"`, with the typed text for "Other". When the user closes the question with no answer: "The user did not answer. Go on with your best judgement, or ask in plain text."
- `details` holds the questions and the answers, so a session that is opened again can show them as a `facts` block (X15).

## 3. Wire (proposal: the standard)

The engine sends ACP `session/elicitation`, form mode. Each question is one property of the schema:

- single choice: a string property with `oneOf` items `{const, title}` (title = label, and the description in the property's `description`);
- multiple choice: an array property with `items.anyOf` of the same items;
- the question text is the property's `title`, `header` goes in `_meta["pi/header"]`;
- "Other" is a client feature: a client that offers it answers with the typed text as the value. The engine accepts a value that is not one of the options as typed text.

The two ACP libraries use different method names for the same request. The Rust schema crate (0.11.4) sends `session/elicitation` and the notification `session/elicitation/complete`; the Python SDK (`agent-client-protocol` 0.12.x) sends `elicitation/create` and `elicitation/complete`, and its request can also carry `toolCallId` beside `sessionId`. The fields that this tool uses (`sessionId`, `message`, `mode: "form"`, `requestedSchema`) and the response (`action`, `content`) have the same form in both. So:

- each engine sends the method of its own library;
- every zycode client (the pager, the daemon, the VS Code extension) takes both method names, and reads `toolCallId` when it is there;
- the capability key is the same in both: `clientCapabilities.elicitation.form`.

When the spec settles on one name, the clients keep the other for one release.

The engine offers the tool only when the client announced `elicitation.form`. So Zed and other clients that do not know it never see the tool, and nothing changes for them.

## 4. Rules

- Not in a sub-agent: `task`, a `swarm` worker and the verifier do not get the tool (no user watches them).
- Not in a turn with no one to answer: `zycode -p`, a scheduled run, the chat gateway.
- No time limit: the turn waits. A cancel of the turn closes the question (`cancel`).
- The permission mode does not apply: asking changes nothing on disk. `always-approve` and Auto do not answer it for the user.

## 5. Clients

| Client | Work |
|---|---|
| `zypi`, agent in a child process | The ACP library that the pager uses (0.10) answers both method names with "method not found" before the pager sees them. So the stdio bridge (`acp/spawn.rs`) renames the request to the extension request `_pi/elicitation`, and the pager answers that with the question view (`app/acp_handler/elicitation.rs`). |
| `zypi`, in-process pi-rust (default) | `SessionClient::elicit` of the in-process backend sends the same extension request through the pump, after the events before it. |
| `zypi attach` and desktop app (daemon) | The daemon turns the request into a new pending item beside `PendingApproval` (new event `question_requested`, `answer_question` from a client), as it does for approvals. The desktop app draws a card with option buttons and a text field. |
| VS Code chat view | `acp-connection.ts` answers the request; the webview draws the options under the message. |
| Agents window | `zycode-ahp` sends `chat/inputRequested` and turns the answer into the ACP response. |

## 6. Work, in order

1. Both engines: the tool, the capability check, the rules of section 4, tests with a fake client.
2. `zypi` (both backends), with a test of the round trip.
3. Daemon and desktop app, `zypi attach`.
4. VS Code chat view and Agents window.

Steps 1 and 2 can be one PR, steps 3 and 4 a second PR.

## 7. Questions for the owner

- **Q1 Wire.** ACP `session/elicitation` (standard, but marked unstable; may change) or our own request `pi/ask_user_question` (stable for us, no other client knows it). Proposal: elicitation. **Decided: elicitation** (with both method names, section 3).
- **Q2 Shape.** As in Claude Code: 1 to 4 questions, 2 to 4 options each, multi-select, free text always possible. Proposal: yes. **Decided: yes.**
- **Q3 Where.** All four clients (the same as the result blocks), in two PRs. Proposal: yes. **Decided: yes.**
- **Q4 Model guidance.** One line in the system prompt: ask with this tool only when the choice changes what you do next; do not ask for things that you can find out yourself. Proposal: yes. **Decided: yes.**

## 8. Not checked

- How Zed and other clients behave with a form elicitation today (the tool is not offered to them, so they see nothing).
- Whether VS Code's Agents window draws `chat/inputRequested` for a host such as zycode in the user's version.
- Whether nsh has a ready control for a text field inside a card.
