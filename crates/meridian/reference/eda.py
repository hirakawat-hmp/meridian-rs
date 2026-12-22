"""Writes tests/data/eda.json: Meridian's checks of the data before the fit.

Run from this directory:
  MERIDIAN_BACKEND=jax uv run --python 3.12 --with google-meridian==2.3.0 eda.py
"""

import json

import numpy as np

import density
from meridian.model import context, spec
from meridian.model.eda import eda_engine


def broken():
  """Data that sets off the checks. The Rust test makes the same changes."""
  data = density.load_data(geo=True, media_only_dates=5)
  media, spend, controls = data.media.values, data.media_spend.values, data.controls.values
  media[:, :, 1] = 2 * media[:, :, 0]
  controls[3, :, 0] = 4.0
  controls[5, :, 1] = 3 * controls[5, :, 0] + 1
  spend[0, 3:6, 2] = 0
  media[1, 10:12, 3] = 0
  data.kpi.values[7] = 5.0
  return data


def table(da, *dims):
  """Nested lists, without the numbers that JSON lacks."""
  values = np.asarray(da.transpose(*dims).values, dtype=np.float64)
  # Exact collinearity gives numbers that are only noise.
  return np.where(np.isnan(values) | (abs(values) > 1e9), None, values).tolist()


def check(engine, national):
  correlation = (engine.check_national_pairwise_corr if national else engine.check_geo_pairwise_corr)()
  vif = (engine.check_national_vif if national else engine.check_geo_vif)()
  std = (engine.check_national_std if national else engine.check_geo_std)()
  cost = (engine.check_national_cost_per_media_unit if national else engine.check_geo_cost_per_media_unit)()
  (cost_artifact,) = cost.analysis_artifacts
  geo = [] if national else ["geo"]
  out = {
      "variables": correlation.analysis_artifacts[0].corr_matrix.var1.values.tolist(),
      "correlation": [table(a.corr_matrix, *geo[:i], "var1", "var2") for i, a in enumerate(correlation.analysis_artifacts)],
      # Meridian returns these with the geos in alphabetical order.
      "vif": [
          table(a.vif_da.sel(geo=engine.kpi_scaled_da.geo) if i else a.vif_da, *geo[:i], "var")
          for i, a in enumerate(vif.analysis_artifacts)],
      "variability": [],
      "total_cost_per_unit": table(cost_artifact.cost_per_media_unit_da.sum("time"), "channel", *geo),
      "n_cost_outliers": len(cost_artifact.outlier_df),
      "n_inconsistent": len(cost_artifact.cost_media_unit_inconsistency_df),
      "findings": sorted(
          [f.finding_cause.name, f.severity.name]
          for outcome in [correlation, vif, std, cost] for f in outcome.findings if f.severity.name != "INFO"),
  }
  for a in std.analysis_artifacts:
    channel = [d for d in a.std_ds.dims if d != "geo"]
    out["variability"].append({
        "sd": table(a.std_ds.std_with_outliers, *channel, *geo),
        "sd_without_outliers": table(a.std_ds.std_without_outliers, *channel, *geo),
        "n_outliers": len(a.outlier_df),
        "outlier_sum": float(a.outlier_df.outliers.sum()),
    })
  return out


def evaluate(data, model_spec):
  engine = eda_engine.EDAEngine(model_context=context.ModelContext(input_data=data, model_spec=model_spec))
  kpi, ratio = engine.check_overall_kpi_invariability(), engine.check_data_param_ratio()
  out = {
      "kpi_sd": float(kpi.analysis_artifacts[0].kpi_stdev),
      "n_parameters": ratio.analysis_artifacts[0].n_parameters,
      "national": check(engine, national=True),
  }
  if len(data.geo) > 1:
    out["geo"] = check(engine, national=False)
    names = lambda ds: [n for v in ds.data_vars for n in ds[v].coords[ds[v].dims[-1]].values.tolist()]
    values = lambda ds: [None if np.isnan(x) else x for v in ds.data_vars for x in ds[v].values.tolist()]
    r_squared = engine.check_variable_geo_time_collinearity().analysis_artifacts[0].rsquared_ds
    out["r_squared"] = {
        n: [None if np.isnan(x) else x for x in map(float, [r_squared.rsquared_geo.sel(var=n), r_squared.rsquared_time.sel(var=n)])]
        for n in r_squared["var"].values.tolist()}
    for key, outcome in [
        ("population", engine.check_population_corr_scaled_treatment_control()),
        ("raw_population", engine.check_population_corr_raw_media())]:
      ds = outcome.analysis_artifacts[0].correlation_ds
      out[key] = dict(zip(names(ds), values(ds)))
  return out


if __name__ == "__main__":
  cases = {
      "national": evaluate(density.load_data(geo=False), spec.ModelSpec()),
      "frequency": evaluate(density.load_frequency(organic=False), spec.ModelSpec(knots=10)),
      "organic_frequency": evaluate(density.load_frequency(organic=True), spec.ModelSpec()),
      "broken": evaluate(broken(), spec.ModelSpec(population_scaled_controls=[density.CONTROLS[1]])),
      "national_treatment": evaluate(density.load_data(geo=False, n_treatments=1), spec.ModelSpec()),
      "treatments": evaluate(
          density.load_data(geo=True, media_only_dates=5, n_treatments=2),
          spec.ModelSpec(**density.TREATMENT_OPTIONS)),
  }
  # Meridian names an organic channel after its column.
  text = json.dumps(cases, allow_nan=False).replace("Channel2_impression", "Channel2")
  (density.DATA / "eda.json").write_text(text)
