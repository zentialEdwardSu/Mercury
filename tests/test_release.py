"""Exercise the release workflow without invoking any platform toolchains."""

import argparse
import base64
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
from unittest.mock import patch
import zipfile

import build
from tools import client, publish, release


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
        self.assertEqual(release.android_code(release.version_arg("0.0.1")), 1)
        for invalid in ("0.0.0", "1.1", "1.01.1", "v1.1.12", "1.1.1000", "1.1000.0", "2100.0.1", "../1.2.3"):
            with self.subTest(invalid=invalid), self.assertRaises(argparse.ArgumentTypeError):
                release.version_arg(invalid)

    def test_local_commands_cannot_inherit_a_distribution_identity(self):
        for target, module in (("windows", client), ("android", client), ("kindle", release.kindle)):
            method = target if target != "kindle" else "build"
            with self.subTest(target=target), patch.dict(os.environ, MERCURY_DISTRIBUTION="1"), \
                 patch.object(sys, "argv", ["build.py", target]), \
                 patch.object(build, "zig_tool"), patch.object(build, "android_sdk"), patch("builtins.print"), \
                 patch.object(module, method, return_value="test artifact") as builder:
                build.main()
                builder.assert_called_once()
                self.assertNotIn("MERCURY_DISTRIBUTION", os.environ)

    def test_distribution_identity_is_scoped_to_the_build_even_on_failure(self):
        observed = []

        def fake_build(*args, **kwargs):
            observed.append(os.environ.get("MERCURY_DISTRIBUTION"))
            if len(observed) == 3:
                raise ValueError("simulated Kindle failure")
            return self.root / "artifact"

        with patch.dict(os.environ, MERCURY_DISTRIBUTION="0"), \
             patch.object(client, "windows", fake_build), patch.object(client, "android", fake_build), \
             patch.object(release.kindle, "build", fake_build), patch.object(release.shutil, "copyfile"):
            with self.assertRaisesRegex(ValueError, "Kindle"):
                release.prepare(self.root, self.root, "zig", True)
            self.assertEqual(observed, ["1", "1", "1"])
            self.assertEqual(os.environ["MERCURY_DISTRIBUTION"], "0")

    def test_ci_builds_only_the_requested_platform(self):
        env = dict(GITHUB_REPOSITORY=release.REPOSITORY, GITHUB_REF="refs/heads/main",
                   GITHUB_EVENT_NAME="workflow_dispatch")
        for platform in release.PLATFORMS:
            root = self.root / platform
            artifact = self.root / f"{platform}.package"
            artifact.write_bytes(platform.encode())
            with self.subTest(platform=platform), patch.dict(os.environ, env, clear=True), \
                 patch.object(sys, "argv", ["publish", "build", platform]), patch.object(publish, "ROOT", root), \
                 patch.object(release, "version_edits", return_value={}), patch.object(publish, "android_sdk") as sdk, \
                 patch.object(publish, "zig_tool") as zig, patch.object(client, "windows", return_value=artifact) as win, \
                 patch.object(client, "android", return_value=artifact) as android, \
                 patch.object(release.kindle, "build", return_value=artifact) as kindle:
                publish.main()
                self.assertEqual([win.called, android.called, kindle.called],
                                 [platform == name for name in release.PLATFORMS])
                self.assertEqual((sdk.called, zig.called), (platform == "android", platform == "kindle"))
                stage = root / "dist" / release.app_config()["version"]
                name = "unsigned.apk" if platform == "android" else artifact.name
                self.assertEqual(list(stage.iterdir()), [stage / name])
                self.assertNotIn("MERCURY_DISTRIBUTION", os.environ)

    def test_manual_run_cannot_sign_or_publish_even_on_a_tag(self):
        for action in ("sign", "publish"):
            with self.subTest(action=action), patch.object(sys, "argv", ["publish", action]), \
                 patch.dict(os.environ, GITHUB_REPOSITORY=release.REPOSITORY, GITHUB_REF_TYPE="tag",
                            GITHUB_REF_NAME="v2.34.56", GITHUB_EVENT_NAME="workflow_dispatch"), \
                 patch("sys.stderr", io.StringIO()), self.assertRaises(SystemExit):
                publish.main()

    def test_sign_requires_three_nonempty_artifacts_from_the_same_version(self):
        stage = self.root / "dist/2.34.56"
        stage.mkdir(parents=True)
        with patch.object(sys, "argv", ["publish", "sign"]), patch.object(publish, "ROOT", self.root), \
             patch.dict(os.environ, GITHUB_REPOSITORY=release.REPOSITORY, GITHUB_REF_TYPE="tag",
                        GITHUB_REF_NAME="v2.34.56", GITHUB_EVENT_NAME="push"), \
             patch.object(publish, "android_sdk"), patch.object(release.AndroidKey, "take") as key, \
             patch.object(release, "finish") as sign:
            (stage / "unsigned.apk").write_bytes(b"apk")
            (stage / "Mercury-Windows-x64-2.34.56.zip").write_bytes(b"zip")
            with self.assertRaisesRegex(ValueError, "artifacts"):
                publish.main()
            package = stage / "mercury_2.34.56_kindlehf.kpkg"
            package.touch()
            with self.assertRaisesRegex(ValueError, "artifacts"):
                publish.main()
            key.assert_not_called()
            package.write_bytes(b"kpkg")
            publish.main()
            sign.assert_called_once()

    def test_android_dev_has_a_separate_id_but_uses_the_shared_jvm_namespace(self):
        namespace = release.app_config()["identifier"]
        info = (f"package: name='{namespace}.dev' versionName='0.0.1-dev' versionCode='1'\n"
                f"launchable-activity: name='{namespace}.MainActivity'\n"
                "application-label:'Mercury Dev'\n")
        with patch.object(client, "android_tools", return_value=self.root), \
             patch.object(client.subprocess, "check_output", return_value=info) as badging:
            def check():
                client.check_apk_identity("development.apk", self.root, version=client.DEV_VERSION,
                                          code=1, distribution=False)

            check()
            for bad in (info.replace(".dev'", "'"), info.replace("Mercury Dev", "Mercury"),
                        info.replace("0.0.1-dev", "1.2.0"), info.replace(".MainActivity", ".dev.MainActivity"),
                        info + "uses-permission: name='android.permission.REQUEST_INSTALL_PACKAGES'\n"):
                with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "identity"):
                    badging.return_value = bad
                    check()

    @unittest.skipUnless(sys.platform == "win32", "Windows packaging logic")
    def test_development_zip_has_a_distinct_name_version_and_executable(self):
        stage = self.root / "Mercury-Dev-Windows-x64-0.0.1-dev"
        stage.mkdir()
        for name in ("peer_connection_windows.dll", "vcruntime140.dll", "Install.ps1", "README.md"):
            (stage / name).write_bytes(b"placeholder")
        binary = self.root / "release/Mercury.exe"
        binary.parent.mkdir()
        binary.write_bytes(b"dev executable")
        with patch.dict(os.environ, MERCURY_DISTRIBUTION="0", CARGO_TARGET_DIR=str(self.root)), \
             patch.object(client, "TARGET", self.root), patch.object(client, "sdk_root", return_value=self.root), \
             patch.object(client, "npm"), patch.object(client, "run"), patch.object(client, "check_exe") as check:
            output = client.windows()
            self.assertEqual(output.name, stage.name + ".zip")
            check.assert_called_once_with(binary, "0.0.1-dev")
        with zipfile.ZipFile(output) as archive:
            self.assertNotIn("Mercury.exe", archive.namelist())
            self.assertEqual(archive.read("Mercury-Dev.exe"), b"dev executable")

    def test_apk_requires_jni_callbacks_in_the_application_namespace(self):
        sdk = self.root / "sdk"
        tools = sdk / "build-tools/37.0.0"
        tools.mkdir(parents=True)
        (tools / ("aapt2.exe" if os.name == "nt" else "aapt2")).touch()
        apk = self.root / "application.apk"
        identifier = release.app_config()["identifier"]
        info = (f"package: name='{identifier}' versionName='2.34.56' versionCode='2034056'\n"
                f"launchable-activity: name='{identifier}.MainActivity'\n"
                "application-label:'Mercury'\n"
                "uses-permission: name='android.permission.REQUEST_INSTALL_PACKAGES'\n"
                "native-code: 'arm64-v8a'\n")

        def make_apk(namespace):
            prefix = "Java_" + namespace.replace(".", "_") + "_"
            library = b"".join((prefix + name).encode() + b"\0" for name in (
                "DirectWatch_lost", "MainActivity_shareReady", "MainActivity_installerActive", "MercuryService_running",
                "MercuryService_working", "MercuryPlugin_visibility"))
            with zipfile.ZipFile(apk, "w") as archive:
                archive.writestr("lib/arm64-v8a/libmercury_lib.so", library)

        with patch.object(release.subprocess, "check_output", return_value=info), \
             patch.object(release.subprocess, "run") as verify:
            certificate = b"test signing certificate"
            fingerprint = hashlib.sha256(certificate).hexdigest()
            pem = ("-----BEGIN CERTIFICATE-----\n" + base64.encodebytes(certificate).decode("ascii")
                   + "-----END CERTIFICATE-----\n")
            verify.return_value.stdout = "V3.0 Signer: certificate DN: CN=Mercury\n" + pem
            make_apk("invalid.package")
            with self.assertRaisesRegex(ValueError, "JNI callback"):
                release.check_apk(apk, sdk, "2.34.56", fingerprint)
            verify.assert_not_called()
            make_apk(identifier)
            release.check_apk(apk, sdk, "2.34.56", fingerprint)
            verify.assert_called_once()
            self.assertIn("--print-certs-pem", verify.call_args.args[0])
            with self.assertRaisesRegex(ValueError, "certificate"):
                release.check_apk(apk, sdk, "2.34.56", "7a" * 32)
            verify.return_value.stdout = "V3.0 Signer: certificate DN: CN=Android Debug\n" + pem
            with self.assertRaisesRegex(ValueError, "debug key"):
                release.check_apk(apk, sdk, "2.34.56", fingerprint)
            for output in ("", f"V3.0 Signer: certificate SHA-256 digest: {fingerprint}\n", pem + pem):
                verify.return_value.stdout = output
                with self.assertRaisesRegex(ValueError, "Expected one Android signing certificate"):
                    release.check_apk(apk, sdk, "2.34.56", fingerprint)

    def test_release_requires_an_explicit_signing_identity(self):
        with patch.dict(os.environ, {}, clear=True), patch.object(release, "prepare") as build:
            with self.assertRaisesRegex(ValueError, "MERCURY_ANDROID_CERT_SHA256"):
                release.build(self.root, "1.0.0", self.root, "zig", False)
            build.assert_not_called()
            os.environ.update(MERCURY_ANDROID_CERT_SHA256="ab:" * 31 + "ab",
                              MERCURY_ANDROID_KEYSTORE_BASE64=" YW\nJj \r\n", MERCURY_ANDROID_KEY_ALIAS="release",
                              MERCURY_ANDROID_KEY_PASSWORD="example", MERCURY_ANDROID_STORE_PASSWORD="example")
            key = release.AndroidKey.take()
            self.assertEqual(key.keystore, b"abc")
            self.assertEqual(key.fingerprint, "ab" * 32)
            self.assertFalse(any(k.startswith("MERCURY_ANDROID_") for k in os.environ))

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
                                  android_sdk=self.root, zig=sys.executable, offline=True)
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

    def packages(self):
        names = ["Mercury-Windows-x64-2.34.56.zip", "Mercury-Android-arm64-2.34.56.apk",
                 "mercury_2.34.56_kindlehf.kpkg"]
        for name in names[:2]:
            (self.root / name).write_bytes(name.encode())
        manifest = json.loads((release.ROOT / "kindle/package/manifest.json").read_bytes())
        manifest["version"] = [2, 34, 56]
        with tarfile.open(self.root / names[-1], "w:gz") as archive:
            data = json.dumps(manifest).encode()
            member = tarfile.TarInfo("manifest.json")
            member.size = len(data)
            archive.addfile(member, io.BytesIO(data))
        release.bundle(self.root, "2.34.56")
        return names

    def test_archive_and_checksums(self):
        names = self.packages()
        combined = "Mercury-2.34.56-All.zip"
        with zipfile.ZipFile(self.root / combined) as archive:
            self.assertCountEqual(archive.namelist(), names)
            for name in names:
                self.assertEqual(archive.read(name), (self.root / name).read_bytes())
        lines = (self.root / "SHA256SUMS.txt").read_text(encoding="ascii").splitlines()
        self.assertCountEqual(lines, [f"{hashlib.sha256((self.root / name).read_bytes()).hexdigest()}  {name}"
                                      for name in names + [combined, "manifest.v2.json"]])
        index = json.loads((self.root / "manifest.v2.json").read_bytes())
        self.assertEqual(index["manifest_version"], 2)
        self.assertEqual(index["id"], "mercury")
        artifact, = index["packages"]["mercury"]["artifacts"]
        self.assertEqual(artifact["version"], [2, 34, 56])
        self.assertEqual(artifact["supported_platforms"], ["kindlehf"])
        self.assertEqual(artifact["sha256"], release.sha256(self.root / names[-1]))
        self.assertEqual(artifact["url"], "https://github.com/zentialEdwardSu/Mercury/releases/"
                         "download/v2.34.56/mercury_2.34.56_kindlehf.kpkg")
        publish.check_packages(self.root, "2.34.56")
        (self.root / names[0]).write_bytes(b"bad download")
        with self.assertRaisesRegex(ValueError, "checksums"):
            publish.check_packages(self.root, "2.34.56")

    def test_only_stable_published_versions_are_changelog_boundaries(self):
        entries = [{"tag_name": tag, "draft": draft, "prerelease": pre} for tag, draft, pre in [
            ("v1.9.0", False, False), ("v1.10.0", False, False),
            ("v1.11.0", True, False), ("v1.12.0", False, True), ("v2.0.0-beta", False, False),
        ]]
        self.assertEqual(publish.previous_tag("v1.13.0", entries), "v1.10.0")
        self.assertIsNone(publish.previous_tag("v1.0.0", []))
        with self.assertRaisesRegex(ValueError, "newer"):
            publish.previous_tag("v1.9.1", entries)
        with self.assertRaisesRegex(ValueError, "already"):
            publish.previous_tag("v1.11.0", entries)

    def test_changelog_uses_only_the_selected_interval(self):
        notes = "## Mercury v2.0.0\n\n### Fixes\n\n- Restore files\n"
        with patch.object(publish.subprocess, "check_output", return_value=notes) as generate, \
             patch.object(publish.subprocess, "run") as ancestor:
            self.assertEqual(publish.changelog("v2.0.0", None), notes)
            self.assertEqual(generate.call_args.args[0][-1], "v2.0.0")
            ancestor.assert_not_called()
            self.assertEqual(publish.changelog("v2.0.0", "v1.1.1"), notes)
            self.assertEqual(generate.call_args.args[0][-1], "v1.1.1..HEAD")
            ancestor.assert_called_once()
            generate.return_value = ""
            with self.assertRaisesRegex(ValueError, "nonempty"):
                publish.changelog("v2.0.0", None)

    @unittest.skipUnless(shutil.which("git-cliff"), "git-cliff is installed by the publishing job")
    def test_changelog_template_uses_english_fallback_for_non_ascii_summaries(self):
        body = subprocess.check_output([
            "git-cliff", "--no-exec", "--tag", "v2.0.0", "--with-commit",
            "fix(测试)!: 修复错误", "feat(client): improve downloads (#421)", "--strip", "all",
        ], cwd=release.ROOT, encoding="utf-8")
        self.assertTrue(body.isascii())
        self.assertIn("**Breaking change** - See the linked commit for details.", body)
        self.assertIn("**client** - Improve downloads", body)
        self.assertIn("https://github.com/zentialEdwardSu/Mercury/pull/421", body)

    def test_incomplete_draft_is_never_published(self):
        self.packages()
        draft = {"tag_name": "v2.34.56", "draft": True, "prerelease": False, "assets": []}
        with patch.object(publish, "changelog", return_value="Notes\n"), \
             patch.object(publish.subprocess, "check_output", return_value="abc"), \
             patch.object(publish, "github", side_effect=["[[]]", "abc", "draft", json.dumps([[draft]])]) as gh:
            with self.assertRaisesRegex(ValueError, "remains a draft"):
                publish.publish("v2.34.56", self.root)
            self.assertIn("--draft", gh.call_args_list[2].args)
            self.assertFalse(any("PATCH" in call.args for call in gh.call_args_list))
        draft["assets"] = [{"name": p.name, "size": p.stat().st_size, "state": "uploaded",
                            "digest": "sha256:" + release.sha256(p)} for p in self.root.iterdir()]
        publish.check_draft(draft, "v2.34.56", self.root)
        draft["assets"][0]["digest"] = "sha256:" + "0" * 64
        with self.assertRaisesRegex(ValueError, "inconsistent"):
            publish.check_draft(draft, "v2.34.56", self.root)

    def test_complete_draft_is_promoted_only_after_verification(self):
        self.packages()
        tag = "v2.34.56"
        notes = "## Mercury v2.34.56\n\n### Fixes\n\n- Restore files\n"
        requests = []

        def github(*args):
            requests.append(args)
            if args[0:2] == ("release", "create"):
                self.assertIn("--verify-tag", args)
                self.assertIn("--draft", args)
                self.assertEqual((self.root / "CHANGELOG.md").read_text(), notes)
                digest = hashlib.sha256(notes.encode()).hexdigest()
                self.assertIn(digest + "  CHANGELOG.md", (self.root / "SHA256SUMS.txt").read_text())
                return "created"
            if "--jq" in args:
                return "abc"
            if "PATCH" in args:
                self.assertIn("draft=false", args)
                self.assertIn("make_latest=true", args)
                return json.dumps({"tag_name": tag, "draft": False, "html_url": "release URL"})
            if len(requests) == 1:
                return "[[]]"
            assets = [{"name": p.name, "size": p.stat().st_size, "state": "uploaded",
                       "digest": "sha256:" + release.sha256(p)} for p in self.root.iterdir()]
            self.assertEqual(len(assets), 7)
            return json.dumps([[{"id": 3, "tag_name": tag, "draft": True, "prerelease": False, "assets": assets}]])

        with patch.object(publish, "changelog", return_value=notes), \
             patch.object(publish.subprocess, "check_output", return_value="abc"), \
             patch.object(publish, "github", side_effect=github), patch("builtins.print"):
            publish.publish(tag, self.root)
        self.assertEqual(len(requests), 6)
        self.assertIn("PATCH", requests[-1])
