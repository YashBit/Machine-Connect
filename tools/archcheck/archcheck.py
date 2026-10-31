#!/usr/bin/env python3
"""Checks every workspace crate's dependencies against rules.toml (P6).

    python3 tools/archcheck/archcheck.py           # check; exit 1 on any violation
    python3 tools/archcheck/archcheck.py --table   # print the rules as a table

Reads `cargo metadata`, so it sees exactly what Cargo sees. Standard library only.
"""

import json
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RULES_PATH = Path(__file__).with_name("rules.toml")


def load_metadata() -> dict:
    try:
        out = subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--no-deps"],
            cwd=ROOT, check=True, capture_output=True, text=True,
        ).stdout
    except FileNotFoundError:
        sys.exit("archcheck: cargo not found on PATH (install Rust via rustup)")
    except subprocess.CalledProcessError as e:
        sys.exit(f"archcheck: cargo metadata failed:\n{e.stderr}")
    return json.loads(out)


def check(packages: dict, rules: dict, forbidden_features: set) -> list[str]:
    crates = rules.get("crates", {})
    errors = [f"{name}: no entry in rules.toml (every crate needs one)"
              for name in sorted(packages) if name not in crates]
    errors += [f"rules.toml: '{name}' is not a workspace crate"
               for name in sorted(crates) if name not in packages]

    for name, pkg in sorted(packages.items()):
        rule = crates.get(name)
        if rule is None:
            continue
        allow = set(rule.get("allow", []))
        dev_allow = allow | {"lg-testkit"} | set(rule.get("dev_allow", []))
        forbid_external = set(rule.get("forbid_external", []))

        for dep in pkg["dependencies"]:
            dep_name, kind = dep["name"], dep["kind"] or "normal"
            if dep_name in packages:
                allowed = dev_allow if kind == "dev" else allow
                if dep_name not in allowed:
                    errors.append(f"{name} -> {dep_name} ({kind}) is not allowed")
                if kind != "dev" and crates.get(dep_name, {}).get("dev_only"):
                    errors.append(f"{name} -> {dep_name} ({kind}): {dep_name} is dev-only")
                if kind != "dev":
                    for feature in dep.get("features", []):
                        if f"{dep_name}/{feature}" in forbidden_features:
                            errors.append(f"{name} enables {dep_name}/{feature} in a {kind} dependency")
            elif kind != "dev" and dep_name in forbid_external:
                errors.append(f"{name} -> {dep_name}: external crate forbidden here")
    return errors


def print_table(rules: dict) -> None:
    print("| Crate | May depend on |")
    print("|---|---|")
    for name, rule in sorted(rules.get("crates", {}).items()):
        allow = ", ".join(rule.get("allow", [])) or "nothing"
        if rule.get("dev_only"):
            allow += " (dev-only crate)"
        print(f"| `{name}` | {allow} |")


def main() -> int:
    rules = tomllib.loads(RULES_PATH.read_text(encoding="utf-8"))
    if "--table" in sys.argv:
        print_table(rules)
        return 0
    meta = load_metadata()
    packages = {p["name"]: p for p in meta["packages"]}
    forbidden = set(rules.get("features", {}).get("forbid_in_normal_deps", []))
    errors = check(packages, rules, forbidden)
    for error in errors:
        print(f"archcheck: {error}")
    if errors:
        return 1
    print(f"archcheck: {len(packages)} crates follow tools/archcheck/rules.toml")
    return 0


if __name__ == "__main__":
    sys.exit(main())
