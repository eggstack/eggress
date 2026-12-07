"""Unit tests for scripts/check_skill_frontmatter.py (no network, no PyYAML)."""

import importlib.util
import sys
from pathlib import Path

import pytest

SCRIPT = (
    Path(__file__).resolve().parents[2] / "scripts" / "check_skill_frontmatter.py"
)


def load_validator():
    spec = importlib.util.spec_from_file_location("check_skill_frontmatter", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    sys.modules["check_skill_frontmatter"] = module
    spec.loader.exec_module(module)
    return module


cf = load_validator()

GOOD_DESCRIPTION = "Load when checking that the frontmatter fixture parses."


def _write_skill(
    root: Path,
    directory: str,
    *,
    frontmatter: bool = True,
    name: str | None = None,
    description: str | None = GOOD_DESCRIPTION,
) -> Path:
    """Write a fixture skill.

    `name=None` defaults to the directory name; pass `""` to omit the field.
    `description=None` omits the field, `""` leaves it empty.
    """
    skill_dir = root / ".skills" / directory
    skill_dir.mkdir(parents=True)
    lines = []
    if frontmatter:
        name_value = directory if name is None else name
        body = [f"name: {name_value}"] if name_value else []
        if description is not None:
            body.append(f"description: {description}")
        lines = ["---", *body, "---", ""]
    lines.append(f"# {directory}")
    path = skill_dir / "SKILL.md"
    path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return path


def test_valid_frontmatter_passes(tmp_path):
    _write_skill(tmp_path, "alpha")
    _write_skill(
        tmp_path,
        "beta",
        description="Load when the second fixture skill is the subject.",
    )
    assert cf.validate(tmp_path) == []


def test_missing_frontmatter_fails(tmp_path):
    _write_skill(tmp_path, "alpha", frontmatter=False)
    problems = cf.validate(tmp_path)
    assert len(problems) == 1
    assert problems[0].startswith(".skills/alpha/SKILL.md: ")
    assert "missing leading '---'" in problems[0]


def test_unterminated_frontmatter_fails(tmp_path):
    skill_dir = tmp_path / ".skills" / "alpha"
    skill_dir.mkdir(parents=True)
    (skill_dir / "SKILL.md").write_text(
        "---\nname: alpha\ndescription: no closing delimiter\n# Alpha\n",
        encoding="utf-8",
    )
    problems = cf.validate(tmp_path)
    assert "missing closing '---'" in problems[0]


def test_name_must_match_directory(tmp_path):
    _write_skill(tmp_path, "alpha", name="not-alpha")
    problems = cf.validate(tmp_path)
    assert len(problems) == 1
    assert "does not match directory 'alpha'" in problems[0]


def test_missing_name_fails(tmp_path):
    _write_skill(tmp_path, "alpha", name="")
    problems = cf.validate(tmp_path)
    assert "'name' is missing or empty" in problems[0]


def test_empty_description_fails(tmp_path):
    _write_skill(tmp_path, "alpha", description="")
    problems = cf.validate(tmp_path)
    assert len(problems) == 1
    assert "'description' is missing or empty" in problems[0]


def test_duplicate_description_fails(tmp_path):
    shared = "Load when two skills claim exactly the same routing text."
    _write_skill(tmp_path, "alpha", description=shared)
    _write_skill(tmp_path, "beta", description=shared)
    problems = cf.validate(tmp_path)
    assert len(problems) == 1
    assert problems[0].startswith(".skills/beta/SKILL.md: ")
    assert "duplicate 'description' already used by .skills/alpha/SKILL.md" in problems[0]


def test_overlong_description_fails(tmp_path):
    _write_skill(tmp_path, "alpha", description="x" * 501)
    problems = cf.validate(tmp_path)
    assert len(problems) == 1
    assert "501 characters" in problems[0]
    assert "limit is 500" in problems[0]


def test_max_length_description_passes(tmp_path):
    _write_skill(tmp_path, "alpha", description="x" * 500)
    assert cf.validate(tmp_path) == []


def test_main_exits_zero_when_clean(tmp_path, capsys):
    _write_skill(tmp_path, "alpha")
    assert cf.main([str(tmp_path)]) == 0
    assert "skill frontmatter OK: 1 skills" in capsys.readouterr().out


def test_main_exits_one_with_path_prefixed_problems(tmp_path, capsys):
    _write_skill(tmp_path, "alpha", frontmatter=False)
    assert cf.main([str(tmp_path)]) == 1
    out = capsys.readouterr().out
    assert out.strip().startswith(".skills/alpha/SKILL.md: missing leading '---'")


def test_repository_skills_are_clean():
    """The real tree must stay valid, not just the fixtures."""
    assert cf.validate() == []
