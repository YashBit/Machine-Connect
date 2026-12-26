#!/usr/bin/env python3
"""Checks that every crate version new to Cargo.lock was published at least 14 days ago
(CONTRIBUTING.md §5: a new release can carry a bug or worse before anyone notices).

"New" means: in Cargo.lock now, but not in Cargo.lock at a git revision (HEAD by
default). Each new version's publish date comes from crates.io, one request a second
as its data access policy asks. Standard library only; needs network access.

    python3 tools/crate_age_check.py                  # compare with HEAD
    python3 tools/crate_age_check.py --since main     # compare with another revision
"""

import argparse
import datetime as dt
import json
import subprocess
import sys
import time
import tomllib
import urllib.request

MIN_AGE = dt.timedelta(days=14)
API = "https://crates.io/api/v1/crates/{name}/{version}"
USER_AGENT = "liquid-gate crate_age_check (https://github.com/Cantor8/liquid_gate)"


def registry_packages(lock_text: str) -> set[tuple[str, str]]:
    """The (name, version) pairs in a Cargo.lock that come from crates.io."""
    if not lock_text:
        return set()
    lock = tomllib.loads(lock_text)
    return {
        (package["name"], package["version"])
        for package in lock.get("package", [])
        if package.get("source", "").startswith("registry+")
    }


def lock_at(revision: str) -> str:
    """Cargo.lock as it was at `revision`, or empty if it didn't exist there."""
    result = subprocess.run(
        ["git", "show", f"{revision}:Cargo.lock"], capture_output=True, text=True
    )
    return result.stdout if result.returncode == 0 else ""


def published(name: str, version: str) -> dt.datetime:
    request = urllib.request.Request(
        API.format(name=name, version=version), headers={"User-Agent": USER_AGENT}
    )
    with urllib.request.urlopen(request, timeout=20) as response:
        created = json.load(response)["version"]["created_at"]
    return dt.datetime.fromisoformat(created.replace("Z", "+00:00"))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--since", default="HEAD", help="git revision to compare with")
    args = parser.parse_args()

    with open("Cargo.lock", encoding="utf-8") as lock_file:
        current = registry_packages(lock_file.read())
    new = sorted(current - registry_packages(lock_at(args.since)))
    if not new:
        print(f"crate_age_check: no crate versions new since {args.since}")
        return 0

    now = dt.datetime.now(dt.timezone.utc)
    too_new = []
    for index, (name, version) in enumerate(new):
        if index:
            time.sleep(1)
        age = now - published(name, version)
        verdict = "ok" if age >= MIN_AGE else "TOO NEW"
        print(f"  {verdict:7}  {name} {version}  ({age.days} days)")
        if age < MIN_AGE:
            too_new.append(name)

    if too_new:
        print(
            f"crate_age_check: {len(too_new)} of {len(new)} new versions are younger than "
            f"{MIN_AGE.days} days. Pin an older one: cargo update -p NAME --precise VERSION"
        )
        return 1
    print(f"crate_age_check: {len(new)} new versions, all at least {MIN_AGE.days} days old")
    return 0


if __name__ == "__main__":
    sys.exit(main())