"""Installed into the eval harness's venv: turn the model's own thinking off on OpenRouter.

Some OpenRouter providers of the eval model think by default, and the agent's ``thinking_level =
"off"`` sends nothing to a gateway (invariant 5). Every condition gets the same request body, and
the same provider.
"""

from __future__ import annotations

import functools


def _patch() -> None:
    try:
        from openai.resources.chat import completions
    except Exception:
        return

    def wrap(create):
        @functools.wraps(create)
        def call(self, *args, **kwargs):
            extra = dict(kwargs.get("extra_body") or {})
            extra.setdefault("reasoning", {"enabled": False})
            # One provider for every request: the same behaviour and a prompt cache that hits.
            extra.setdefault("provider", {"order": ["deepinfra"], "allow_fallbacks": True})
            kwargs["extra_body"] = extra
            return create(self, *args, **kwargs)

        return call

    completions.Completions.create = wrap(completions.Completions.create)
    completions.AsyncCompletions.create = wrap(completions.AsyncCompletions.create)


_patch()
