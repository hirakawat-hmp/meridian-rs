"""Writes tests/data/analysis.json: Meridian's analysis and optimization of a few draws.

The full-funnel analyzer is the one in Meridian's notebook, which is not in the package.
Run from this directory:
  curl -LO https://raw.githubusercontent.com/google/meridian/v2.3.0/demo/Meridian_Full_Funnel.ipynb
  MERIDIAN_BACKEND=jax uv run --python 3.12 --with google-meridian==2.3.0 analysis.py Meridian_Full_Funnel.ipynb
"""

import dataclasses
import json
import sys
from typing import Any, Mapping, Optional, Sequence

import altair as alt
import arviz as az
import numpy as np
import pandas as pd

import density
from meridian import backend, constants
from meridian.analysis import analyzer, changepoint_effects, multi_model_optimizer, optimizer, tensors, visualizer
from meridian.analysis.review import checks, configs, results, reviewer
from meridian.model import context, equations, model, prior_distribution, spec
from meridian.templates import formatter

METRICS = ["mean", "median", "ci_lo", "ci_hi"]


def notebook_code(path):
  """The cells that define the full-funnel analyzer and the functions built on it."""
  cells = ["".join(c["source"]) for c in json.load(open(path))["cells"] if c["cell_type"] == "code"]
  keep = lambda line: not line.startswith(("plot_", "comparison_df", "roi_df = "))
  for name in ["class AnalyzerFullFunnel", "def compute_roi_decomposition", "def _create_media_pulse_data"]:
    (cell,) = [c for c in cells if name in c]
    # Leaves out the calls that follow the definitions.
    lines = cell.split("\n")
    yield "\n".join(lines[: next((i for i, l in enumerate(lines) if not keep(l)), len(lines))])


def fit(data, model_spec, seed):
  mmm = model.Meridian(input_data=data, model_spec=model_spec)
  mmm.sample_prior(3)
  # Far too short to be a good fit, which does not matter here.
  mmm.sample_posterior(n_chains=2, n_adapt=100, n_burnin=10, n_keep=3, seed=seed)
  return mmm


def draws(mmm):
  """Parameters by chain and draw, named and ordered as in the Rust model."""
  ctx, posterior = mmm.model_context, mmm.inference_data.posterior
  p = {k: np.asarray(v, dtype=np.float64) for k, v in posterior.items()}
  normal = ctx.model_spec.media_effects_dist == "normal"
  out = {k: p[k] for k in ["knot_values", "sigma"]}
  out["tau_g_excl_baseline"] = np.delete(p["tau_g"], ctx.baseline_geo_idx, axis=-1)
  effects = [("m", "gm", "roi_m")]
  if ctx.n_organic_media_channels:
    effects.append(("om", "gom", "contribution_om"))
  if ctx.n_rf_channels:
    effects.append(("rf", "grf", "roi_rf"))
  if ctx.n_organic_rf_channels:
    effects.append(("orf", "gorf", "contribution_orf"))
  names = density.effect_names(ctx.model_spec)
  for kind, geo_kind, effect in effects:
    out |= {f"{k}_{kind}": p[f"{k}_{kind}"] for k in ["alpha", "ec", "slope", "eta"]}
    out[effect] = p[names[effect]]
    beta = p[f"beta_{geo_kind}"] if normal else np.log(p[f"beta_{geo_kind}"])
    out[f"beta_{geo_kind}_dev"] = (beta - p[f"beta_{kind}"][:, :, None]) / p[f"eta_{kind}"][:, :, None]
  if ctx.n_controls:
    out |= {k: p[k] for k in ["gamma_c", "xi_c"]}
    out["gamma_gc_dev"] = (p["gamma_gc"] - p["gamma_c"][:, :, None]) / p["xi_c"][:, :, None]
  if ctx.n_non_media_channels:
    out |= {k: p[k] for k in ["contribution_n", "xi_n"]}
    out["gamma_gn_dev"] = (p["gamma_gn"] - p["gamma_n"][:, :, None]) / p["xi_n"][:, :, None]
  changes = [k for k in p if k.startswith(("zeta_", "varphi_"))]
  out = density.merge_frequency(density.merge_changepoints(ctx, out | {k: p[k] for k in changes}), {})
  return [[{k: v[c, d].T.ravel().tolist() for k, v in out.items()} for d in range(3)] for c in range(2)]


def stats(dataset, names):
  dataset = dataset.sel(distribution="posterior") if "distribution" in dataset.dims else dataset
  return {n: dataset[n].transpose(..., "metric").sel(metric=METRICS).values.tolist() for n in names}


def analyze(a, targets, **scope):
  level = scope.setdefault("confidence_level", 0.9)
  dates = scope.get("selected_times")
  paid = a.summary_metrics(**scope)
  effects = ["incremental_outcome", "pct_of_contribution", "effectiveness"]
  out = {
      "paid": stats(paid, [*effects, "roi", "mroi", "cpik", "mcpik"]),
      "spend": {k: paid[k].values.tolist() for k in ["spend", "pct_of_spend", "impressions", "pct_of_impressions", "cpm"]},
      "baseline": stats(a.baseline_summary_metrics(**scope), ["baseline_outcome", "pct_of_contribution"]),
  }
  n_paid = a.model_context.n_media_channels + a.model_context.n_rf_channels
  n_organic = n_paid + a.model_context.n_organic_media_channels
  if n_organic > n_paid or a.model_context.n_non_media_channels:
    unpaid = stats(a.summary_metrics(include_non_paid_channels=True, **scope), effects)
    out["organic"] = {k: v[n_paid:n_organic] for k, v in unpaid.items()}
    out["treatments"] = {k: v[n_organic:-1] for k, v in unpaid.items()}
  no_level = {k: v for k, v in scope.items() if k != "confidence_level"}
  out["negative_baseline"] = float(a.negative_baseline_probability(**no_level))
  curves = a.response_curves(spend_multipliers=[0.0, 0.5, 1.7], **scope)
  out["curves"] = {
      "spend": curves.spend.values.tolist(),
      "outcome": curves.incremental_outcome.sel(metric=["mean", "ci_lo", "ci_hi"]).values.tolist(),
  }
  common = {k: v for k, v in scope.items() if k != "selected_times"}
  if dates:
    common |= dict(start_date=dates[0], end_date=dates[-1])
  roi, mroi = targets
  runs = {"fixed": {}, "roi": dict(fixed_budget=False, target_roi=roi), "mroi": dict(fixed_budget=False, target_mroi=mroi)}
  out["targets"], out["optimize"] = {"roi": roi, "mroi": mroi}, {}
  for name, options in runs.items():
    out["optimize"][name] = optimize(a, **common, **options)
    print(name, [[round(x) for x in out["optimize"][name][w]["spend"]] for w in ["before", "after"]], file=sys.stderr)
  return out


def optimize(a, **options):
  result = optimizer.BudgetOptimizer(analyzer=a).optimize(**options)
  return {
      when: {"spend": d.spend.values.tolist(), "outcome": d.incremental_outcome.values.tolist(), "roi": d.roi.values.tolist()}
      for when, d in [("before", result.nonoptimized_data), ("after", result.optimized_data)]
  }


def changepoints():
  """Over a changepoint of each channel. Has budgets of every effect."""
  model_spec = spec.ModelSpec(
      knots=10, changepoints={"Channel1": ["2021-09-06", "2023-01-02"], "Channel3": ["2022-02-07"]})
  mmm = fit(density.load_data(geo=True, media_only_dates=5), model_spec, seed=8)
  a = analyzer.Analyzer(meridian=mmm)
  times = [str(t) for t in mmm.input_data.time.values][20:60]
  dates = dict(start_date=times[0], end_date=times[-1])
  effects = {"history": changepoint_effects.History(), "on": changepoint_effects.Interval(date="2021-09-06")}
  return {
      "draws": [draws(mmm)],
      "times": [times[0], times[-1]],
      "health": health(mmm),
      **analyze(a, (3.0, 1.5), selected_times=times),
      "effects": {name: optimize(a, changepoint_effect=e, **dates) for name, e in effects.items()},
  }


def plan():
  """A budget for 20 weeks after the data, with media and costs that differ from those of the past."""
  mmm = fit(
      density.load_frequency(organic=False), spec.ModelSpec(knots=10, changepoints={"Channel1": ["2023-01-02"]}), seed=9)
  data = mmm.input_data
  dates = pd.date_range(str(data.time.values[-1]), periods=21, freq="7D").strftime("%Y-%m-%d").tolist()[1:]
  part = lambda x: x.values[:, 40:60]
  new_data = tensors.DataTensors(
      media=part(data.media) * [1.5, 0.5, 1.0],
      reach=part(data.reach) * 2.0,
      frequency=part(data.frequency) * 0.8,
      media_spend=part(data.media_spend) * [1.2, 0.6, 1.1],
      rf_spend=part(data.rf_spend) * 1.5,
      revenue_per_kpi=part(data.revenue_per_kpi) * 1.1,
      time=dates,
  )
  a = analyzer.Analyzer(meridian=mmm)
  runs = {
      "best_frequency": dict(start_date=dates[4]),
      "planned_frequency": dict(use_optimal_frequency=False, selected_geos=["Geo3", "Geo17"], budget=1e5),
  }
  return {
      "draws": [draws(mmm)],
      "times": dates,
      "optimize": {name: optimize(a, new_data=new_data, **options) for name, options in runs.items()},
  }


def several():
  """One budget over three models, of which the second has fewer paid channels."""
  models = {
      name: fit(density.load_frequency(organic), spec.ModelSpec(knots=10), seed)
      for name, organic, seed in [("A", False, 10), ("B", True, 11), ("C", False, 12)]
  }
  # These are far from converged.
  multi_model_optimizer._check_convergence = lambda *_: None
  joint = multi_model_optimizer.MultiModelBudgetOptimizer({k: analyzer.Analyzer(meridian=m) for k, m in models.items()})
  # Fine enough that the line between two multipliers is the curve.
  grids = {
      best: joint.create_weekly_grids(multiplier_step=0.0005, use_optimal_frequency=best, max_frequency=6.0, batch_size=100)
      for best in [False, True]
  }
  times = [str(t) for t in models["A"].input_data.time.values][20:60]
  dates = dict(start_date=times[0], end_date=times[-1])
  runs = {
      "budget": dict(weekly_grids=grids[False], budget=8e7, **dates),
      "roi": dict(weekly_grids=grids[False], fixed_budget=False, target_roi=3.5),
      "best_frequency": dict(weekly_grids=grids[True], **dates),
  }
  out = {}
  for name, options in runs.items():
    result = joint.optimize(**options)
    out[name] = {
        when: {
            "channels": d.channel.values.tolist(),
            **{k: d[k].values.ravel().tolist() for k in ["spend", "incremental_outcome", "roi", "mroi"]},
            "model_spend": result.allocation_by_model[f"{key}_spend"].values.tolist(),
            "model_outcome": result.allocation_by_model[f"{key}_incremental_outcome"].values.tolist(),
        }
        for when, key, d in [
            ("before", "nonoptimized", result.nonoptimized_data), ("after", "optimized", result.optimized_data)]
    }
    print(name, [[round(x) for x in out[name][w]["spend"]] for w in ["before", "after"]], file=sys.stderr)
  return {"draws": [draws(m) for m in models.values()], "times": [times[0], times[-1]], "optimize": out}


def optimal_frequency(a):
  result = a.optimal_freq()
  names = [f"optimized_{k}" for k in ["incremental_outcome", "effectiveness", "roi", "mroi_by_reach", "mroi_by_frequency", "cpik"]]
  return {
      "optimal_frequency": result.optimal_frequency.values.tolist(),
      "frequency": result.frequency.values.tolist(),
      **stats(result, ["roi", *names]),
  }


def health(mmm, roi_prior=None):
  """The checks of `ModelReviewer`, even if the model did not converge.

  `roi_prior` is what the checks take for the prior, to set them off.
  """
  ctx = mmm.model_context
  if roi_prior:
    prior = dataclasses.replace(ctx.model_spec.prior, roi_m=roi_prior)
    ctx = context.ModelContext(input_data=ctx.input_data, model_spec=dataclasses.replace(ctx.model_spec, prior=prior))
  args = dict(model_context=ctx, inference_data=mmm.inference_data)
  r = reviewer.ModelReviewer(**args)
  r._run_and_handle(checks.ConvergenceCheck, configs.ConvergenceConfig())
  for check, config in reviewer._POST_CONVERGENCE_CHECKS.items():
    if r._is_relevant(check):
      r._run_and_handle(check, config)
  status = lambda result: result.case.status.name
  value = lambda c: next(
      (float(getattr(c, k)) for k in ["posterior_roi_mean", "roi_mean", "max_abs_correlation"] if hasattr(c, k)), None)
  rhat = {k: np.asarray(v, dtype=np.float64) for k, v in r._analyzer.get_rhat().items()}
  fit = r._analyzer.expected_vs_actual_data(aggregate_geos=True)
  accuracy = r._analyzer.predictive_accuracy().value.sel(metric=["R_Squared", "MAPE", "wMAPE"])
  if "evaluation_set" in accuracy.dims:
    accuracy = accuracy.sel(evaluation_set=["All Data", "Train", "Test"])
  p = r._results[checks.BayesianPPPCheck].bayesian_ppp
  converged = r._results[checks.ConvergenceCheck].case
  return {
      "status": {k.__name__: status(v) for k, v in r._results.items()},
      "score": 0.0 if converged is results.ConvergenceCases.NOT_CONVERGED else float(r._compute_health_score()),
      "p_value": p,
      "rhat": {k: float(np.nanmax(rhat[k])) for k in ["knot_values", "sigma", "alpha_m", "eta_m", "gamma_c"] if k in rhat},
      "channels": {
          k.__name__: {
              "status": [status(c) for c in v.channel_results],
              "value": [c.relative_width_ratio * c.spend_share if k is checks.HighVarianceCheck else value(c) for c in v.channel_results],
          }
          for k, v in r._results.items() if hasattr(v, "channel_results")},
      "accuracy": accuracy.transpose(..., "geo_granularity", "metric").values.tolist(),
      "expected": fit.expected.sel(metric=["mean", "ci_lo", "ci_hi"]).values.tolist(),
      "actual": fit.actual.values.tolist(),
  }


def decay(a, confidence_level):
  """As in the notebook's `plot_compounding_adstock_decay`, before it plots."""
  lags = a.model_context.model_spec.max_lag + max(m.model_context.model_spec.max_lag for m in a._mediator_models.values())
  parts = [
      np.asarray(a.incremental_outcome(
          new_data=_create_media_pulse_data(a), aggregate_times=False, use_kpi=True,
          effect_type=effect, include_non_paid_channels=True))[:, :, : lags + 1, :3]
      for effect in ["indirect", "remaining"]
  ]
  total = sum(parts).sum(axis=2, keepdims=True)
  parts = [p / total for p in parts]
  return [
      analyzer.get_central_tendency_and_ci(p, confidence_level, axis=(0, 1), include_median=True).tolist()
      for p in [*parts, sum(parts)]
  ]


if __name__ == "__main__":
  assert backend.float_dtype == np.float64, "run with MERIDIAN_BACKEND=jax"
  for code in notebook_code(sys.argv[1]):
    exec(code)

  stage_1 = fit(density.load_funnel(1), spec.ModelSpec(knots=36), seed=1)
  stage_2 = fit(
      density.load_funnel(2),
      spec.ModelSpec(
          knots=36,
          saturation_spec={"BrandedGQV_control": "none"},
          population_scaled_controls=["GenericGQV_control"],
      ),
      seed=2)
  funnel = AnalyzerFullFunnel(meridian=stage_2, mediator_models={"BrandedGQV_control": stage_1})
  roi = compute_roi_decomposition(funnel)
  single = fit(
      density.load_data(geo=True, media_only_dates=5),
      spec.ModelSpec(
          prior=prior_distribution.PriorDistribution(slope_m=backend.tfd.LogNormal(np.float64(0.2), np.float64(0.4))),
          media_effects_dist="normal",
          hill_before_adstock=True,
          max_lag=12,
          knots=10,
          adstock_decay_spec={"Channel1": "binomial", "Channel3": "binomial"},
      ),
      seed=3)
  treatments = fit(
      density.load_data(geo=True, media_only_dates=5, n_treatments=2),
      spec.ModelSpec(knots=10, **density.TREATMENT_OPTIONS), seed=5)
  times = [str(t) for t in single.input_data.time.values][20:60]
  frequency = fit(density.load_frequency(organic=False), spec.ModelSpec(knots=10), seed=4)
  frequency_analyzer = analyzer.Analyzer(meridian=frequency)
  holdout = fit(density.load_data(geo=True), spec.ModelSpec(knots=10, holdout=density.HOLDOUT), seed=6)
  prior_types = fit(density.load_frequency(organic=False), spec.ModelSpec(knots=10, rf_prior_type="mroi"), seed=7)
  out = {
      "frequency": {
          "draws": [draws(frequency)],
          **analyze(frequency_analyzer, (2.0, 1.5)),
          "health": health(frequency),
          "optimal_frequency": optimal_frequency(frequency_analyzer),
      },
      "funnel": {
          "draws": [draws(stage_1), draws(stage_2)],
          **analyze(funnel, (1.3, 1.0)),
          "health": health(stage_2),
          "roi_decomposition": roi.drop(columns="channel").values.tolist(),
          "adstock_decay": decay(funnel, 0.8),
      },
      "single": {
          "draws": [draws(single)],
          "times": [times[0], times[-1]],
          "health": health(single, backend.tfd.LogNormal(np.array([-3.0, 0.2, 3.0, 0.2]), np.float64(0.3))),
          **analyze(analyzer.Analyzer(meridian=single), (3.0, 1.5), selected_geos=["Geo3", "Geo17"],
                    selected_times=times, confidence_level=0.8),
      },
      "treatments": {
          "draws": [draws(treatments)],
          "times": [times[0], times[-1]],
          **analyze(analyzer.Analyzer(meridian=treatments), (3.0, 1.5), selected_geos=["Geo3", "Geo17"],
                    selected_times=times),
      },
      "changepoints": changepoints(),
      "plan": plan(),
      "several": several(),
      "holdout": {"draws": [draws(holdout)], "health": health(holdout)},
      "prior_types": {
          "draws": [draws(prior_types)],
          "health": health(prior_types, backend.tfd.LogNormal(np.array([-3.0, 0.2, 3.0]), np.float64(0.3))),
      },
  }
  (density.DATA / "analysis.json").write_text(json.dumps(out).replace("NaN", "null"))
