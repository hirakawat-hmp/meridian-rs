"""Writes data/: results and a saved model of Meridian itself, on JAX, for `test_results.py`.

Run from this directory:
  uv run --python 3.12 --with 'google-meridian[schema]==2.3.0' reference.py
"""

import pathlib
import sys

import arviz as az
import numpy as np

RESULTS = pathlib.Path(__file__).parent / "data" / "results.npz"
SAVED = RESULTS.with_name("national_treatment.binpb")
CASES = [
    "national_treatment", "geo_options", "treatment_options", "organic_unsaturated", "organic_frequency", "changepoints"]


def model_of(case, draws=None):
  """The model of `reference/density.py`, with draws from its prior as both prior and posterior."""
  sys.path.insert(0, str(pathlib.Path(__file__).parents[2] / "meridian" / "reference"))
  import density
  from meridian.model import model

  data, model_spec = density.cases(lambda data, model_spec, n_points=None: (data, model_spec))[case]
  mmm = model.Meridian(input_data=data, model_spec=model_spec)
  if draws is None:
    mmm.sample_prior(6, seed=1)
    draws = {k: x.values for k, x in mmm.inference_data.prior.items()}
  dims = mmm.model_context.create_inference_data_dims()
  group = lambda n_chains: {k: x.reshape(n_chains, -1, *x.shape[2:]) for k, x in draws.items()}
  arguments = {
      "coords": {k: v for k, v in mmm.model_context.create_inference_data_coords(1, 1).items()
                 if k not in ("chain", "draw")},
      "dims": {k: dims[k][2:] for k in draws},
  }
  both = az.concat(az.from_dict(prior=group(1), **arguments), az.from_dict(posterior=group(2), **arguments))
  return model.Meridian(input_data=data, model_spec=model_spec, inference_data=both), draws


def results(mmm):
  """The numbers of the main results of `mmm`, by name."""
  from meridian.analysis import analyzer, optimizer

  a = analyzer.Analyzer(model_context=mmm.model_context, inference_data=mmm.inference_data)
  engine = mmm.eda_engine
  tables = {
      "summary": a.summary_metrics(include_non_paid_channels=False),
      "all_channels": a.summary_metrics(include_non_paid_channels=True),
      "response": a.response_curves(),
      "decay": a.adstock_decay(),
      "hill": a.hill_curves(),
      "baseline": a.baseline_summary_metrics(),
      "fit": a.expected_vs_actual_data(),
      "accuracy": a.predictive_accuracy(),
      "scaled": engine.national_treatment_control_scaled_ds,
      "optimized": optimizer.BudgetOptimizer(mmm).optimize().optimized_data,
  }
  if mmm.input_data.rf_channel is not None:
    tables["frequency"] = a.optimal_freq()
  found = {f"negative/{i}": x for i, x in enumerate(np.ravel(a.negative_baseline_probability()))}
  for artifact in engine.check_vif().analysis_artifacts:
    found[f"vif/{artifact.level.name}"] = artifact.vif_da.values
  for name, table in tables.items():
    table = table if hasattr(table, "data_vars") else table.to_xarray()
    found |= {f"{name}/{k}": x.values for k, x in table.data_vars.items()}
  return {k: x for k, x in found.items() if np.asarray(x).dtype.kind in "fi"}


if __name__ == "__main__":
  from meridian.schema.serde import meridian_serde

  RESULTS.parent.mkdir(exist_ok=True)
  out = {}
  for case in CASES:
    mmm, draws = model_of(case)
    out |= {f"{case}/draws/{k}": x for k, x in draws.items()}
    out |= {f"{case}/results/{k}": x for k, x in results(mmm).items()}
    if case == SAVED.stem:
      meridian_serde.save_meridian(mmm, str(SAVED))
  np.savez_compressed(RESULTS, **out)
