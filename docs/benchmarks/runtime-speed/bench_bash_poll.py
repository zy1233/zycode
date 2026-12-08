"""How much of a short bash call was the fixed 20 ms exit poll?

Times the bash tool on short commands as it is (the exit poll starts at 1 ms and doubles to
20 ms), then with the fixed 20 ms poll that the tool used before (a patched
``_exit_poll_delays`` inside the bash module only), and the same command without the tool.
"""

from __future__ import annotations

import asyncio
import itertools
import subprocess
import tempfile
import time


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

    backoff = bash_mod._exit_poll_delays
    for cmd in ("echo hi", "git --version", "python3 -c pass"):
        native = float("inf")
        for _ in range(15):
            t0 = time.perf_counter()
            subprocess.run(["bash", "-c", cmd], capture_output=True)
            native = min(native, time.perf_counter() - t0)
        as_is = await best_of(lambda c=cmd: call(c))
        bash_mod._exit_poll_delays = lambda: itertools.repeat(0.02)
        try:
            fixed = await best_of(lambda c=cmd: call(c))
        finally:
            bash_mod._exit_poll_delays = backoff
        print(
            f"{cmd!r:22} native {native * 1000:6.1f} ms | tool, fixed 20 ms poll {fixed:6.1f} ms"
            f" | tool as is (backoff poll) {as_is:6.1f} ms"
        )


asyncio.run(main())
