# Review of PR 158: the open items (2026-11-30)

PR 158 brought the chat gateway (`packages/pi-chat-gateway`: Feishu, Slack, WeCom), one writer per
session file (X11, invariant 10) and the roadmap audit of 2026-11-28. An automated reviewer read it
twice:

- The first review asked for changes: 8 blocking and 33 non-blocking findings.
- The second review approved it at `7f0a7a6`, with 0 blocking findings, 21 first-round findings
  still open and 12 new ones (N1 to N12).

All blocking findings are fixed, and so are N1, N2, N3, N4, N6, N8, N9 and N12 (`1afd990`). This
file keeps what is left, so that it is not lost after the merge. **None of it blocks the gateway's
personal mode.** Numbers are those of the review comments on the PR.

Tick an item when a commit fixes it, and name the commit.

**Checked against the code on 2026-12-10** (branch `claude/chat-gateway-followups`, from `main`
at `5a89863`). Fixed on that branch: 11, 14, 18, 19 and 36. Partly done before: one test of 39
(X8 is never sent: `test_chat_always_approve.py`). Every other item was read against the code
and is still open as written, with the notes below. 27 (mutations) and 37 (a live WeCom run)
were not checked: they need a mutation run and a live tenant.

## Gateway: security and policy

- [ ] **3 (rest). The file on a machine without a credential manager.** On a server without a
      desktop session, or in a container, `credential_store = "auto"` keeps
      `<home>/chat/credentials.toml`. The agent's `read` opens it with no question. README rule 4
      says so, and `credential_store = "keyring"` refuses to start without a manager.
      Options:
      - make `keyring` the default;
      - or give the agent's file tools a protected path. That touches invariant 8.
- [ ] **N10. The credential entry has no life cycle.**
      - No command removes an entry: `credential_store.delete` has no caller. Add
        `zycode-chat credentials --remove <id>`.
      - On Windows, `keyring` may keep a copy of the previous secret under a second target name
        (code reading only).
      - `load` and `save` have no timeout. A locked Secret Service collection over SSH can hang
        `run` before it prints anything. Use a thread with a 30 s timeout.
- [x] **11. `/resume` can bind one session to two chats.** Fixed in `84e6d99`: `resume`
      refuses a session that another chat is bound to, before the binding is written; a tap
      must name a session of the list that the chat was shown last; a group's `/sessions` lists
      only the sessions that the group has used (`chat_sessions` in `state.sqlite`, since
      `b4d7dc1`; an older state file knows only the sessions bound now).
      The finding: `resume` writes the binding before it checks who uses the session. Also, `_tap_resume` does not check the session id against the
      card, and in a group `/resume` lists every session of the project. Fix all three.
- [x] **14. A group's turn card shows the full tool command.** Fixed in `d4b741f`: with
      `approvals_in_dm` (the default) a group's tool lines show the tool's name only; design
      §5.2 now says so next to §6.1 item 5. No new setting (an implementer's choice).
      The finding: the design sends group approvals to
      the owner's DM for exactly that reason. Show only the tool name in a group, or add
      `[gateway] group_tool_lines`. Also make lines 300 and 337 of the design agree.
- [x] **16. The audit log.** Fixed in `8e69f6e`: at most 10 MiB, then
      `audit.log.1` (one older file); one `ignored` line per sender and chat an hour; tool titles
      pass the redactor; the dedupe runs after `may_talk` (`/pair` is deduplicated too).
      The finding:
      - It has no size limit.
      - It writes an `ignored` line for every message of an unknown sender.
      - Tool titles (commands) are not scrubbed.
      - The event dedupe runs before `may_talk`.
- [x] **18. Pairing.** Fixed in `d3b06dd`: `/pair` is answered only in a direct chat and only
      while the platform has no owner (then only the owner hears "taken"); wrong tries count
      against the open code, and the fifth burns it. (It was DM-only already.)
      The finding:
      - `/pair` answers anyone, in any chat.
      - Five wrong codes from a stranger lock the owner out for an hour.
      - Answer `/pair` only in a DM and only while there is no owner, and count failures per code.
- [x] **19. An inherited `PI_TRUST_PROJECT_EXTENSIONS=1` removes the trust question for chat
      sessions.** Fixed in `b514f37`: dropped from the agents' environment with a warning;
      `[gateway.agent_env]` may not set it; README rule 2 says so.
      The finding: drop it from the agents' environment, or warn about it, and say so in README rule 2.
- [ ] **N7. The last-resort `defang` also changes code.** It breaks `a[0][1]`, `x<y` and
      `http://` inside code blocks and spans. It fires on common answers: a link text in
      backticks, citation links `[[1]](...)`, a URL with parentheses, reference links,
      `'title'`. Defang only the lines of the live token, never code. Let `_LINK` and `_IMAGE`
      accept those forms.
- [ ] **40 (f).** `tap` does not compare the tapper's platform with the request's. It is not
      exploitable today.

## Gateway: life cycle

- [x] **40 (a).** The approval text says the full text follows "below", but the extra cards come
      before the approval card. Fixed in `8e69f6e`: the text says "above"; the order stays, so
      the card with the buttons is the last message.
- [x] **40 (b).** If the approval card cannot be posted, the call fails closed, but neither the
      chat nor the audit log gets a line. Fixed in `8e69f6e`: the request is refused, the chat
      gets a line, and the audit log `approval_not_posted`.
- [ ] **40 (d).** A second SIGINT or SIGTERM only sets the same event, and `adapter.stop()` has no
      timeout. Add a timeout, and force an exit on the second signal.
- [x] **36. Image downloads have no size cap before the bytes are in memory.** Fixed in
      `7624957`: `download_image(max_bytes=)` and `ImageTooLarge`; Slack as asked; Feishu copies
      at most the limit and one byte (the SDK holds the whole body already); WeCom checks after
      the SDK's read, and the README says so.
      The finding:
      - Slack: check `Content-Length` and read in chunks.
      - Feishu: read at most the limit plus one byte.
      - WeCom: the SDK has no limit; document it.

## X11 (one writer per session file)

- [ ] **21. The lock fails open for every `OSError`.** Only a log line says so, and
      `singleWriter` stays `true`. Probe `<home>/sessions/.locks` at `initialize` and send the
      first fall-back as a notice.
- [ ] **23 (rest).** No test asserts `data.message`. The pager was not run with the error.
      VS Code keeps the refused message in the transcript and does not return it to the composer.
- [ ] **24. `session/cancel` does not end the wait for the lock.** A cancelled prompt ends with
      `session_in_use` after the full wait. Pass the abort signal into `Session.writing`.
- [ ] **25. The size check after an append** (`state.consumed = os.stat(...).st_size`) can swallow
      bytes that an older agent appended at that moment. Compute it from what this process wrote.
- [ ] **26. A torn last line stops all appends for good.** Only an older writer can leave one.
      After a grace period, move the tail aside and send a notice.
- [ ] **27. Mutations that no test catches:**
      - `set_config_option` not mapped to `session_in_use`;
      - `compact()` without the lock;
      - `navigate_tree()` without the lock;
      - the `newline_due` branch;
      - `set_holder(client=...)`.
- [ ] **29. Lock files.**
      - One `.lock` stays for every chat ever written.
      - `discard()` on POSIX unlinks a file that another process may hold open.
      - `JsonlSessionRepo.delete` takes no lock.
- [ ] **N5. The holder text is not typed or bounded when it is read.** (2026-12-10: the read
      is bounded to 4096 bytes, `_HOLDER_LIMIT`; the fields are still not typed or cut.) A lock file that another
      process wrote can put any type and any length into the error. Keep only a `str` client
      (printable, 64 characters), an `int` pid and a short `since`.

## Platforms

- [ ] **33. Feishu.**
      - If the long-connection thread dies (a wrong or rotated secret), the gateway only logs it.
      - Two `type = "feishu"` platforms break each other (`ws_client.loop` is a module global).
      - After a WeCom takeover, the gateway stays up with WeCom stopped, and `status` does not
        show it.
- [ ] **35 (rest). A WeCom stream change.** The new stream starts with the whole text again, so
      the text before the change shows twice. Send only the text after the change.
- [ ] **37. WeCom: check in the first live run, and name in the README:**
      - the button styles (1 to 4);
      - `compat_info`;
      - a Markdown reply and a template card on one `req_id`.
- [ ] **41 (rest).**
      - Feishu: an empty `bot_open_id` at start ignores every group mention until a restart.
      - WeCom: `_cards` and `_tapped` never shrink.
      - WeCom: `_LEADING_MENTION` removes one word only.

## Docs

- [ ] **38 (d).** `trust.py` and the design promise a shared `clients/core/trust.ts` that does
      not exist, and no test ties `trust.py` to the agent's trust prompt.
- [ ] **38 (e). The design doc.**
      - Its layout misses `commands.py`, `logs.py`, `__main__.py`, `slack.py`, `wecom.py`,
        `cardkit.py`, `kinds.py` and `credential_store.py`.
      - It still says TypeScript, vitest and 60 tests.
      - It promises an X8 test that does not exist.
- [x] **38 (f).** `texts.py` names `test_texts.py`; the test is in `test_chat_units.py`. Fixed
      in `8e69f6e`.
- [ ] **38 (g). README "Not verified" misses:** (2026-12-10: "`/resume` from two chats" is no
      longer needed, item 11 is fixed.)
      - the `set_mode` failure path;
      - `/resume` from two chats;
      - findings 5, 6, 31, 35 and 37.
- [ ] **38 (h).** Audit item RM-14 counts 6 of 23 `vscode/src/core` modules that use Node.
      `diff-store.ts`, `chat-controller.ts` and `agent-process.ts` use `Buffer` or `process` too.
- [x] **WeCom numbers.** Fixed in `8e69f6e`: the docstring and the README say 5 minutes and
      4 s, as the code does, and that the first gateway stops using WeCom after a take-over.
      The finding:
      - The docstring and README still say 9.5 minutes, 2.5 s and 10 minutes. The code says
        300 s and 4 s.
      - README says the first of two gateways "logs it". It now stops using WeCom.

## Tests

- [ ] **39 and N11. Tests still missing:** (2026-12-10: the X8 test exists,
      `test_chat_always_approve.py`; a group test now covers `users` and `approvals_in_dm` for
      the turn card and the approval in the DM, `test_chat_commands.py`, but not `approvers`.)
      - ~~X8 (`pi/yolo_mode_changed`) is never sent;~~
      - no card holds tool output;
      - a group end to end (`users`, `approvers`, `approvals_in_dm`);
      - `trust.py` pinned to the agent;
      - an agent with no `modes`;
      - the documented Slack and WeCom payloads through the SDKs' own models.
- [ ] **N11. Fixes that no failing test pins:**
      - the races of 10 (`stop_requested`) and 13 (`#project` busy check);
      - 12 (`/resume` titles), 17 (the trust notice after `/new`), 40 (c) and 40 (e);
      - 32: `make_adapter` without the SDK;
      - 34: the update intervals;
      - 41: the second Slack `auth.test`;
      - 5: a real frame through the WeCom SDK's frame handler;
      - 28: `_client_label` with a long name, a newline and U+202E.
