"""Write the licence texts of every Rust crate built into the program (their licences ask for this in binary releases).

Usage: python third_party_licenses.py <target triple> <output file>, from the repository.
"""
import json
import pathlib
import subprocess
import sys

NAMES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")

triple, out = sys.argv[1:]
meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", triple]))
parts = []
for p in sorted(meta["packages"], key=lambda p: (p["name"], p["version"])):
    if p["source"] is None:
        continue  # our own crates
    folder = pathlib.Path(p["manifest_path"]).parent
    files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(NAMES))
    if not files:
        sys.exit(f"no licence file in {p['name']} {p['version']}: add its text by hand")
    texts = "\n\n".join(f.read_text("utf-8", "replace").strip() for f in files)
    parts.append(f"{'=' * 80}\n{p['name']} {p['version']} ({p['license']})\n{p['repository'] or ''}\n{'=' * 80}\n\n{texts}\n")
assert parts, "no dependencies found"
pathlib.Path(out).write_text("\n".join(parts), "utf-8", newline="\n")
