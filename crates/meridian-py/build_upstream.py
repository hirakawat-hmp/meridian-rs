"""Builds with maturin, after putting the code of Google Meridian in the package."""

import hashlib
import io
import os
import pathlib
import shutil
import subprocess
import sys
import urllib.request
import zipfile

import maturin
from maturin import *  # noqa: F403

PYPI = "https://files.pythonhosted.org/packages/py3"
# The second is only the protocol buffers of the first, but installing it brings TensorFlow.
SHA256 = {
    "google_meridian-2.3.0-py3-none-any.whl": "1b3f35b5a7337f210d37130938d7bdf2a5c817ec28953dd15e0e7e67e88d345c",
    "mmm_proto_schema-1.8.0-py3-none-any.whl": "f5ae26b235f08659db4890b92e29f022c923808dcf3bf657d4892189886d2703",
}
UPSTREAM = pathlib.Path(__file__).parent / "python" / "meridian_rs" / "upstream"


def _download():
  if all((UPSTREAM / name).exists() for name in SHA256):
    return
  shutil.rmtree(UPSTREAM, ignore_errors=True)
  for name, sha256 in SHA256.items():
    project = name.split("-")[0].replace("_", "-")
    with urllib.request.urlopen(f"{PYPI}/{project[0]}/{project}/{name}") as response:
      wheel = response.read()
    if hashlib.sha256(wheel).hexdigest() != sha256:
      raise ValueError(f"{name} is not the expected file")
    with zipfile.ZipFile(io.BytesIO(wheel)) as files:
      names = [n for n in files.namelist() if n.startswith(("meridian/", "mmm/")) or n.endswith(("/LICENSE", "/METADATA"))]
      files.extractall(UPSTREAM, names)
    (UPSTREAM / name).touch()  # It is complete.


def _licenses():
  """Lists the Rust libraries in the wheel, as their licenses ask."""
  root = pathlib.Path(__file__).parents[2]
  command = [sys.executable, "plugin/licenses.py", "meridian-py"]
  text = subprocess.run(command, cwd=root, env={**os.environ, "PYTHONIOENCODING": "utf-8"}, check=True, stdout=subprocess.PIPE).stdout
  (UPSTREAM.parent / "THIRD_PARTY_LICENSES.txt").write_bytes(text)


def build_wheel(*args, **kwargs):
  _download()
  _licenses()
  return maturin.build_wheel(*args, **kwargs)


def build_editable(*args, **kwargs):
  _download()
  return maturin.build_editable(*args, **kwargs)
