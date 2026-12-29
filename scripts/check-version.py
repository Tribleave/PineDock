#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Keep development builds distinct from the documented stable downloads."""
import argparse
import json
from pathlib import Path
import re
import runpy
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]


def require(ok, reason):
    if not ok:
        raise SystemExit(reason)


def read(name):
    return (ROOT / name).read_text(encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release", action="store_true", help="require a stable, documented version")
    args = parser.parse_args()
    version = tomllib.loads(read("Cargo.toml"))["workspace"]["package"]["version"]
    order = runpy.run_path(str(ROOT / "packaging/upgrade.py"))["version_key"]
    order(version)
    require(order("0.9.2") < order("0.10.0-dev.1") < order("0.10.0-rc.1") < order("0.10.0"),
            "Installer does not order development and stable versions correctly")
    lock = tomllib.loads(read("Cargo.lock"))["package"]
    for name in ("core", "desktop", "tui"):
        package = "pinedock-" + name
        require([p["version"] for p in lock if p["name"] == package] == [version],
                f"{package} in Cargo.lock must match {version}")
    for file in ("frontend/package.json", "frontend/package-lock.json", "desktop/tauri.conf.json"):
        data = json.loads(read(file))
        require(data["version"] == version, f"{file} must match {version}")
        if "packages" in data:
            require(data["packages"][""]["version"] == version, f"Lockfile root must match {version}")
    launcher = subprocess.check_output([ROOT / "pinedock-linux", "--version"], text=True).strip()
    require(launcher == "PineDock " + version and launcher + " ·" in read("pinedock-linux"),
            f"Launcher and doctor must match {version}")
    changelog = read("CHANGELOG.md")
    stable = re.search(r"^## (\d+\.\d+\.\d+)(?: |$)", changelog, re.M)
    require(stable, "No stable release in CHANGELOG.md")
    stable = stable[1]
    require(order(stable) <= order(version), "Stable changelog version is newer than this build")
    for path in ("README.md", "docs/README.en.md", "docs/LINUX.md"):
        doc = read(path)
        downloads = re.findall(r"PineDock-([0-9][\w.\-]*?)-linux-x86_64", doc)
        require(downloads and set(downloads) == {stable}, f"{path} must point to {stable}")
        if path.endswith(("README.md", "README.en.md")):
            require(f"/releases/download/v{stable}/PineDock-{stable}-linux-x86_64.tar.gz" in doc,
                    f"{path} has a mismatched stable URL")
    if "-" in version:
        require("## 未发布" in changelog, "Document unreleased changes in CHANGELOG.md")
    if args.release:
        require(version == stable and "-" not in version,
                f"Refusing stable release of {version}. Latest documented release is {stable}.")
    print(f"Build {version} · stable downloads {stable}")


if __name__ == "__main__":
    main()
