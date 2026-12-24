"""Google Meridian without JAX and TensorFlow: it samples in Rust and computes with NumPy.

`upstream/meridian` has the Python code of Meridian 2.3.0 as it is. Import this in place of `meridian`:

    import meridian_rs as meridian
    from meridian.model import model, spec

    mmm = model.Meridian(input_data=data, model_spec=spec.ModelSpec())
    mmm.sample_posterior(n_chains=4, n_adapt=1000, n_burnin=500, n_keep=1000)
"""

import functools
import importlib.util
import inspect
import json
import os
import pathlib
import sys
import warnings

import arviz as az
import numpy as np
from tensorflow_probability import substrates

from meridian_rs import _rust, backend, tensorflow_protos

if "meridian" in sys.modules:
  raise ImportError("import meridian_rs before meridian")
sys.path.insert(0, str(pathlib.Path(__file__).parent / "upstream"))
if importlib.util.find_spec("tensorflow") is None:
  tensorflow_protos.install()
# The tests also use Meridian's own computations with JAX, to compare.
if "MERIDIAN_RS_JAX" not in os.environ:
  # JAX divides by zero without a word.
  warnings.filterwarnings("ignore", category=RuntimeWarning, module="meridian|tensorflow_probability")
  sys.modules["meridian.backend"] = backend
  # So that priors made as Meridian's notebooks do are of the same kind as the rest.
  sys.modules["tensorflow_probability.substrates.jax"] = substrates.jax = substrates.numpy

import meridian  # noqa: E402
from meridian import constants as c  # noqa: E402
from meridian.analysis import analyzer, optimizer, weekly_optimization_grid  # noqa: E402
from meridian.model import adstock_hill, posterior_sampler  # noqa: E402

meridian.backend = sys.modules["meridian.backend"]

# By type of distribution, the name of the Rust prior and its fields.
_PRIORS = {
    "Normal": ("normal", {"mean": "loc", "sd": "scale"}),
    "HalfNormal": ("half_normal", {"sd": "scale"}),
    "LogNormal": ("log_normal", {"mu": "loc", "sigma": "scale"}),
    "Uniform": ("uniform", {"low": "low", "high": "high"}),
    "TruncatedNormal": ("truncated_normal", {"mean": "loc", "sd": "scale", "low": "low", "high": "high"}),
    "Beta": ("beta", {"a": "concentration1", "b": "concentration0"}),
    "Gamma": ("gamma", {"shape": "concentration", "rate": "rate"}),
}


def _priors(dist, n):
  """The Rust priors of the `n` elements of a distribution of TensorFlow Probability."""
  numbers = lambda x: np.broadcast_to(np.asarray(x, np.float64), n).tolist()
  kind = type(dist).__name__
  if hasattr(dist, "distributions"):  # Meridian's own mix of several, such as calibrated priors.
    return [prior for d in dist.distributions for prior in _priors(d, d.batch_shape[0])]
  if kind == "BatchBroadcast":
    inner = dist.distribution
    # One for all, or else one for each.
    return _priors(inner, inner.batch_shape[0] if len(inner.batch_shape) else 1) * (
        1 if len(inner.batch_shape) else n)
  if kind == "Deterministic":
    return [{"fixed": x} for x in numbers(dist.loc)]
  if kind == "TransformedDistribution" and type(dist.bijector).__name__ == "Shift":
    inner = _priors(dist.distribution, n)
    if all("log_normal" in prior for prior in inner):
      shifts = numbers(dist.bijector.shift)
      return [{"shifted_log_normal": {**p["log_normal"], "shift": s}} for p, s in zip(inner, shifts)]
  if kind not in _PRIORS:
    raise NotImplementedError(f"meridian_rs has no {kind} priors, as {dist.name} has")
  name, fields = _PRIORS[kind]
  values = zip(*(numbers(dist.parameters[theirs]) for theirs in fields.values()))
  return [{name: dict(zip(fields, row))} for row in values]


def _names(coordinate):
  return [] if coordinate is None else [str(x) for x in coordinate.values]


def _flat(array):
  return np.asarray(array, np.float64).ravel().tolist()


def _by_name(names, *arrays):
  """By name, its part of each array, whose last dimension is that of the names."""
  part = lambda array, i: None if array is None else _flat(np.asarray(array)[..., i])
  return [(name, *(part(array, i) for array in arrays)) for i, name in enumerate(names)]


def _data(data):
  is_national = len(data.geo) == 1
  return {
      "geos": _names(data.geo),
      "times": _names(data.time),
      "media_times": _names(data.media_time),
      "kpi": _flat(data.kpi),
      "revenue_per_kpi": None if data.revenue_per_kpi is None else _flat(data.revenue_per_kpi),
      "population": [1.0] if is_national else _flat(data.population),
      "controls": _by_name(_names(data.control_variable), data.controls),
      "channels": [
          *_by_name(_names(data.media_channel), data.media, None, data.allocated_media_spend),
          *_by_name(_names(data.rf_channel), data.reach, data.frequency, data.allocated_rf_spend),
      ],
      "organic_media": [
          *_by_name(_names(data.organic_media_channel), data.organic_media, None),
          *_by_name(_names(data.organic_rf_channel), data.organic_reach, data.organic_frequency),
      ],
      "non_media_treatments": _by_name(_names(data.non_media_channel), data.non_media_treatments),
  }


def _periods(names, mask, dates):
  """The name, and the first and last date, of every run of `True` in `mask`, `[name, date]`."""
  for name, row in zip(names, np.asarray(mask, int)):
    edges = np.flatnonzero(np.diff(row, prepend=0, append=0)).reshape(-1, 2)
    yield from ((name, dates[start], dates[end - 1]) for start, end in edges)


def _spec(context):
  data, spec, prior = context.input_data, context.model_spec, context.prior_broadcast
  media, rf = _names(data.media_channel), _names(data.rf_channel)
  organic_media, organic_rf = _names(data.organic_media_channel), _names(data.organic_rf_channel)
  geos, treatments = _names(data.geo), _names(data.non_media_channel)
  paid, organic = {"m": media, "rf": rf}, {"om": organic_media, "orf": organic_rf}

  priors = {}

  def add(name, groups):
    """The priors of `groups`, which hold the names of their elements by suffix."""
    found = [
        p for suffix, names in groups.items() if names
        for p in _priors(getattr(prior, name + suffix), len(names))]
    if found:
      priors[name + next(iter(groups))] = found

  knots = range(context.knot_info.n_knots)
  add("knot_values", {"": knots})
  add("sigma", {"": geos if context.unique_sigma_for_each_geo else [""]})
  add("gamma_c", {"": _names(data.control_variable)})
  for name in ("alpha_", "ec_", "slope_"):
    add(name, paid)
    add(name, organic)
  # The Rust model has these fixed if it is national.
  if not context.is_national:
    add("tau_g_excl_baseline", {"": geos[1:]})
    add("xi_c", {"": _names(data.control_variable)})
    add("xi_n", {"": treatments})
    add("eta_", paid)
    add("eta_", organic)

  # What the prior of each channel or treatment is about, and those priors.
  effect = {c.TREATMENT_PRIOR_TYPE_COEFFICIENT: "beta_"}
  uses = lambda is_rf, prior_type: context._channels_using_prior_type(is_rf, prior_type)
  paid_types = [None] * (len(media) + len(rf))
  for prior_type in c.PAID_TREATMENT_PRIOR_TYPES:
    used = np.concatenate([uses(False, prior_type), uses(True, prior_type)])
    paid_types = [prior_type if u else t for u, t in zip(used, paid_types)]
    if used.any():
      add(effect.get(prior_type, prior_type + "_"), paid)
  organic_types = [spec.organic_media_prior_type] * len(organic_media)
  organic_types += [spec.organic_rf_prior_type] * len(organic_rf)
  for prior_type in set(organic_types):
    add(effect.get(prior_type, prior_type + "_"), organic)
  treatment_type = spec.non_media_treatments_prior_type
  add("gamma_n" if treatment_type in effect else "contribution_n", {"": treatments})
  zeta = {
      suffix: [name for name in names if name in (spec.changepoints or {})] for suffix, names in paid.items()}
  add("zeta_", zeta)

  calibration = []
  for names, mask in (
      (media, context.compiled_roi_calibration_period), (rf, context.compiled_rf_roi_calibration_period)):
    if mask is not None:
      calibration += _periods(names, np.asarray(mask).T, _names(data.media_time))
  holdout = None
  if context.holdout_id is not None:
    mask = np.reshape(context.holdout_id, (len(geos), -1))
    holdout = [
        {"geos": [geo], "start": start, "end": end} for geo, start, end in _periods(geos, mask, _names(data.time))]

  decay = context.adstock_decay_spec
  decays = []
  for names, of in ((media, decay.media), (rf, decay.rf), (organic_media, decay.organic_media),
                    (organic_rf, decay.organic_rf)):
    decays += [of] * len(names) if isinstance(of, str) else of
  channels = media + rf + organic_media + organic_rf
  saturation = spec.saturation_spec
  if isinstance(saturation, str):
    saturation = dict.fromkeys(channels, saturation)
  baselines = spec.non_media_baseline_values or {}
  return {
      "priors": priors,
      "media_effects": context.media_effects_dist,
      "hill_before_adstock": spec.hill_before_adstock,
      "max_lag": spec.max_lag,
      "unique_sigma_for_each_geo": context.unique_sigma_for_each_geo,
      "knots": {"at": np.asarray(context.knot_info.knot_locations).tolist()},
      "baseline_geo": geos[context.baseline_geo_idx],
      "adstock_decay": decays,
      "unsaturated_channels": [name for name in channels if saturation.get(name) == c.NONE],
      "population_scaled_controls": list(spec.population_scaled_controls or []),
      "population_scaled_treatments": list(spec.population_scaled_non_media_channels or []),
      "treatment_baselines": {
          name: x if isinstance(x, str) else {"value": float(x)} for name, x in baselines.items()},
      "paid_prior_types": paid_types,
      "organic_prior_types": organic_types or [c.TREATMENT_PRIOR_TYPE_CONTRIBUTION],
      "treatment_prior_types": [treatment_type],
      "roi_calibration": [{"channels": [name], "start": start, "end": end} for name, start, end in calibration],
      "changepoints": {name: [str(date) for date in dates] for name, dates in (spec.changepoints or {}).items()},
      "changepoint_effects": spec.changepoint_media_effects_dist,
      "positive_total_baseline": context.aggregate_baseline_constraint is not None,
      "holdout": holdout and {"periods": holdout},
  }


_upstream_call = posterior_sampler.PosteriorMCMCSampler.__call__


def _sample(self, n_chains, n_adapt, n_burnin, n_keep, dual_averaging_kwargs=None, seed=None,
            progress_callback=None, **others):
  """Takes the place of `PosteriorMCMCSampler.__call__`. The burn-in tunes the sampler as well."""
  defaults = inspect.signature(_upstream_call).parameters
  ignored = [k for k, v in others.items() if k not in defaults or v is not None and v != defaults[k].default]
  if ignored:
    warnings.warn(f"meridian_rs samples without {', '.join(ignored)}", stacklevel=3)
  context = self._model_context
  n_chains, n_tune = int(np.sum(n_chains)), n_adapt + n_burnin
  reporter = posterior_sampler._PosteriorProgressReporter(
      progress_callback, n_chain_batches=1, n_adapt=n_adapt, n_burnin=n_burnin, n_keep=n_keep,
      n_reconstruction_batches=1)
  reporter.start_chain_batch(0)

  def on_draws(n):
    while reporter._draw < n:
      reporter._on_step(0)

  rng = np.random.default_rng(None if seed is None else np.ravel(seed))
  draws, stats = _rust.sample(
      _data(context.input_data), json.dumps(_spec(context)), n_chains, n_tune, n_keep,
      (dual_averaging_kwargs or {}).get("target_accept_prob", 0.85), int(rng.integers(2**32)),
      on_draws if progress_callback else None)

  coords = context.create_inference_data_coords(n_chains, n_keep)
  dims = context.create_inference_data_dims()
  size = lambda dim: len(coords[dim])
  posterior = {name: x.reshape([size(dim) for dim in dims[name]]) for name, x in draws.items()}
  stats = {name: x.reshape(n_chains, n_keep) for name, x in stats.items()}
  stats["diverging"] = stats["diverging"].astype(bool)
  stats["n_steps"] = stats["n_steps"].astype(np.int64)
  stats["tune"] = np.zeros((n_chains, n_keep), bool)
  reporter.finish_chain_batch({"diverging": np.pad(stats["diverging"].T, ((n_burnin, 0), (0, 0)))})
  reporter.finish_reconstruction_batch(1, 1)
  return az.concat(
      az.from_dict(posterior, coords=coords, dims={name: dims[name][2:] for name in posterior}),
      az.convert_to_inference_data(stats, group="trace"),
      az.from_dict(sample_stats={
          theirs: stats[name] for name, theirs in c.SAMPLE_STATS_METRICS.items() if name in stats}))


posterior_sampler.PosteriorMCMCSampler.__call__ = _sample

_upstream_hill = adstock_hill._hill


def _hill(media, ec, slope):
  fits = slope.shape == ec.shape and media.shape[-1] == slope.shape[-1] and media.shape[:-3] in ((), slope.shape[:-1])
  return (backend.hill if fits else _upstream_hill)(media, ec, slope)  # The latter says what is wrong.


_upstream_grid_row = optimizer.BudgetOptimizer._eval_media_grid_row


@functools.wraps(_upstream_grid_row)
def _grid_row(self, multiplier_row, slope_m, media_base, base_t1, t2, weight_gtm, is_hill_mask, **others):
  arrays = dict(media_base=media_base, base_t1=base_t1, weight_gtm=weight_gtm, t2=t2)
  if self._analyzer.model_context.model_spec.hill_before_adstock:
    return _upstream_grid_row(
        self, multiplier_row=multiplier_row, slope_m=slope_m, is_hill_mask=is_hill_mask, **arrays, **others)
  return backend.grid_row(*arrays.values(), multiplier_row**slope_m, multiplier_row, is_hill_mask)


if meridian.backend is backend:
  adstock_hill._hill = _hill
  # Those that Meridian compiles with JAX, and take most of the time.
  for _name in ("_incremental_outcome_impl", "_get_kpi_means"):
    setattr(analyzer.Analyzer, _name, backend.by_draws(
        getattr(analyzer.Analyzer, _name), {"dist_tensors": None},
        lambda parts, _: backend.concatenate(parts, axis=1)))
  optimizer.BudgetOptimizer._eval_media_grid_row = backend.by_draws(
      _grid_row, {"alpha_m": 3, "slope_m": 3, "media_base": 5, "base_t1": 5, "t2": 5, "weight_gtm": 5},
      lambda parts, _: sum(parts))
  _grid = weekly_optimization_grid.WeeklyOptimizationGrid
  for _name, _arguments in {
      "_compute_batch": {"alpha_m": 3, "ec_m": 3, "slope_m": 3, "beta_gm": 4},
      "_compute_rf_batch": {"alpha_rf": 3, "ec_rf": 3, "slope_rf": 3, "beta_grf": 4},
  }.items():
    setattr(_grid, _name, staticmethod(backend.by_draws(
        getattr(_grid, _name), _arguments, lambda parts, n_draws: np.average(parts, axis=0, weights=n_draws))))

# `import meridian_rs as meridian` is then the same as `import meridian`.
sys.modules[__name__] = meridian
