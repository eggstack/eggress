#!/usr/bin/env python3
"""Validate the canonical eggress PyPI artifact set (wheels + sdist).

The expected set has two wheel families plus one sdist:

- the Tier A matrix: ten ordinary-CPython `cp39-abi3` wheel families;
- the free-threaded family: version-specific `cp314-cp314t` wheels for the
  targets whose build proof exists (currently Linux x86_64 GNU only).

The `cp39-abi3` family remains the only family for GIL builds and is never
narrowed or replaced. Free-threaded wheels are additive and are enumerated per
target, so adding a target means adding it here together with the build job in
`.github/workflows/publish-python.yml`. `cp313t` is deliberately absent: it
has no build proof, and the upstream free-threading guidance targets 3.14+.

Wheel filenames are parsed with the `packaging` library (standards-aware),
not manual `name.split("-")` parsing. The validator is fail-closed: any
missing, duplicate, mislabeled, or unexpected family fails the release, as
does any version mismatch or debug artifact.
"""

from __future__ import annotations

import fnmatch
import re
import sys
from pathlib import Path

try:
    from packaging.utils import parse_wheel_filename
except ImportError:
    print(
        "ERROR: the 'packaging' library is required "
        "(python -m pip install 'packaging>=24')",
        file=sys.stderr,
    )
    raise SystemExit(2)

DIST_DIR = Path("dist")

# Ordinary-CPython stable-ABI wheel families. Each must appear exactly once; no
# other family may appear in a production publish.
EXPECTED_FAMILIES = frozenset(
    {
        "linux-x86_64-gnu",
        "linux-aarch64-gnu",
        "linux-armv7l-gnu",
        "linux-x86_64-musl",
        "linux-aarch64-musl",
        "linux-armv7l-musl",
        "macos-x86_64",
        "macos-arm64",
        "windows-x86_64",
        "windows-arm64",
    }
)

# Free-threaded families. Version-specific tags only: `abi3t` exists from
# CPython 3.15 and is not adopted until a 3.15 build lane exists.
EXPECTED_FREE_THREADED_FAMILIES = frozenset(
    {
        "linux-x86_64-gnu",
    }
)

# (glob over the platform tag, family). Order matters: first match wins.
PLATFORM_FAMILY_MAP = (
    ("manylinux*x86_64", "linux-x86_64-gnu"),
    ("manylinux*aarch64", "linux-aarch64-gnu"),
    ("manylinux*armv7l", "linux-armv7l-gnu"),
    ("musllinux*x86_64", "linux-x86_64-musl"),
    ("musllinux*aarch64", "linux-aarch64-musl"),
    ("musllinux*armv7l", "linux-armv7l-musl"),
    ("macosx*x86_64", "macos-x86_64"),
    ("macosx*arm64", "macos-arm64"),
    ("win_amd64", "windows-x86_64"),
    ("win_arm64", "windows-arm64"),
)

DEFAULT_TAGS = ("cp39", "abi3")
FREE_THREADED_TAGS = ("cp314", "cp314t")

# group name -> (interpreter/abi pair, expected families)
WHEEL_GROUPS = {
    "default": (DEFAULT_TAGS, EXPECTED_FAMILIES),
    "free-threaded": (FREE_THREADED_TAGS, EXPECTED_FREE_THREADED_FAMILIES),
}

EXPECTED_DIST_NAME = "eggress"
EXPECTED_WHEEL_COUNT = sum(len(families) for _, families in WHEEL_GROUPS.values())


def family_for_platform_tag(platform_tag: str) -> str | None:
    for pattern, family in PLATFORM_FAMILY_MAP:
        if fnmatch.fnmatchcase(platform_tag, pattern):
            return family
    return None


def group_for_tags(interpreter: str, abi: str) -> str | None:
    for group, (tags, _families) in WHEEL_GROUPS.items():
        if (interpreter, abi) == tags:
            return group
    return None


def validate(dist_dir: Path = DIST_DIR) -> dict[str, str]:
    wheels = sorted(dist_dir.glob("*.whl"))
    sdists = sorted(dist_dir.glob("*.tar.gz"))
    if len(wheels) != EXPECTED_WHEEL_COUNT:
        raise SystemExit(
            f"::error::expected {EXPECTED_WHEEL_COUNT} wheels "
            f"(Tier A matrix plus the free-threaded family), found {len(wheels)}"
        )
    if len(sdists) != 1:
        raise SystemExit(f"::error::expected exactly one sdist, found {len(sdists)}")

    version: str | None = None
    targets: dict[str, str] = {}
    covered: dict[str, set[str]] = {group: set() for group in WHEEL_GROUPS}
    for wheel in wheels:
        try:
            name, ver, _build, tags = parse_wheel_filename(wheel.name)
        except ValueError:
            raise SystemExit(f"::error::unexpected wheel filename: {wheel.name}")
        if name != EXPECTED_DIST_NAME:
            raise SystemExit(f"::error::unexpected distribution name: {wheel.name}")
        if version is None:
            version = str(ver)
        elif str(ver) != version:
            raise SystemExit(f"::error::wheel version mismatch: {wheel.name}")
        if len({(tag.interpreter, tag.abi) for tag in tags}) != 1:
            raise SystemExit(
                f"::error::wheel must carry one interpreter/abi pair: {wheel.name}"
            )
        tag = next(iter(tags))
        group = group_for_tags(tag.interpreter, tag.abi)
        if group is None:
            raise SystemExit(
                f"::error::wheel has an unapproved interpreter/abi tag "
                f"{tag.interpreter}-{tag.abi}: {wheel.name}"
            )
        # Maturin emits compressed platform tags (for example both
        # `manylinux_2_17_aarch64` and its `manylinux2014_aarch64` alias) for
        # installer compatibility. Every platform tag must map to the same
        # known family; mixed or unknown platforms fail closed.
        families = {
            family_for_platform_tag(t.platform)
            for t in tags
            if family_for_platform_tag(t.platform) is not None
        }
        if not families:
            raise SystemExit(f"::error::unapproved wheel platform: {wheel.name}")
        if len(families) != 1:
            raise SystemExit(
                f"::error::wheel spans multiple platform families: {wheel.name}"
            )
        family = families.pop()
        if family not in WHEEL_GROUPS[group][1]:
            raise SystemExit(
                f"::error::unapproved {group} wheel target {family}: {wheel.name}"
            )
        key = family if group == "default" else f"{family}@{tag.abi}"
        if key in targets:
            raise SystemExit(f"::error::duplicate wheel target {key}: {wheel.name}")
        targets[key] = wheel.name
        covered[group].add(family)

    for group, (_tags, expected) in WHEEL_GROUPS.items():
        if covered[group] != set(expected):
            missing = set(expected) - covered[group]
            extra = covered[group] - set(expected)
            raise SystemExit(
                f"::error::{group} wheel target set mismatch: "
                f"missing={sorted(missing)} extra={sorted(extra)}"
            )
    if version is None or sdists[0].name != f"eggress-{version}.tar.gz":
        raise SystemExit(
            f"::error::sdist version does not match wheels: {sdists[0].name}"
        )
    if not re.fullmatch(r"eggress-[0-9]+\.[0-9]+\.[0-9]+\.tar\.gz", sdists[0].name):
        raise SystemExit(f"::error::unexpected sdist filename: {sdists[0].name}")
    if any("debug" in path.name.lower() for path in [*wheels, *sdists]):
        raise SystemExit("::error::debug artifact found")

    return {"version": version, **targets, "sdist": sdists[0].name}


def main() -> int:
    result = validate()
    print("approved artifact set:")
    for family in sorted(EXPECTED_FAMILIES):
        print(f"  {family}: {result[family]}")
    for family in sorted(EXPECTED_FREE_THREADED_FAMILIES):
        print(f"  {family} (free-threaded): {result[f'{family}@{FREE_THREADED_TAGS[1]}']}")
    print(f"  sdist: {result['sdist']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
