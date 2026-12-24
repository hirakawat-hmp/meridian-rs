"""Prints the licenses of the libraries inside the binaries of a crate: meridian-mcp or meridian-py. Run from the repository."""

import json
import pathlib
import subprocess
import sys

CRATE = sys.argv[1]
TARGETS = ("aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu")
NAMES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."""


def cargo(*args):
  return subprocess.run(["cargo", *args, "--locked"], check=True, capture_output=True, encoding="utf-8").stdout


# Normal dependencies, procedural macros included.
linked = set()
for target in TARGETS:
  tree = cargo("tree", "-p", CRATE, "-e", "normal", "--target", target, "--prefix", "none", "-f", "{p}")
  linked |= {tuple(line.split()[:2]) for line in tree.splitlines()}

texts = {}  # license text -> the crates that come with it
rows = []
for p in json.loads(cargo("metadata", "--format-version", "1"))["packages"]:
  if p["source"] is None or (p["name"], "v" + p["version"]) not in linked:
    continue
  crate = f"{p['name']} {p['version']}"
  rows.append(f"{crate}  {p['license']}  {p['repository'] or ''}".rstrip())
  folder = pathlib.Path(p["manifest_path"]).parent
  files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(NAMES))
  found = [f.read_text(encoding="utf-8").strip() for f in files]
  if not found:
    if "MIT" not in p["license"]:
      raise SystemExit(f"{crate} has no license file")
    found = [f"Copyright (c) {', '.join(p['authors']) or f'the authors of {p["name"]}'}\n\n{MIT}"]
  for text in found:
    texts.setdefault(text, []).append(crate)

print(f"{CRATE} contains the libraries below, the Rust standard library (MIT OR Apache-2.0,")
print("https://github.com/rust-lang/rust)" + (" and SQLite (public domain, https://sqlite.org)" if "rusqlite" in str(linked) else "") + ".\n")
print("\n".join(sorted(rows)))
for text, crates in texts.items():
  print(f"\n{'=' * 80}\n{', '.join(crates)}\n{'=' * 80}\n\n{text}")
