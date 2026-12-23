"""Compares the sampling in Rust with Meridian itself, for every model of `reference/density.py`.

Run from `crates/meridian-py`, for example with 4 processes:
  pip install . pytest pytest-xdist && pytest -n 4
"""

import pathlib
import sys

import jax
import meridian_rs
import numpy as np
import pytest
from meridian import backend
from meridian.analysis import analyzer
from meridian.model import model, posterior_sampler

sys.path.insert(0, str(pathlib.Path(__file__).parents[2] / "meridian" / "reference"))
import density  # noqa: E402

CASES = density.cases(lambda data, model_spec, n_points=None: (data, model_spec))


def deviations(posterior, effect, mean, scale, is_log):
  """The standard normal ones that the effects by geo come from. They are not kept."""
  x = np.log(posterior[effect]) if is_log else posterior[effect]
  difference = x - posterior[mean][..., None, :]
  scale = np.broadcast_to(posterior[scale][..., None, :], difference.shape)
  return np.divide(difference, scale, out=np.zeros(difference.shape), where=scale > 0)


def latents(context, posterior):
  """What Meridian would have sampled to get `posterior`."""
  out = {}
  for media, geo, info in [
      ("m", "gm", context._media_changepoint_info), ("rf", "grf", context._rf_changepoint_info),
      ("om", "gom", None), ("orf", "gorf", None)]:
    if f"beta_{geo}" in posterior:
      args = posterior, f"beta_{geo}", f"beta_{media}", f"eta_{media}"
      is_log = np.full(posterior[f"beta_{media}"].shape[-1], context.media_effects_dist == "log_normal")
      if info is not None:
        # Channels with changepoints may have effects of another distribution.
        is_log[info.is_changepoint_channel] = context.model_spec.changepoint_media_effects_dist == "log_normal"
      with np.errstate(invalid="ignore"):
        out[f"beta_{geo}_dev"] = np.where(is_log, deviations(*args, True), deviations(*args, False))
  for kind in ("c", "n"):
    if f"gamma_g{kind}" in posterior:
      out[f"gamma_g{kind}_dev"] = deviations(posterior, f"gamma_g{kind}", f"gamma_{kind}", f"xi_{kind}", False)
  out["tau_g_excl_baseline"] = np.delete(posterior["tau_g"], context.baseline_geo_idx, axis=-1)
  if (limit := context.aggregate_baseline_constraint) is not None:
    rotated = posterior["knot_values"] @ np.asarray(limit.knot_rotation_matrix).T
    out |= {"rotated_knot_0": rotated[..., 0], "rotated_knot_rest": rotated[..., 1:]}
  # Channels without a prior of this kind have none of these. Any value does.
  return out | {name: np.nan_to_num(x, nan=0.1) for name, x in posterior.items()}


@pytest.mark.parametrize("name", CASES)
def test_same_model(name):
  data, model_spec = CASES[name]
  mmm = model.Meridian(input_data=data, model_spec=model_spec)
  mmm.sample_posterior(n_chains=2, n_adapt=30, n_burnin=0, n_keep=5, seed=1)
  found = mmm.inference_data
  posterior = {k: x.values for k, x in found.posterior.items()}
  sampler = posterior_sampler.PosteriorMCMCSampler(model_context=mmm.model_context)
  density_of = sampler._get_joint_dist_sampling()
  every = latents(mmm.model_context, posterior)
  sampled = {k: every[k] for k in density_of.dtype._fields}

  # The same density, up to a constant.
  flat = {k: backend.to_tensor(x.reshape(10, *x.shape[2:])) for k, x in sampled.items()}
  theirs = np.asarray(jax.vmap(lambda x: density_of.log_prob(**x))(flat))
  difference = theirs - found.sample_stats.lp.values.ravel()
  np.testing.assert_allclose(difference, difference[0], rtol=1e-9, atol=1e-5)

  # The same parameters, and those that Meridian computes from the sampled ones have the same values.
  computed = sampler._reconstruct_posteriors(
      latents=sampler._prepare_latents_for_reconstruction({k: backend.to_tensor(x) for k, x in sampled.items()}),
      rng_handler=backend.RNGHandler(0), batch_size=100)
  expected = sampler._prepare_mcmc_states(sampled, computed)
  assert set(posterior) == set(expected)
  for k, x in expected.items():
    np.testing.assert_allclose(posterior[k], np.reshape(x, posterior[k].shape), rtol=1e-6, atol=1e-8, err_msg=k)
  dims = mmm.model_context.create_inference_data_dims()
  assert all(list(x.dims) == list(dims[k]) for k, x in found.posterior.items())


def test_import():
  assert meridian_rs is sys.modules["meridian"]


def test_options():
  data, model_spec = CASES["national"]
  mmm = model.Meridian(input_data=data, model_spec=model_spec)
  seen = []
  options = dict(n_chains=[1, 1], n_adapt=50, n_burnin=10, n_keep=20, progress_callback=seen.append)
  mmm.sample_posterior(seed=1, **options)
  first = mmm.inference_data.posterior.roi_m.values
  assert first.shape[:2] == (2, 20)
  assert seen[-1].draw == 80
  mmm.sample_posterior(seed=1, **options)
  np.testing.assert_array_equal(mmm.inference_data.posterior.roi_m.values, first)
  with pytest.warns(UserWarning, match="without max_tree_depth"):
    mmm.sample_posterior(seed=2, max_tree_depth=3, **options)
  assert (mmm.inference_data.posterior.roi_m.values != first).any()
  analyzer.Analyzer(model_context=mmm.model_context, inference_data=mmm.inference_data).get_rhat()
