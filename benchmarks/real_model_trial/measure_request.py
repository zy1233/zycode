"""What one request of the Python engine holds, with no model and no network.

Builds a session as the agent does for a client with forms, Plan mode and X18, sends one prompt to a
fake model, and writes the system prompt and the tool definitions that the fake model got.
Run in the repository root:
  PYTHONPATH=.:packages/... python3 measure_request.py <out folder>
"""
import asyncio, importlib, json, sys, tempfile
from dataclasses import replace
from pathlib import Path

from pi_agent_cli import intelligent_ui, memory
from pi_agent_cli.config import load_config
from pi_agent_cli.factory import create_session_harness
from pi_agent_cli.plan_mode import PlanHost, PlanState
from pi_agent_cli.session_search import SessionSearch
from pi_agent_core.tests.mock_stream import mock_text_stream
from pi_agent_harness.session.jsonl_repo import JsonlSessionRepo

EXTENSIONS = ["pi_web_access", "pi_goal_x", "pi_dynamic_workflows", "pi_mcp", "pi_codemode"]


async def one(name, out, *, iui, remember, search, extensions):
    seen = []

    async def model(model, context, options=None):
        seen.append(context)
        return await mock_text_stream(model, context, options)

    with tempfile.TemporaryDirectory() as tmp:
        home, cwd = Path(tmp) / "home", Path(tmp) / "project"
        home.mkdir(), cwd.mkdir()
        config = load_config(home)
        repo = JsonlSessionRepo(home / "sessions")
        session = await repo.create({"cwd": str(cwd)})

        async def nothing(*a, **k):
            return None

        notes = memory.Memory(files=memory.MemoryFiles.of(home, str(cwd)), session_id="s", elicit=nothing)
        harness = await create_session_harness(
            session=session, cwd=cwd, config=config, stream_fn=model, home=home,
            ask_user_question=nothing,
            plan=PlanHost(state=PlanState(), enter=nothing, submit=nothing),
            memory=notes if remember else None,
            session_search=SessionSearch(directory=home / "sessions", cwd=str(cwd), session_id="s") if search else None,
            intelligent_ui_components=intelligent_ui.parse_client_cap(CAPS).components if iui else None,
            extensions=extensions,
        )
        await harness.prompt("hello")
    context = seen[0]
    tools = []
    for tool in context.tools or []:
        parameters = tool.parameters
        schema = parameters if isinstance(parameters, dict) else parameters.model_json_schema()
        tools.append({"type": "function", "function": {"name": tool.name, "description": tool.description, "parameters": schema}})
    (out / f"{name}.json").write_text(json.dumps({"system": context.system_prompt, "tools": tools}, ensure_ascii=False, indent=1))
    print(name, "system chars", len(context.system_prompt), "tools", len(tools), "chars", len(json.dumps(tools)))


class CAPS:
    field_meta = {"pi/capabilities": {"intelligentUi": {"version": 1, "components": list(json.loads(
        (Path(intelligent_ui.__file__).parent / "data" / "iui-catalog-v1.json").read_text())["components"])}}}


async def main():
    out = Path(sys.argv[1]); out.mkdir(parents=True, exist_ok=True)
    extensions = []
    for name in EXTENSIONS:
        try:
            extensions.append(importlib.import_module(name).activate)
        except Exception as error:
            print("no", name, repr(error)[:120])
    for name, flags in {
        "base": dict(iui=False, remember=False, search=False),
        "remember": dict(iui=False, remember=True, search=False),
        "remember_search": dict(iui=False, remember=True, search=True),
        "iui": dict(iui=True, remember=True, search=False),
        "all": dict(iui=True, remember=True, search=True),
    }.items():
        await one(name, out, extensions=extensions, **flags)


asyncio.run(main())
