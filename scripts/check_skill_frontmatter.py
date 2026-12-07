#!/usr/bin/env python3
"""Guard the YAML frontmatter of every agent skill under `.skills/`.

A skill loader routes a task to a skill by matching the skill's `name` and
`description` frontmatter fields. A skill file that begins directly with an
`# H1` has neither, so it cannot be selected by description. This validator is
fail-closed and enforces the minimum contract for each
`.skills/<directory>/SKILL.md`:

- a leading `---` line and a later closing `---` line;
- a non-empty `name:` that exactly matches the containing directory name;
- a non-empty `description:` of at most 500 characters;
- no two skills sharing one description, because a loader matches on
  distinctiveness and two identical descriptions are not selectable apart.

The frontmatter is read by a deliberately small line-based parser instead of
PyYAML, which is not a guaranteed dependency of this repository. Only
`.skills/*/SKILL.md` is inspected; the `.agents/skills` and
`.opencode/skills` mirrors are symlinks into `.skills` and need no separate
validation. `SKILL.md` is the Agent Skills convention; the twelve files were
renamed from `skill.md` when RQ-M002's WP-G decision landed.

Exit codes: 0 when every skill is clean, 1 when any problem was found, 2 on a
usage error.
"""

from __future__ import annotations

import sys
from pathlib import Path

SKILLS_DIRNAME = ".skills"
SKILL_FILENAME = "SKILL.md"
FRONTMATTER_DELIMITER = "---"
MAX_DESCRIPTION_LENGTH = 500

# YAML scalar forms this line-based reader refuses rather than misreads.
UNSUPPORTED_SCALAR_INDICATORS = frozenset({"|", ">", "|-", ">-", "|+", ">+"})


def repo_root() -> Path:
    """Repository root, derived from this script's location."""
    return Path(__file__).resolve().parents[1]


def skill_paths(root: Path | None = None) -> list[Path]:
    """Every `.skills/<directory>/SKILL.md` file, sorted."""
    root = repo_root() if root is None else root
    return sorted((root / SKILLS_DIRNAME).glob(f"*/{SKILL_FILENAME}"))


def _display(path: Path, root: Path) -> str:
    try:
        return path.relative_to(root).as_posix()
    except ValueError:
        return str(path)


def _unquote(value: str) -> str:
    if len(value) >= 2 and value[0] == value[-1] and value[0] in {'"', "'"}:
        return value[1:-1]
    return value


def split_frontmatter(lines: list[str]) -> tuple[list[str], str | None]:
    """Return the frontmatter body lines and an error for the delimiters."""
    if not lines or lines[0].strip() != FRONTMATTER_DELIMITER:
        return [], f"missing leading '{FRONTMATTER_DELIMITER}' frontmatter line"
    for index in range(1, len(lines)):
        if lines[index].strip() == FRONTMATTER_DELIMITER:
            return lines[1:index], None
    return [], f"missing closing '{FRONTMATTER_DELIMITER}' frontmatter line"


def parse_fields(block: list[str]) -> tuple[dict[str, str], list[str]]:
    """Parse `key: value` lines into a mapping, reporting anything else."""
    fields: dict[str, str] = {}
    problems: list[str] = []
    for offset, raw in enumerate(block):
        line_number = offset + 2
        line = raw.rstrip()
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if line[:1].isspace():
            problems.append(
                f"line {line_number}: indented or multi-line values are not supported"
            )
            continue
        key, separator, value = line.partition(":")
        if not separator or not key.strip():
            problems.append(f"line {line_number}: expected 'key: value'")
            continue
        value = value.strip()
        if value in UNSUPPORTED_SCALAR_INDICATORS:
            problems.append(
                f"line {line_number}: YAML block scalars are not supported, "
                "keep the value on one line"
            )
            continue
        fields[key.strip()] = _unquote(value)
    return fields, problems


def check_skill(skill_dir: Path) -> tuple[list[str], str | None]:
    """Return the problems for one skill directory and its description."""
    path = skill_dir / SKILL_FILENAME
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as exc:
        return [f"cannot read skill file: {exc}"], None

    block, error = split_frontmatter(text.splitlines())
    if error is not None:
        return [error], None

    fields, problems = parse_fields(block)

    name = fields.get("name", "").strip()
    if not name:
        problems.append("frontmatter 'name' is missing or empty")
    elif name != skill_dir.name:
        problems.append(
            f"frontmatter 'name' {name!r} does not match directory "
            f"{skill_dir.name!r}"
        )

    description = fields.get("description", "").strip()
    if not description:
        problems.append("frontmatter 'description' is missing or empty")
    elif len(description) > MAX_DESCRIPTION_LENGTH:
        problems.append(
            f"frontmatter 'description' is {len(description)} characters, "
            f"limit is {MAX_DESCRIPTION_LENGTH}"
        )

    return problems, description or None


def validate(root: Path | None = None) -> list[str]:
    """Return `path: problem` lines for the whole skill tree; empty is clean."""
    root = repo_root() if root is None else root
    paths = skill_paths(root)
    if not paths:
        return [
            f"{SKILLS_DIRNAME}/{SKILL_FILENAME}: no skill files found under "
            f"{_display(root / SKILLS_DIRNAME, root)}"
        ]

    problems: list[str] = []
    owners: dict[str, str] = {}
    for path in paths:
        relative = _display(path, root)
        skill_problems, description = check_skill(path.parent)
        problems.extend(f"{relative}: {problem}" for problem in skill_problems)
        if description is None:
            continue
        previous = owners.get(description)
        if previous is not None:
            problems.append(
                f"{relative}: duplicate 'description' already used by {previous}"
            )
        else:
            owners[description] = relative

    return problems


def main(argv: list[str] | None = None) -> int:
    arguments = list(sys.argv[1:] if argv is None else argv)
    if len(arguments) > 1:
        print(
            "usage: check_skill_frontmatter.py [repo-root]",
            file=sys.stderr,
        )
        return 2

    root = Path(arguments[0]) if arguments else repo_root()
    problems = validate(root)
    for problem in problems:
        print(problem)
    if problems:
        return 1

    count = len(skill_paths(root))
    print(f"skill frontmatter OK: {count} skills under {SKILLS_DIRNAME}/")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
