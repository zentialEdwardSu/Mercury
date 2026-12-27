"""Exercise the package hooks in a temporary filesystem with a local mock UI."""

import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import shutil
import sys
import tarfile
import tempfile
import time
import unittest
from unittest.mock import patch

from tools.kpm import HERE, SCRIPTS, build, distribution, package_config, package_script

MOCK = r"""
#define _POSIX_C_SOURCE 200809L
#include <fcntl.h>
#include <signal.h>
#include <stdlib.h>
#include <time.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
static volatile sig_atomic_t stopping;
static int logfd;
static const char *busy;
static void handle(int signal) {
    if (signal == SIGUSR2 && busy && access(busy, F_OK) == 0) return;
    if (signal == SIGTERM || signal == SIGUSR2) stopping = 1;
    else (void)write(logfd, "raised\n", 7);
}
int main(int argc,char **argv) {
    int service=argc==2 && !strcmp(argv[1],"--service");
    const char *path = getenv("KINDLE_TEST_UI_LOG");
    busy = getenv("KINDLE_TEST_BUSY");
    if (!path || (logfd = open(path, O_WRONLY | O_APPEND | O_CREAT, 0600)) < 0) return 2;
    struct sigaction action = {.sa_handler = handle};
    sigemptyset(&action.sa_mask);
    if (sigaction(SIGTERM, &action, NULL) || sigaction(SIGUSR1, &action, NULL) || sigaction(SIGUSR2, &action, NULL)) return 3;
    if (service) {
        const char *state=getenv("KINDLE_TEST_STATE");
        if (!state) return 4;
        char pidfile[256];
        if (snprintf(pidfile,sizeof pidfile,"%s/service.pid",state)>=(int)sizeof pidfile) return 5;
        struct sockaddr_un address={.sun_family=AF_UNIX};
        if (snprintf(address.sun_path,sizeof address.sun_path,"%s/mercury.sock",state)>=(int)sizeof address.sun_path) return 5;
        FILE *record=fopen(pidfile,"w"); if (!record) return 6;
        fprintf(record,"%ld\n",(long)getpid()); fclose(record);
        int sock=socket(AF_UNIX,SOCK_STREAM,0);
        if (sock<0 || bind(sock,(struct sockaddr*)&address,sizeof address) || listen(sock,1)) return 7;
        (void)write(logfd,"service-start\n",14);
        while (!stopping) nanosleep(&(struct timespec){0, 10000000}, NULL);
        close(sock); unlink(address.sun_path); unlink(pidfile);
        (void)write(logfd,"service-stop\n",13);
    } else {
        (void)write(logfd, "opened\n", 7);
        while (!stopping) nanosleep(&(struct timespec){0, 10000000}, NULL);
        (void)write(logfd, "closed\n", 7);
    }
    return close(logfd);
}
"""


def expect(command, success=True, **options):
    run = subprocess.run(command, timeout=20, capture_output=True, text=True, **options)
    assert (run.returncode == 0) == success, f"{command}: {run.returncode}\n{run.stdout}{run.stderr}"
    return run.stdout


def wait_text(log, text):
    for _ in range(100):
        if log.exists() and text in log.read_text():
            return
        time.sleep(0.02)
    raise AssertionError(f"no {text!r} from mock UI")


def exercise_hooks(stage, root):
    config = package_config()
    package_id = config["id"]
    title = config["name"]
    source = root / "package"
    source.mkdir()
    if stage is not None:
        output_a = root / "a"
        output_b = root / "b"
        archive = build(stage, output_a)
        repeat = build(stage, output_b)
        assert hashlib.sha256(archive.read_bytes()).digest() == hashlib.sha256(repeat.read_bytes()).digest()
        with tarfile.open(archive) as package:
            members = package.getmembers()
            expected = {
                "manifest.json", "icon.png", "launcher.png", "install.sh", "verify.sh", "launch.sh",
                "uninstall.sh", "layout.sh", "mercury-ble", "mercury-agent",
                "mercury-ui", "mercury-kfx", "mercury-jxr", "mercury-share",
                "LICENSE.jxrlib", "LICENSE.musl", "LICENSE.zig",
            }
            assert len(members) == len(expected) and set(package.getnames()) == expected
            assert all(member.isfile() and "/" not in member.name and member.mtime == 0 for member in members)
            info = json.load(package.extractfile("manifest.json"))
            assert info == config
            assert info["supported_platforms"] == ["kindlehf"] and info["id"] == package_id
            version = ".".join(map(str, info["version"]))
            assert archive.name == f"{package_id}_{version}_kindlehf.kpkg"
            assert package.extractfile("icon.png").read() == (HERE/"mercury.png").read_bytes()
            package.extractall(source, filter="data")
    else:
        for name in SCRIPTS:
            (source / name).write_bytes(package_script(name))
        shutil.copy(HERE / "launcher.png", source / "launcher.png")
        shutil.copy(HERE / "mercury.png", source / "icon.png")
        for name in ("mercury-ble", "mercury-share", "mercury-kfx", "mercury-jxr", "LICENSE.jxrlib", "LICENSE.musl", "LICENSE.zig"):
            (source / name).write_bytes(b"test payload")
    pdata = root / "pdata"
    docs = root / "mnt" / "us" / "documents"
    docs.mkdir(parents=True)
    pdata.mkdir()
    for path in source.glob("*.sh"):
        script = path.read_text().replace("/pdata", str(pdata)).replace("/mnt/us/documents", str(docs))
        script = script.replace("/mnt/us/kmc", str(root / "kmc"))
        # The offline WSL host stores its standard commands in the Nix profile.
        script = script.replace("export PATH=/usr/sbin:/usr/bin:/sbin:/bin:/usr/local/bin", 'export PATH="$PATH"')
        if path.name == "layout.sh":
            script = script.replace("sleep 1", "sleep 0.1")
        path.write_text(script)
    mock = root / "mock.c"
    mock.write_text(MOCK)
    expect([os.environ.get("CC", "cc"), "-std=c11", "-Wall", "-Wextra", "-Werror", str(mock), "-o", str(source / "mercury-ui")])

    shutil.copy(source / "mercury-ui", source / "mercury-agent")
    environment={**os.environ, "KINDLE_TEST_UI_LOG": str(root / "ui.log"),
                 "KINDLE_TEST_BUSY": str(root / "busy"),
                 "KINDLE_TEST_STATE": str(pdata / package_id)}

    def hook(name, success=True, *args):
        return expect(["sh", str(source / name), *args], success, env=environment)

    app = pdata / f".{package_id}"
    private = pdata / package_id / "runtime"
    library = docs / f"{title}.sh"
    other = "mercury-dev" if distribution() else "mercury"
    other_app = pdata / f".{other}"
    other_app.mkdir()
    (other_app / "mercury-ui").write_bytes(b"other edition")
    (pdata / other).mkdir()
    (pdata / other / "mercury.sqlite").write_bytes(b"other database")
    other_shortcut = docs / ("Mercury Dev.sh" if distribution() else "Mercury.sh")
    other_shortcut.write_text("other launcher")
    neighbor = pdata / "another-app"
    (neighbor / "runtime").mkdir(parents=True)
    (neighbor / "runtime" / "pins").write_text("other identity")
    (neighbor / "mercury.sqlite").write_text("other state")
    other_entry = docs / "Another.sh"
    other_entry.write_text("another app launcher")
    app.symlink_to(docs, target_is_directory=True)
    hook("install.sh", False)
    app.unlink()
    library.write_text("unrelated user launcher\n")
    hook("install.sh", False)
    assert library.read_text() == "unrelated user launcher\n"
    library.unlink()
    private.parent.symlink_to(neighbor, target_is_directory=True)
    hook("install.sh", False)
    private.parent.unlink()
    hook("install.sh")
    hook("verify.sh")
    assert not (private / "pins").exists() and not (private.parent / "mercury.sqlite").exists()
    assert (app / "mercury-share").stat().st_mode & 0o777 == 0o755
    hook("install.sh")
    assert not list(pdata.glob(f".{package_id}.previous.*"))
    script = library.read_text()
    assert f"# Name: {title}\n" in script and "# DontUseFBInk\n" in script
    assert script.endswith(f"exec /var/local/kmc/bin/kpm launch {package_id}\n")
    assert len(script.encode()) < 65536
    icon = script.split("# Icon: data:image/png;base64,", 1)[1].splitlines()[0]
    assert base64.b64decode(icon,validate=True) == (source/"launcher.png").read_bytes()
    assert (source/"launcher.png").read_bytes()[16:24] == bytes.fromhex("000001dd000002d9")
    library.write_text(script + "# customized\n")
    hook("install.sh", False)
    hook("verify.sh", False)
    assert library.read_text() == script + "# customized\n"
    library.write_text(script)
    assert private.stat().st_mode & 0o777 == 0o700
    (private / "pins").write_text("example state")
    (private.parent / "mercury.sqlite").write_text("example database")
    book = docs / title / "saved.pdf"
    book.parent.mkdir()
    book.write_bytes(b"my book")

    # Never replace or remove an incomplete or unfamiliar directory.
    share = app / "mercury-share"
    share.unlink()
    for command in ("install.sh", "uninstall.sh", "verify.sh"):
        hook(command, False)
    assert not share.exists() and (app / "mercury-agent").exists()
    share.symlink_to(other_entry)
    for command in ("install.sh", "uninstall.sh", "verify.sh"):
        hook(command, False)
    share.unlink()
    shutil.copyfile(source / "mercury-share", share)
    share.chmod(0o755)
    hook("verify.sh")
    helper = (app / "mercury-ble").read_bytes()
    process = subprocess.Popen(["sh", str(source / "launch.sh")], env=environment)
    log = root / "ui.log"
    try:
        wait_text(log, "opened")
        wait_text(log, "service-start")
        service_record=pdata / package_id / "service.pid"
        first_service=service_record.read_text()
        hook("launch.sh")
        wait_text(log, "raised")
        assert log.read_text().count("opened") == 1
        hook("install.sh")
        assert process.poll() is None and service_record.read_text() == first_service
        hidden = app / ".unrelated"
        hidden.touch()
        hook("install.sh", False)
        hook("uninstall.sh", False)
        assert hidden.exists() and process.poll() is None
        assert service_record.read_text() == first_service
        hidden.unlink()
        process.terminate()
        assert process.wait(timeout=5)==0
        assert service_record.read_text()==first_service
        assert "service-stop" not in log.read_text()
        process=subprocess.Popen(["sh",str(source/"launch.sh")],env=environment)
        for _ in range(100):
            if log.read_text().count("opened") == 2:
                break
            time.sleep(0.02)
        assert log.read_text().count("opened")==2
        assert log.read_text().count("service-start")==1
        # A changed executable package stops only its verified UI and service,
        # while retaining the prior version and existing state.
        archive = root / f"kmc/kpm/packages/tmp/{package_id}_2.0.0_kindlehf.kpkg"
        archive.parent.mkdir(parents=True)
        archive.write_bytes(b"candidate")
        environment["MERCURY_UPDATE_VERSION"] = "2.0.0"
        environment["MERCURY_UPDATE_SHA256"] = "0" * 64
        hook("install.sh", False, "upgrade")
        environment["MERCURY_UPDATE_SHA256"] = hashlib.sha256(archive.read_bytes()).hexdigest()
        hook("uninstall.sh", True, "upgrade")
        assert process.poll() is None and service_record.read_text() == first_service
        # KPM removes its old package directory and unpacks the new hooks.
        (source / ".installed").unlink()
        (source / "mercury-ble").write_bytes(b"")
        hook("install.sh", False, "upgrade")
        hook("uninstall.sh")
        assert process.poll() is None and service_record.read_text() == first_service
        assert (app / "mercury-ble").read_bytes() == helper
        (source / "mercury-ble").write_bytes(b"updated helper")
        (root / "busy").touch()
        hook("install.sh", False, "upgrade")
        hook("uninstall.sh")
        assert process.poll() is None and service_record.read_text() == first_service
        assert (app / "mercury-ble").read_bytes() == helper
        (root / "busy").unlink()
        hook("install.sh", True, "upgrade")
        del environment["MERCURY_UPDATE_SHA256"], environment["MERCURY_UPDATE_VERSION"]
        assert process.wait(timeout=5)==0
        wait_text(log,"service-stop")
        assert not service_record.exists()
        backups = list(pdata.glob(f".{package_id}.previous.*"))
        assert len(backups) == 1 and (backups[0] / "mercury-ble").read_bytes() == helper
        assert (app / "mercury-ble").read_bytes() == b"updated helper"
        hook("verify.sh")
        assert (private / "pins").read_text()=="example state"
        process=subprocess.Popen(["sh",str(source/"launch.sh")],env=environment)
        for _ in range(100):
            if log.read_text().count("opened") == 3:
                break
            time.sleep(0.02)
        assert log.read_text().count("opened")==3
        assert log.read_text().count("service-start")==2
        hook("uninstall.sh")
        wait_text(log,"service-stop")
        assert not service_record.exists()
        wait_text(log, "closed")
        assert process.wait(timeout=5) == 0
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=5)
    assert not app.exists() and not library.exists()
    assert (private / "pins").read_text() == "example state"
    assert (private.parent / "mercury.sqlite").read_text() == "example database"
    assert book.read_bytes() == b"my book"
    hook("install.sh")
    hook("verify.sh")
    unrelated = app / "user-file"
    unrelated.touch()
    hook("uninstall.sh", False)
    assert unrelated.exists() and (app / "mercury-agent").exists()
    unrelated.unlink()
    library.write_text("custom launcher")
    hook("uninstall.sh")
    assert library.read_text() == "custom launcher"
    assert (neighbor / "runtime" / "pins").read_text() == "other identity"
    assert (neighbor / "mercury.sqlite").read_text() == "other state"
    assert other_entry.read_text() == "another app launcher"
    assert (other_app / "mercury-ui").read_bytes() == b"other edition"
    assert (pdata / other / "mercury.sqlite").read_bytes() == b"other database"
    assert other_shortcut.read_text() == "other launcher"
    if stage is not None:
        print("Reproducible KPM archive passed.")
    print("Mercury payload, shortcut ownership, state isolation, UI and service lifecycle passed.")


class PackageIdentityTests(unittest.TestCase):
    def test_dev_is_default_and_has_a_different_identity(self):
        with patch.dict(os.environ, MERCURY_DISTRIBUTION=""):
            dev = package_config()
            self.assertEqual((dev["id"], dev["name"], dev["version"]),
                             ("mercury-dev", "Mercury Dev", [0, 0, 1]))
            self.assertIn(b"package=mercury-dev\ntitle='Mercury Dev'", package_script("layout.sh"))
        with patch.dict(os.environ, MERCURY_DISTRIBUTION="1"):
            self.assertEqual(package_config(), json.loads((HERE / "manifest.json").read_bytes()))
            self.assertEqual(package_script("layout.sh"), (HERE / "layout.sh").read_bytes())


@unittest.skipUnless(sys.platform.startswith("linux"), "requires Linux /proc and POSIX shell tools")
class KpmTests(unittest.TestCase):
    def test_lifecycle(self):
        stage = os.environ.get("MERCURY_KPM_STAGE")
        for official in ([distribution()] if stage else [False, True]):
            with (self.subTest(distribution=official),
                  patch.dict(os.environ, MERCURY_DISTRIBUTION=str(int(official))),
                  tempfile.TemporaryDirectory(prefix="mercury-kpm-") as directory):
                exercise_hooks(Path(stage).resolve() if stage else None, Path(directory))
