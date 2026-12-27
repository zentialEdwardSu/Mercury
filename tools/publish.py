"""GitHub Actions entry points. Only 'publish' can write to GitHub."""

import argparse
import json
import os
import subprocess

from . import release
from .common import ROOT, android_sdk, app_config, zig_tool


def tag_version(tag):
    if not tag.startswith("v"):
        raise ValueError(f"Expected vMAJOR.MINOR.PATCH, got {tag!r}")
    return release.version_arg(tag[1:])


def previous_tag(tag, releases):
    """A failed tag, draft or prerelease is not a changelog boundary."""
    previous = None
    versions = []
    for entry in releases:
        name = entry["tag_name"]
        if name == tag:
            raise ValueError(f"{tag} already has a release or draft. Inspect it before retrying.")
        if entry["draft"] or entry["prerelease"]:
            continue
        try:
            versions.append((release.android_code(tag_version(name)), name))
        except (argparse.ArgumentTypeError, ValueError):
            continue
    if versions:
        code, previous = max(versions)
        if code >= release.android_code(tag_version(tag)):
            raise ValueError(f"{tag} must be newer than {previous}")
    return previous


def changelog(tag, previous):
    cmd = ["git-cliff", "--no-exec", "--strip", "all", "--tag", tag]
    if previous:
        subprocess.run(["git", "merge-base", "--is-ancestor", previous, "HEAD"], check=True)
        cmd.extend(["--", f"{previous}..HEAD"])
    body = subprocess.check_output(cmd, encoding="utf-8").strip()
    if not body.isascii():
        raise ValueError("Unexpected non-ASCII release notes. Check the English changelog template.")
    if not body.startswith(f"## Mercury {tag}\n") or "\n- " not in body:
        raise ValueError("Expected nonempty release notes for the current tag")
    return body + "\n"


def check_packages(stage, version):
    names = {f"Mercury-Windows-x64-{version}.zip", f"Mercury-Android-arm64-{version}.apk",
             f"mercury_{version}_kindlehf.kpkg", f"Mercury-{version}-All.zip", "manifest.v2.json"}
    if {p.name for p in stage.iterdir()} != names | {"SHA256SUMS.txt"}:
        raise ValueError("Unexpected release file set")
    actual = (stage / "SHA256SUMS.txt").read_text(encoding="ascii").splitlines()
    expected = [f"{release.sha256(stage / name)}  {name}" for name in names]
    if sorted(actual) != sorted(expected):
        raise ValueError("Package checksums differ from the signing job")


def check_draft(draft, tag, stage):
    if draft["tag_name"] != tag or not draft["draft"] or draft["prerelease"]:
        raise ValueError("Expected a draft for this stable tag")
    expected = {p.name: (p.stat().st_size, "sha256:" + release.sha256(p)) for p in stage.iterdir()}
    uploaded = {a["name"]: (a["size"], a.get("digest")) for a in draft["assets"] if a["state"] == "uploaded"}
    if len(draft["assets"]) != len(expected) or uploaded != expected:
        raise ValueError("Incomplete or inconsistent release assets. The release remains a draft.")


def github(*args):
    return subprocess.check_output(["gh", *args], encoding="utf-8").strip()


def publish(tag, stage):
    version = tag_version(tag)
    check_packages(stage, version)
    repo = release.REPOSITORY
    api = f"repos/{repo}"
    pages = json.loads(github("api", "--paginate", "--slurp", f"{api}/releases?per_page=100"))
    previous = previous_tag(tag, (entry for page in pages for entry in page))
    notes = stage / "CHANGELOG.md"
    notes.write_text(changelog(tag, previous), encoding="utf-8", newline="\n")
    release.write_checksums(stage)
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], encoding="ascii").strip()
    if github("api", f"{api}/commits/{tag}", "--jq", ".sha") != head:
        raise ValueError("The remote tag no longer points at the built commit")
    github("release", "create", tag, "--repo", repo, "--draft", "--verify-tag",
           "--title", f"Mercury {tag}", "--notes-file", str(notes),
           *(str(p) for p in sorted(stage.iterdir())))
    # Draft releases are visible to the publishing token through the list endpoint.
    pages = json.loads(github("api", "--paginate", "--slurp", f"{api}/releases?per_page=100"))
    draft, = (r for page in pages for r in page if r["tag_name"] == tag)
    check_draft(draft, tag, stage)
    if github("api", f"{api}/commits/{tag}", "--jq", ".sha") != head:
        raise ValueError("The remote tag changed during upload. The release remains a draft.")
    published = json.loads(github("api", "--method", "PATCH", f"{api}/releases/{draft['id']}",
                                  "-F", "draft=false", "-f", "make_latest=true"))
    if published["draft"] or published["tag_name"] != tag:
        raise ValueError("Publication was not confirmed")
    print(f"Published {published['html_url']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    commands.add_parser("build").add_argument("platform", choices=release.PLATFORMS)
    commands.add_parser("sign")
    commands.add_parser("publish")
    args = parser.parse_args()
    if os.environ.get("GITHUB_REPOSITORY", "").lower() != release.REPOSITORY.lower():
        parser.error("Expected the Mercury repository")
    event = os.environ.get("GITHUB_EVENT_NAME")
    if event == "push" and os.environ.get("GITHUB_REF_TYPE") == "tag":
        tag = os.environ["GITHUB_REF_NAME"]
        version = tag_version(tag)
    elif (event == "workflow_dispatch" and os.environ.get("GITHUB_REF") == "refs/heads/main"
          and args.action == "build"):
        version = release.version_arg(app_config()["version"])
    else:
        parser.error("Only Mercury version tag pushes can sign or publish")
    stage = ROOT / "dist" / version
    if args.action == "publish":
        publish(tag, stage)
        return
    if args.action == "sign":
        expected = {f"Mercury-Windows-x64-{version}.zip", "unsigned.apk", f"mercury_{version}_kindlehf.kpkg"}
        if {p.name for p in stage.iterdir()} != expected or not all((stage / name).stat().st_size for name in expected):
            raise ValueError("Missing or unexpected platform artifacts")
        sdk = android_sdk(argparse.Namespace(android_sdk=None))
        release.finish(stage, version, sdk, release.AndroidKey.take())
    else:
        stage.mkdir(parents=True)
        sdk = android_sdk(argparse.Namespace(android_sdk=None)) if args.platform == "android" else None
        zig = zig_tool(argparse.Namespace(zig=None)) if args.platform == "kindle" else None
        with release.versioned_sources(release.version_edits(ROOT, version), keep=False):
            release.prepare(stage, sdk, zig, offline=False, platforms=(args.platform,))


if __name__ == "__main__":
    main()
