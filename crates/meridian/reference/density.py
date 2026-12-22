"""Writes tests/data/density.json: log densities and gradients from Meridian.

Run from this directory:
  MERIDIAN_BACKEND=jax uv run --python 3.12 --with google-meridian==2.3.0 density.py
"""

import json
import pathlib

import numpy as np
import pandas as pd
from meridian import backend
from meridian.data import load
from meridian.model import model, posterior_sampler, prior_distribution, spec

DATA = pathlib.Path(__file__).parent.parent / "tests" / "data"
CHANNELS = [f"Channel{i}" for i in range(4)]
CONTROLS = ["competitor_activity_score_control", "sentiment_score_control"]


def load_data(geo, revenue=True, media_only_dates=0):
  df = pd.read_csv(DATA / ("geo_media.csv" if geo else "national_media.csv"))
  spend = [f"{c}_spend" for c in CHANNELS]
  early = df.time.isin(sorted(df.time.unique())[:media_only_dates])
  df.loc[early, ["conversions", "revenue_per_conversion", *CONTROLS, *spend]] = np.nan
  media = [f"{c}_impression" for c in CHANNELS]
  return load.DataFrameDataLoader(
      df=df,
      kpi_type="non_revenue",
      coord_to_columns=load.CoordToColumns(
          time="time",
          geo="geo" if geo else None,
          kpi="conversions",
          revenue_per_kpi="revenue_per_conversion" if revenue else None,
          population="population" if geo else None,
          controls=CONTROLS,
          media=media,
          media_spend=spend,
      ),
      media_to_channel=dict(zip(media, CHANNELS)),
      media_spend_to_channel=dict(zip(spend, CHANNELS)),
  ).load()


def load_funnel(stage):
  """The data of a stage of Meridian's full-funnel notebook."""
  if stage == 1:
    channels = ["AwarenessVideo"]
    columns = dict(kpi="BrandedGQV_control")
  else:
    channels = ["PerformanceNative", "PerformanceDisplay", "AwarenessVideo"]
    columns = dict(
        kpi="conversions", revenue_per_kpi="revenue_per_conversion",
        controls=["GenericGQV_control"], organic_media=["BrandedGQV_control"])
  media = [f"{c}_impression" for c in channels]
  spend = [f"{c}_spend" for c in channels]
  return load.DataFrameDataLoader(
      df=pd.read_csv(DATA / "geo_full_funnel_data.csv"),
      kpi_type="non_revenue",
      coord_to_columns=load.CoordToColumns(
          time="time", geo="geo", population="population", media=media, media_spend=spend, **columns),
      media_to_channel=dict(zip(media, channels)),
      media_spend_to_channel=dict(zip(spend, channels)),
  ).load()


def evaluate(data, model_spec, n_points=3):
  import jax

  mmm = model.Meridian(input_data=data, model_spec=model_spec)
  ctx = mmm.model_context
  density = posterior_sampler.PosteriorMCMCSampler(model_context=ctx)._get_joint_dist_sampling()
  n_geos, n_media, n_controls = ctx.n_geos, ctx.n_media_channels, ctx.n_controls
  national = n_geos == 1
  slope_fixed = ctx.prior_broadcast.has_deterministic_param("slope_m")
  fixed = {"beta_gm_dev", "gamma_gc_dev", "eta_m", "xi_c", "tau_g_excl_baseline"} if national else set()
  fixed.add("slope_om")
  if slope_fixed:
    fixed.add("slope_m")
  rng = np.random.default_rng(1)
  points = []
  for _ in range(n_points):
    theta = {
        "knot_values": rng.normal(size=ctx.knot_info.n_knots),
        "sigma": rng.uniform(0.3, 1.5, size=n_geos if ctx.unique_sigma_for_each_geo else ()),
        "tau_g_excl_baseline": rng.normal(size=n_geos - 1),
        "alpha_m": rng.uniform(0.05, 0.95, size=n_media),
        "ec_m": rng.uniform(0.2, 3, size=n_media),
        "eta_m": rng.uniform(0.1, 1, size=n_media) * (not national),
        "slope_m": np.ones(n_media) if slope_fixed else rng.uniform(0.6, 2, size=n_media),
        "beta_gm_dev": rng.normal(size=(n_geos, n_media)) * (not national),
        "roi_m": rng.uniform(0.2, 4, size=n_media),
        "gamma_c": rng.normal(size=n_controls),
        "xi_c": rng.uniform(0.1, 1, size=n_controls) * (not national),
        "gamma_gc_dev": rng.normal(size=(n_geos, n_controls)) * (not national),
    }
    if n_organic := ctx.n_organic_media_channels:
      theta |= {
          "alpha_om": rng.uniform(0.05, 0.95, size=n_organic),
          "ec_om": rng.uniform(0.2, 3, size=n_organic),
          "eta_om": rng.uniform(0.1, 1, size=n_organic),
          "slope_om": np.ones(n_organic),
          "beta_gom_dev": rng.normal(size=(n_geos, n_organic)),
          "contribution_om": rng.uniform(0.005, 0.1, size=n_organic),
      }
    theta = {k: np.asarray(v, dtype=np.float64) for k, v in theta.items()}
    value, grad = jax.value_and_grad(lambda x: density.log_prob(**x))(theta)
    keep = [k for k in theta if k not in fixed]
    flat = lambda x: np.asarray(x, dtype=np.float64).T.ravel().tolist()
    points.append({
        "log_density": float(value),
        "theta": {k: flat(theta[k]) for k in keep},
        "grad": {k: flat(grad[k]) for k in keep},
    })
  return points


if __name__ == "__main__":
  assert backend.float_dtype == np.float64, "run with MERIDIAN_BACKEND=jax"
  sampled_slope = prior_distribution.PriorDistribution(slope_m=backend.tfd.LogNormal(np.float64(0.2), np.float64(0.4)))
  cases = {
      "national": evaluate(load_data(geo=False), spec.ModelSpec()),
      "geo": evaluate(load_data(geo=True), spec.ModelSpec(), n_points=2),
      "geo_normal_effects": evaluate(
          load_data(geo=True), spec.ModelSpec(media_effects_dist="normal", knots=[3, 40, 90, 150])),
      "geo_no_revenue": evaluate(load_data(geo=True, revenue=False), spec.ModelSpec(knots=10)),
      # Every other option at once, with 5 dates of media before the first KPI.
      "geo_options": evaluate(
          load_data(geo=True, media_only_dates=5),
          spec.ModelSpec(
              prior=sampled_slope,
              hill_before_adstock=True,
              max_lag=12,
              unique_sigma_for_each_geo=True,
              knots=10,
              baseline_geo="Geo7",
              adstock_decay_spec={"Channel1": "binomial", "Channel3": "binomial"},
              population_scaled_controls=[CONTROLS[1]],
          )),
      "geo_sampled_slope": evaluate(load_data(geo=True), spec.ModelSpec(prior=sampled_slope, knots=10)),
      "organic": evaluate(load_funnel(2), spec.ModelSpec(knots=10), n_points=2),
      "organic_unsaturated": evaluate(
          load_funnel(2),
          spec.ModelSpec(
              media_effects_dist="normal",
              knots=10,
              saturation_spec={"BrandedGQV_control": "none", "AwarenessVideo": "none"},
              adstock_decay_spec={"BrandedGQV_control": "binomial"},
              hill_before_adstock=True,
              population_scaled_controls=["GenericGQV_control"],
          ),
          n_points=2),
  }
  (DATA / "density.json").write_text(json.dumps(cases))
