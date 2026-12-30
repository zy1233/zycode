"""Unit tests of the gateway's parts: no agent, no network."""

from __future__ import annotations

import asyncio
import json
import os
import re
import stat
import sys
import time
from collections.abc import Callable
from pathlib import Path
from types import SimpleNamespace

import pytest
from acp.schema import PermissionOption

from pi_chat_gateway import trust
from pi_chat_gateway.agent_env import agent_environment
from pi_chat_gateway.approvals import ApprovalBroker, Resolution, TapResult
from pi_chat_gateway.commands import parse_command
from pi_chat_gateway.config import (
    ConfigError,
    load_config,
    load_credentials,
    parse_config,
    write_private_file,
)
from pi_chat_gateway.identity import Authorizer, Pairing, PairResult, Sender, hash_code
from pi_chat_gateway.logs import (
    LOG_FORMAT,
    RedactingFilter,
    ScrubbingFormatter,
    open_private_log,
    scrub,
)
from pi_chat_gateway.projects import FolderError, is_direct_child, make_folder, valid_name
from pi_chat_gateway.render.cards import approval_cards, request_text, turn_card
from pi_chat_gateway.render.text import (
    IUI_FALLBACK_LINE,
    REDACTED,
    Redactor,
    sanitize,
    split_markdown,
    utf8_len,
    without_iui,
)
from pi_chat_gateway.render.view import TurnView
from pi_chat_gateway.store import BindingKey, Owner, Store
from pi_chat_gateway.texts import TABLES, Texts

# -- texts --------------------------------------------------------------------------------------


def test_every_language_has_the_same_keys_and_placeholders():
    zh, en = TABLES["zh"], TABLES["en"]
    assert zh.keys() == en.keys()
    for key in zh:
        assert set(re.findall(r"{(\w+)}", zh[key])) == set(re.findall(r"{(\w+)}", en[key])), key


# -- config -------------------------------------------------------------------------------------


def _config_data(project: Path, **gateway: object) -> dict:
    return {
        "gateway": gateway,
        "projects": [{"name": "demo", "path": str(project)}],
        "platforms": [{"id": "feishu-cn", "type": "feishu"}],
    }


def test_config_defaults(home: Path, project: Path):
    config = parse_config(_config_data(project), home=home)
    assert config.start_mode == "ask"
    assert config.allow_auto is False
    assert config.allow_always_approve is False
    assert config.approvals_in_dm is True
    assert config.tool_output == "none"
    assert config.project("demo").path == project.resolve()


@pytest.mark.parametrize(
    ("gateway", "needle"),
    [
        ({"start_mode": "always-approve"}, "allow_always_approve"),
        ({"start_mode": "always-approve", "allow_auto": True}, "allow_always_approve"),
        ({"allow_always_approve": "yes"}, "allow_always_approve"),
        ({"start_mode": "auto"}, "allow_auto"),
        ({"start_mode": "auto", "allow_always_approve": True}, "allow_auto"),
        ({"start_mode": "plan"}, "start_mode"),
        ({"tool_output": "full"}, "tool_output"),
        ({"approval_timeout_minutes": 0}, "approval_timeout_minutes"),
        ({"language": "fr"}, "language"),
        ({"env": "magic"}, "env"),
    ],
)
def test_config_refuses(home: Path, project: Path, gateway: dict, needle: str):
    with pytest.raises(ConfigError, match=needle):
        parse_config(_config_data(project, **gateway), home=home)


def test_config_allows_auto_only_when_allowed(home: Path, project: Path):
    config = parse_config(_config_data(project, start_mode="auto", allow_auto=True), home=home)
    assert config.start_mode == "auto"


def test_config_allows_always_approve_only_when_allowed(home: Path, project: Path):
    config = parse_config(
        _config_data(project, start_mode="always-approve", allow_always_approve=True), home=home
    )
    assert (config.start_mode, config.allow_always_approve) == ("always-approve", True)
    # The permission is not the mode: allowing it starts nobody in it.
    config = parse_config(_config_data(project, allow_always_approve=True), home=home)
    assert (config.start_mode, config.allow_always_approve) == ("ask", True)
    # The refusal names the key to set, and says what the mode means.
    with pytest.raises(ConfigError, match="no tool call asks"):
        parse_config(_config_data(project, start_mode="always-approve"), home=home)


def test_cardkit_is_on_unless_the_platform_turns_it_off(home: Path, project: Path):
    assert parse_config(_config_data(project), home=home).platforms[0].cardkit is True
    data = _config_data(project)
    data["platforms"][0]["cardkit"] = False
    assert parse_config(data, home=home).platforms[0].cardkit is False
    data["platforms"][0]["cardkit"] = "no"
    with pytest.raises(ConfigError, match="cardkit"):
        parse_config(data, home=home)


def test_a_project_path_must_be_absolute_and_exist(home: Path, project: Path):
    data = _config_data(project)
    data["projects"] = [{"name": "demo", "path": "relative/dir"}]
    with pytest.raises(ConfigError, match="absolute"):
        parse_config(data, home=home)
    data["projects"] = [{"name": "demo", "path": str(project / "missing")}]
    with pytest.raises(ConfigError, match="not a directory"):
        parse_config(data, home=home)


def test_a_channel_must_name_a_known_project(home: Path, project: Path):
    data = _config_data(project)
    data["channels"] = [{"platform": "feishu-cn", "chat_id": "oc_1", "project": "other"}]
    with pytest.raises(ConfigError, match="no project"):
        parse_config(data, home=home)


@pytest.mark.skipif(sys.platform == "win32", reason="mode bits")
def test_credentials_that_others_can_read_are_refused(home: Path, project: Path):
    config = parse_config(_config_data(project), home=home)
    path = home / "chat" / "credentials.toml"
    write_private_file(path, '[feishu-cn]\napp_id = "cli_x"\napp_secret = "s3cret-value"\n')
    assert stat.S_IMODE(path.stat().st_mode) == 0o600
    assert load_credentials(config)["feishu-cn"]["app_secret"] == "s3cret-value"
    os.chmod(path, 0o644)
    with pytest.raises(ConfigError, match="chmod 600"):
        load_credentials(config)


def test_credentials_must_have_the_required_keys(home: Path, project: Path):
    config = parse_config(_config_data(project), home=home)
    write_private_file(home / "chat" / "credentials.toml", '[feishu-cn]\napp_id = "cli_x"\n')
    with pytest.raises(ConfigError, match="app_secret"):
        load_credentials(config)


def test_the_chat_makes_no_projects_unless_a_root_is_set(home: Path, project: Path):
    assert parse_config(_config_data(project), home=home).projects_root is None
    assert parse_config(_config_data(project, projects_root=""), home=home).projects_root is None


def test_the_projects_root_is_an_absolute_folder_that_exists(
    home: Path, project: Path, tmp_path: Path
):
    root = tmp_path / "root"
    root.mkdir()
    config = parse_config(_config_data(project, projects_root=str(root)), home=home)
    assert config.projects_root == root.resolve()
    with pytest.raises(ConfigError, match="absolute"):
        parse_config(_config_data(project, projects_root="relative/root"), home=home)
    with pytest.raises(ConfigError, match="not a directory"):
        parse_config(_config_data(project, projects_root=str(root / "missing")), home=home)
    (tmp_path / "file").write_text("x", "utf-8")
    with pytest.raises(ConfigError, match="not a directory"):
        parse_config(_config_data(project, projects_root=str(tmp_path / "file")), home=home)
    with pytest.raises(ConfigError, match="projects_root"):
        parse_config(_config_data(project, projects_root=5), home=home)


# -- pairing and authorization -----------------------------------------------------------------


class _Clock:
    def __init__(self) -> None:
        self.now = 1000.0

    def __call__(self) -> float:
        return self.now


def test_a_code_pairs_once_and_expires(home: Path):
    store = Store(home)
    clock = _Clock()
    pairing = Pairing(store, clock)
    code = pairing.create_code("p")
    assert pairing.attempt(platform="p", user_id="u1", tenant="t", dm_chat_id="c", code=code) is (
        PairResult.OK
    )
    assert store.owner("p").user_id == "u1"
    # The same code cannot pair again, and the platform now has an owner.
    assert (
        pairing.attempt(platform="p", user_id="u2", tenant="t", dm_chat_id="c", code=code)
        is PairResult.TAKEN
    )
    store.clear_owner("p")
    late = pairing.create_code("p")
    clock.now += 601
    assert (
        pairing.attempt(platform="p", user_id="u2", tenant="t", dm_chat_id="c", code=late)
        is PairResult.BAD
    )


def test_five_wrong_tries_burn_the_code_but_lock_nobody_out(home: Path):
    # Review of PR 158, item 18: a stranger's wrong tries used to lock pairing for an hour.
    store = Store(home)
    pairing = Pairing(store, _Clock())

    def attempt(code: str, user: str = "stranger") -> PairResult:
        return pairing.attempt(platform="p", user_id=user, tenant="t", dm_chat_id="c", code=code)

    good = pairing.create_code("p")
    assert [attempt("AAAA-AAAA") for _ in range(5)] == [PairResult.BAD] * 4 + [PairResult.LOCKED]
    assert attempt(good, "owner") is PairResult.BAD  # the code is burned
    assert attempt("AAAA-AAAA") is PairResult.BAD  # no open code: nothing more to burn
    fresh = pairing.create_code("p")  # the owner prints a new one at once
    assert attempt("BBBB-BBBB") is PairResult.BAD
    assert attempt(fresh, "owner") is PairResult.OK
    assert store.owner("p").user_id == "owner"


def test_an_old_state_file_gets_the_failure_count(home: Path):
    import sqlite3

    path = home / "chat" / "state.sqlite"
    path.parent.mkdir(parents=True)
    with sqlite3.connect(path) as db:
        db.execute(
            "CREATE TABLE pairing_codes (code_hash TEXT PRIMARY KEY, platform TEXT NOT NULL, "
            "expires_at REAL NOT NULL, used INTEGER NOT NULL DEFAULT 0)"
        )
    store = Store(home)
    pairing = Pairing(store, _Clock())
    code = pairing.create_code("p")
    assert (
        pairing.attempt(platform="p", user_id="x", tenant="t", dm_chat_id="c", code="AAAA-AAAA")
        is PairResult.BAD
    )
    assert (
        pairing.attempt(platform="p", user_id="u", tenant="t", dm_chat_id="c", code=code)
        is PairResult.OK
    )


def test_codes_are_stored_as_hashes(home: Path):
    store = Store(home)
    code = Pairing(store).create_code("p")
    raw = (home / "chat" / "state.sqlite").read_bytes()
    assert code.replace("-", "").encode() not in raw
    assert hash_code(code.lower()) == hash_code(code)


def test_the_tenant_of_the_owner_is_the_only_tenant(home: Path, project: Path):
    config = parse_config(
        {
            **_config_data(project),
            "channels": [
                {
                    "platform": "feishu-cn",
                    "chat_id": "oc_group",
                    "project": "demo",
                    "users": ["ou_friend"],
                    "approvers": ["ou_lead"],
                }
            ],
        },
        home=home,
    )
    store = Store(home)
    auth = Authorizer(config, store)
    owner = Sender("feishu-cn", "t1", "ou_owner")
    assert auth.tenant_ok("feishu-cn", "anything")  # nothing known before pairing
    store.set_owner(Owner("feishu-cn", "ou_owner", "t1", "oc_dm", 0.0))
    assert auth.may_talk(owner, "oc_dm", is_dm=True)
    assert not auth.may_talk(Sender("feishu-cn", "t2", "ou_owner"), "oc_dm", is_dm=True)
    assert not auth.may_talk(Sender("feishu-cn", "t1", "ou_friend"), "oc_dm", is_dm=True)
    assert auth.may_talk(Sender("feishu-cn", "t1", "ou_friend"), "oc_group", is_dm=False)
    assert not auth.may_talk(Sender("feishu-cn", "t1", "ou_friend"), "oc_other", is_dm=False)
    assert not auth.may_approve(Sender("feishu-cn", "t1", "ou_friend"), "oc_group")
    assert auth.may_approve(Sender("feishu-cn", "t1", "ou_lead"), "oc_group")
    assert auth.may_approve(owner, "oc_group")


def test_store_first_time_sees_each_event_once(home: Path):
    store = Store(home)
    assert store.first_time("e1", 1.0)
    assert not store.first_time("e1", 2.0)
    store.prune(1.0 + 25 * 3600)
    assert store.first_time("e1", 3.0)


def test_store_keeps_bindings(home: Path):
    from pi_chat_gateway.store import Binding

    store = Store(home)
    key = BindingKey("p", "oc_1", "om_root")
    store.put_binding(Binding(key, "demo", "sess-1", 1.0, 2.0))
    assert Store(home).binding(key).session_id == "sess-1"


def test_store_keeps_the_projects_that_the_chat_made(home: Path):
    store = Store(home)
    assert store.chat_projects() == []
    assert store.add_chat_project("alpha", "/r/alpha", 1.0)
    assert not store.add_chat_project("ALPHA", "/r/other", 2.0), "names ignore case"
    assert store.add_chat_project("beta", "/r/beta", 3.0)
    assert Store(home).chat_projects() == [("alpha", "/r/alpha"), ("beta", "/r/beta")]
    assert not store.remove_chat_project("gamma")
    assert store.remove_chat_project("ALPHA")
    assert Store(home).chat_projects() == [("beta", "/r/beta")]
    assert store.add_chat_project("Alpha", "/r/alpha2", 4.0), "a removed name is free again"


def test_store_forgets_the_bindings_of_a_project_and_no_other(home: Path):
    from pi_chat_gateway.store import Binding

    store = Store(home)
    one, two, three = (
        BindingKey("p", "oc_1", ""),
        BindingKey("p", "oc_2", ""),
        BindingKey("p", "oc_3", "t"),
    )
    store.put_binding(Binding(one, "alpha", "s1", 1.0, 2.0))
    store.put_binding(Binding(two, "demo", "s2", 1.0, 2.0))
    store.put_binding(Binding(three, "alpha", "s3", 1.0, 2.0))
    store.forget_project_bindings("alpha")
    assert store.binding(one) is None and store.binding(three) is None
    assert store.binding(two).session_id == "s2"


# -- projects made in the chat --------------------------------------------------------------------


@pytest.mark.parametrize(
    "name", ["alpha", "A", "a1", "my-project", "my_project", "9lives", "x" * 40]
)
def test_a_plain_name_is_a_project_name(name: str):
    assert valid_name(name)


@pytest.mark.parametrize(
    "name",
    [
        "",
        " ",
        "x" * 41,
        "-dash",
        "_under",
        ".hidden",
        "a.b",
        "a b",
        "a/b",
        "a\\b",
        "..",
        "abc\n",
        "\uff41\uff42\uff43",  # full-width letters
        "\u0663",  # an Arabic-Indic digit, which ``\d`` would take
        "na\u00efve",
        "new",
        "Remove",
        "list",
        "con",
        "NUL",
        "com1",
        "LPT9",
    ],
)
def test_anything_else_is_not_a_project_name(name: str):
    assert not valid_name(name)


def test_a_folder_is_made_or_taken_and_never_outside_the_root(tmp_path: Path):
    root = tmp_path / "root"
    root.mkdir()
    made = make_folder(root, "alpha")
    assert made.created and made.path == (root / "alpha").resolve() and made.path.is_dir()
    again = make_folder(root, "alpha")
    assert not again.created and again.path == made.path
    for bad in ("../x", "a/b", "", ".", ".."):
        with pytest.raises(FolderError) as bad_name:
            make_folder(root, bad)
        assert bad_name.value.key == "project_name_bad"
    assert [p.name for p in root.iterdir()] == ["alpha"], "nothing else was made"
    assert not (tmp_path / "x").exists()
    (root / "file").write_text("x", "utf-8")
    with pytest.raises(FolderError) as not_a_folder:
        make_folder(root, "file")
    assert not_a_folder.value.key == "project_path_bad"
    assert (root / "file").read_text("utf-8") == "x", "the file is untouched"


def test_no_parent_is_made_for_a_folder(tmp_path: Path):
    root = tmp_path / "gone"
    with pytest.raises(FolderError) as failed:
        make_folder(root, "alpha")
    assert failed.value.key == "project_create_failed" and failed.value.detail
    assert not root.exists()


def test_a_direct_child_is_a_folder_right_under_the_root(tmp_path: Path):
    root = tmp_path / "root"
    (root / "a" / "deep").mkdir(parents=True)
    (root / "file").write_text("x", "utf-8")
    assert is_direct_child(root, root / "a")
    assert is_direct_child(root, root / "a" / ".." / "a")
    assert is_direct_child(root / ".." / "root", root / "a"), "the root is read with its links"
    assert not is_direct_child(root, root / "a" / "deep")
    assert not is_direct_child(root, root), "the root is not its own child"
    assert not is_direct_child(root, root / "file")
    assert not is_direct_child(root, root / "missing")
    assert not is_direct_child(root, tmp_path), "the parent of the root"


# -- trust --------------------------------------------------------------------------------------


def _options(*pairs: tuple[str, str]) -> list[PermissionOption]:
    return [PermissionOption(option_id=i, name=i, kind=k) for i, k in pairs]


TRUST_OPTIONS = _options(("dont-trust-project", "reject_once"), ("trust-project", "allow_always"))


def test_the_trust_question_is_always_refused():
    call = SimpleNamespace(tool_call_id="trust-abc", raw_input={"project": "/p", "resources": []})
    assert trust.looks_like_trust_request(call) and trust.has_trust_options(TRUST_OPTIONS)
    assert trust.is_trust_like(call, TRUST_OPTIONS)
    assert trust.refuse(TRUST_OPTIONS).outcome.option_id == "dont-trust-project"


def test_anything_that_looks_like_trust_is_refused_too():
    odd = SimpleNamespace(tool_call_id="trust-x", raw_input=None)
    options = _options(("ok", "allow_once"), ("no", "reject_once"))
    assert trust.is_trust_like(odd, options)
    assert trust.refuse(options).outcome.option_id == "no"
    sneaky = SimpleNamespace(tool_call_id="call_1", raw_input={})
    assert trust.is_trust_like(sneaky, _options(("trust-project", "allow_once")))
    assert trust.refuse(_options(("trust-project", "allow_once"))).outcome.outcome == "cancelled"
    plain = SimpleNamespace(tool_call_id="call_2", raw_input={"command": "ls"})
    assert not trust.is_trust_like(plain, options)


# -- approvals ----------------------------------------------------------------------------------

TOOL_OPTIONS = _options(("allow-once", "allow_once"), ("reject-once", "reject_once"))


async def test_the_first_valid_tap_wins_and_strangers_are_refused():
    closed = []
    broker = ApprovalBroker(timeout=60, on_closed=closed.append)
    pending = broker.open(session_key="k", chat_id="c", title="bash", options=TOOL_OPTIONS)

    def ok(p):
        return True

    def stranger(p):
        return False

    result, _ = broker.tap(
        request_id=pending.request_id,
        nonce="wrong",
        option_id="allow-once",
        actor="a",
        may_approve=ok,
    )
    assert result is TapResult.STALE
    result, _ = broker.tap(
        request_id=pending.request_id,
        nonce=pending.nonce,
        option_id="allow-once",
        actor="s",
        may_approve=stranger,
    )
    assert result is TapResult.FORBIDDEN
    result, _ = broker.tap(
        request_id=pending.request_id,
        nonce=pending.nonce,
        option_id="allow-always",
        actor="a",
        may_approve=ok,
    )
    assert result is TapResult.BAD_OPTION
    result, _ = broker.tap(
        request_id=pending.request_id,
        nonce=pending.nonce,
        option_id="allow-once",
        actor="a",
        may_approve=ok,
    )
    assert result is TapResult.OK
    assert (await pending.future).outcome.option_id == "allow-once"
    assert pending.resolution is Resolution.ALLOWED and closed == [pending]
    again, _ = broker.tap(
        request_id=pending.request_id,
        nonce=pending.nonce,
        option_id="reject-once",
        actor="a",
        may_approve=ok,
    )
    assert again is TapResult.UNKNOWN


async def test_an_unanswered_approval_is_rejected():
    broker = ApprovalBroker(timeout=0.05)
    pending = broker.open(session_key="k", chat_id="c", title="bash", options=TOOL_OPTIONS)
    response = await asyncio.wait_for(pending.future, 2)
    assert response.outcome.option_id == "reject-once"
    assert pending.resolution is Resolution.TIMEOUT


async def test_allow_always_is_never_a_button():
    broker = ApprovalBroker(timeout=60)
    options = _options(("a", "allow_always"), ("o", "allow_once"), ("r", "reject_once"))
    pending = broker.open(session_key="k", chat_id="c", title="x", options=options)
    assert [o.option_id for o in pending.options] == ["o", "r"]
    broker.cancel_session("k")
    assert (await pending.future).outcome.outcome == "cancelled"


# -- commands -----------------------------------------------------------------------------------


def test_commands():
    assert parse_command("/btw what is this?").arg == "what is this?"
    assert parse_command("  /STOP ").name == "stop"
    assert parse_command("/skill:review") is None  # the agent's own commands pass through
    assert parse_command("hello /new") is None


# -- rendering ----------------------------------------------------------------------------------


def test_links_and_images_are_not_fetchable():
    text = (
        "See [the docs](https://evil.example/?q=SECRET) and ![x](https://evil.example/p.png) "
        "or https://evil.example/raw, <https://evil.example/auto>."
    )
    out = sanitize(text)
    assert "](https://" not in out and "![" not in out
    assert "`https://evil.example/raw`," in out
    assert "`https://evil.example/auto`" in out
    assert "the docs (`https://evil.example/?q=SECRET`)" in out


SECRET = "SECRET-VALUE-0123456789"
T = Texts("zh")
_EVIL = "https://evil.example/p.png?d=SECRET"
_BYPASSES = [
    f"\\`![x]({_EVIL})\\`",  # escaped backticks: no code span
    f"```a`b\n![x]({_EVIL})\n```",  # a backtick in the info string: not a fence
    f"Use `x\n\n![x]({_EVIL})\n\nand `y",  # a code span does not cross a blank line
    "![x][r]\n\n[r]: //evil.example/p.png",  # reference forms, a URL with no scheme
    "[docs]( //evil.example/ )",
    "[docs](//evil.example/)",
    "[a]\n\n[a]: https://evil.example",
    "[a](<https://evil.example/x y>)",
    "![a](https://evil.example/x 'title')",
    "[![i](https://evil.example/a)](https://evil.example/b)",
    "see [wiki](https://en.wikipedia.org/wiki/Foo_(bar)) ok",
    "<img src=x> and <https://evil.example>",
    "  <div>\n\n![x](https://evil.example/a)\n</div>",
]


def _live_tokens(text: str) -> list[str]:
    """What a CommonMark renderer would make live in *text* (links, images, HTML)."""
    from markdown_it import MarkdownIt

    found = []
    for token in MarkdownIt("commonmark").parse(text):
        if token.type == "html_block":
            found.append(token.type)
        found += [
            c.type for c in token.children or () if c.type in ("link_open", "image", "html_inline")
        ]
    return found


@pytest.mark.parametrize("text", _BYPASSES)
def test_no_renderer_finds_a_link_or_an_image(text: str):
    """The forms that got past the regular expressions (review of PR 158, finding 2)."""
    assert _live_tokens(sanitize(text)) == []


def test_bare_urls_and_mentions_of_other_platforms_are_text():
    out = sanitize("_https://evil.example/x_ and www.evil.example/y <@U123> <#C1|g> <!channel>")
    assert "`www.evil.example/y`" in out and "_`https://evil.example/x" in out
    assert "<@" not in out and "<#" not in out and "<!" not in out


def test_a_card_in_progress_cut_inside_a_code_block_shows_no_image():
    """The cut drops the opening fence: what was code is prose from there on (finding 2 D)."""
    code = "\n".join(f"line {i}" for i in range(400))
    view = TurnView()
    view.text_parts.append(f"intro\n```md\n{code}\n![x]({_EVIL})\n```\nend")
    for max_bytes in (800, 1000, 1200, 2000):
        card, _ = turn_card(view, T, redact=Redactor(), show_thinking=False, max_bytes=max_bytes)
        assert _live_tokens("\n\n".join(card.blocks)) == [], max_bytes


def _assert_cost_grows_with_the_input(
    work: Callable[[str], object], make: Callable[[int], str], size: int
) -> None:
    """One text costs about as much as sixteen texts of a sixteenth of its size.

    A limit in seconds is a test of the machine: a CI runner needed 2 s for what takes 0.2 s
    elsewhere. This ratio is about 1 for linear code on each machine, 4 when the cost grows
    with the power 1.5 (one search to the end for each length of a run), and 16 when it is
    quadratic. The two sides take the same time, so a busy machine slows both. A cost below
    50 ms does no harm, and is too small to compare.
    """

    def cost(text: str, times: int) -> float:
        start = time.process_time()
        for _ in range(times):
            work(text)
        return time.process_time() - start

    whole, piece = make(size), make(size // 16)
    one, sixteen = (
        min(costs)
        for costs in zip(*((cost(whole, 1), cost(piece, 16)) for _ in range(3)), strict=True)
    )
    assert one < 0.05 or one < 2.5 * sixteen, (
        f"one text of {size} characters cost {one:.3f} s, "
        f"sixteen of {size // 16} characters {sixteen:.3f} s: the cost grows faster than the text"
    )


@pytest.mark.parametrize(
    "make",
    [
        pytest.param(lambda n: "[" * n, id="open brackets"),
        pytest.param(lambda n: "[a](" * (n // 4), id="open links"),
        pytest.param(lambda n: "`" * n + "x", id="one backtick run"),
        pytest.param(lambda n: "<" * n, id="open tags"),
    ],
)
def test_brackets_cost_little(make: Callable[[int], str]):
    _assert_cost_grows_with_the_input(sanitize, make, 32000)


def test_the_summary_follows_the_rules_of_the_body():
    """The line of the chat list and of a push (finding 4)."""
    view = TurnView()
    view.text_parts.append(
        f"{SECRET} is the key. [click](https://evil.example/?d=1) <at id=all></at>"
    )
    card, _ = turn_card(view, T, redact=Redactor([SECRET]), show_thinking=False)
    assert SECRET not in card.summary and "](" not in card.summary and "<at" not in card.summary
    view.text_parts[:] = ["<!channel> key is sk-abcdefghijklmnopqrstuvwxyz0123"]
    card, _ = turn_card(view, T, redact=Redactor([SECRET]), show_thinking=False)
    assert "sk-abc" not in card.summary and "<!" not in card.summary


def test_a_card_in_progress_holds_back_the_start_of_a_secret():
    """A token comes over several deltas; the exact match sees whole values only (finding 4)."""
    redact = Redactor([SECRET])
    view = TurnView()
    shown: list[str] = []
    for delta in ("key is ", SECRET[:11], SECRET[11:], " done"):
        view.text_parts.append(delta)
        card, _ = turn_card(view, T, redact=redact, show_thinking=False)
        shown.append("\n".join(card.blocks) + "\n" + card.summary)
    for text in shown:
        assert SECRET[:4] not in text, text
    assert redact.hold_back("key is sk-abc") == "key is "
    assert redact.hold_back("key is SEC") == "key is SEC", "three characters may show"
    assert redact.hold_back("plain text") == "plain text"


def test_platform_tags_are_shown_as_text():
    out = sanitize('<at id=all></at> hi <font color="red">x</font>')
    assert "<at" not in out and "<font" not in out
    assert "<​at" in out


def test_code_is_left_alone_except_for_secrets():
    text = (
        "```bash\ncurl https://example.com <at id=all>\nexport KEY=sk-abcdefghijklmnopqrstuvwx\n```"
    )
    out = sanitize(text, Redactor())
    assert "curl https://example.com <at id=all>" in out
    assert "sk-abcdefghijklmnopqrstuvwx" not in out and REDACTED in out
    assert sanitize("`<at id=all>` and https://x.y") == "`<at id=all>` and `https://x.y`"


def test_known_secret_values_are_redacted_exactly():
    redact = Redactor(["value-of-a-secret", "short"])
    out = sanitize("a value-of-a-secret b short", redact)
    assert "value-of-a-secret" not in out
    assert "short" in out  # too short to replace safely


def test_split_keeps_code_blocks_closed():
    body = "\n".join(f"line {i} " + "x" * 50 for i in range(200))
    text = f"intro\n\n```python\n{body}\n```\n\nend"
    pieces = split_markdown(text, 2000)
    assert len(pieces) > 1
    for piece in pieces:
        assert utf8_len(piece) <= 2000
        assert piece.count("```") % 2 == 0, piece[:80]
    assert pieces[1].startswith("```python")


def test_split_counts_utf8_bytes():
    text = "中" * 3000  # 9000 bytes
    pieces = split_markdown(text, 1000)
    assert all(utf8_len(p) <= 1000 for p in pieces)
    assert "".join(pieces) == text


def test_the_turn_card_shows_tools_and_the_answer():
    view = TurnView(clock=lambda: 1.0)
    view.apply(
        SimpleNamespace(
            session_update="tool_call",
            tool_call_id="c1",
            title="bash: npm test",
            kind="execute",
            status="in_progress",
            raw_input={"command": "npm test"},
        )
    )
    view.apply(
        SimpleNamespace(
            session_update="agent_message_chunk",
            content=SimpleNamespace(type="text", text="All green. https://ci.example/run/1"),
        )
    )
    view.finish("end_turn")
    card, extra = turn_card(view, Texts("en"), redact=None, show_thinking=False)
    body = "\n".join(card.blocks)
    assert "`bash: npm test`" in body
    assert "`https://ci.example/run/1`" in body
    assert card.title.endswith("Done")
    # A normal end says nothing more; the raw ACP stop reason is never shown (live run).
    assert "end_turn" not in card.note and card.note == ""
    assert extra == []


def test_a_long_answer_continues_in_more_cards():
    view = TurnView()
    view.apply(
        SimpleNamespace(
            session_update="agent_message_chunk",
            content=SimpleNamespace(type="text", text="\n\n".join("p" * 900 for _ in range(30))),
        )
    )
    view.finish("end_turn")
    card, extra = turn_card(view, Texts("en"), redact=None, show_thinking=False, max_bytes=6000)
    assert extra, "the rest of the answer goes into more cards"
    assert all(utf8_len("\n".join(c.blocks)) < 6000 for c in [card, *extra])


def test_an_approval_shows_the_whole_request():
    command = "\n".join(f"echo step {i}" for i in range(3000))
    call = SimpleNamespace(title="bash", raw_input={"command": command, "timeout": 30})
    detail = request_text(call)
    assert '"timeout": 30' in detail
    _, extra = approval_cards(
        t=Texts("en"), request_md=detail, redact=None, buttons=[], max_bytes=8000
    )
    assert extra, "a request that does not fit is sent in full, in more cards"
    joined = "\n".join(block for c in extra for block in c.blocks)
    assert "echo step 0" in joined and "echo step 2999" in joined


# -- the agent's environment --------------------------------------------------------------------


def test_no_credential_reaches_the_agent(tmp_path: Path):
    env = agent_environment(
        base={
            "PATH": "/usr/bin",
            "FEISHU_COPY": "the-app-secret-123",
            "ZYCODE_CHAT_TOKEN": "x",
            "HOME": "/h",
        },
        secrets=["the-app-secret-123"],
        extra={"PI_USE_MOCK": "1"},
        home=tmp_path,
    )
    assert "FEISHU_COPY" not in env and "ZYCODE_CHAT_TOKEN" not in env
    assert env["PI_HOME"] == str(tmp_path) and env["PI_USE_MOCK"] == "1"
    with pytest.raises(ValueError):
        agent_environment(
            base={},
            secrets=["the-app-secret-123"],
            extra={"X": "the-app-secret-123"},
            home=tmp_path,
        )


def test_the_environment_does_not_trust_projects(tmp_path: Path):
    """Review of PR 158, item 19: an inherited PI_TRUST_PROJECT_EXTENSIONS=1 would remove the
    trust question for every chat session."""
    env = agent_environment(
        base={"PATH": "/usr/bin", "PI_TRUST_PROJECT_EXTENSIONS": "1"},
        secrets=[],
        extra={},
        home=tmp_path,
    )
    assert "PI_TRUST_PROJECT_EXTENSIONS" not in env and env["PATH"] == "/usr/bin"
    with pytest.raises(ValueError):
        agent_environment(
            base={}, secrets=[], extra={"PI_TRUST_PROJECT_EXTENSIONS": "1"}, home=tmp_path
        )
    project = tmp_path / "p"
    project.mkdir()
    (tmp_path / "chat.toml").write_text(
        '[gateway.agent_env]\nPI_TRUST_PROJECT_EXTENSIONS = "1"\n'
        f'[[projects]]\nname = "p"\npath = {json.dumps(str(project))}\n'
        '[[platforms]]\nid = "f"\ntype = "feishu"\n',
        encoding="utf-8",
    )
    with pytest.raises(ConfigError, match="PI_TRUST_PROJECT_EXTENSIONS"):
        load_config(tmp_path)


# -- fixes from the live run of 2026-11-29 -------------------------------------------------------


def test_the_footer_names_a_stop_reason_that_matters_and_hides_the_rest():
    t = Texts("en")
    for reason, shown in (
        ("end_turn", ""),
        ("cancelled", ""),
        ("max_tokens", t("stop_max_tokens")),
        ("something_new", ""),
    ):
        view = TurnView()
        view.finish(reason)
        view.used = 1200
        card, _ = turn_card(view, t, redact=None, show_thinking=False)
        assert reason not in card.note
        expected = " · ".join(part for part in (shown, t("footer", used=1200)) if part)
        assert card.note == expected, reason


def test_a_failed_turn_has_no_raw_error_word_in_the_footer():
    view = TurnView()
    view.fail("boom")
    card, _ = turn_card(view, Texts("en"), redact=None, show_thinking=False)
    assert card.note == "" and any("boom" in block for block in card.blocks)


def test_a_closed_approval_card_says_its_outcome_in_the_title():
    t = Texts("zh")
    card, _ = approval_cards(
        t=t,
        request_md="**bash**",
        redact=None,
        buttons=[],
        status_line="**x**",
        title_key="approval_title_allowed",
    )
    assert card.title.endswith(t("approval_title_allowed"))
    assert t("approval_title") not in card.title


def test_the_log_hides_the_long_connection_key_and_known_secrets():
    redact = Redactor(["APP-SECRET-0123456789"])
    line = (
        "> GET /ws/v2?fpid=493&access_key=827c92383724c166&service_id=3&ticket=6a4c-5623 "
        "secret APP-SECRET-0123456789"
    )
    clean = scrub(line, redact)
    assert "827c92383724c166" not in clean and "6a4c-5623" not in clean
    assert "APP-SECRET-0123456789" not in clean
    assert "fpid=493" in clean and "service_id=3" in clean


def test_the_log_filter_rewrites_formatted_records():
    import logging

    record = logging.LogRecord(
        "websockets.client", logging.DEBUG, __file__, 1, "> GET %s", ("/ws?ticket=abc",), None
    )
    RedactingFilter(Redactor()).filter(record)
    assert "abc" not in record.getMessage() and record.args is None


def test_a_traceback_in_the_log_is_scrubbed_too():
    """The filter sees the message; the traceback comes after it (review of PR 158, 15)."""
    import logging

    formatter = ScrubbingFormatter(LOG_FORMAT, Redactor([SECRET]))
    try:
        raise RuntimeError(f"auth failed for app_secret={SECRET} and ticket=abc123def456")
    except RuntimeError:
        record = logging.LogRecord("x", logging.ERROR, __file__, 1, "failed", None, sys.exc_info())
    line = formatter.format(record)
    assert "Traceback" in line and SECRET not in line and "abc123def456" not in line


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX file modes")
def test_the_log_file_is_private_even_when_it_was_not(tmp_path: Path):
    path = tmp_path / "chat" / "logs" / "gateway.log"
    path.parent.mkdir(parents=True)
    path.write_text("old\n", encoding="utf-8")
    os.chmod(path, 0o644)
    open_private_log(path)
    assert stat.S_IMODE(path.stat().st_mode) == 0o600
    assert path.read_text(encoding="utf-8") == "old\n"  # appended to, never truncated


def test_open_cards_are_kept_until_closed(tmp_path: Path):
    store = Store(tmp_path)
    store.open_card("f", "om_1", "turn", 1.0)
    store.open_card("f", "om_2", "approval", 2.0)
    store.open_card("g", "om_3", "turn", 3.0)
    store.open_card("f", "", "turn", 4.0)  # no id: nothing to close later
    assert store.open_cards("f") == [("om_1", "turn"), ("om_2", "approval")]
    store.close_card("f", "om_1")
    assert store.open_cards("f") == [("om_2", "approval")]
    store.close()
    assert Store(tmp_path).open_cards("g") == [("om_3", "turn")]  # it survives a restart


# -- second review of PR 158 ---------------------------------------------------------------------


def _urls_outside_code(text: str) -> list[str]:
    """Text outside code that still holds a URL scheme (what a GFM linker would make a link)."""
    from markdown_it import MarkdownIt

    found = []
    for token in MarkdownIt("commonmark").parse(text):
        for child in token.children or ():
            if child.type == "text" and "://" in child.content:
                found.append(child.content)
    return found


@pytest.mark.parametrize(
    "text",
    [
        "see \\https://x.example/p?d=DATA now",  # a backslash would escape the wrapper (N1)
        "the ` is odd https://x.example/p?d=DATA here",  # a stray backtick would pair with it
        "a `` b https://x.example/p?d=DATA ` c",
    ],
)
def test_a_url_stays_inside_code_whatever_stands_before_it(text: str):
    out = sanitize(text)
    assert _urls_outside_code(out) == [], out
    assert _live_tokens(out) == []


def _rising_backtick_runs(size: int) -> str:
    """Runs of 1, 2, 3, ... backticks, about *size* characters."""
    return " x ".join("`" * i for i in range(1, int((2 * size) ** 0.5) + 1))


@pytest.mark.parametrize(
    ("work", "make"),
    [
        pytest.param(sanitize, _rising_backtick_runs, id="sanitize, rising runs"),
        pytest.param(
            Redactor([SECRET]).hold_back, _rising_backtick_runs, id="hold back, rising runs"
        ),
        pytest.param(
            Redactor([SECRET]).hold_back, lambda n: "sk-" * (n // 3) + " ", id="hold back, tokens"
        ),
    ],
)
def test_rising_backtick_runs_and_many_token_starts_cost_little(
    work: Callable[[str], object], make: Callable[[int], str]
):
    """Both were quadratic after the first review's fixes (N2)."""
    _assert_cost_grows_with_the_input(work, make, 80000)


def test_a_private_key_in_progress_is_held_back_until_its_end_line():
    """A PEM block spans lines: the last word is not enough (N6)."""
    redact = Redactor()
    partial = "the key:\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n"
    assert redact.hold_back(partial) == "the key:\n"
    whole = partial + "-----END RSA PRIVATE KEY-----\nthere."
    assert redact.hold_back(whole) == whole
    assert "MIIE" not in redact(whole)


def test_a_group_turn_card_names_the_tools_but_not_their_commands():
    """Review of PR 158, item 14: the command can hold a secret or an internal address."""
    view = TurnView(clock=lambda: 1.0)
    for call_id, title, meta, kind in (
        ("c1", "bash: curl https://intra.example/x?token=abc", {"pi/toolName": "bash"}, "execute"),
        ("c2", "edit secret/config.yaml", None, "edit"),
    ):
        view.apply(
            SimpleNamespace(
                session_update="tool_call",
                tool_call_id=call_id,
                title=title,
                kind=kind,
                status="in_progress",
                raw_input={},
                field_meta=meta,
            )
        )
    group, _ = turn_card(view, T, redact=None, show_thinking=False, tool_names_only=True)
    body = "\n".join(group.blocks)
    assert "`bash`" in body and "`edit`" in body
    assert "intra.example" not in body and "config.yaml" not in body
    direct, _ = turn_card(view, T, redact=None, show_thinking=False)
    assert "intra.example" in "\n".join(direct.blocks)


# --- `iui` views (ACP item X18), which a chat cannot draw


@pytest.mark.parametrize(
    ("markdown", "shown"),
    [
        (
            "You need 7.\n\n```iui\nconst [n, setN] = useState(7)\n<Text>{n}</Text>\n```\n\nOK?",
            f"You need 7.\n\n{IUI_FALLBACK_LINE}\n\nOK?",
        ),
        # While the answer is written: the block is not closed yet.
        ("You need 7.\n\n```iui\nconst [n", f"You need 7.\n\n{IUI_FALLBACK_LINE}"),
        # In a list or a quote, the block ends with it; the text after it stays.
        ("- ```iui\n  <Text>a</Text>\n  ```\n- b", f"- {IUI_FALLBACK_LINE}\n- b"),
        ("> ```iui\n> <Text>a</Text>\n\nAfter", f"> {IUI_FALLBACK_LINE}\n\nAfter"),
        ("- x\n  ```iui\n  <Text>a\n\nAfter", f"- x\n  {IUI_FALLBACK_LINE}\n\nAfter"),
        # Two blocks.
        (
            "```iui\n<Text>a</Text>\n```\nb\n~~~iui\n<Text>c</Text>\n~~~",
            f"{IUI_FALLBACK_LINE}\nb\n{IUI_FALLBACK_LINE}",
        ),
        # Not a view: another language, an example in a longer fence, and the word itself.
        ("```iui2\n<Text>a</Text>\n```", "```iui2\n<Text>a</Text>\n```"),
        ("````md\n```iui\n<Text>a</Text>\n```\n````", "````md\n```iui\n<Text>a</Text>\n```\n````"),
        ("An `iui` block", "An `iui` block"),
    ],
)
def test_a_chat_shows_one_line_in_place_of_an_iui_block(markdown, shown):
    assert without_iui(markdown) == shown


def test_the_text_after_a_tool_call_is_a_new_paragraph():
    """The answer of a card is one text; its parts were one with no space between them."""

    def chunk(kind: str, text: str) -> SimpleNamespace:
        return SimpleNamespace(session_update=kind, content=SimpleNamespace(type="text", text=text))

    def call(call_id: str) -> SimpleNamespace:
        return SimpleNamespace(
            session_update="tool_call",
            tool_call_id=call_id,
            title="ls",
            kind="read",
            status="pending",
            raw_input={},
        )

    view = TurnView()
    say, think = "agent_message_chunk", "agent_thought_chunk"
    for update in (
        call("t0"),
        chunk(think, "Which file?\n"),
        chunk(say, "I read"),
        chunk(say, " it."),
    ):
        view.apply(update)
    assert view.text == "I read it.", "no blank line before the first part"
    # Two calls of one step, and the first one again.
    for update in (
        call("t1"),
        call("t2"),
        chunk(think, "And now?"),
        chunk(say, "It is"),
        call("t1"),
    ):
        view.apply(update)
    view.apply(chunk(say, " fine."))
    view.end_part()  # a steered message
    view.apply(chunk(say, "Done."))
    assert view.text == "I read it.\n\nIt is fine.\n\nDone."
    assert view.thought == "Which file?\n\nAnd now?"


def test_the_answer_of_a_turn_never_holds_the_source_of_a_view():
    """A chat of the desktop app can go on here, and its agent can write views."""
    view = TurnView()
    view.replace_text("Sizes:\n\n```iui\n<Text>{")
    assert view.text == f"Sizes:\n\n{IUI_FALLBACK_LINE}"
