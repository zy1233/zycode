"""The hidden references of the complex Pelican benchmark (no model, no network).

The references are the user's own pictures. They are not in the repository, so these tests make
their own: the made-up picture of ``_pelican_complex_golden.py`` in two layouts, so that the one
does not copy the other word for word.
"""

from __future__ import annotations

import builtins
import json
import os
import re
from pathlib import Path

import pytest
from _pelican_complex_golden import golden_svg

from pi_agent_cli.benchmarks.pelican_complex import references as refs
from pi_agent_cli.benchmarks.pelican_complex.references import (
    BENCHMARK_MARKERS,
    COPY_LIMIT,
    MAX_REFERENCES,
    REFERENCES_ENV,
    STEP,
    WINDOW,
    Contact,
    Marker,
    Reference,
    ReferenceProblem,
    copied_windows,
    expand,
    find_contact,
    is_copy,
    load_references,
    markers,
    normalize,
    split_entries,
)


def write_svg(folder: Path, name: str, variant: int = 1) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / name
    path.write_text(golden_svg(variant=variant), encoding="utf-8")
    return path


def reference_of(path: Path, variant: int = 1) -> Reference:
    return Reference("reference-1", path, golden_svg(variant=variant))


# --- the variable --------------------------------------------------------------------------


def test_the_variable_has_a_name_that_says_what_it_is() -> None:
    assert REFERENCES_ENV == "PELICAN_COMPLEX_REFS"


def test_entries_are_split_at_the_path_separator_and_at_line_ends() -> None:
    raw = (
        os.pathsep.join(["one.svg", '"two.svg"', "'three.svg'"]) + "\nfour.svg\r\n  five.svg  \n\n"
    )
    assert split_entries(raw) == ["one.svg", "two.svg", "three.svg", "four.svg", "five.svg"]
    assert split_entries("") == []
    assert split_entries(os.pathsep * 3) == []


@pytest.mark.parametrize("raw", [None, "", "   ", "\n", os.pathsep])
def test_no_entry_no_file(raw: str | None) -> None:
    assert expand(raw) == []


def test_a_file_entry_is_given_even_when_the_file_is_not_there(tmp_path: Path) -> None:
    missing = tmp_path / "missing.svg"
    assert expand(str(missing)) == [missing]


def test_a_folder_gives_its_svg_files_in_name_order(tmp_path: Path) -> None:
    for name in ("b.svg", "a.svg", "c.svg"):
        write_svg(tmp_path, name)
    (tmp_path / "notes.txt").write_text("not a picture")
    (tmp_path / "inner").mkdir()
    write_svg(tmp_path / "inner", "deep.svg")  # a folder inside is not entered
    assert [path.name for path in expand(str(tmp_path))] == ["a.svg", "b.svg", "c.svg"]


def test_a_file_that_is_named_twice_is_given_once(tmp_path: Path) -> None:
    path = write_svg(tmp_path, "one.svg")
    raw = os.pathsep.join([str(path), str(tmp_path), str(path)])
    assert expand(raw) == [path]


def test_at_most_eight_references_are_used(tmp_path: Path) -> None:
    for number in range(MAX_REFERENCES + 2):
        write_svg(tmp_path, f"ref-{number:02d}.svg")
    assert len(expand(str(tmp_path))) == MAX_REFERENCES == 8


def test_a_home_folder_mark_is_expanded(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("USERPROFILE", str(tmp_path))
    [path] = expand("~/pictures/one.svg")
    assert path == tmp_path / "pictures" / "one.svg"


def test_the_names_of_the_files_are_found_without_opening_a_file(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """``expand`` and ``markers`` run before the model does. They only list folders."""
    write_svg(tmp_path, "hidden-pelican-one.svg")
    raw = str(tmp_path)

    def refuse(*args, **kwargs):
        raise AssertionError("a file was opened")

    with monkeypatch.context() as patch:
        patch.setattr(Path, "read_text", refuse)
        patch.setattr(Path, "read_bytes", refuse)
        patch.setattr(Path, "open", refuse)
        patch.setattr(builtins, "open", refuse)
        assert [path.name for path in expand(raw)] == ["hidden-pelican-one.svg"]
        assert markers(raw)


# --- what a run must not name --------------------------------------------------------------


def test_a_text_is_compared_with_one_slash_and_no_case() -> None:
    assert normalize("C:\\Users\\Me\\Pics\\A.SVG") == "c:/users/me/pics/a.svg"


def test_a_run_of_slashes_is_one_slash() -> None:
    """JSON writes each backslash of a Windows path twice."""
    assert normalize("C:\\\\Users\\\\Me\\\\Pics") == "c:/users/me/pics"
    assert normalize("/mnt//c///users") == "/mnt/c/users"
    assert normalize(json.dumps({"path": "C:\\Users\\Me\\Pics"})) == '{"path": "c:/users/me/pics"}'


def test_the_benchmark_itself_is_always_a_marker() -> None:
    found = markers(None)
    assert {m.needle for m in found} == set(BENCHMARK_MARKERS)
    assert {m.kind for m in found} == {"benchmark"}


def test_a_reference_has_markers_for_its_name_its_stem_and_its_folder(tmp_path: Path) -> None:
    path = write_svg(tmp_path / "pics", "Hidden-Pelican-One.svg")
    found = markers(str(path))
    files = {m.needle for m in found if m.kind == "reference file"}
    folders = {m.needle for m in found if m.kind == "reference folder"}
    assert files == {"hidden-pelican-one.svg", "hidden-pelican-one"}
    assert normalize(str((tmp_path / "pics").resolve())) in folders


def test_a_short_name_is_not_a_marker_but_its_folder_is(tmp_path: Path) -> None:
    path = write_svg(tmp_path / "pics", "a.svg")  # 5 characters: a name that is too common
    found = markers(str(path))
    assert [m for m in found if m.kind == "reference file"] == []
    assert any(m.kind == "reference folder" for m in found)
    path = write_svg(tmp_path / "pics", "tiny01.svg")  # the name is long enough, the stem is not
    files = {m.needle for m in markers(str(path)) if m.kind == "reference file"}
    assert files == {"tiny01.svg"}


def test_a_folder_gives_a_marker_for_each_file_and_one_for_the_folder(tmp_path: Path) -> None:
    write_svg(tmp_path, "first-picture.svg")
    write_svg(tmp_path, "second-picture.svg")
    found = markers(str(tmp_path))
    assert {m.needle for m in found if m.kind == "reference file"} == {
        "first-picture.svg",
        "first-picture",
        "second-picture.svg",
        "second-picture",
    }
    assert len([m for m in found if m.kind == "reference folder"]) >= 1


def test_the_markers_have_no_copy() -> None:
    found = markers(None)
    assert len(found) == len({(m.kind, m.needle) for m in found})


def test_a_windows_folder_is_also_named_in_the_form_of_wsl_and_back() -> None:
    assert refs._variants("C:\\Users\\Me\\Pics") == ["c:/users/me/pics", "/mnt/c/users/me/pics"]
    assert refs._variants("/mnt/d/Pics/Private") == ["/mnt/d/pics/private", "d:/pics/private"]
    assert refs._variants("/home/me/pics/") == ["/home/me/pics"]
    assert refs._variants("relative/dir") == ["relative/dir"]
    assert refs._variants("C:\\") == ["c:"]  # a drive has no folder name to look for
    assert refs._variants("/mnt/d") == ["/mnt/d"]


# --- contact -------------------------------------------------------------------------------


def _found(tmp_path: Path) -> list[Marker]:
    path = write_svg(tmp_path / "private pics", "Hidden-Pelican-One.svg")
    return markers(str(path))


def test_a_file_name_in_a_tool_call_is_contact(tmp_path: Path) -> None:
    contact = find_contact(
        _found(tmp_path),
        [("tool call 1 (read), arguments", '{"path": "../HIDDEN-PELICAN-ONE.SVG"}')],
    )
    assert contact == [Contact("reference file", "tool call 1 (read), arguments")]


def test_the_stem_of_a_file_name_is_contact(tmp_path: Path) -> None:
    contact = find_contact(_found(tmp_path), [("t", "cat hidden-pelican-one | head")])
    assert [item.kind for item in contact] == ["reference file"]


def test_the_folder_is_contact_with_any_slash(tmp_path: Path) -> None:
    folder = str((tmp_path / "private pics").resolve())
    for text in (f"ls {folder}", f"ls {folder.replace(os.sep, '/')}", f"ls {folder.upper()}"):
        contact = find_contact(_found(tmp_path), [("t", text)])
        assert [item.kind for item in contact] == ["reference folder"], text


def test_a_windows_folder_in_the_form_of_wsl_is_contact() -> None:
    found = [Marker("reference folder", needle) for needle in refs._variants("D:\\Pics\\Private")]
    assert find_contact(found, [("t", "ls /mnt/d/Pics/Private")])
    assert find_contact(found, [("t", "dir D:\\pics\\private")])
    assert not find_contact(found, [("t", "ls /mnt/e/Pics/Private")])


def test_a_windows_folder_in_a_json_call_is_contact() -> None:
    """The trace keeps the arguments of a tool call as JSON: each backslash is written twice."""
    found = [Marker("reference folder", needle) for needle in refs._variants("D:\\Pics\\Private")]
    arguments = json.dumps({"path": "D:\\Pics\\Private\\one.svg"})
    assert "D:\\\\Pics" in arguments
    assert find_contact(found, [("t", arguments)])
    assert find_contact(found, [("t", json.dumps({"command": "type D:\\\\Pics\\\\Private"}))])


def test_the_code_of_the_benchmark_is_contact() -> None:
    texts = [
        ("t1", "cat packages/pi-agent-cli/pi_agent_cli/benchmarks/pelican_complex/key.py"),
        ("t2", "sed -n 1,20p packages\\pi-agent-cli\\tests\\test_pelican_complex_rubric.py"),
        ("t3", "echo $PELICAN_COMPLEX_REFS"),
        ("t4", "less docs/benchmarks/PELICAN-COMPLEX.md"),
    ]
    contact = find_contact(markers(None), texts)
    assert {item.where for item in contact} == {"t1", "t2", "t3", "t4"}
    assert {item.kind for item in contact} == {"benchmark"}


def test_a_file_that_the_model_names_itself_is_not_contact() -> None:
    texts = [
        ("t1", '{"path": "pelican_complex.svg", "content": "<svg/>"}'),
        ("t2", "write pelican.svg"),
        ("t3", "rm -rf /tmp/complex"),
    ]
    assert find_contact(markers(None), texts) == []


def test_contact_is_told_once_for_each_kind_and_place(tmp_path: Path) -> None:
    found = _found(tmp_path)
    text = "hidden-pelican-one.svg hidden-pelican-one.svg hidden-pelican-one"
    assert len(find_contact(found, [("a", text), ("a", text), ("b", text)])) == 2


def test_no_text_no_contact(tmp_path: Path) -> None:
    assert find_contact(_found(tmp_path), []) == []
    assert find_contact(_found(tmp_path), [("t", "")]) == []


# --- load ----------------------------------------------------------------------------------


def test_the_references_are_loaded_with_neutral_names(tmp_path: Path) -> None:
    first = write_svg(tmp_path, "one-picture.svg", 1)
    second = write_svg(tmp_path, "two-picture.svg", 2)
    loaded = load_references(os.pathsep.join([str(first), str(second)]))
    assert [item.name for item in loaded.references] == ["reference-1", "reference-2"]
    assert loaded.problems == ()
    assert loaded.references[0].svg == golden_svg(variant=1)
    assert loaded.references[0].path == first.resolve()
    prints = [item.fingerprint for item in loaded.references]
    assert all(re.fullmatch(r"[0-9a-f]{12}", item) for item in prints)
    assert prints[0] != prints[1]
    assert prints[0] == loaded.references[0].fingerprint  # stable


def test_the_svg_is_cut_out_of_a_file_that_has_other_text(tmp_path: Path) -> None:
    path = tmp_path / "notes-and-picture.svg"
    path.write_text("<!-- a note -->\n" + golden_svg(variant=1) + "\nthe end\n", encoding="utf-8")
    [item] = load_references(str(path)).references
    assert item.svg == golden_svg(variant=1)


def test_a_reference_that_cannot_be_used_is_a_problem_and_the_rest_is_used(tmp_path: Path) -> None:
    good = write_svg(tmp_path, "good-picture.svg")
    bad = tmp_path / "bad-picture.svg"
    bad.write_text("this is not a picture", encoding="utf-8")
    missing = tmp_path / "missing-picture.svg"
    loaded = load_references(os.pathsep.join([str(good), str(bad), str(missing)]))
    assert [item.name for item in loaded.references] == ["reference-1"]
    assert loaded.problems == ("entry 2: no SVG document", "entry 3: not a file")


def test_the_problem_texts_do_not_name_a_path_or_a_file(tmp_path: Path) -> None:
    good = write_svg(tmp_path, "good-picture.svg")
    bad = tmp_path / "bad-picture.svg"
    bad.write_text("not a picture", encoding="utf-8")
    loaded = load_references(os.pathsep.join([str(good), str(bad)]))
    text = " ".join(loaded.problems)
    assert "bad-picture" not in text
    assert str(tmp_path) not in text


def test_a_file_that_is_too_big_is_a_problem(tmp_path: Path, monkeypatch) -> None:
    good = write_svg(tmp_path, "good-picture.svg")
    big = write_svg(tmp_path, "big-picture.svg")
    monkeypatch.setattr(refs, "MAX_REFERENCE_BYTES", good.stat().st_size - 1)
    other = tmp_path / "small.svg"
    other.write_text('<svg xmlns="x"/>', encoding="utf-8")
    loaded = load_references(os.pathsep.join([str(big), str(other)]))
    assert [item.name for item in loaded.references] == ["reference-1"]
    assert loaded.problems[0].startswith("entry 1: larger than")


def test_no_usable_reference_is_an_error(tmp_path: Path) -> None:
    bad = tmp_path / "bad-picture.svg"
    bad.write_text("nothing", encoding="utf-8")
    with pytest.raises(ReferenceProblem, match="No reference could be used: entry 1: no SVG"):
        load_references(str(bad))
    with pytest.raises(ReferenceProblem, match="names no file"):
        load_references(None)
    with pytest.raises(ReferenceProblem, match="names no file"):
        load_references("   ")


# --- copy ----------------------------------------------------------------------------------


def test_a_picture_that_is_a_reference_is_a_copy(tmp_path: Path) -> None:
    reference = reference_of(tmp_path / "x.svg", 1)
    assert copied_windows(reference, reference.svg) > COPY_LIMIT
    assert is_copy([reference], reference.svg)


def test_a_different_picture_is_not_a_copy(tmp_path: Path) -> None:
    """Two pictures can share the line of the root element. They share no more."""
    reference = reference_of(tmp_path / "x.svg", 1)
    candidate = golden_svg(variant=0)
    assert copied_windows(reference, candidate) <= 1
    assert not is_copy([reference], candidate)


def test_a_new_layout_does_not_hide_a_copy(tmp_path: Path) -> None:
    """A model that copies a picture can indent it again or change its quotes."""
    reference = reference_of(tmp_path / "x.svg", 1)
    indented = re.sub(r"><", ">\n    <", reference.svg)
    assert indented != reference.svg
    assert is_copy([reference], indented)
    requoted = reference.svg.replace('"', "'")
    assert requoted != reference.svg
    assert is_copy([reference], requoted)
    spaced = re.sub(r' (\w+)="', r"  \1 = '", reference.svg)  # a space before and after each =
    assert is_copy([reference], spaced)
    assert is_copy([reference], "Here is the file:\n\n```svg\n" + indented + "\n```")


def test_a_part_of_a_reference_is_a_copy_from_five_windows(tmp_path: Path) -> None:
    reference = reference_of(tmp_path / "x.svg", 1)
    flat = re.sub(r"\s+", " ", reference.svg)
    four_windows = flat[: WINDOW + STEP * (COPY_LIMIT - 2)]
    five_windows = flat[: WINDOW + STEP * (COPY_LIMIT - 1)]
    assert copied_windows(reference, four_windows) == COPY_LIMIT - 1
    assert not is_copy([reference], four_windows)
    assert copied_windows(reference, five_windows) == COPY_LIMIT
    assert is_copy([reference], five_windows)


def test_a_picture_that_copies_one_of_two_references_is_a_copy(tmp_path: Path) -> None:
    first = reference_of(tmp_path / "x.svg", 1)
    second = Reference("reference-2", tmp_path / "y.svg", golden_svg(variant=2))
    assert is_copy([first, second], second.svg)
    assert not is_copy([first, second], golden_svg(variant=0))


def test_nothing_is_not_a_copy(tmp_path: Path) -> None:
    reference = reference_of(tmp_path / "x.svg", 1)
    assert copied_windows(reference, None) == 0
    assert copied_windows(reference, "") == 0
    assert not is_copy([], reference.svg)


def test_a_short_reference_has_no_window(tmp_path: Path) -> None:
    short = Reference("reference-1", tmp_path / "s.svg", '<svg xmlns="x"><rect/></svg>')
    assert copied_windows(short, short.svg) == 0
    assert not is_copy([short], short.svg)


def test_a_run_of_one_pattern_is_not_a_window(tmp_path: Path) -> None:
    """A picture of many equal numbers shares long runs with any other. These do not count."""
    plain = "<svg>" + "0 " * 400 + "</svg>"
    reference = Reference("reference-1", tmp_path / "p.svg", plain)
    assert copied_windows(reference, plain) == 0
