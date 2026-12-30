#!/usr/bin/env python3
"""Checks the Rust safety rules the compiler can't. Run from anywhere; exits 1 with a list when a rule is broken.

The rules are in docs/rust/crates-and-ci.md, under Lints:
- `unsafe` only in the three crates that talk to Windows and the hardware.
- Only cs-hw-nct67xx may use the fan-writing feature of cs-hw-pawnio. Cargo merges features, so rustc wouldn't notice.
- A plugin never opens a USB device itself.
"""
import re
import sys
import tomllib
from pathlib import Path

UNSAFE_CRATES = {"cs-hw-pawnio", "cs-hw-adl", "cs-win"}
# These may say "deny" instead of "forbid", for the one macro that needs it.
DENY_CRATES = {"cs-guardian", "cs-core", "cs-app"}
WRITERS = {"cs-hw-nct67xx"}
USB_CRATES = {"hidapi", "nusb", "rusb"}


def dependencies(manifest):
    """Every dependency table, also the ones for one platform, as (real crate name, its settings)."""
    for table in [manifest, *manifest.get("target", {}).values()]:
        for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
            for name, spec in table.get(kind, {}).items():
                spec = spec if isinstance(spec, dict) else {}
                yield spec.get("package", name), spec


def check(root):
    problems = []
    workspace = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    lints = workspace["workspace"]["lints"]["rust"]
    if lints.get("unsafe_code") != "forbid":
        problems.append('Cargo.toml: workspace.lints.rust.unsafe_code must be "forbid"')
    for name, spec in workspace["workspace"].get("dependencies", {}).items():
        # A feature named here would reach every crate that uses the dependency.
        if isinstance(spec, dict) and spec.get("package", name) == "cs-hw-pawnio" and "write" in spec.get("features", []):
            problems.append("Cargo.toml: the write feature of cs-hw-pawnio may not be set for the whole workspace")

    for path in sorted([*root.glob("crates/*/Cargo.toml"), *root.glob("plugins/*/Cargo.toml")]):
        where = path.relative_to(root).as_posix()
        manifest = tomllib.loads(path.read_text(encoding="utf-8"))
        crate = manifest["package"]["name"]
        own = manifest.get("lints", {})
        if own.get("workspace") is not True:
            level = own.get("rust", {}).get("unsafe_code")
            level = level.get("level") if isinstance(level, dict) else level
            allowed = {"forbid"} | ({"deny"} if crate in DENY_CRATES else set()) | ({"allow", "deny"} if crate in UNSAFE_CRATES else set())
            if level not in allowed:
                problems.append(f"{where}: {crate} may not set unsafe_code to {level!r}")
        for name, spec in dependencies(manifest):
            if name == "cs-hw-pawnio" and "write" in spec.get("features", []) and crate not in WRITERS:
                problems.append(f"{where}: only cs-hw-nct67xx may write to the fan chip")
            if name in USB_CRATES and crate not in {"cs-core", "cs-win"}:
                problems.append(f"{where}: {crate} may not open USB devices ({name})")
        if crate not in UNSAFE_CRATES | DENY_CRATES:
            for source in path.parent.rglob("*.rs"):
                if re.search(r"#!?\[\s*(?:allow|expect|warn)\s*\([^)]*\bunsafe_code\b", source.read_text(encoding="utf-8")):
                    problems.append(f"{source.relative_to(root).as_posix()}: may not switch the unsafe_code lint off")
    return problems


def main():
    problems = check(Path(__file__).resolve().parent.parent)
    for problem in problems:
        print(problem)
    print(f"{len(problems)} broken rules" if problems else "Rust safety rules: fine")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
