"""Checks that Python's Meridian reads the files of `Model::to_python`, and finds the same in them.

Run from this directory:
  cargo test --test density -- --ignored write_for_python
  uv run --python 3.12 --with "google-meridian[schema]==2.3.0" export.py ../../../target/tmp/export
"""

import json
import pathlib
import sys

import numpy as np

import density
from meridian import backend
from meridian.analysis import analyzer
from meridian.schema.serde import meridian_serde

METRICS = {"mean": "mean", "median": "median", "ci_low": "ci_lo", "ci_high": "ci_hi"}


def compare(what, ours, theirs):
  ours, theirs = np.asarray(ours, dtype=np.float64), np.asarray(theirs, dtype=np.float64)
  # The format has the baselines of non-media treatments in single precision.
  assert np.allclose(ours, theirs, rtol=1e-6, atol=1e-8, equal_nan=True), f"{what}: {ours}, expected {theirs}"


def compare_metrics(what, rows, dataset, first, names):
  """`rows` by channel, against as many channels of `dataset` from `first` on."""
  dataset = dataset.sel(distribution="posterior")
  for name in names:
    for i, row in enumerate(rows):
      if row[name] is not None:
        theirs = dataset[name].transpose(..., "metric").values[first + i]
        theirs = dict(zip(dataset.metric.values, theirs))
        compare(f"{what} {name} {i}", [row[name][k] for k in METRICS], [theirs[k] for k in METRICS.values()])


def check(path, points):
  mmm = meridian_serde.load_meridian(str(path))
  # The data, the settings and the priors are those of the model that Python built itself.
  loaded = density.evaluate_model(mmm, len(points))
  for a, b in zip(loaded, points):
    compare("density", a["log_density"], b["log_density"])
    for k in b["grad"]:
      scale = max(1, np.nanmax(np.abs(np.asarray(b["grad"][k], dtype=np.float64)), initial=0))
      ours, theirs = (np.asarray(x["grad"][k], dtype=np.float64) / scale for x in (a, b))
      compare(f"gradient of {k}", ours, theirs)

  # And the draws give the same results.
  ours = json.loads(path.with_suffix(".json").read_text())
  a = analyzer.Analyzer(meridian=mmm)
  effects = ["incremental_outcome", "pct_of_contribution", "effectiveness"]
  every = a.summary_metrics(include_non_paid_channels=True)
  compare_metrics("paid", ours["paid"], a.summary_metrics(), 0, [*effects, "roi", "mroi", "cpik"])
  # The last of them is their total.
  n_paid = len(ours["paid"]) - 1
  compare_metrics("organic", ours["organic"], every, n_paid, effects)
  compare_metrics("treatments", ours["treatments"], every, n_paid + len(ours["organic"]), effects[:2])
  baseline = a.baseline_summary_metrics().sel(distribution="posterior").baseline_outcome
  theirs = [float(baseline.sel(metric=k)) for k in METRICS.values()]
  compare("baseline", [ours["baseline"]["outcome"][k] for k in METRICS], theirs)
  a.predictive_accuracy()
  a.get_rhat()


if __name__ == "__main__":
  assert backend.float_dtype == np.float64, "run with MERIDIAN_BACKEND=jax"
  recorded = json.loads((density.DATA / "density.json").read_text())
  names = sys.argv[2:] or list(recorded)
  failed = 0
  for name in names:
    try:
      check(pathlib.Path(sys.argv[1]) / f"{name}.binpb", recorded[name])
      print("ok", name, flush=True)
    except Exception as e:
      failed += 1
      print("FAILED", name, type(e).__name__, str(e)[:1500], flush=True)
  sys.exit(failed > 0)
