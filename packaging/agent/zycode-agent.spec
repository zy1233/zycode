# PyInstaller spec of the frozen agent (one-dir). Run by ``packaging/agent/build.py``, which
# freezes the workflow script process first and names its folder in ZYCODE_CHILD_DIR.
#
# Using --onedir instead of --onefile eliminates per-launch decompression to /tmp/_MEI* and
# repeated macOS Gatekeeper / Windows Defender scans of extracted binaries on every invocation.
#
# Only the OpenAI-format provider is put in. The others (``langchain_anthropic``,
# ``langchain_deepseek``) are left out on purpose: a frozen build says so when one of them is
# chosen (``pi_agent_core.adapters.langchain_stream``).
import os
import sys

from PyInstaller.utils.hooks import collect_data_files, collect_submodules, copy_metadata

CHILD_DIR = os.environ["ZYCODE_CHILD_DIR"]

OUR_PACKAGES = [
    "pi_agent_core",
    "pi_agent_harness",
    "pi_agent_cli",
    "pi_web_access",
    "pi_goal_x",
    "pi_dynamic_workflows",
    "pi_mcp",
    "pi_codemode",
    "pi_computer_use",
]
# Distributions whose entry points (group ``pi_agent.extensions``) and versions are read at run
# time through ``importlib.metadata``: the metadata has to be in the bundle.
OUR_DISTRIBUTIONS = [
    "pi-agent-core-lc",
    "pi-agent-harness-lc",
    "pi-agent-cli-lc",
    "pi-web-access-py",
    "pi-goal-x-py",
    "pi-dynamic-workflows-py",
    "pi-mcp-py",
    "pi-codemode-py",
    "pi-computer-use-py",
]
# Packages that load part of themselves by name, so the analysis does not see it.
BY_NAME = ["langchain_openai", "langchain_core", "tiktoken_ext", "acp"]

hiddenimports = []
for package in [*OUR_PACKAGES, *BY_NAME]:
    hiddenimports += collect_submodules(
        package, filter=lambda name: ".tests.test_" not in name and not name.endswith(".conftest")
    )

datas = [(CHILD_DIR, "pi_agent_core/sandbox/frozen-child")]
for package in ("pi_dynamic_workflows", "pi_agent_cli", "pi_agent_core", "pi_web_access", "pi_goal_x"):
    datas += collect_data_files(package)
for distribution in OUR_DISTRIBUTIONS:
    datas += copy_metadata(distribution)

a = Analysis(
    [os.path.join(SPECPATH, "entry.py")],
    hiddenimports=hiddenimports,
    datas=datas,
    excludes=["langchain_anthropic", "langchain_deepseek", "pytest", "tkinter"],
    noarchive=False,
)
pyz = PYZ(a.pure)
exe = EXE(
    pyz,
    a.scripts,
    [],
    exclude_binaries=True,
    name="zycode-agent",
    debug=False,
    bootloader_ignore_signals=False,
    strip=sys.platform.startswith("linux"),
    upx=False,
    console=True,
)
coll = COLLECT(
    exe,
    a.binaries,
    a.datas,
    # Linux only: the shared objects of the wheels and of python.org's libpython carry their
    # debug information and symbol tables (76.8 % of libpython, 91 % of each zstandard module in
    # the v1.2.0 build; audit RM-16). `strip` keeps `.dynsym`, which is what loading needs.
    # Off on macOS (PyInstaller signs the binaries there, and they hold no DWARF; it lives in
    # dSYM bundles) and on Windows (PE files keep their debug information in .pdb files that
    # wheels do not ship).
    strip=sys.platform.startswith("linux"),
    upx=False,
    name="zycode-agent",
    contents_directory="_internal",
)
