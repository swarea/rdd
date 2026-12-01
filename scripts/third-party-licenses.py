#!/usr/bin/env python3
"""Collect license texts for the crates linked into rdd for one target.

Usage: third-party-licenses.py TARGET > THIRD-PARTY-LICENSES.txt
"""
import json
import pathlib
import re
import subprocess
import sys

target = sys.argv[1]
tree = subprocess.run(
    ["cargo", "tree", "--locked", "-e", "normal", "--prefix", "none",
     "--format", "{p}", "--target", target],
    check=True, capture_output=True, text=True,
).stdout
linked = set()
for line in tree.splitlines():
    match = re.match(r"(\S+) v(\S+)", line)
    if match and match.group(1) != "rdd":
        linked.add((match.group(1), match.group(2)))

metadata = json.loads(subprocess.run(
    ["cargo", "metadata", "--locked", "--format-version", "1"],
    check=True, capture_output=True, text=True,
).stdout)
missing = []
print("Third-party licenses for rdd on", target)
for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
    if (package["name"], package["version"]) not in linked:
        continue
    root = pathlib.Path(package["manifest_path"]).parent
    files = sorted(
        path for path in root.iterdir()
        if path.is_file() and re.match(r"(?i)(licen[cs]e|copying|notice|unlicense)", path.name)
    )
    print("\n" + "=" * 72)
    print(f"{package['name']} {package['version']}")
    print(f"License: {package.get('license') or 'see files'}")
    if package.get("repository"):
        print(f"Source: {package['repository']}")
    if not files:
        missing.append(package["name"])
    for path in files:
        print(f"\n--- {path.name}\n")
        print(path.read_text(errors="replace").rstrip())
# Code linked from the toolchain rather than from crates.io.
licenses = pathlib.Path(__file__).parent / "licenses"
bundled = [("Rust standard library", "MIT OR Apache-2.0", "https://github.com/rust-lang/rust",
            ["rust-MIT.txt", "rust-Apache-2.0.txt"])]
if "musl" in target:
    bundled.append(("musl libc", "MIT", "https://musl.libc.org", ["musl-COPYRIGHT"]))
for name, license, source, files in bundled:
    print("\n" + "=" * 72)
    print(name)
    print(f"License: {license}")
    print(f"Source: {source}")
    for file in files:
        print(f"\n--- {file}\n")
        print((licenses / file).read_text().rstrip())
if missing:
    print("no license file found for: " + ", ".join(missing), file=sys.stderr)
