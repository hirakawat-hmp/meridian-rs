"""Writes tests/data/knots.json: the knots that Meridian chooses.

Run from this directory:
  MERIDIAN_BACKEND=jax uv run --python 3.12 --with google-meridian==2.3.0 knots.py
"""

import json

import density
from meridian.model import knots


def choose(data):
  return knots.AKS(data).automatic_knot_selection().knots.tolist()


cases = {
    "national": choose(density.load_data(geo=False)),
    "geo": choose(density.load_data(geo=True, media_only_dates=5)),
}
# The KPI of one geo, in all of them.
for g in range(20):
  data = density.load_data(geo=True)
  data.kpi.values[:] = data.kpi.values[g].copy()
  cases[str(g)] = choose(data)
(density.DATA / "knots.json").write_text(json.dumps(cases))
