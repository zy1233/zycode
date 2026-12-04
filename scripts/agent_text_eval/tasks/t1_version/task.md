Add a `--version` flag to the agent program (`python -m pi_agent_cli`, package `pi-agent-cli`).

- `python -m pi_agent_cli --version` prints one line, `<name> <version>`, and exits with status 0.
- The name and the version must be the same values that the agent reports as `agentInfo` in the ACP `initialize` response, so the two can never differ.
- The flag must work on a machine where the agent is not set up or is set up wrongly: it must not read the configuration (`agent.toml`) or `local.env`, must not start the first-run setup, must not create or change anything in the agent's home folder, and must not open a network connection.
- `--version` cannot be combined with a prompt (`-p`) or with `--setup`: argparse refuses it (exit status 2).
- Add tests. Keep the change small and in the style of the code around it.

Work in this repository. You cannot ask questions; make reasonable decisions. When you are done, reply with a short summary.
