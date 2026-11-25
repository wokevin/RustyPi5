#!/usr/bin/env python3
"""Copyright-header checks shared by the devtool and its Git hook."""

from __future__ import annotations

import re
from datetime import date
from pathlib import Path
from typing import Iterable, List, Optional, Union

_YEAR = re.compile(r"\d{4}")


def copyright_years_from_text(text: str) -> List[int]:
    """Return every four-digit year on lines containing ``Copyright``."""
    return [int(year) for line in text.splitlines() if "Copyright" in line for year in _YEAR.findall(line)]


def copyright_years(file: Union[str, Path]) -> List[int]:
    """Return the copyright years found in a UTF-8 source file."""
    return copyright_years_from_text(Path(file).read_text(encoding="utf-8", errors="replace"))


def copyright_check_files(
    source_files: Iterable[Union[str, Path]], *, current_year: Optional[int] = None
) -> bool:
    """Check files in sorted order and report the first missing current-year header."""
    year = date.today().year if current_year is None else current_year
    for source_file in sorted(source_files, key=str):
        print(f"Checking for copyright: {source_file}")
        years = copyright_years(source_file)
        if year not in years:
            print(f"\tOnly found years: {years}")
            return False
    return True
