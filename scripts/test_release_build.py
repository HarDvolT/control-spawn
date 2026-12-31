"""Tests for release-build.py, with made-up crates. python -m unittest discover -s scripts"""
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("release_build", Path(__file__).with_name("release-build.py"))
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)


class Made(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.write("LICENSE", "MPL text")

    def write(self, path, text):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")
        return file

    def crate(self, name, licence, files=(), folder=None, ours=False, repository=None, bins=()):
        folder = folder or f"registry/{name}"
        for file in files:
            self.write(f"{folder}/{file}", f"{file} of {name}")
        manifest = self.write(f"{folder}/Cargo.toml", "")
        return {"id": name, "name": name, "version": "1.0.0", "license": licence, "manifest_path": str(manifest),
                "source": None if ours else "registry", "repository": repository,
                "targets": [{"name": b, "kind": ["bin"]} for b in bins]}

    def collect(self, *packages):
        return release.collect(list(packages), self.root, self.root / "out")

    def test_expressions(self):
        self.assertTrue(release.offers("MIT OR Apache-2.0", {"Apache-2.0"}))
        self.assertTrue(release.offers("MIT/Apache-2.0", {"Apache-2.0"}))
        self.assertFalse(release.offers("MIT AND Apache-2.0", {"Apache-2.0"}))
        self.assertFalse(release.offers("(MIT OR Apache-2.0) AND Unicode-3.0", {"Apache-2.0"}))
        self.assertFalse(release.offers("Apache-2.0 WITH LLVM-exception", {"Apache-2.0"}))
        self.assertFalse(release.offers("", {"Apache-2.0"}))

    def test_a_missing_text_is_reported(self):
        _, missing = self.collect(self.crate("lonely", "MIT"))
        self.assertEqual(len(missing), 1)
        self.assertIn("lonely", missing[0])

    def test_a_text_added_by_hand_counts(self):
        self.write("installer/licences/lonely/LICENSE", "the text")
        _, missing = self.collect(self.crate("lonely", "MIT"))
        self.assertEqual(missing, [])
        self.assertTrue((self.root / "out/lonely-1.0.0/LICENSE").is_file())

    def test_stand_ins(self):
        rows, missing = self.collect(
            self.crate("first", "MIT", ["LICENSE"], repository="https://example.invalid/one"),
            self.crate("second", "MIT", repository="https://example.invalid/one"),
            self.crate("third", "Apache-2.0", ["LICENSE-APACHE"]),
            self.crate("fourth", "MIT OR Apache-2.0"),
        )
        self.assertEqual(missing, [])
        self.assertEqual({r[0]: r[3] for r in rows}["second"], "first, same project")
        self.assertTrue((self.root / "out/fourth-1.0.0/LICENSE-APACHE").is_file())

    def test_ported_code_needs_its_notice(self):
        _, missing = self.collect(self.crate("port", "MPL-2.0 AND MIT", ours=True))
        self.assertEqual(len(missing), 1)
        _, missing = self.collect(self.crate("port2", "MPL-2.0 AND MIT", ["LICENSE-other.txt"], ours=True))
        self.assertEqual(missing, [])

    def test_slint_needs_the_royalty_free_text(self):
        licence = "GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0"
        _, missing = self.collect(self.crate("slint", licence, ["LICENSES/GPL-3.0-only.txt"]))
        self.assertEqual(len(missing), 1)
        self.write("installer/licences/slint/LicenseRef-Slint-Royalty-free-2.0.md", "the text")
        _, missing = self.collect(self.crate("slint", licence, ["LICENSES/GPL-3.0-only.txt"]))
        self.assertEqual(missing, [])

    def test_only_normal_dependencies_ship(self):
        def node(name, *deps):
            return {"id": name, "deps": [{"pkg": d, "dep_kinds": [{"kind": k}]} for d, k in deps]}

        meta = {
            "packages": [{"id": n, "name": n, "version": "1"} for n in ("app", "used", "deeper", "tool", "tester")],
            "resolve": {"nodes": [node("app", ("used", None), ("tool", "build"), ("tester", "dev")), node("used", ("deeper", None)),
                                  node("deeper"), node("tool"), node("tester")]},
        }
        self.assertEqual([p["name"] for p in release.closure(meta, ["app"])], ["app", "deeper", "used"])

    def test_the_plugins_come_from_the_workspace(self):
        self.write("plugins/lamp/plugin.json", json.dumps({"id": "com.example.lamp", "backend": {"run": "lamp.exe"}}))
        packages = [
            self.crate("cs-app", "MPL-2.0", folder="crates/cs-app", bins=["window"]),
            self.crate("cs-core", "MPL-2.0", folder="crates/cs-core", bins=["core"]),
            self.crate("lamp", "MPL-2.0", folder="plugins/lamp", bins=["lamp", "lamp-tool"]),
        ]
        meta = {"workspace_root": str(self.root), "workspace_members": [p["id"] for p in packages], "packages": packages}
        self.assertEqual([(e["bin"], e["to"]) for e in release.shipped(meta)],
                         [("window", "."), ("core", "."), ("lamp", "plugins/com.example.lamp")])
        self.assertEqual(release.plugins(meta), [{"package": "lamp", "program": "lamp", "id": "com.example.lamp",
                                                  "manifest": str(self.root / "plugins/lamp/plugin.json")}])

    def test_the_budget_is_in_the_document(self):
        text = (release.ROOT / "docs/rust/app.md").read_text(encoding="utf-8")
        self.assertEqual(release.download_budget(text), 40_000_000)

    def test_over_budget_fails(self):
        self.assertTrue(release.size_table([("a.exe", 1)], 1, 40, 40)[1])
        table, fits = release.size_table([("a.exe", 1)], 1, 41, 40)
        self.assertFalse(fits)
        self.assertIn("none in app.md", table)


if __name__ == "__main__":
    unittest.main()
