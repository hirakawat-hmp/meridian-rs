"""Writes tests/data/density.json: log densities and gradients from Meridian.

Run from this directory:
  MERIDIAN_BACKEND=jax uv run --python 3.12 --with google-meridian==2.3.0 density.py
"""

import dataclasses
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

TREATMENT_OPTIONS = dict(
    media_effects_dist="normal",
    population_scaled_non_media_channels=[CONTROLS[0]],
    non_media_baseline_values={CONTROLS[0]: "max", CONTROLS[1]: 0.3},
)

# Some dates of two geos, and the last dates of all.
HOLDOUT = spec.HoldoutSpec([
    spec.GeoHoldoutSpec(["Geo3", "Geo17"], [spec.DateRange("2021-03-01", "2021-08-30")]),
    spec.GeoHoldoutSpec([f"Geo{i}" for i in range(20)], [spec.DateRange("2023-10-02", None)]),
])


# From before the first KPI for one channel, two periods for another.
CALIBRATION = spec.CalibrationSpec([
    spec.ChannelCalibrationSpec(["Channel1"], [spec.DateRange("2021-02-08", "2021-08-30")]),
    spec.ChannelCalibrationSpec(
        ["Channel2"], [spec.DateRange("2021-08-30", "2021-11-29"), spec.DateRange("2023-10-02", None)]),
])


# The parameter that each prior type is about, by the one whose place it takes in the Rust model.
EFFECTS = {
    "roi_m": {"roi": "roi_m", "mroi": "mroi_m", "contribution": "contribution_m", "coefficient": "beta_m"},
    "roi_rf": {"roi": "roi_rf", "mroi": "mroi_rf", "contribution": "contribution_rf", "coefficient": "beta_rf"},
    "contribution_om": {"contribution": "contribution_om", "coefficient": "beta_om"},
    "contribution_orf": {"contribution": "contribution_orf", "coefficient": "beta_orf"},
    "contribution_n": {"contribution": "contribution_n", "coefficient": "gamma_n"},
}


def effect_names(model_spec):
  types = {
      "roi_m": model_spec.effective_media_prior_type,
      "roi_rf": model_spec.effective_rf_prior_type,
      "contribution_om": model_spec.organic_media_prior_type,
      "contribution_orf": model_spec.organic_rf_prior_type,
      "contribution_n": model_spec.non_media_treatments_prior_type,
  }
  return {place: EFFECTS[place][t] for place, t in types.items()}


def load_data(geo, revenue=True, media_only_dates=0, n_treatments=0):
  """The last `n_treatments` controls are taken for non-media treatments."""
  n_controls = len(CONTROLS) - n_treatments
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
          controls=CONTROLS[:n_controls] or None,
          non_media_treatments=CONTROLS[n_controls:] or None,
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


def load_frequency(organic):
  """The last channel has a reach and a frequency. If `organic`, the last two have no spend."""
  n_media = 2 if organic else 3
  media = [f"{c}_impression" for c in CHANNELS[:n_media]]
  spend = [f"{c}_spend" for c in CHANNELS[:n_media]]
  reach, frequency = ["Channel3_reach"], ["Channel3_frequency"]
  if organic:
    columns = dict(organic_media=["Channel2_impression"], organic_reach=reach, organic_frequency=frequency)
    names = dict(
        organic_reach_to_channel={reach[0]: "Channel3"}, organic_frequency_to_channel={frequency[0]: "Channel3"})
  else:
    columns = dict(reach=reach, frequency=frequency, rf_spend=["Channel3_spend"])
    names = dict(
        reach_to_channel={reach[0]: "Channel3"}, frequency_to_channel={frequency[0]: "Channel3"},
        rf_spend_to_channel={"Channel3_spend": "Channel3"})
  return load.DataFrameDataLoader(
      df=pd.read_csv(DATA / "geo_media_rf.csv"),
      kpi_type="non_revenue",
      coord_to_columns=load.CoordToColumns(
          time="time", geo="geo", population="population", kpi="conversions",
          revenue_per_kpi="revenue_per_conversion", controls=CONTROLS, media=media, media_spend=spend, **columns),
      media_to_channel=dict(zip(media, CHANNELS)),
      media_spend_to_channel=dict(zip(spend, CHANNELS)),
      **names,
  ).load()


def load_total_spend():
  """`load_frequency(False)`, but with the spend known only in total."""
  data = load_frequency(organic=False)
  total = lambda spend: spend.sum(["geo", "time"])
  return dataclasses.replace(data, media_spend=total(data.media_spend), rf_spend=total(data.rf_spend))


def merge_frequency(values, fill):
  """Puts channels with a frequency after the others, in one array as in the Rust model."""
  out = dict(values)
  for rf, plain in [("orf", "om"), ("rf", "m")]:
    for name in [k for k in values if f"_{rf}" in k or f"_g{rf}" in k]:
      # Not in the values if it is fixed.
      other = name.replace(rf, plain)
      x = out.pop(name)
      out[other] = np.concatenate([out.get(other, fill.get(other)), x], axis=-1)
  return out


def merge_changepoints(ctx, values):
  """`varphi_m` of the Rust model: the intervals of one channel after another, without padding."""
  infos = {"varphi_m": ctx._media_changepoint_info, "varphi_rf": ctx._rf_changepoint_info}
  infos = {k: info for k, info in infos.items() if info is not None}
  out = {k: v for k, v in values.items() if k not in infos}
  if infos:
    out["varphi_m"] = np.concatenate([np.asarray(values[k])[..., info.mask] for k, info in infos.items()], axis=-1)
  return out


def evaluate(data, model_spec, n_points=3):
  return evaluate_model(model.Meridian(input_data=data, model_spec=model_spec), n_points)


def evaluate_model(mmm, n_points):
  import jax

  ctx, model_spec = mmm.model_context, mmm.model_spec
  density = posterior_sampler.PosteriorMCMCSampler(model_context=ctx)._get_joint_dist_sampling()
  n_geos, n_media, n_controls = ctx.n_geos, ctx.n_media_channels, ctx.n_controls
  national = n_geos == 1
  slope_fixed = ctx.prior_broadcast.has_deterministic_param("slope_m")
  fixed = {"beta_gm_dev", "gamma_gc_dev", "eta_m", "xi_c", "tau_g_excl_baseline", "xi_n", "gamma_gn_dev"} if national else set()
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
    }
    if n_controls:
      theta |= {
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
    if n_treatments := ctx.n_non_media_channels:
      theta |= {
          "contribution_n": rng.uniform(-0.3, 0.3, size=n_treatments),
          "xi_n": rng.uniform(0.1, 1, size=n_treatments) * (not national),
          "gamma_gn_dev": rng.normal(size=(n_geos, n_treatments)) * (not national),
      }
    for kind, geo_kind, effect, n in [
        ("rf", "grf", "roi_rf", ctx.n_rf_channels), ("orf", "gorf", "contribution_orf", ctx.n_organic_rf_channels)]:
      if n:
        theta |= {
            f"alpha_{kind}": rng.uniform(0.05, 0.95, size=n),
            f"ec_{kind}": rng.uniform(0.5, 4, size=n),
            f"eta_{kind}": rng.uniform(0.1, 1, size=n),
            f"slope_{kind}": rng.uniform(0.6, 3, size=n),
            f"beta_{geo_kind}_dev": rng.normal(size=(n_geos, n)),
            effect: rng.uniform(0.2, 4, size=n) if kind == "rf" else rng.uniform(0.005, 0.1, size=n),
        }
    for kind, info in [("m", ctx._media_changepoint_info), ("rf", ctx._rf_changepoint_info)]:
      if info is not None:
        theta |= {
            f"zeta_{kind}": rng.uniform(0.1, 1, size=info.n_channels),
            f"varphi_{kind}": rng.normal(size=info.mask.shape) * info.mask,
        }
    names = effect_names(model_spec)
    for place, name in names.items():
      if place in theta and "contribution" in name and "contribution" not in place:
        theta[place] = theta[place] / 40
    theta = {k: np.asarray(v, dtype=np.float64) for k, v in theta.items()}
    limit = ctx.aggregate_baseline_constraint

    def log_prob(x):
      x = {names.get(k, k): v for k, v in x.items()}
      if limit is not None:
        rotated = limit.knot_rotation_matrix @ x.pop("knot_values")
        x |= {"rotated_knot_0": rotated[0], "rotated_knot_rest": rotated[1:]}
      return density.log_prob(**x)

    if limit is not None:
      # Far enough from a negative baseline.
      theta["knot_values"] += 5 * limit.knot_rotation_matrix[0]
    value, grad = jax.value_and_grad(log_prob)(theta)
    keep = [k for k in theta if k not in fixed]
    fill = {k: np.full(theta[k].shape, np.nan) for k in fixed if k in theta}
    merge = lambda x: merge_frequency(merge_changepoints(ctx, x), fill)
    flat = lambda x: np.asarray(x, dtype=np.float64).T.ravel().tolist()
    points.append({
        "log_density": float(value),
        "theta": {k: flat(v) for k, v in merge({k: theta[k] for k in keep}).items()},
        "grad": {k: flat(v) for k, v in merge({k: grad[k] for k in keep}).items()},
    })
  return points


def cases(evaluate=evaluate):
  """By name, what `evaluate` makes of the data and settings of a model."""
  sampled_slope = prior_distribution.PriorDistribution(slope_m=backend.tfd.LogNormal(np.float64(0.2), np.float64(0.4)))
  return {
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
      "frequency": evaluate(load_frequency(organic=False), spec.ModelSpec(knots=10), n_points=2),
      "organic_frequency": evaluate(
          load_frequency(organic=True),
          spec.ModelSpec(media_effects_dist="normal", knots=10, adstock_decay_spec="binomial"), n_points=2),
      "frequency_unsaturated": evaluate(
          load_frequency(organic=False), spec.ModelSpec(knots=10, saturation_spec={"Channel3": "none"}), n_points=2),
      "national_treatment": evaluate(load_data(geo=False, n_treatments=1), spec.ModelSpec(), n_points=2),
      "treatment": evaluate(load_data(geo=True, n_treatments=1), spec.ModelSpec(knots=10), n_points=2),
      "treatment_options": evaluate(
          load_data(geo=True, media_only_dates=5, n_treatments=2), spec.ModelSpec(knots=10, **TREATMENT_OPTIONS),
          n_points=2),
      "national_holdout": evaluate(
          load_data(geo=False),
          spec.ModelSpec(
              holdout=spec.HoldoutSpec([spec.DateRange(None, "2021-03-01"), spec.DateRange("2023-10-02", None)])),
          n_points=2),
      "holdout": evaluate(
          load_data(geo=True), spec.ModelSpec(knots=10, unique_sigma_for_each_geo=True, holdout=HOLDOUT), n_points=2),
      "national_calibration": evaluate(
          load_data(geo=False),
          spec.ModelSpec(
              hill_before_adstock=True,
              roi_calibration=spec.CalibrationSpec([spec.DateRange("2021-08-30", "2021-11-29")])),
          n_points=2),
      "calibration": evaluate(
          load_data(geo=True, media_only_dates=5),
          spec.ModelSpec(prior=sampled_slope, knots=10, roi_calibration=CALIBRATION), n_points=2),
      "frequency_calibration": evaluate(
          load_frequency(organic=False),
          spec.ModelSpec(
              knots=10,
              roi_calibration=CALIBRATION,
              rf_roi_calibration=spec.CalibrationSpec([spec.DateRange("2022-01-03", "2022-06-27")])),
          n_points=2),
      # The spend of a period depends on how the total is split.
      "total_spend": evaluate(
          load_total_spend(),
          spec.ModelSpec(
              knots=10,
              roi_calibration=CALIBRATION,
              rf_roi_calibration=spec.CalibrationSpec([spec.DateRange("2022-01-03", "2022-06-27")])),
          n_points=2),
      "national_mroi": evaluate(load_data(geo=False), spec.ModelSpec(media_prior_type="mroi"), n_points=2),
      "frequency_prior_types": evaluate(
          load_frequency(organic=False),
          spec.ModelSpec(prior=sampled_slope, knots=10, media_prior_type="contribution", rf_prior_type="mroi"),
          n_points=2),
      "coefficient": evaluate(
          load_frequency(organic=True),
          spec.ModelSpec(
              knots=10, media_prior_type="coefficient", organic_media_prior_type="coefficient",
              organic_rf_prior_type="coefficient"),
          n_points=2),
      "normal_coefficient": evaluate(
          load_data(geo=True, n_treatments=1),
          spec.ModelSpec(
              media_effects_dist="normal", knots=10, media_prior_type="coefficient",
              non_media_treatments_prior_type="coefficient"),
          n_points=2),
      "national_changepoints": evaluate(
          load_data(geo=False),
          spec.ModelSpec(
              changepoints={"Channel1": ["2023-01-02", "2022-01-03"]}, media_prior_type="coefficient",
              changepoint_media_prior_type="coefficient"),
          n_points=2),
      # Log-normal effects for these channels alone.
      "changepoints": evaluate(
          load_frequency(organic=False),
          spec.ModelSpec(
              media_effects_dist="normal", knots=10,
              changepoints={"Channel1": ["2022-01-03", "2023-01-02"], "Channel3": ["2022-06-27"]}),
          n_points=2),
      "normal_changepoints": evaluate(
          load_data(geo=True, media_only_dates=5),
          spec.ModelSpec(
              hill_before_adstock=True, knots=10, media_prior_type="mroi", changepoint_media_prior_type="mroi",
              changepoint_media_effects_dist="normal",
              changepoints={"Channel0": ["2022-06-27"], "Channel2": ["2022-01-03", "2023-01-02"]}),
          n_points=2),
      "positive_baseline": evaluate(
          load_data(geo=True, media_only_dates=5, n_treatments=1),
          spec.ModelSpec(knots=10, allows_negative_aggregate_baseline=False)),
  }


if __name__ == "__main__":
  assert backend.float_dtype == np.float64, "run with MERIDIAN_BACKEND=jax"
  (DATA / "density.json").write_text(json.dumps(cases()).replace("NaN", "null"))
