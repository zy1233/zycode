"""``ask_user_question``: the model asks the user one to four questions with options.

Design ``docs/specs/2026-12-22-structured-questions.md``. The question goes to the client as an
ACP form question (``elicitation/create`` in this SDK; ``session/elicitation`` in the Rust
schema crate; a zycode client takes both). The session offers the tool only when the client
announced ``clientCapabilities.elicitation.form``, and a sub-agent never has it (its tools are
built elsewhere).

``crates/zycode-acp/src/ask.rs`` is the same tool in ``pi-rust``: the texts are the same
(``test_ask_user_question.py``).
"""

from __future__ import annotations

from collections.abc import Awaitable, Callable
from typing import Any

from pydantic import BaseModel, Field

from pi_agent_core.coding_tools._base import CodingTool
from pi_agent_core.types import AgentToolResult

NAME = "ask_user_question"
SNIPPET = "Ask the user one to four questions with options to pick from"
DESCRIPTION = (
    "Ask the user one to four questions, each with two to four options to pick from. The user "
    "can also type another answer. Use it only when the answer changes what you do next and "
    "you cannot find it yourself."
)
GUIDELINE = (
    "Use `ask_user_question` only when the user's choice changes what you do next (for example "
    "which of two designs, or which of several files) and you cannot find the answer yourself "
    "by reading files or running commands. Give each question two to four short options with a "
    'one-line description each; put the option you recommend first and add "(recommended)" to '
    "its label. Do not use it to ask for permission to run a tool: the user is asked for that "
    "already."
)
NO_ANSWER = "The user did not answer. Go on with your best judgement, or ask in plain text."
NOT_SHOWN = "The question could not be shown to the user. Ask in plain text."
QUESTIONS_META = "pi/questions"

MAX_QUESTIONS = 4
MIN_OPTIONS = 2
MAX_OPTIONS = 4
MAX_HEADER_CHARS = 12
MAX_QUESTION_CHARS = 300
MAX_LABEL_CHARS = 60
MAX_DESCRIPTION_CHARS = 200


class QuestionOption(BaseModel):
    label: str = Field(
        min_length=1,
        max_length=MAX_LABEL_CHARS,
        description="The text of the choice, one to five words.",
    )
    description: str = Field(
        default="",
        max_length=MAX_DESCRIPTION_CHARS,
        description="What the choice means or what it costs, in one line.",
    )


class Question(BaseModel):
    question: str = Field(
        min_length=1,
        max_length=MAX_QUESTION_CHARS,
        description="The complete question, ending with a question mark.",
    )
    header: str = Field(
        min_length=1,
        max_length=MAX_HEADER_CHARS,
        description=(
            'A short label for the question, at most 12 characters (for example "Database").'
        ),
    )
    options: list[QuestionOption] = Field(
        min_length=MIN_OPTIONS,
        max_length=MAX_OPTIONS,
        description=(
            'Two to four choices. Do not add an "Other" choice: the user can always type '
            "another answer."
        ),
    )
    multiSelect: bool = Field(
        default=False, description="True when the user may pick more than one choice."
    )


class AskParams(BaseModel):
    questions: list[Question] = Field(
        min_length=1, max_length=MAX_QUESTIONS, description="The questions, asked together."
    )


def check_questions(questions: list[Question]) -> str | None:
    """What is wrong with the questions beyond the schema, or ``None``: two options of one
    question with the same label, or a blank text."""
    for i, q in enumerate(questions):
        if not q.question.strip() or not q.header.strip():
            return f"questions[{i}]: `question` and `header` must not be blank"
        seen: set[str] = set()
        for option in q.options:
            key = option.label.strip().lower()
            if not key:
                return f"questions[{i}]: a label must not be blank"
            if key in seen:
                return f"questions[{i}]: two options have the label {option.label!r}"
            seen.add(key)
    return None


def key(index: int) -> str:
    """The key of a question in the form: ``q1`` to ``q4``."""
    return f"q{index + 1}"


def questions_json(questions: list[Question]) -> list[dict[str, Any]]:
    return [
        {
            "question": q.question.strip(),
            "header": q.header.strip(),
            "multiSelect": q.multiSelect,
            "options": [
                {"label": o.label.strip(), "description": o.description.strip()} for o in q.options
            ],
        }
        for q in questions
    ]


def elicitation_request(
    session_id: str, tool_call_id: str, questions: list[Question]
) -> dict[str, Any]:
    """The parameters of the form question: one property for each question (``q1`` to
    ``q4``), as ``elicitation_request`` in ``ask.rs``."""
    properties: dict[str, Any] = {}
    for i, q in enumerate(questions):
        choices = [{"const": o.label.strip(), "title": o.label.strip()} for o in q.options]
        if q.multiSelect:
            prop: dict[str, Any] = {
                "type": "array",
                "title": q.question.strip(),
                "description": q.header.strip(),
                "items": {"anyOf": choices},
            }
        else:
            prop = {
                "type": "string",
                "title": q.question.strip(),
                "description": q.header.strip(),
                "oneOf": choices,
            }
        properties[key(i)] = prop
    message = (
        questions[0].question.strip()
        if len(questions) == 1
        else f"The agent asks {len(questions)} questions."
    )
    return {
        "sessionId": session_id,
        "toolCallId": tool_call_id,
        "mode": "form",
        "message": message,
        "requestedSchema": {
            "type": "object",
            "properties": properties,
            "required": [key(i) for i in range(len(questions))],
        },
        "_meta": {QUESTIONS_META: questions_json(questions)},
    }


def parse_answer(result: Any, count: int) -> list[list[str]] | None:
    """The answers of an ``accept`` result in question order, or ``None`` for no answer. A
    value that is not one of the options is text that the user typed."""
    if not isinstance(result, dict) or result.get("action") != "accept":
        return None
    content = result.get("content") or {}
    answers: list[list[str]] = []
    for i in range(count):
        value = content.get(key(i)) if isinstance(content, dict) else None
        if isinstance(value, str):
            picked = [value]
        elif isinstance(value, list):
            picked = [v for v in value if isinstance(v, str)]
        elif isinstance(value, bool):
            picked = ["true" if value else "false"]
        elif isinstance(value, int | float):
            picked = [str(value)]
        else:
            picked = []
        answers.append([p for p in picked if p.strip()])
    return answers


def result_text(questions: list[Question], answers: list[list[str]]) -> str:
    lines = ["The user answered:"]
    for q, a in zip(questions, answers, strict=False):
        answer = ", ".join(a) if a else "(no answer)"
        lines.append(f'"{q.question.strip()}" = "{answer}"')
    return "\n".join(lines)


def answered_details(questions: list[Question], answers: list[list[str]]) -> dict[str, Any]:
    items = [
        {"label": q.header.strip(), "value": ", ".join(a) if a else "(no answer)"}
        for q, a in zip(questions, answers, strict=False)
    ]
    return {
        "questions": questions_json(questions),
        "answers": {key(i): a for i, a in enumerate(answers)},
        "blocks": [{"kind": "facts", "title": "Answers", "items": items}],
    }


class NotShownError(Exception):
    """The client could not show the question (it does not know the method)."""


Elicit = Callable[[dict[str, Any]], Awaitable[Any]]


def create_ask_user_question_tool(session_id: str, elicit: Elicit) -> CodingTool:
    """The tool for one session. *elicit* sends the parameters to the client and gives back
    its result; it raises :class:`NotShownError` when the client cannot show the question."""

    async def execute(
        tool_call_id: str, params: AskParams, signal: Any = None, on_update: Any = None
    ) -> AgentToolResult:
        problem = check_questions(params.questions)
        if problem is not None:
            raise ValueError(problem)
        questions = params.questions
        request = elicitation_request(session_id, tool_call_id, questions)
        asked = questions_json(questions)

        def text(t: str, details: dict[str, Any]) -> AgentToolResult:
            return AgentToolResult(content=[{"type": "text", "text": t}], details=details)

        try:
            result = await elicit(request)
        except NotShownError:
            return text(NOT_SHOWN, {"questions": asked, "answers": None, "error": "not shown"})
        except Exception as error:
            return text(
                f"{NOT_SHOWN} ({error})",
                {"questions": asked, "answers": None, "error": str(error)},
            )
        answers = parse_answer(result, len(questions))
        if answers is None:
            return text(NO_ANSWER, {"questions": asked, "answers": None})
        return text(result_text(questions, answers), answered_details(questions, answers))

    return CodingTool(
        name=NAME,
        description=DESCRIPTION,
        label="Ask the user",
        parameters=AskParams,
        execute_fn=execute,
        prompt_snippet=SNIPPET,
        prompt_guidelines=[GUIDELINE],
        # Asking changes nothing: no permission question, also in `ask` mode and Auto.
        annotations={"readOnlyHint": True},
    )
