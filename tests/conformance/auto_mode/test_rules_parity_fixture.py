"""``rules_parity.json`` holds what the Auto rules of pi-python answer now.

``crates/zycode-safety`` (the Rust port) is tested against that file. When ``auto_rules.py``
changes, this test fails until the file is made again (``python scripts/auto_rules_parity.py``),
and then the Rust test fails until the port gives the new answers.
"""

from __future__ import annotations

import importlib.util
import json
import os
import sys
import unicodedata
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[3]
SCRIPT = ROOT / "scripts" / "auto_rules_parity.py"
FIXTURE = Path(__file__).resolve().parent / "rules_parity.json"


def _load_script():
    spec = importlib.util.spec_from_file_location("_auto_rules_parity", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _made_by_this_python() -> bool:
    data = json.loads(FIXTURE.read_text(encoding="utf-8"))
    version = f"{sys.version_info.major}.{sys.version_info.minor}"
    return data["python"] == version and data["unicode"] == unicodedata.unidata_version


@pytest.mark.skipif(os.name != "posix", reason="the file holds the answers of posixpath")
@pytest.mark.skipif(
    not _made_by_this_python(),
    reason="the file holds the answers of another Python version (fnmatch, os.path, Unicode)",
)
def test_rules_parity_fixture_is_current() -> None:
    module = _load_script()
    expected = module.render(module.build())
    assert FIXTURE.read_text(encoding="utf-8") == expected, (
        "auto_rules.py answers differently now: run `python scripts/auto_rules_parity.py`, "
        "then port the change to crates/zycode-safety"
    )


def test_unicode_tables_are_current() -> None:
    """``crates/zycode-safety/src/pyuni_tables.rs`` holds the Unicode facts of this Python."""
    spec = importlib.util.spec_from_file_location(
        "_gen_pyuni_tables", ROOT / "scripts" / "gen_pyuni_tables.py"
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    current = module.OUT.read_text(encoding="utf-8")
    if f'UNICODE_VERSION: &str = "{unicodedata.unidata_version}"' not in current:
        pytest.skip("the tables hold the Unicode data of another Python version")
    assert current == module.render(), "run `python scripts/gen_pyuni_tables.py`"


CLASSIFIER_FIXTURE = Path(__file__).resolve().parent / "classifier_parity.json"


def _classifier_fixture_made_by_this_python() -> bool:
    data = json.loads(CLASSIFIER_FIXTURE.read_text(encoding="utf-8"))
    version = f"{sys.version_info.major}.{sys.version_info.minor}"
    return data["python"] == version and data["unicode"] == unicodedata.unidata_version


@pytest.mark.skipif(
    not _classifier_fixture_made_by_this_python(),
    reason="the file holds the answers of another Python version (float repr, Unicode)",
)
def test_classifier_parity_fixture_is_current() -> None:
    """``classifier_parity.json`` holds what the model step of pi-python makes of its input
    now; ``crates/zycode-safety/tests/classifier.rs`` tests the Rust port against it."""
    spec = importlib.util.spec_from_file_location(
        "_auto_classifier_parity", ROOT / "scripts" / "auto_classifier_parity.py"
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    assert CLASSIFIER_FIXTURE.read_text(encoding="utf-8") == module.render(module.build()), (
        "auto_classifier.py answers differently now: run "
        "`python scripts/auto_classifier_parity.py`, then port the change to crates/zycode-safety"
    )
