"""``ask_user_question`` (design ``docs/specs/2026-12-22-structured-questions.md``).

The tool sends one form question for 1 to 4 questions and gives the answers back as lines and
a ``facts`` block; a closed question and a client that cannot show it say so; the session has
the tool only when the client announced ``elicitation.form``; ``pi-rust`` has the same texts.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

import pytest
from acp import RequestError
from acp.schema import ClientCapabilities

from pi_agent_cli.agent import PiAcpAgent, _client_supports_form_questions
from pi_agent_cli.ask_user_question import (
    DESCRIPTION,
    GUIDELINE,
    NO_ANSWER,
    NOT_SHOWN,
    QUESTIONS_META,
    SNIPPET,
    AskParams,
    NotShownError,
    check_questions,
    create_ask_user_question_tool,
    elicitation_request,
)


def _params() -> AskParams:
    return AskParams.model_validate(
        {
            "questions": [
                {
                    "question": "Which database?",
                    "header": "Database",
                    "options": [
                        {"label": "SQLite (recommended)", "description": "One file, no server"},
                        {"label": "Postgres", "description": "Needs a server"},
                    ],
                },
                {
                    "question": "Which parts?",
                    "header": "Parts",
                    "multiSelect": True,
                    "options": [{"label": "API"}, {"label": "CLI"}, {"label": "UI"}],
                },
            ]
        }
    )


def _text(result: Any) -> str:
    block = result.content[0]
    return block["text"] if isinstance(block, dict) else block.text


def test_the_form_has_one_property_for_each_question() -> None:
    request = elicitation_request("s1", "c1", _params().questions)
    assert request["mode"] == "form"
    assert request["message"] == "The agent asks 2 questions."
    props = request["requestedSchema"]["properties"]
    assert props["q1"]["oneOf"][1] == {"const": "Postgres", "title": "Postgres"}
    assert props["q2"]["type"] == "array"
    assert len(props["q2"]["items"]["anyOf"]) == 3
    assert request["requestedSchema"]["required"] == ["q1", "q2"]
    assert request["_meta"][QUESTIONS_META][0]["options"][0]["description"] == (
        "One file, no server"
    )


def test_two_options_with_one_label_are_refused() -> None:
    params = AskParams.model_validate(
        {
            "questions": [
                {
                    "question": "Q?",
                    "header": "H",
                    "options": [{"label": "A"}, {"label": "a"}],
                }
            ]
        }
    )
    assert check_questions(params.questions) is not None
    with pytest.raises(ValueError):
        AskParams.model_validate(
            {"questions": [{"question": "Q?", "header": "H", "options": [{"label": "A"}]}]}
        )


async def test_an_answer_goes_back_as_lines_and_a_facts_block() -> None:
    sent: list[dict[str, Any]] = []

    async def elicit(request: dict[str, Any]) -> Any:
        sent.append(request)
        return {"action": "accept", "content": {"q1": "Postgres", "q2": ["API", "a TUI too"]}}

    tool = create_ask_user_question_tool("s1", elicit)
    result = await tool.execute("c1", _params())
    assert _text(result) == (
        'The user answered:\n"Which database?" = "Postgres"\n"Which parts?" = "API, a TUI too"'
    )
    assert result.details["answers"]["q2"] == ["API", "a TUI too"]
    assert result.details["blocks"][0]["items"][0] == {"label": "Database", "value": "Postgres"}
    assert sent[0]["toolCallId"] == "c1"
    assert tool.annotations == {"readOnlyHint": True}


@pytest.mark.parametrize("reply", [{"action": "decline"}, {"action": "cancel"}])
async def test_a_closed_question_says_so(reply: dict[str, Any]) -> None:
    async def elicit(request: dict[str, Any]) -> Any:
        return reply

    result = await create_ask_user_question_tool("s1", elicit).execute("c1", _params())
    assert _text(result) == NO_ANSWER


async def test_a_question_that_could_not_be_shown_says_so() -> None:
    async def elicit(request: dict[str, Any]) -> Any:
        raise NotShownError()

    result = await create_ask_user_question_tool("s1", elicit).execute("c1", _params())
    assert _text(result) == NOT_SHOWN


def test_only_a_client_with_form_questions_gets_the_tool() -> None:
    assert _client_supports_form_questions(
        ClientCapabilities.model_validate({"elicitation": {"form": {}}})
    )
    assert not _client_supports_form_questions(ClientCapabilities.model_validate({}))
    assert not _client_supports_form_questions(None)


async def test_a_client_that_does_not_know_the_method_means_not_shown() -> None:
    class _Inner:
        async def send_request(self, method: str, params: Any) -> Any:
            assert method == "elicitation/create"
            raise RequestError(-32601, "Method not found")

    class _Conn:
        _conn = _Inner()

    agent = PiAcpAgent.__new__(PiAcpAgent)
    agent._conn = _Conn()  # type: ignore[assignment]
    with pytest.raises(NotShownError):
        await agent._elicit({"sessionId": "s1"})


def test_the_pi_rust_port_has_the_same_texts() -> None:
    rust = Path(__file__).resolve().parents[3] / "crates" / "zycode-acp" / "src" / "ask.rs"
    if not rust.is_file():
        pytest.skip("no crates folder next to this package")
    text = rust.read_text(encoding="utf-8")
    for shared in (DESCRIPTION, GUIDELINE, SNIPPET, NO_ANSWER, NOT_SHOWN):
        assert shared.replace('"', '\\"') in text, shared
