#!/usr/bin/env python3
"""The release build that releases nothing. Run by .github/workflows/rust-release-build.yml, one step per command:

    build      compile the window, the core and every plugin in the workspace, and lay them out in out/
    licences   collect the licence text of everything in those programs; fails if one is missing
    sbom       write the parts lists (CycloneDX)
    sizes      compare the sizes with docs/rust/app.md; fails above a budget

`plugins` prints the workspace's plugins as JSON. The preview's installer and its checks take their list from there.
"""
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "out"
TARGET = "x86_64-pc-windows-msvc"
# The window and the core. The plugins are whatever the workspace holds under plugins/.
OWN = ("cs-app", "cs-core")
# Texts that no crate carries, added by hand: installer/licences/<crate>/.
BY_HAND = "installer/licences"
LICENCE_NAME = re.compile(r"^(licen[cs]e|copying|copyright|unlicense)(?!.*\.rs$)", re.IGNORECASE)
NOTICE_NAME = re.compile(r"^notice(?!.*\.rs$)", re.IGNORECASE)


def metadata():
    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET]
    return json.loads(subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout)


def shipped(meta):
    """What we ship: one entry per program, with the folder it goes in and its plugin.json."""
    members = set(meta["workspace_members"])
    root = Path(meta["workspace_root"])
    found = []
    for package in sorted(meta["packages"], key=lambda p: p["name"]):
        if package["id"] not in members:
            continue
        folder = Path(package["manifest_path"]).parent
        if folder.parent == root / "plugins":
            # plugin.json says which program the core starts. Other programs of the crate are our own tools.
            manifest = json.loads((folder / "plugin.json").read_text(encoding="utf-8"))
            program = manifest["backend"]["run"].removesuffix(".exe")
            found.append({"package": package, "bin": program, "to": f"plugins/{manifest['id']}", "manifest": folder / "plugin.json"})
        elif package["name"] in OWN:
            bins = [t["name"] for t in package["targets"] if "bin" in t["kind"]]
            found += [{"package": package, "bin": name, "to": ".", "manifest": None} for name in bins]
    missing = set(OWN) - {entry["package"]["name"] for entry in found}
    if missing:
        raise SystemExit(f"not in the workspace, or without a program: {', '.join(sorted(missing))}")
    return found


def plugins(meta):
    """The plugins among what we ship: the package to build, its program, its id and its plugin.json."""
    return [{"package": entry["package"]["name"], "program": entry["bin"], "id": entry["to"].removeprefix("plugins/"),
             "manifest": str(entry["manifest"])} for entry in shipped(meta) if entry["manifest"]]


def list_plugins():
    print(json.dumps(plugins(metadata())))
    return 0


def build():
    meta = metadata()
    programs = shipped(meta)
    command = ["cargo", "auditable", "build", "--release", "--locked"]
    for name in sorted({entry["package"]["name"] for entry in programs}):
        command += ["-p", name]
    for entry in programs:
        command += ["--bin", entry["bin"]]
    print(" ".join(command), flush=True)
    subprocess.run(command, cwd=ROOT, check=True)

    built = Path(meta["target_directory"]) / "release"
    shutil.rmtree(OUT, ignore_errors=True)
    (OUT / "symbols").mkdir(parents=True)
    for entry in programs:
        folder = OUT / "ship" / entry["to"]
        folder.mkdir(parents=True, exist_ok=True)
        shutil.copy2(built / f"{entry['bin']}.exe", folder)
        if entry["manifest"]:
            shutil.copy2(entry["manifest"], folder)
        # The linker names the symbol file with underscores.
        shutil.copy2(built / f"{entry['bin'].replace('-', '_')}.pdb", OUT / "symbols")
    return 0


def closure(meta, roots):
    """The packages whose code can end up in these programs: normal dependencies only, not tests or build tools."""
    nodes = {node["id"]: node for node in meta["resolve"]["nodes"]}
    seen, todo = set(), list(roots)
    while todo:
        current = todo.pop()
        if current in seen:
            continue
        seen.add(current)
        todo += [d["pkg"] for d in nodes[current]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return sorted((p for p in meta["packages"] if p["id"] in seen), key=lambda p: (p["name"], p["version"]))


def offers(expression, have):
    """Whether a licence expression (SPDX) can be met with the licences in `have` alone."""
    tokens = re.findall(r"\(|\)|[^\s()]+", expression.replace("/", " OR "))

    def either():
        result = every()
        while tokens and tokens[0] == "OR":
            tokens.pop(0)
            result = every() or result
        return result

    def every():
        result = one()
        while tokens and tokens[0] == "AND":
            tokens.pop(0)
            result = one() and result
        return result

    def one():
        token = tokens.pop(0)
        if token == "(":
            result = either()
            tokens.pop(0)
            return result
        if tokens and tokens[0] == "WITH":
            tokens.pop(0)
            token = f"{token} WITH {tokens.pop(0)}"
        return token in have

    return bool(tokens) and either()


def files_in(folder, pattern):
    return sorted(p for p in folder.iterdir() if p.is_file() and pattern.match(p.name)) if folder.is_dir() else []


def licence_files(package, root):
    folder = Path(package["manifest_path"]).parent
    found = files_in(folder, LICENCE_NAME)
    for inner in ("LICENSES", "licenses"):
        found += sorted(p for p in (folder / inner).rglob("*") if p.is_file())
    if package.get("license_file"):
        found.append(folder / package["license_file"])
    by_hand = root / BY_HAND / package["name"]
    if by_hand.is_dir():
        found += sorted(p for p in by_hand.iterdir() if p.is_file())
    # Windows sees LICENSES and licenses as one folder.
    return list({os.path.normcase(p.resolve()): p for p in found if p.is_file()}.values())


def keep(files, folder):
    folder.mkdir(parents=True, exist_ok=True)
    for file in files:
        shutil.copyfile(file, folder / file.name)


def collect(packages, root, out):
    """Copies the texts of these crates into `out`. Gives back the index rows and what is missing."""
    own = {p["id"]: licence_files(p, root) for p in packages}
    # The Apache text most crates carry is the one with nobody's name filled in.
    apache = [f for files in own.values() for f in files if "apache" in f.name.lower()]
    common = Counter(hashlib.sha256(f.read_bytes()).digest() for f in apache).most_common(1)
    apache = next((f for f in apache if hashlib.sha256(f.read_bytes()).digest() == common[0][0]), None)

    rows, missing = [], []
    for package in packages:
        name, version = package["name"], package["version"]
        expression = package.get("license") or ""
        files, source = own[package["id"]], "its own files"
        if package.get("source") is None:
            # Ours: the repository's LICENSE, plus the notices of what a crate ported.
            if not offers(expression, {"MPL-2.0"}) and not files:
                missing.append(f"{name}: {expression} needs a notice beside its Cargo.toml")
            files, source = [root / "LICENSE", *files], "the repository"
        elif not files:
            # Crates of one project often carry the text only once.
            sibling = next((p for p in packages if own[p["id"]] and p.get("repository") and p["repository"] == package.get("repository") and p.get("license") == package.get("license")), None)
            if sibling:
                files, source = own[sibling["id"]], f"{sibling['name']}, same project"
            # These two texts are the same for everyone. MIT and BSD name their owner, so no stand-in will do.
            elif apache and offers(expression, {"Apache-2.0"}):
                files, source = [apache], "the standard Apache-2.0 text"
            elif offers(expression, {"MPL-2.0"}):
                files, source = [root / "LICENSE"], "the standard MPL-2.0 text"
            else:
                missing.append(f"{name} {version} ({expression or 'no licence named'}): put its text in {BY_HAND}/{name}/")
                source = "MISSING"
        notices = files_in(Path(package["manifest_path"]).parent, NOTICE_NAME)
        if files or notices:
            keep([*files, *notices], out / f"{name}-{version}")
        rows.append((name, version, expression, source))

    # We may use Slint only under this licence, so another text of theirs (the GPL) doesn't count.
    slint = [p for p in packages if "LicenseRef-Slint" in (p.get("license") or "")]
    if slint and not any("royalty-free" in f.name.lower() for p in slint for f in own[p["id"]]):
        missing.append(f"Slint Royalty-free Licence 2.0: put its text in {BY_HAND}/slint/LicenseRef-Slint-Royalty-free-2.0.md")
    return rows, missing


def other_parts(packages, target, sysroot):
    """What is in our programs but is no crate: (name, version, licence, files that must exist)."""
    docs = sysroot / "share" / "doc" / "rust"
    library = [p for p in (docs / "COPYRIGHT-library.html", docs / "COPYRIGHT.html", docs / "COPYRIGHT") if p.is_file()]
    if library:
        library += sorted(p for p in [*docs.glob("LICENSE*"), *docs.glob("licenses/*")] if p.is_file())
    parts = [("Rust standard library", "", "MIT OR Apache-2.0", library)]
    names = {p["name"]: p["version"] for p in packages}
    if "cs-app" in names:
        font = ROOT / "crates/cs-app/assets/Geist-OFL.txt"
        parts.append(("Geist", "", "OFL-1.1", [font] if font.is_file() else []))
    if "skia-bindings" in names:
        # The build of skia-bindings downloads Skia ready-made, with its licence.
        skia = sorted(target.glob("release/build/skia-bindings*/**/LICENSE_SKIA"))[:1]
        parts.append(("Skia", names["skia-bindings"], "BSD-3-Clause", skia))
        inside = ROOT / BY_HAND / "skia-third-party.txt"
        # Written for one version. Another may hold other libraries, so its text has to be looked at again.
        fits = inside.is_file() and f"skia-bindings {names['skia-bindings']} " in inside.read_text(encoding="utf-8").split("\n", 1)[0]
        parts.append(("Libraries built into Skia", "", "", [inside] if fits else []))
    return parts


def bom(parts):
    components = [{"type": "library", "name": name, **({"version": version} if version else {})} for name, version, _, _ in parts]
    return {"bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1, "components": components}


def summary(text):
    print(text)
    if page := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(page, "a", encoding="utf-8") as file:
            file.write(text + "\n")


def licences():
    meta = metadata()
    packages = closure(meta, {entry["package"]["id"] for entry in shipped(meta)})
    out = OUT / "licences"
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    shutil.copyfile(ROOT / "LICENSE", out / "Control-Spawn-LICENSE.txt")
    rows, missing = collect(packages, ROOT, out)

    sysroot = Path(subprocess.run(["rustc", "--print", "sysroot"], cwd=ROOT, check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout.strip())
    parts = other_parts(packages, Path(meta["target_directory"]), sysroot)
    for name, version, expression, files in parts:
        if files:
            keep(files, out / name.lower().replace(" ", "-"))
        else:
            where = f"write {BY_HAND}/skia-third-party.txt" if name == "Libraries built into Skia" else "see other_parts in scripts/release-build.py"
            missing.append(f"{name}: its licence text was not found ({where})")
        rows.append((name, version, expression, "its own files" if files else "MISSING"))

    index = "".join(f"| {' | '.join(row)} |\n" for row in rows)
    (out / "INDEX.md").write_text(f"| Part | Version | Licence | Text from |\n|---|---|---|---|\n{index}", encoding="utf-8")
    (OUT / "sbom").mkdir(exist_ok=True)
    (OUT / "sbom" / "not-crates.cdx.json").write_text(json.dumps(bom(parts), indent=2), encoding="utf-8")

    summary(f"## Licences\n{len(rows)} parts, {len(missing)} texts missing.\n" + "".join(f"- {line}\n" for line in missing))
    return 1 if missing else 0


def sbom():
    meta = metadata()
    # Writes <crate>.cdx.json beside each Cargo.toml of the workspace.
    subprocess.run(["cargo", "cyclonedx", "--format", "json", "--target", TARGET], cwd=ROOT, check=True)
    (OUT / "sbom").mkdir(parents=True, exist_ok=True)
    for package in {entry["package"]["name"]: entry["package"] for entry in shipped(meta)}.values():
        file = Path(package["manifest_path"]).parent / f"{package['name']}.cdx.json"
        shutil.move(file, OUT / "sbom" / file.name)
    return 0


def download_budget(text):
    """The one size budget app.md has, in bytes. Read from there, so there is one place to change it."""
    row = re.search(r"^\| App download size[^|]*\|\s*(\d+) MB \|", text, re.MULTILINE)
    if not row:
        raise SystemExit("docs/rust/app.md has no 'App download size' row any more")
    return int(row[1]) * 1_000_000


def size_table(programs, unpacked, packed, budget):
    """`programs` is (name, bytes). Gives back the table and whether the budget holds."""
    def megabytes(size):
        return f"{size / 1_000_000:.1f} MB"

    fits = packed <= budget
    lines = ["| What | Size | Budget | Result |", "|---|---|---|---|"]
    lines += [f"| {name} | {megabytes(size)} | none in app.md | printed only |" for name, size in programs]
    lines.append(f"| Everything, unpacked | {megabytes(unpacked)} | none in app.md | printed only |")
    lines.append(f"| Download (zipped) | {megabytes(packed)} | {megabytes(budget)} | {'fits' if fits else '**over**'} |")
    return "\n".join(lines) + "\n", fits


def sizes():
    budget = download_budget((ROOT / "docs/rust/app.md").read_text(encoding="utf-8"))
    files = sorted(p for folder in ("ship", "licences") for p in (OUT / folder).rglob("*") if p.is_file())
    # There is no installer yet. A zip stands in for the download.
    with tempfile.TemporaryFile() as packed:
        with zipfile.ZipFile(packed, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
            for file in files:
                archive.write(file, file.relative_to(OUT))
        packed_size = packed.seek(0, os.SEEK_END)
    programs = [(p.name, p.stat().st_size) for p in files if p.suffix == ".exe"]
    table, fits = size_table(programs, sum(p.stat().st_size for p in files), packed_size, budget)
    (OUT / "sizes.md").write_text(table, encoding="utf-8")
    summary(f"## Sizes\n{table}")
    return 0 if fits else 1


if __name__ == "__main__":
    commands = {"build": build, "licences": licences, "sbom": sbom, "sizes": sizes, "plugins": list_plugins}
    if len(sys.argv) != 2 or sys.argv[1] not in commands:
        sys.exit(__doc__)
    sys.exit(commands[sys.argv[1]]())
