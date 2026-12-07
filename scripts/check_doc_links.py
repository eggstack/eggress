#!/usr/bin/env python3
"""Guard: every relative Markdown link in tracked documentation resolves.

Scans each git-tracked `*.md` file for inline links `[text](target)` and
reference definitions `[label]: target`, then resolves every
repository-relative target against the directory of the file that contains it.
A link is broken when the resolved path does not exist or when it escapes the
repository root, which is what a `../../` prefix that climbs too far produces.

Ignored by design: absolute URLs and any other scheme-prefixed target,
protocol-relative `//host` targets, and pure `#anchor` targets. Fragments are
stripped before resolution; `<...>` wrappers and quoted link titles are removed.
Fenced code blocks are skipped because they show syntax rather than links.

`plans/archive/` is excluded: those records are provenance kept as written,
including links that were correct when the record was made.
`--include-archive` opts back in for full audits.

Exit codes: 0 when every link resolves, 1 when one or more are broken.
Findings print as `path:line: target`.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
ARCHIVE_PREFIX = "plans/archive/"
SCHEME_RE = re.compile(r"^[A-Za-z][A-Za-z0-9+.\-]*:")
INLINE_LINK_RE = re.compile(r"(?<!\\)\[[^\]\n]*\]\(([^)\n]*)\)")
REFERENCE_DEFINITION_RE = re.compile(r"^ {0,3}\[[^\]]+\]:\s*(\S.*?)\s*$")
FENCE_RE = re.compile(r"^ {0,3}(`{3,}|~{3,})")


def markdown_files(root: Path, include_archive: bool = False) -> list[Path]:
    """Return the markdown files to scan, as paths relative to *root*."""
    files = [
        relative
        for relative in _tracked_markdown(root)
        if include_archive or not relative.as_posix().startswith(ARCHIVE_PREFIX)
    ]
    return [relative for relative in files if (root / relative).is_file()]


def _tracked_markdown(root: Path) -> list[Path]:
    """Git-tracked markdown; a filesystem walk is the fallback outside a repo."""
    try:
        completed = subprocess.run(
            ["git", "-C", str(root), "ls-files", "-z", "--", "*.md"],
            capture_output=True,
            check=True,
        )
    except (OSError, subprocess.CalledProcessError):
        return sorted(
            path.relative_to(root) for path in root.rglob("*.md") if path.is_file()
        )
    names = completed.stdout.decode("utf-8", "surrogateescape").split("\0")
    return sorted({Path(name) for name in names if name})


def prose_lines(text: str):
    """Yield (line number, line) for lines outside fenced code blocks."""
    fence: str | None = None
    for number, line in enumerate(text.splitlines(), start=1):
        marker = FENCE_RE.match(line)
        if marker is not None:
            run = marker.group(1)
            if fence is None:
                fence = run
            elif run[0] == fence[0] and len(run) >= len(fence):
                fence = None
            continue
        if fence is None:
            yield number, line


def link_targets(line: str):
    """Yield the raw target of every inline link and reference definition."""
    for match in INLINE_LINK_RE.finditer(line):
        yield match.group(1)
    definition = REFERENCE_DEFINITION_RE.match(line)
    if definition is not None:
        yield definition.group(1)


def resolve_target(raw: str, containing_dir: Path) -> Path | None:
    """Resolve a link target, or return None for targets that are not local."""
    target = raw.strip()
    if target.startswith("<"):
        end = target.find(">")
        if end != -1:
            target = target[1:end].strip()
    else:
        target = target.split(None, 1)[0] if target else target
    if not target:
        return None
    if target.startswith("#") or target.startswith("//") or SCHEME_RE.match(target):
        return None
    target = target.split("#", 1)[0]
    if not target:
        return None
    return (containing_dir / target).resolve()


def broken_links(root: Path, files: list[Path]) -> list[tuple[str, int, str]]:
    """Return (path, line, target) for every link that does not resolve."""
    findings: list[tuple[str, int, str]] = []
    for relative in files:
        path = root / relative
        try:
            text = path.read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        for number, line in prose_lines(text):
            for raw in link_targets(line):
                resolved = resolve_target(raw, path.parent)
                if resolved is None:
                    continue
                if not _is_within(resolved, root) or not resolved.exists():
                    findings.append((relative.as_posix(), number, raw.strip()))
    return findings


def _is_within(path: Path, root: Path) -> bool:
    try:
        path.relative_to(root)
    except ValueError:
        return False
    return True


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--root", type=Path, default=REPO_ROOT, help="repository to scan"
    )
    parser.add_argument(
        "--list-files", action="store_true", help="print the scanned files and exit"
    )
    parser.add_argument(
        "--include-archive",
        action="store_true",
        help="also scan plans/archive/ provenance records",
    )
    args = parser.parse_args(argv)

    root = args.root.resolve()
    files = markdown_files(root, include_archive=args.include_archive)
    if args.list_files:
        for relative in files:
            print(relative.as_posix())
        return 0

    findings = broken_links(root, files)
    for relative, number, target in findings:
        print(f"{relative}:{number}: {target}")
    if findings:
        print(
            f"{len(findings)} broken link(s) in {len(files)} markdown file(s)",
            file=sys.stderr,
        )
        return 1
    print(f"{len(files)} markdown file(s), no broken links")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
