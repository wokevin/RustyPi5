#!/usr/bin/env python3
"""Copyright-header checks shared by the devtool and its Git hook."""

from __future__ import annotations

import re
from pathlib import Path
from typing import Iterable, List, Union

_YEAR = re.compile(r"\d{4}")


def copyright_years_from_text(text: str) -> List[int]:
    """Return every four-digit year on lines containing ``Copyright``."""
    return [int(year) for line in text.splitlines() if "Copyright" in line for year in _YEAR.findall(line)]


def copyright_years(file: Union[str, Path]) -> List[int]:
    """Return the copyright years found in a UTF-8 source file."""
    return copyright_years_from_text(Path(file).read_text(encoding="utf-8", errors="replace"))


def has_license_notice(text: str) -> bool:
    """Accept a dated copyright notice or the project's dual-license SPDX identifier."""
    return bool(copyright_years_from_text(text)) or any(
        re.fullmatch(r"\s*(?://|#+|/\*|\*)\s*SPDX-License-Identifier:\s*MIT OR Apache-2\.0\s*(?:\*/)?\s*", line)
        for line in text.splitlines()
    )


def copyright_check_files(source_files: Iterable[Union[str, Path]]) -> bool:
    """Report the first source file without a copyright or license notice."""
    for source_file in sorted(source_files, key=str):
        print(f"Checking for copyright: {source_file}")
        text = Path(source_file).read_text(encoding="utf-8", errors="replace")
        if not has_license_notice(text):
            print("\tMissing dated copyright notice or project SPDX identifier")
            return False
    return True
