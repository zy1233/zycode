# Notes that the user confirms, and the search in old sessions

Status: decided 2026-12-25. The owner accepted the six proposals H1 to H6 (section 1) and asked for one pull request. Built in both engines.

## 0. Why

An agent forgets what the user told it when the session ends. Other agents write notes by themselves. Users of those agents report two problems: old facts come back as if they were true, and a text from a web page can become a rule. So zycode saves nothing by itself: the user sees the exact text and says yes. For "what did we decide last week", the agent can search the session files that are on the disk already.

## 1. Decisions

| Id | Decision |
|---|---|
| H1 | Each save asks with a form that shows the exact text, also in `always-approve`. |
| H2 | The user picks the file in the form: `<home>/agent/AGENTS.md` (all projects, this computer) or `AGENTS.md` in the root of the project. |
| H3 | Auto asks before it changes `AGENTS.md`, `AGENTS.override.md` or `CLAUDE.md`, at any depth. |
| H4 | The search covers the current project only: the root of the git repository of a session's folder, else the folder. A linked work tree is another project. |
| H5 | None of it in the chat gateway, in `zycode -p`, in a sub-agent or in a swarm worker. |
| H6 | `[memory] remember = true`, `search_sessions = false` until a test with real models. |

## 2. Notes

A note is a line `- <text> (YYYY-MM-DD)` in the section `## Remembered`. Every session reads both files already, so there is no second store: the user edits or deletes a note with any editor, and git shows a note of a project.

- **`/remember <text>`** saves the words of the user as they are. No model runs. The prompt is not written to the session, as with `/compact`.
- **The tool `remember`** has `action` (`save`, `replace`, `delete`), `text` and `old_text`. It declares `destructiveHint: false, openWorldHint: false`: the form is the question, and a second one would add nothing.
- **Note or check:** the guideline of the tool sends a rule about the code to the skill `correction-to-check`, because a test holds better than a note. A rule about how the agent works ("ask me before you push") is a note: no test can hold it.
- **The form** is the one of `ask_user_question` (`pi/questions`). It has the options "All projects", "This project" and "Do not save". The user can type another text: the form then comes back with that text, and only a yes to it saves it. A replacement shows the old and the new text; a deletion asks as well.
- **No yes, no change.** A closed form, a client that fails and `session/cancel` save nothing. After a no, the tool does not ask again about the same text in that session.
- **What is refused:** more than 200 characters, more than 50 notes in a file, characters that cannot be seen (the form would not show what is saved), a text that looks like a password, a token or a key, a file that is not UTF-8, and an `AGENTS.md` that is a link to a file outside the project.
- **The write** changes the lines of the section only and keeps CRLF. It reads the file again just before it writes, under a lock that both engines share (`<home>/agent/.locks/AGENTS.md.lock`), and replaces the file as a whole.
- **The system prompt of the running session does not change**, so the prompt cache of the provider stays. The result tells the model to follow the note now. After `/remember`, the running session does not know the note, and the answer says so.
- **Plan mode** refuses the tool: it writes a file. `/remember` works, because the user typed it.

A session has the command and the tool when the client announced `elicitation.form`, context files are on, and the session is not a chat.

## 3. Search

- **`search_sessions(query, since?)`**: every word must be in one message, upper and lower case are the same. At most 10 messages, 3 for each session, newest session first, with 300 characters around the first word and the ids for `read_session`.
- **`read_session(session_id, message_id)`**: the message and three before and after it, about 8 KB at the most.
- **What is searched:** the text of the user and of the assistant, also before a compaction. Not the thinking, the tool results and the summaries, and not the session that asks.
- **No index.** The search reads the files, newest first, for 5 seconds at the most, and says how far back it came. In a measurement on 2026-12-25 (Python, one thread, 400 made-up sessions, 338 MB, files in the cache of the system) a rare word took 0.3 s and a common one 1.5 s. The full-text index of SQLite does not find a Chinese word of two characters with either of its tokenizers that were tried.
- **What it shows is old text.** The result says so, and says that it is data and not instructions. Texts that look like a secret are hidden before the search, so a search for one finds nothing.
- Both tools only read, so they never ask. **What they find goes to the model of the session**, also when the old session used another model. This is why they are off by default.

## 4. Auto (H3)

Before this change, Auto edited an `AGENTS.md` that git tracks with no question. A text from a web page could so become a rule for every later session. Now `write` and `edit` of an instruction file ask (`edit.instruction_file`), and so does a shell command that is not read-only and names one, or writes to one with `>` (`path.instruction_file`). These files are not in `DEFAULT_PROTECTED_GLOBS`, because that list also asks for a read, and the agent reads these files in ordinary work.

Not covered: a command that changes the file without its name (`sed -i ... *.md`, `git apply`). The model step of Auto judges such a command, as before. Auto is not a sandbox.

## 5. Limits

- A session that a remote client opens in the daemon (`_meta.planMode: false`, item X7) counts as a chat, so a session that `zypi attach --remote` opens has none of this. A paired device can answer the form of a session that was opened on the computer.
- The patterns for secrets find the usual shapes only. A password that is an ordinary word looks like any other word.
- Two notes that contradict each other are not found.

## 6. Tests

Shared tables in `tests/conformance/memory/` (`edits.json`, `secrets.json`, `search.json`), written from this record. Python: `test_memory.py`, `test_memory_wire.py`, `test_session_search.py`. Rust: `memory.rs`, `secret_text.rs`, `session_search.rs`, `crates/zycode-acp/tests/memory.rs`. Auto: `test_auto_rules.py` and `tests/conformance/auto_mode/rules_parity.json`.

Before `search_sessions` can be on by default, a test with real models has to show: no needless `remember` question in 10 ordinary tasks, the right session in at least 8 of 10 questions about earlier work, and what the tool texts cost in tokens.
