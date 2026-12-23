"""Builds with maturin, after putting the code of Google Meridian in the package."""

import hashlib
import io
import pathlib
import shutil
import urllib.request
import zipfile

import maturin
from maturin import *  # noqa: F403

NAME = "google_meridian-2.3.0-py3-none-any.whl"
SHA256 = "1b3f35b5a7337f210d37130938d7bdf2a5c817ec28953dd15e0e7e67e88d345c"
UPSTREAM = pathlib.Path(__file__).parent / "python" / "meridian_rs" / "upstream"


def _download():
  if (UPSTREAM / NAME).exists():
    return
  with urllib.request.urlopen(f"https://files.pythonhosted.org/packages/py3/g/google-meridian/{NAME}") as response:
    wheel = response.read()
  if hashlib.sha256(wheel).hexdigest() != SHA256:
    raise ValueError(f"{NAME} is not the expected file")
  shutil.rmtree(UPSTREAM, ignore_errors=True)
  with zipfile.ZipFile(io.BytesIO(wheel)) as files:
    names = [n for n in files.namelist() if n.startswith("meridian/") or n.endswith("/LICENSE")]
    files.extractall(UPSTREAM, names)
  (UPSTREAM / NAME).touch()  # It is complete.


def build_wheel(*args, **kwargs):
  _download()
  return maturin.build_wheel(*args, **kwargs)


def build_editable(*args, **kwargs):
  _download()
  return maturin.build_editable(*args, **kwargs)
