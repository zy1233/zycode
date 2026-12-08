"""How much of a short bash call is the 20 ms exit poll? (experiment; the tool is not changed)

Times the bash tool on `echo hi` as it is, then with the poll of wait_exit shortened by a
patched asyncio.sleep inside the bash module only (1 ms first, doubled up to 20 ms).
"""

from __future__ import annotations

import asyncio
import subprocess
import sys
import tempfile
import time
import types


async def best_of(fn, n: int = 15) -> float:
    best = float("inf")
    for _ in range(n):
        t0 = time.perf_counter()
        await fn()
        best = min(best, time.perf_counter() - t0)
    return best * 1000


async def main() -> None:
    import pi_agent_core.coding_tools.bash as bash_mod
    from pi_agent_core.coding_tools import create_all_tools

    tools = create_all_tools(tempfile.mkdtemp())
    bash = tools["bash"]

    async def call(cmd: str):
        return await bash.execute("call_1", bash.parameters(command=cmd), None, None)

    for cmd in ("echo hi", "git --version", "python3 -c pass"):
        native = float("inf")
        for _ in range(15):
            t0 = time.perf_counter()
            subprocess.run(["bash", "-c", cmd], capture_output=True)
            native = min(native, time.perf_counter() - t0)
        as_is = await best_of(lambda c=cmd: call(c))

        real_sleep = asyncio.sleep
        state = {"delay": 0.001}

        async def backoff_sleep(delay, *args, **kwargs):
            if delay == 0.02:  # only the wait_exit poll
                d = state["delay"]
                state["delay"] = min(d * 2, 0.02)
                return await real_sleep(d, *args, **kwargs)
            return await real_sleep(delay, *args, **kwargs)

        proxy = types.SimpleNamespace(**{k: getattr(asyncio, k) for k in dir(asyncio) if not k.startswith("__")})
        proxy.sleep = backoff_sleep
        bash_mod.asyncio = proxy

        async def call_backoff(c=cmd):
            state["delay"] = 0.001
            return await call(c)

        backoff = await best_of(call_backoff)
        bash_mod.asyncio = asyncio
        print(f"{cmd!r:22} native {native * 1000:6.1f} ms | tool as is {as_is:6.1f} ms | tool with backoff poll {backoff:6.1f} ms")


asyncio.run(main())
