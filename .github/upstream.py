"""Opens an issue for each release of Meridian newer than the one in UPSTREAM.md."""

import json
import pathlib
import re
import subprocess


def gh(*args, **kwargs):
  return subprocess.run(["gh", *args], check=True, capture_output=True, text=True, **kwargs).stdout


def number(version):
  return tuple(map(int, version.split(".")))


root = pathlib.Path(__file__).parent.parent
checked = re.search(r"^確認済みの版: (\d+\.\d+\.\d+)$", (root / "UPSTREAM.md").read_text(encoding="utf-8"), re.M)[1]
raw = "Accept: application/vnd.github.raw"
changelog = gh("api", "repos/google/meridian/contents/CHANGELOG.md", "-H", raw)
# "## [2.3.0] - 2026-12-15" and what follows, up to the next version or the links at the end.
sections = re.findall(r"^## \[(\d+\.\d+\.\d+)\][^\n]*\n(.*?)(?=^## \[|^\[[^\]\n]+\]: |\Z)", changelog, re.M | re.S)
if checked not in dict(sections):
  raise SystemExit(f"{checked} is not in the changelog of Meridian; has its format changed?")

known = {i["title"] for i in json.loads(gh("issue", "list", "--state", "all", "--limit", "1000", "--json", "title"))}
for version, notes in sorted(sections, key=lambda s: number(s[0])):
  title = f"本家Meridian {version} への対応を確認"
  if number(version) <= number(checked) or title in known:
    continue
  # Fenced, so that nothing in it notifies anyone or links here.
  body = (
      f"本家の[{version}](https://github.com/google/meridian/blob/main/CHANGELOG.md)が出ました"
      f"(確認済みの版は{checked})。計算の不具合修正と追加機能を確認し、終わったら `UPSTREAM.md` の版を"
      f"書き換えてください。\n\n~~~~~~~~\n{notes.strip()[:60000]}\n~~~~~~~~\n"
  )
  print(gh("issue", "create", "--title", title, "--body-file", "-", input=body).strip())
