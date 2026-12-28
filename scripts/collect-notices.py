#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Collect redistribution notices after a locked Cargo and frontend build."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess


ROOT = Path(__file__).resolve().parents[1]
EXTRA = ROOT / "scripts/license-texts"
PREFIXES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")
SPROTO = ("https://github.com/Austrust/drive-native/tree/"
          "407cf47dc81a1923fe3b0583be43707fa9ca90b1/crates/sproto"
          " (derived from https://github.com/m1guelpf/sproto)")
# Upstream repositories that publish subcrates without their shared license files.
FALLBACK = {
    "alloc-stdlib-0.2.4": ("alloc-BSD",),
    "dlopen2-0.8.2": ("dlopen2-MIT",),
    "dlopen2_derive-0.4.3": ("dlopen2-MIT",),
    "selectors-0.36.1": ("MPL-2.0.txt",),
    **{f"unic-{name}-0.9.0": ("unic-MIT", "unic-APACHE")
       for name in ("char-property", "char-range", "common", "ucd-ident", "ucd-version")},
}
SHARED = {
    "macon_api-1.3.0": "macon-1.3.0",
    "macon_derive-1.3.0": "macon-1.3.0",
    "libappindicator-sys-0.9.0": "libappindicator-0.9.0",
}


def host_triple():
    version = subprocess.check_output(["rustc", "-vV"], text=True)
    return next(line.split()[1] for line in version.splitlines() if line.startswith("host:"))


def texts(root):
    return {file for file in root.rglob("*")
            if file.is_file() and file.name.upper().startswith(PREFIXES)}


def copy(root, files, dest):
    for source in sorted(files):
        target = dest / source.resolve().relative_to(root.resolve())
        target.parent.mkdir(exist_ok=True, parents=True)
        shutil.copyfile(source, target)


def rust(dest, target, rows, missing):
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--offline", "--locked",
         "--filter-platform", target], cwd=ROOT)
    packages = json.loads(metadata)["packages"]
    roots = {f"{p['name']}-{p['version']}": Path(p["manifest_path"]).parent for p in packages}
    rows.extend([f"Rust ({target}), including build dependencies", ""])
    for p in sorted(packages, key=lambda p: (p["name"], p["version"])):
        name, version = p["name"], p["version"]
        if not p["source"] and name.startswith("pinedock-"):
            continue
        key = f"{name}-{version}"
        license_id = p.get("license") or "see license file"
        repo = SPROTO if name == "sproto" else p.get("repository") or ""
        rows.append(f"{key} {license_id} {repo}".rstrip())
        if "MPL" in license_id:
            rows.append(f"  Unmodified source: https://crates.io/api/v1/crates/{name}/{version}/download")
        root = roots[SHARED.get(key, key)]
        if key in SHARED:
            rows.append(f"  Shared license texts from {SHARED[key]} in the same repository.")
        files = texts(root)
        if p.get("license_file"):
            files.add(root / p["license_file"])
        if not files and key in FALLBACK:
            root = EXTRA
            files = {EXTRA / f for f in FALLBACK[key]}
        if not files:
            missing.append(key)
        copy(root, files, dest / "rust" / key)


def frontend(dest, rows, missing):
    modules = ROOT / "frontend/node_modules"
    locked = json.loads((ROOT / "frontend/package-lock.json").read_text())["packages"]
    names = {"@tauri-apps/api", "@lucide/vue", "vue", "vite", "pdfjs-dist"}
    names.update(k.removeprefix("node_modules/") for k in locked if k.startswith("node_modules/@vue/"))
    rows.extend(["", "Frontend, including Vue build packages and Vite", ""])
    for name in sorted(names):
        root = modules / name
        package = json.loads((root / "package.json").read_text())
        version = package["version"]
        if version != locked[f"node_modules/{name}"]["version"]:
            raise SystemExit(f"Version mismatch for {name}. Run npm ci in frontend first.")
        rows.append(f"{name} {version} {package['license']} https://www.npmjs.com/package/{name}/v/{version}")
        files = {f for f in root.iterdir() if f.is_file() and f.name.upper().startswith(PREFIXES)}
        if name == "pdfjs-dist":
            for folder in ["cmaps","standard_fonts","wasm","iccs"]:
                files.update((root / folder).glob("LICENSE*"))
        if not files:
            missing.append(name)
        copy(root, files, dest / "frontend" / f"{name}-{version}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New or empty directory")
    parser.add_argument("--target", default=host_triple())
    parser.add_argument("--std-license", type=Path, required=True,
                        help="Rust library copyright HTML from the build toolchain")
    args = parser.parse_args()
    if not args.std_license.is_file():
        parser.error("Rust library copyright file does not exist")
    args.output.mkdir(exist_ok=True, parents=True)
    if any(args.output.iterdir()):
        parser.error("Output directory must be empty")
    rows, missing = [], []
    rust(args.output, args.target, rows, missing)
    frontend(args.output, rows, missing)
    shutil.copyfile(args.std_license, args.output / "Rust-std-copyright.html")
    shutil.copyfile(EXTRA / "SOURCES.md", args.output / "SOURCES.md")
    (args.output / "INDEX.txt").write_text("\n".join(rows) + "\n", encoding="utf8")
    if missing:
        raise SystemExit("Missing license files for " + ", ".join(missing))
    print(f"Collected notices in {args.output}")


if __name__ == "__main__":
    main()
