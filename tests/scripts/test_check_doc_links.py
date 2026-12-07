"""Tests for scripts/check_doc_links.py."""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "scripts"))

import check_doc_links as guard  # noqa: E402


def write(root: Path, relative: str, text: str) -> Path:
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    return path


def findings(root: Path, *, include_archive: bool = False):
    files = guard.markdown_files(root, include_archive=include_archive)
    return guard.broken_links(root, files)


def test_valid_relative_link_passes(tmp_path: Path) -> None:
    write(tmp_path, "target.md", "# Target\n")
    write(tmp_path, "doc.md", "See [target](target.md).\n")
    assert findings(tmp_path) == []


def test_missing_target_fails(tmp_path: Path) -> None:
    write(tmp_path, "doc.md", "See [gone](gone.md).\n")
    result = findings(tmp_path)
    assert len(result) == 1
    assert result[0][0] == "doc.md"
    assert result[0][2] == "gone.md"


def test_absolute_url_is_ignored(tmp_path: Path) -> None:
    write(tmp_path, "doc.md", "See [site](https://example.invalid/x.md).\n")
    assert findings(tmp_path) == []


def test_anchor_only_link_is_ignored(tmp_path: Path) -> None:
    write(tmp_path, "doc.md", "See [below](#a-section).\n")
    assert findings(tmp_path) == []


def test_fragment_is_stripped_before_resolving(tmp_path: Path) -> None:
    write(tmp_path, "target.md", "# Target\n")
    write(tmp_path, "doc.md", "See [target](target.md#part).\n")
    assert findings(tmp_path) == []


def test_link_escaping_the_root_fails(tmp_path: Path) -> None:
    write(tmp_path, "sub/doc.md", "See [out](../../outside.md).\n")
    result = findings(tmp_path)
    assert len(result) == 1
    assert result[0][2] == "../../outside.md"


def test_links_inside_fenced_code_are_ignored(tmp_path: Path) -> None:
    write(tmp_path, "doc.md", "```markdown\n[gone](gone.md)\n```\n")
    assert findings(tmp_path) == []


def test_reference_definitions_are_checked(tmp_path: Path) -> None:
    write(tmp_path, "doc.md", "Text.\n\n[label]: gone.md\n")
    result = findings(tmp_path)
    assert len(result) == 1
    assert result[0][2] == "gone.md"


def test_archive_is_excluded_unless_requested(tmp_path: Path) -> None:
    write(tmp_path, "doc.md", "# Fine\n")
    write(tmp_path, "plans/archive/old.md", "See [gone](gone.md).\n")
    assert findings(tmp_path) == []
    archived = findings(tmp_path, include_archive=True)
    assert len(archived) == 1
    assert archived[0][0] == "plans/archive/old.md"


def test_main_reports_success_and_failure(tmp_path: Path, capsys) -> None:
    write(tmp_path, "doc.md", "See [target](target.md).\n")
    write(tmp_path, "target.md", "# Target\n")
    assert guard.main(["--root", str(tmp_path)]) == 0

    write(tmp_path, "broken.md", "See [gone](gone.md).\n")
    assert guard.main(["--root", str(tmp_path)]) == 1
    captured = capsys.readouterr()
    assert "broken.md" in captured.out


@pytest.mark.parametrize("target", ["https://example.invalid", "mailto:a@b.example"])
def test_non_local_schemes_are_not_resolved(target: str) -> None:
    assert guard.resolve_target(target, Path("/tmp")) is None
