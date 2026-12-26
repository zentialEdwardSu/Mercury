"""Exercise the release workflow without invoking any platform toolchains."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch
import zipfile

import release


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def sources(self):
        for name in ("client/package.json", "client/package-lock.json", "client/src-tauri/tauri.conf.json",
                     "kindle/package/manifest.json", "client/src-tauri/Cargo.toml", "client/src-tauri/Cargo.lock",
                     "kindle/agent/Cargo.toml", "Cargo.lock"):
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(release.ROOT / name, path)
        return release.version_edits(self.root, "2.34.56")

    def test_versions_and_android_codes(self):
        self.assertEqual(release.android_code(release.version_arg("1.1.12")), 1001012)
        for invalid in ("1.1", "1.01.1", "v1.1.12", "1.1.1000", "1.1000.0", "2100.0.1", "../1.2.3"):
            with self.subTest(invalid=invalid), self.assertRaises(argparse.ArgumentTypeError):
                release.version_arg(invalid)

    def test_version_changes_only_touch_application_entries_and_round_trip(self):
        edits = self.sources()
        with release.versioned_sources(edits, keep=False):
            for path, (original, _) in edits.items():
                if path.suffix == ".json":
                    expected = json.loads(original)
                    expected["version"] = [2, 34, 56] if path.name == "manifest.json" else "2.34.56"
                    if path.name == "package-lock.json":
                        expected["packages"][""]["version"] = "2.34.56"
                    self.assertEqual(json.loads(path.read_bytes()), expected)
                else:
                    expected = tomllib.loads(original.decode())
                    if path.name == "Cargo.lock":
                        name = "mercury-agent" if path.parent == self.root else "mercury"
                        app, = (p for p in expected["package"] if p["name"] == name)
                    else:
                        app = expected["package"]
                    app["version"] = "2.34.56"
                    self.assertEqual(tomllib.loads(path.read_text(encoding="utf-8")), expected)
        for path, (original, _) in edits.items():
            self.assertEqual(path.read_bytes(), original)

    def test_keep_version_requires_success(self):
        edits = self.sources()
        with self.assertRaises(KeyboardInterrupt), release.versioned_sources(edits, keep=True):
            raise KeyboardInterrupt
        for path, (original, _) in edits.items():
            self.assertEqual(path.read_bytes(), original)
        with release.versioned_sources(edits, keep=True):
            pass
        self.assertEqual(release.version_edits(self.root, "2.34.56"), {})

    def test_bad_lockfile_stops_before_any_edits(self):
        edits = self.sources()
        (self.root / "Cargo.lock").write_text("version = 4\n", encoding="ascii")
        with self.assertRaisesRegex(ValueError, "mercury-agent"):
            release.version_edits(self.root, "2.34.56")
        for path, (original, _) in edits.items():
            if path != self.root / "Cargo.lock":
                self.assertEqual(path.read_bytes(), original)

    @unittest.skipUnless(sys.platform == "win32", "uses the Windows build lock")
    def test_failed_build_leaves_no_packages_and_can_retry(self):
        edits = self.sources()
        args = argparse.Namespace(version="2.34.56", out=None, dry_run=False, keep_version=True,
                                  android_sdk=self.root, zig=sys.executable)
        output = self.root / "dist/2.34.56"

        def fail(stage, *args):
            (stage / "unfinished.zip").write_bytes(b"partial")
            raise ValueError("simulated Android failure")

        with patch.object(release, "ROOT", self.root), patch.object(release, "build", side_effect=fail) as builder:
            with self.assertRaisesRegex(ValueError, "simulated Android failure"):
                release.release(args)
            self.assertEqual(list(output.parent.iterdir()), [])
            for path, (original, _) in edits.items():
                self.assertEqual(path.read_bytes(), original)
            builder.side_effect = None
            release.release(args)
            self.assertTrue(output.is_dir())
            with self.assertRaisesRegex(ValueError, "already exists"):
                release.release(args)
            self.assertEqual(builder.call_count, 2)

    def test_archive_and_checksums(self):
        names = ["windows.zip", "android.apk", "kindle.kpkg"]
        for name in names:
            (self.root / name).write_bytes(name.encode())
        release.bundle(self.root, "2.34.56")
        combined = "Mercury-2.34.56-All.zip"
        with zipfile.ZipFile(self.root / combined) as archive:
            self.assertCountEqual(archive.namelist(), names)
            for name in names:
                self.assertEqual(archive.read(name), name.encode())
        lines = (self.root / "SHA256SUMS.txt").read_text(encoding="ascii").splitlines()
        self.assertCountEqual(lines, [f"{hashlib.sha256((self.root / name).read_bytes()).hexdigest()}  {name}"
                                      for name in names + [combined]])
