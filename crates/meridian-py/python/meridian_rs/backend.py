"""Takes the place of `meridian.backend`, by which Meridian computes with JAX. This is NumPy.

Only what Meridian uses is here, as its JAX backend has it.
"""

import enum
from typing import Any

import numpy as np
import tensorflow_probability.substrates.numpy as tfp

tfd, bijectors, mcmc, util = tfp.distributions, tfp.bijectors, tfp.mcmc, tfp.util
Tensor = np.ndarray
SeedType = Any
ExtensionType = object
float_dtype = np_float_dtype = np.float64
bool_, newaxis = np.bool_, None


class errors:
  ResourceExhaustedError = MemoryError
  InvalidArgumentError = ValueError


absolute, allclose, arange, broadcast_to, concatenate, cumsum = (
    np.abs, np.allclose, np.arange, np.broadcast_to, np.concatenate, np.cumsum)
divide, equal, exp, expand_dims = np.divide, np.equal, np.exp, np.expand_dims
is_finite, is_nan, log, maximum, minimum = np.isfinite, np.isnan, np.log, np.maximum, np.minimum
nanmean, nanmedian, nansum, nanvar = np.nanmean, np.nanmedian, np.nansum, np.nanvar
ones, ones_like, rank, reduce_any, reduce_max, reduce_mean = np.ones, np.ones_like, np.ndim, np.any, np.max, np.mean
reduce_min, reduce_std, reduce_sum, repeat, reshape, roll = np.min, np.std, np.sum, np.repeat, np.reshape, np.roll
searchsorted, squeeze, stack, where = np.searchsorted, np.squeeze, np.stack, np.where
zeros, zeros_like, fill = np.zeros, np.zeros_like, np.full
broadcast_dynamic_shape = np.broadcast_shapes
result_type = lambda *types: np.result_type(*types).name
standardize_dtype = lambda dtype: np.dtype(dtype).name
cast = lambda x, dtype: np.asarray(x).astype(dtype)
transpose = lambda a, perm=None: np.transpose(a, perm)
tile = lambda input, multiples: np.tile(input, multiples)
argmax = lambda tensor, axis=None: np.argmax(tensor, axis or 0)
gather = lambda params, indices, axis=0: np.take(np.asarray(params), indices, axis)
boolean_mask = lambda tensor, mask, axis=None: np.compress(mask, tensor, axis or 0)
get_indices_where = np.argwhere
TensorShape = lambda dims: (dims,) if isinstance(dims, int) else tuple(dims)
block_until_ready = lambda x: x
einsum = lambda *args: np.einsum(*args, optimize=True)
compile_temporary_function = lambda func: func
vectorized_map = lambda fn, elems: np.stack([fn(e) for e in (zip(*elems) if isinstance(elems, tuple) else elems)])
set_random_seed = lambda seed: None


def function(func=None, **_):
  return func or (lambda f: f)


def divide_no_nan(x, y):
  return np.where(np.equal(y, 0), 0.0, divide(x, y))


def split(value, num_or_size_splits, axis=0):
  if not isinstance(num_or_size_splits, int):
    num_or_size_splits = np.cumsum(num_or_size_splits)[:-1]
  return np.split(value, num_or_size_splits, axis)


def unique_with_counts(x):
  y, counts = np.unique(x, return_counts=True)
  return y, None, counts


def one_hot(indices, depth, on_value=1, off_value=0, axis=None, dtype=None):
  hot = np.asarray(indices)[..., None] == np.arange(depth)
  return np.moveaxis(np.where(hot, on_value, off_value).astype(dtype), -1, -1 if axis is None else axis)


def to_tensor(data, dtype=None):
  if hasattr(data, "values") and not callable(data.values):
    data = data.values
  return np.array(data, dtype)


def adstock_process(media, weights, n_times_output):
  windows = np.stack([media[..., i : i + n_times_output, :] for i in range(weights.shape[-1])])
  return np.einsum("...cw,w...gtc->...gtc", weights, windows, optimize=True)


def stabilize_rf_roi_grid(spend_grid, outcome_grid, n_rf_channels):
  spend, outcome = spend_grid[:, -n_rf_channels:], outcome_grid[:, -n_rf_channels:]
  last = np.sum(~np.isnan(spend), axis=0) - 1, np.arange(n_rf_channels)
  return np.concatenate([outcome_grid[:, :-n_rf_channels], divide_no_nan(outcome[last], spend[last]) * spend], axis=1)


class random:
  sanitize_seed = staticmethod(tfp.random.sanitize_seed)
  split_seed = staticmethod(tfp.random.split_seed)

  @staticmethod
  def stateless_uniform(key, shape, dtype=np.float64, minval=0.0, maxval=1.0):
    return np.random.default_rng(np.asarray(key).astype(np.uint32)).uniform(minval, maxval, shape).astype(dtype)


class RNGHandler:

  def __init__(self, seed):
    self._rng = np.random.default_rng(None if seed is None else np.ravel(seed))

  def get_kernel_seed(self):
    return int(self._rng.integers(2**31))

  def get_next_seed(self):
    return self._rng.integers(2**31, size=2, dtype=np.int32)

  def advance_handler(self):
    return RNGHandler(self._rng.integers(2**31))


def xla_windowed_adaptive_nuts(**_):
  raise NotImplementedError("sampling is in Rust")


class ComputationBackend(enum.IntEnum):
  COMPUTATION_BACKEND_UNSPECIFIED = 0


class ComputationPrecision(enum.IntEnum):
  FLOAT64 = 2


computation_backend = lambda: ComputationBackend.COMPUTATION_BACKEND_UNSPECIFIED
computation_precision = lambda: ComputationPrecision.FLOAT64


class _Tensor(np.ndarray):
  """An array that `x += y` leaves as it is, as with JAX. Meridian relies on it."""

  __iadd__, __isub__, __imul__ = np.ndarray.__add__, np.ndarray.__sub__, np.ndarray.__mul__
  __itruediv__, __iand__, __ior__ = np.ndarray.__truediv__, np.ndarray.__and__, np.ndarray.__or__

  def __round__(self, digits=None):
    return np.round(self, digits or 0).astype(int if digits is None else self.dtype)


def _of_tensors(f):
  """`f`, but it returns a `_Tensor`, and a list may be the axes."""

  def wrapped(*args, **kwargs):
    if isinstance(kwargs.get("axis"), list):
      kwargs["axis"] = tuple(kwargs["axis"])
    return np.asarray(f(*args, **kwargs)).view(_Tensor)

  return wrapped


for _name in """absolute adstock_process arange argmax boolean_mask broadcast_to cast concatenate cumsum
    divide divide_no_nan einsum equal exp expand_dims fill gather get_indices_where is_finite is_nan
    log maximum minimum nanmean nanmedian nansum nanvar one_hot ones ones_like reduce_any reduce_max reduce_mean
    reduce_min reduce_std reduce_sum repeat reshape roll searchsorted squeeze stack tile to_tensor transpose
    vectorized_map where zeros zeros_like""".split():
  globals()[_name] = _of_tensors(globals()[_name])
