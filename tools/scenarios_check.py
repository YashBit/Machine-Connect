#!/usr/bin/env python3
"""Checks docs/scenarios.md against the tests (P7).

- An `active` scenario must have a test whose name starts with its ID
  (`AMT-03` -> `amt_03_...`) somewhere under its Test path.
- A `tool` scenario's Test path must exist.
- Any test named like a scenario ID must be listed in the catalogue.

    python3 tools/scenarios_check.py
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CATALOGUE = ROOT / "docs" / "scenarios.md"
ID_RE = re.compile(r"^[A-Z]{3}-\d{2}$")
TEST_FN_RE = re.compile(r"\b(?:fn|def)\s+(?:test_)?([a-z]{3}_\d{2})_\w*")
SEARCH_DIRS = ["crates", "apps", "tests", "sdk", "tools"]
STATUSES = {"active", "pending", "tool"}


def read_catalogue() -> list[dict]:
    rows = []
    for line in CATALOGUE.read_text(encoding="utf-8").splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) >= 5 and ID_RE.match(cells[0]):
            rows.append({"id": cells[0], "paths": cells[3], "status": cells[4]})
    return rows


def test_ids_in(path: Path) -> set[str]:
    files = [path] if path.is_file() else [
        p for p in path.rglob("*") if p.suffix in {".rs", ".py"} and "target" not in p.parts
    ]
    found = set()
    for f in files:
        for match in TEST_FN_RE.finditer(f.read_text(encoding="utf-8", errors="replace")):
            found.add(match.group(1))
    return found


def main() -> int:
    errors = []
    rows = read_catalogue()
    listed = {r["id"].lower().replace("-", "_") for r in rows}
    seen = set()
    for row in rows:
        sid, status = row["id"], row["status"]
        if sid in seen:
            errors.append(f"{sid}: listed twice")
        seen.add(sid)
        if status not in STATUSES:
            errors.append(f"{sid}: status '{status}' is not one of {sorted(STATUSES)}")
            continue
        if status == "pending":
            continue
        paths = [ROOT / p.strip().strip("`") for p in row["paths"].split(",") if p.strip()]
        missing = [p for p in paths if not p.exists()]
        if not paths or missing:
            errors.append(f"{sid}: test path missing: {', '.join(str(p.relative_to(ROOT)) for p in missing) or '(none)'}")
            continue
        if status == "active":
            prefix = sid.lower().replace("-", "_")
            if not any(prefix in test_ids_in(p) for p in paths):
                errors.append(f"{sid}: no test named {prefix}_... under {row['paths']}")

    for d in SEARCH_DIRS:
        base = ROOT / d
        if base.exists():
            for tid in sorted(test_ids_in(base) - listed):
                errors.append(f"test prefix {tid}_ is not in docs/scenarios.md")

    for error in errors:
        print(f"scenarios_check: {error}")
    if errors:
        return 1
    print(f"scenarios_check: {len(rows)} scenarios, all accounted for")
    return 0


if __name__ == "__main__":
    sys.exit(main())
