#!/usr/bin/env python3
"""Update copyright year ranges in tracked regular files."""

from __future__ import annotations

import os
import re
import subprocess
import sys
from datetime import date
from pathlib import Path
from typing import List

ROOT = Path(__file__).resolve().parent.parent


def tracked_files() -> List[str]:
    try:
        result = subprocess.run(
            ["git", "ls-files", "-z"], cwd=ROOT, capture_output=True, check=False
        )
    except OSError as error:
        raise RuntimeError(f"Could not run git: {error}") from error
    if result.returncode:
        raise RuntimeError(result.stderr.decode(errors="replace").strip() or "git ls-files failed")
    return [os.fsdecode(name) for name in result.stdout.split(b"\0") if name]


def updated_content(content: bytes, year: int) -> bytes:
    """Apply the two legacy year-range substitutions without changing other bytes."""
    current = str(year).encode("ascii")
    previous = str(year - 1).encode("ascii")
    content = re.sub(rb"(Copyright .* 20..)-20..", lambda match: match.group(1) + b"-" + current, content)
    pattern = re.compile(rb"(Copyright .* " + re.escape(previous) + rb") ")
    return pattern.sub(lambda match: match.group(1) + b"-" + current + b" ", content)


def main() -> int:
    year = date.today().year
    try:
        files = tracked_files()
        for name in files:
            path = ROOT / name
            if path.is_symlink() or not path.is_file():
                continue
            try:
                original = path.read_bytes()
                updated = updated_content(original, year)
                if updated != original:
                    path.write_bytes(updated)
            except OSError as error:
                raise RuntimeError(f"Could not update {name}: {error}") from error
    except RuntimeError as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
