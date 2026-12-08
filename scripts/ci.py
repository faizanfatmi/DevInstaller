#!/usr/bin/env python3
"""Select pushed revisions and update build metadata for release artifacts."""

import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET


NUMBER = r"(?:0|[1-9][0-9]*)"
PRERELEASE_ID = rf"(?:{NUMBER}|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)"
VERSION = rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-{PRERELEASE_ID}(?:\.{PRERELEASE_ID})*)?"
MARKER = re.compile(rf"(?:release|relase):[ \t]*v?({VERSION})[ \t]*")


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def git_has(object_name):
    return subprocess.run(
        ["git", "cat-file", "-e", object_name],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    ).returncode == 0


def event_revisions():
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
    before, after = event["before"], event["after"]
    if git_has(before):
        return git("rev-list", "--reverse", f"{before}..{after}").splitlines()
    return list(dict.fromkeys([*(commit["id"] for commit in event["commits"]), after]))


def revisions_with_file(all_pushed, filename):
    revisions = event_revisions() if all_pushed else [git("rev-parse", "HEAD")]
    return [sha for sha in revisions if git_has(f"{sha}:{filename}")]


def release_plan():
    releases = []
    tags = set()
    for sha in event_revisions():
        versions = set()
        for line in git("show", "-s", "--format=%B", sha).splitlines():
            if match := MARKER.fullmatch(line):
                versions.add(match[1])
            elif line.startswith(("release:", "relase:")):
                raise SystemExit(f"{sha}: use release:MAJOR.MINOR.PATCH with an optional prerelease suffix")
        if not versions:
            continue
        if len(versions) != 1 or not git_has(f"{sha}:Cargo.toml"):
            raise SystemExit(f"{sha}: a release requires one version and a Rust package")
        version, = versions
        if version in tags:
            raise SystemExit(f"{sha}: release version {version} appears on more than one commit")
        tags.add(version)
        releases.append({"version": version, "revision": sha})
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        print(f"releases={json.dumps(releases, separators=(',', ':'))}", file=output)


def set_version(version):
    if not re.fullmatch(VERSION, version):
        raise SystemExit("Invalid release version")
    manifest = Path("Cargo.toml")
    package = tomllib.loads(manifest.read_text())["package"]
    old = package["version"]
    name = package["name"]
    lockfile = Path("Cargo.lock")
    manifest_text = manifest.read_text()
    lock_text = lockfile.read_text()
    package_header = f'\n[package]\n{name_line(name, old)}'
    lock_header = f'\n[[package]]\n{name_line(name, old)}'
    if manifest_text.count(package_header) != 1 or lock_text.count(lock_header) != 1:
        raise SystemExit("The Cargo package and lockfile versions could not be updated together")
    manifest.write_text(manifest_text.replace(package_header, f'\n[package]\n{name_line(name, version)}'))
    lockfile.write_text(lock_text.replace(lock_header, f'\n[[package]]\n{name_line(name, version)}'))

    plist = Path("packaging/Info.plist")
    fields = plistlib.loads(plist.read_bytes())
    numeric_version = re.match(r"[0-9]+\.[0-9]+\.[0-9]+", version)[0]
    fields["CFBundleShortVersionString"] = numeric_version
    fields["CFBundleVersion"] = numeric_version
    plist.write_bytes(plistlib.dumps(fields, sort_keys=False))

    metadata = Path("packaging/io.devinstaller.DevInstaller.metainfo.xml")
    tree = ET.parse(metadata)
    releases = tree.getroot().find("releases")
    if not any(release.get("version") == version for release in releases):
        releases.insert(0, ET.Element("release", {"version": version, "date": git("show", "-s", "--format=%cs")}))
    ET.indent(tree, space="    ")
    tree.write(metadata, encoding="utf-8", xml_declaration=True)


def name_line(name, version):
    return f'name = "{name}"\nversion = "{version}"\n'


def check_revisions(action, all_pushed):
    revisions = revisions_with_file(all_pushed, "Cargo.lock" if action == "audit" else "Cargo.toml")
    if not revisions:
        return
    test = ["cargo", "test", "--lib", "--no-default-features"]
    if action == "test" and not all_pushed:
        subprocess.run([*test, "--locked"], check=True)
        return

    with tempfile.TemporaryDirectory(prefix="devinstaller-checks-") as directory:
        path = Path(directory)
        failed = []
        if action == "audit":
            locks = set()
            for sha in revisions:
                lockfile = subprocess.check_output(["git", "show", f"{sha}:Cargo.lock"])
                digest = hashlib.sha256(lockfile).digest()
                if digest in locks:
                    continue
                locks.add(digest)
                (path / "Cargo.lock").write_bytes(lockfile)
                print(f"RustSec audit for {sha}", flush=True)
                result = subprocess.run(
                    ["cargo", "audit", "--no-fetch", "--db", os.environ["ADVISORY_DB"], "--file", str(path / "Cargo.lock")],
                )
                if result.returncode:
                    failed.append(sha)
        else:
            checkout = path / "source"
            env = os.environ | {"CARGO_TARGET_DIR": str(Path("target").resolve())}
            git("worktree", "add", "--detach", str(checkout), revisions[0])
            try:
                for sha in revisions:
                    git("-C", str(checkout), "checkout", "--quiet", "--detach", sha)
                    print(f"Testing {sha}", flush=True)
                    lockfile = checkout / "Cargo.lock"
                    locked = lockfile.exists()
                    command = [*test, "--locked"] if locked else test
                    if subprocess.run(command, cwd=checkout, env=env).returncode:
                        failed.append(sha)
                    if not locked:
                        lockfile.unlink(missing_ok=True)
            finally:
                git("worktree", "remove", "--force", str(checkout))
        if failed:
            raise SystemExit(f"{action} failed for {', '.join(failed)}")


if __name__ == "__main__":
    command = sys.argv[1]
    if command == "release-plan":
        release_plan()
    elif command == "set-version":
        set_version(sys.argv[2])
    elif command in {"test", "audit"}:
        check_revisions(command, sys.argv[2] == "true")
    else:
        raise SystemExit(f"Unknown command: {command}")
