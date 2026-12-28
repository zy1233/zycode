"""zycode (``pi-rust``) as an agent of the Harbor benchmark runner, for the FrontierHarness Arena.

The Arena (https://arena.frontierharness.org) compares agent programs on the same tasks with the
same model. It runs them with Harbor, on Docker or on its hosted runner. This file is one
complete module that exports ``CustomAgent``: Harbor loads it by its import path, and the hosted
runner takes it as pasted text. It needs Harbor 0.31 and nothing else of this repository::

    PYTHONPATH=scripts harbor run -d frontier-harness-eval/frontier-harness-eval-lite \\
        --agent arena_zycode_agent:CustomAgent -m PROVIDER/MODEL \\
        --ak version=1.10.0 --ak reasoning_effort=max --ak context_window=1000000 -k 4

What runs: the released ``pi-rust`` program with its default settings, as a user installs it. The
file sets only what a user must set (model, endpoint, thinking level) and
``permission = "always-approve"``, because nobody is there to answer. ``pi-rust`` speaks ACP on
stdio and has no print mode, so a short Bash client (``DRIVER``) sends it one prompt. It is Bash
and not Python, because an agent that ends its own servers with ``pkill -f python`` would end the
client too. The session asks for no Plan mode (``planMode: false``): a plan waits for a person,
and the headless mode of the Python engine has none either.

Tokens: the numbers come from the session file, not from the ACP answer. The answer of a prompt
leaves out the sub-agents (``task``, ``swarm``, ``advisor``), and it never comes when the time
limit ends the agent. The session file is written line by line in Harbor's log folder, so a trial
that ran out of time keeps the count of every finished model call. ``n_input_tokens`` includes
the cached tokens, as Harbor defines it. The model calls of a compaction are not in the session
file: ``metadata["zycode"]`` gives the number of compactions, and a trial with one or more has
``usage_complete = false``. To compare zycode with another program, count the tokens of both at one
proxy in front of the model: each program's own count leaves out other calls.
"""

from __future__ import annotations

import json
import shlex
from collections.abc import Iterable, Iterator
from pathlib import Path
from typing import Any, Literal

from harbor.agents.agent_auth_resolution import ModelConnectionSpec, require_model_api_key
from harbor.agents.capabilities import AgentCapabilities
from harbor.agents.installed.base import BaseInstalledAgent, with_prompt_template
from harbor.agents.options import InstalledAgentOptions
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext
from harbor.models.model_api_format import ModelApiFormat
from harbor.models.trajectories import (
    Agent,
    FinalMetrics,
    Metrics,
    Observation,
    ObservationResult,
    Step,
    ToolCall,
    Trajectory,
)
from pydantic import Field

RELEASES = "https://github.com/zy1233/zycode/releases/download"
INSTALL_DIR = "/opt/zycode"
PROGRAM = f"{INSTALL_DIR}/pi-rust"
# Tools whose result holds the tokens of other model calls in ``details.usage``. The messages of
# the session do not count them (rule R6 of docs/specs/2026-12-21-swarm-v1-design.md).
SUBAGENT_TOOLS = ("task", "swarm", "advisor")

# The ACP client. It reads the answers that it waits for and refuses what the agent asks: with
# no Plan mode, no forms and "always-approve", the one question left is if the project's own
# extensions may run, and the answer to that is no. `grep` drops the session updates (a tool
# result can be megabytes, and `read` takes a pipe byte by byte); the session file has them.
DRIVER = r"""#!/usr/bin/env bash
# usage: drive.sh PROGRAM HOME PROMPT_FILE LOGS   (PROMPT_FILE: the "prompt" array, as JSON)
set -u
program=$1 home=$2 prompt=$3 logs=$4
export ZYCODE_HOME=$home PI_HOME=$home
cwd=$(pwd -P)
case $cwd in *[\"\\]*) echo "zycode driver: a folder name with a quote: $cwd" >&2; exit 2;; esac
pipes=$(mktemp -d) && mkfifo "$pipes/in" "$pipes/out" || exit 2
trap 'rm -f "$pipes/in" "$pipes/out"; rmdir "$pipes"' EXIT
"$program" <"$pipes/in" >"$pipes/out" 2>"$logs/zycode-stderr.log" &
agent=$!
# In this order: a `grep` that has fd 3 too would keep the agent's stdin open at the end.
exec 4< <(grep -a --line-buffered -v '"method":"session/update"' "$pipes/out")
exec 3>"$pipes/in"

id_of() { sed -n 's/^[^{]*{[^{]*"id":\("[^"]*"\|[0-9][0-9]*\).*/\1/p' <<<"${1:0:400}"; }

answer() { # wait for the answer to request $1; it is in $line
  while IFS= read -r line <&4; do
    case ${line:0:4000} in
      *'"method":'*)
        local id; id=$(id_of "$line")
        [ -z "$id" ] || printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' \
          "$id" '{"outcome":{"outcome":"cancelled"}}' >&3;;
      *) printf '%s\n' "${line:0:4000}" >>"$logs/zycode-acp.jsonl"
        if [ "$(id_of "$line")" = "$1" ]; then
          case $line in *'"error":'*) echo "zycode driver: $line" >&2; return 1;; esac
          return 0
        fi;;
    esac
  done
  echo "zycode driver: the agent ended before it answered request $1" >&2
  tail -c 4000 "$logs/zycode-stderr.log" >&2
  return 1
}

request() { # send request $1 with method $2 and the params on stdin, and wait for the answer
  { printf '{"jsonrpc":"2.0","id":%s,"method":"%s","params":' "$1" "$2"
    tr -d '\n'
    printf '}\n'; } >&3
  answer "$1"
}

status=1
if request 1 initialize <<<'{"protocolVersion":1,"clientCapabilities":{}}' \
  && request 2 session/new <<<'{"cwd":"'"$cwd"'","mcpServers":[],"_meta":{"planMode":false}}'
then
  session=$(sed -n 's/.*"sessionId":"\([^"]*\)".*/\1/p' <<<"$line")
  request 3 session/prompt \
    < <(printf '{"sessionId":"%s","prompt":' "$session"; cat "$prompt"; printf '}') && status=0
fi
exec 3>&-
wait "$agent"
# A model that failed ends the prompt as any other prompt: the last message says it. The text goes
# to stderr, where Harbor finds the kind of the error (a rate limit is not a failed task).
last=$(find "$home/sessions" -name '*.jsonl' -exec cat {} + 2>/dev/null \
  | grep -a '"role":"assistant"' | tail -n 1)
case $last in
  *'"stopReason":"error"'*)
    echo "zycode: the model failed" >&2
    sed -n 's/.*"errorMessage":"\(\(\\.\|[^"\\]\)*\)".*/\1/p' <<<"$last" | head -c 4000 >&2
    status=1;;
esac
exit "$status"
"""


class ZycodeOptions(InstalledAgentOptions):
    reasoning_effort: Literal["off", "minimal", "low", "medium", "high", "xhigh", "max"] | None = (
        Field(default=None, description="Thinking level (thinking_level of agent.toml).")
    )
    context_window: int | None = Field(
        default=None, ge=1, description="Context window of the model, in tokens."
    )
    replay_reasoning: bool | None = Field(
        default=None, description="Send the thinking of earlier turns back to the endpoint."
    )
    supports_images: bool | None = Field(
        default=None, description="The model takes images. Unset: the agent's own default."
    )
    sha256: str | None = Field(default=None, description="Checksum of the released program.")
    program: str | None = Field(
        default=None,
        description="A local pi-rust to upload in place of a release (a build under test).",
    )
    settings: str | None = Field(
        default=None,
        description="More lines for agent.toml (tables). Say so when you publish a result.",
    )


class ZycodeAgent(BaseInstalledAgent):
    """The Rust engine of zycode, started as an ACP agent."""

    capabilities = AgentCapabilities(base_url=True, reasoning_effort=True, atif=True)
    MODEL_CONNECTION = ModelConnectionSpec(
        inject_default_base_url=True,
        base_url_destination_names={"default": None},
        supported_api_formats=[ModelApiFormat.OPENAI_CHAT_COMPLETIONS],
        default_api_format_by_provider={"default": ModelApiFormat.OPENAI_CHAT_COMPLETIONS},
    )
    options_model = ZycodeOptions
    options: ZycodeOptions

    @staticmethod
    def name() -> str:
        return "zycode"

    @classmethod
    def check_model_credentials(
        cls, connection: Any, *, kwargs: Any, env: Any, explicit_env: Any = None
    ) -> None:
        require_model_api_key(connection, cls.name())

    def get_version_command(self) -> str | None:
        return f"{PROGRAM} --version"

    def parse_version(self, stdout: str) -> str:
        return stdout.strip().split()[-1]

    async def install(self, environment: BaseEnvironment) -> None:
        await self.exec_as_root(environment, f"mkdir -p {INSTALL_DIR}")
        if self.options.program:
            await environment.upload_file(Path(self.options.program), PROGRAM)
        else:
            if not self._version:
                raise ValueError("zycode needs a version (--ak version=X.Y.Z) or a program")
            await self.ensure_system_dependencies(environment, ("curl", "ca_certificates"))
            url = f"{RELEASES}/v{self._version}/pi-rust-linux-"
            await self.exec_as_root(
                environment,
                'case "$(uname -m)" in x86_64|amd64) arch=x86_64;; *) arch=aarch64;; esac; '
                f'curl -fsSL --retry 5 -o {PROGRAM} {shlex.quote(url)}"$arch"',
            )
        if self.options.sha256:
            line = shlex.quote(f"{self.options.sha256}  {PROGRAM}")
            await self.exec_as_root(environment, f"echo {line} | sha256sum -c -")
        await self._upload_config_text(
            environment, content=DRIVER, remote_path=f"{INSTALL_DIR}/drive.sh", filename="drive.sh"
        )
        await self.exec_as_root(
            environment, f"chmod 755 {PROGRAM} {INSTALL_DIR}/drive.sh && {PROGRAM} --version"
        )

    def agent_toml(self, model: str, base_url: str, key_env: str) -> str:
        """The configuration of the run; a TOML basic string takes the escapes of JSON."""
        options = self.options
        lines = ['permission = "always-approve"']
        if options.reasoning_effort:
            lines.append(f'thinking_level = "{options.reasoning_effort}"')
        lines += ["", "[model]", 'provider = "openai"', f"id = {json.dumps(model)}"]
        lines += [f"base_url = {json.dumps(base_url)}", f"api_key_env = {json.dumps(key_env)}"]
        if options.context_window is not None:
            lines.append(f"context_window = {options.context_window}")
        for key in ("replay_reasoning", "supports_images"):
            value = getattr(options, key)
            if value is not None:
                lines.append(f"{key} = {str(value).lower()}")
        if options.settings:
            lines += ["", options.settings]
        return "\n".join(lines) + "\n"

    @with_prompt_template
    async def run(
        self, instruction: str, environment: BaseEnvironment, context: AgentContext
    ) -> None:
        if not self.model_name:
            raise ValueError("zycode needs a model name")
        _, model = self._parse_model_name(self.model_name)
        connection = self.model_connection
        base_url = connection.execution_base_url or connection.candidate_base_url
        if not base_url or not connection.api_key:
            raise ValueError("zycode needs the base URL and the API key of the model")
        logs = self.environment_logs_dir.as_posix()
        home = f"{logs}/zycode"
        key_env = "ZYCODE_ARENA_API_KEY"
        await self.exec_as_agent(environment, f"mkdir -p {shlex.quote(home)}")
        prompt = json.dumps([{"type": "text", "text": instruction}])
        for content, path in (
            (self.agent_toml(model, base_url, key_env), f"{home}/agent.toml"),
            (prompt, "/tmp/zycode-prompt.json"),
        ):
            await self._upload_config_text(
                environment, content=content, remote_path=path, filename=Path(path).name
            )
        arguments = [PROGRAM, home, "/tmp/zycode-prompt.json", logs]
        command = shlex.join(["bash", f"{INSTALL_DIR}/drive.sh", *arguments])
        await self.exec_as_agent(environment, command, env={key_env: connection.api_key})

    def populate_context_post_run(self, context: AgentContext) -> None:
        entries = list(session_entries(self.logs_dir / "zycode" / "sessions"))
        if not entries:
            return
        usage = session_usage(entries)
        context.n_input_tokens = usage["input"]
        context.n_cache_tokens = usage["cached"]
        context.n_output_tokens = usage["output"]
        context.metadata = {"zycode": usage}
        steps = trajectory_steps(entries)
        if not steps:
            return
        trajectory = Trajectory(
            schema_version="ATIF-v1.6",
            session_id=str(entries[0].get("id") or "zycode"),
            agent=Agent(
                name=self.name(), version=self.version() or "unknown", model_name=self.model_name
            ),
            steps=steps,
            final_metrics=FinalMetrics(
                total_prompt_tokens=usage["input"],
                total_completion_tokens=usage["output"],
                total_cached_tokens=usage["cached"],
                total_steps=len(steps),
            ),
        )
        (self.logs_dir / "trajectory.json").write_text(
            json.dumps(trajectory.to_json_dict(), ensure_ascii=False, indent=2), encoding="utf-8"
        )


def session_entries(folder: Path) -> Iterator[dict[str, Any]]:
    """The entries of the newest session file. A last line that was cut off is left out."""
    files = sorted(folder.rglob("*.jsonl"), key=lambda p: (p.stat().st_mtime_ns, p.name))
    if not files:
        return
    for line in files[-1].read_text(encoding="utf-8", errors="replace").splitlines():
        try:
            entry = json.loads(line)
        except ValueError:
            continue
        if isinstance(entry, dict):
            yield entry


def messages_of(entries: Iterable[dict[str, Any]]) -> Iterator[dict[str, Any]]:
    for entry in entries:
        message = entry.get("message") if entry.get("type") == "message" else None
        if isinstance(message, dict):
            yield message


def whole(value: Any) -> int:
    return value if isinstance(value, int) and not isinstance(value, bool) and value > 0 else 0


def session_usage(entries: list[dict[str, Any]]) -> dict[str, Any]:
    """The tokens of a session: its own model calls, and those of its sub-agents.

    ``input`` of a zycode usage record is the provider's prompt count, cached tokens included.
    """
    total = {"input": 0, "cached": 0, "output": 0}
    subagents = dict(total)
    calls = 0
    for message in messages_of(entries):
        if message.get("role") == "assistant":
            calls += 1
            usage, target = message.get("usage"), total
        elif message.get("toolName") in SUBAGENT_TOOLS:
            usage, target = (message.get("details") or {}).get("usage"), subagents
        else:
            continue
        for key, name in (("input", "input"), ("cached", "cacheRead"), ("output", "output")):
            target[key] += whole((usage or {}).get(name))
    compactions = sum(1 for entry in entries if entry.get("type") == "compaction")
    return {
        **{key: total[key] + subagents[key] for key in total},
        "subagents": subagents,
        "model_calls": calls,
        "compactions": compactions,
        "usage_complete": compactions == 0,
    }


def text_of(content: Any, kind: str = "text") -> str:
    if isinstance(content, str):
        return content if kind == "text" else ""
    blocks = [b for b in content or [] if isinstance(b, dict) and b.get("type") == kind]
    return "\n".join(str(b.get(kind) or "") for b in blocks)


def trajectory_steps(entries: list[dict[str, Any]]) -> list[Step]:
    """One step for each user message and each model call, with the results of its tools."""
    steps: list[Step] = []
    owner: dict[str, Step] = {}
    for message in messages_of(entries):
        role, content = message.get("role"), message.get("content")
        if role == "user":
            steps.append(Step(step_id=len(steps) + 1, source="user", message=text_of(content)))
        elif role == "assistant":
            usage = message.get("usage") or {}
            calls = [
                ToolCall(
                    tool_call_id=str(b.get("id")),
                    function_name=str(b.get("name")),
                    arguments=b["arguments"] if isinstance(b.get("arguments"), dict) else {},
                )
                for b in (content if isinstance(content, list) else [])
                if isinstance(b, dict) and b.get("type") == "toolCall"
            ]
            step = Step(
                step_id=len(steps) + 1,
                source="agent",
                message=text_of(content) or str(message.get("errorMessage") or ""),
                reasoning_content=text_of(content, "thinking") or None,
                tool_calls=calls or None,
                metrics=Metrics(
                    prompt_tokens=whole(usage.get("input")),
                    cached_tokens=whole(usage.get("cacheRead")),
                    completion_tokens=whole(usage.get("output")),
                ),
            )
            steps.append(step)
            owner.update({call.tool_call_id: step for call in calls})
        elif role == "toolResult":
            call_id = str(message.get("toolCallId"))
            found = owner.get(call_id)
            if found is None:
                continue
            result = ObservationResult(source_call_id=call_id, content=text_of(content))
            if found.observation is None:
                found.observation = Observation(results=[result])
            else:
                found.observation.results.append(result)
    return steps


CustomAgent = ZycodeAgent
