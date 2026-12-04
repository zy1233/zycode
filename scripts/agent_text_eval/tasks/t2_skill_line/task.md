When a user runs a skill with `/skill:<name> [args]`, the harness stores the expanded prompt that `format_skill_invocation` (in `pi_agent_harness.skills`) makes: "Use skill `<name>`.", a "References are relative to ..." line, the text of the skill, and the user's arguments. Clients then show that whole machinery text instead of what the user typed.

Make the clients show the line that the user typed:

- Add `skill_invocation_command(text: str) -> str | None` to `pi_agent_harness.skills` (and export it from `pi_agent_harness`). For a text that `format_skill_invocation` made, it returns `/skill:<name>`, or `/skill:<name> <args>` when the user gave arguments. For any other text it returns `None`. It must read back exactly what `format_skill_invocation` writes, for every skill path (POSIX or Windows, with spaces) and for arguments with several lines.
- The title of a past chat in `session/list` (`pi_agent_cli.session_list`) uses that line instead of the expanded text.
- The replay of a user message on `session/load` (`pi_agent_cli.events.project_message_replay`) and the live projection of a steered user message (`project_steered_user_message`) show that line.
- The stored message does not change: the model still reads the full skill text.
- Add tests. Keep the change small and in the style of the code around it.

Work in this repository. You cannot ask questions; make reasonable decisions. When you are done, reply with a short summary.
