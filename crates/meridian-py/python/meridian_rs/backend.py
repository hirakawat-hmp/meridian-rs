"""Takes the place of `meridian.backend`, by which Meridian computes with JAX. This is NumPy.

Only what Meridian uses is here, as its JAX backend has it.
"""

import ast
import concurrent.futures
import copy
import enum
import functools
import inspect
import os
import pathlib
from typing import Any

import numpy as np
import tensorflow_probability.substrates.numpy as tfp

from meridian_rs import _rust

tfd, bijectors, mcmc, util = tfp.distributions, tfp.bijectors, tfp.mcmc, tfp.util
Tensor = np.ndarray
SeedType = Any
float_dtype = np_float_dtype = np.float64
bool_, newaxis = np.bool_, None


class ExtensionType:
  """The base of Meridian's containers of tensors."""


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


def _batches(x, n_dims):
  """`x` as Rust takes it: with one dimension for all batches, before the last `n_dims`."""
  return np.ascontiguousarray(x, np.float64).reshape(-1, *x.shape[-n_dims:])


def adstock_process(media, weights, n_times_output):
  out = _rust.adstock(_batches(media, 3), _batches(weights, 2), n_times_output)
  return out.reshape(*weights.shape[:-2], media.shape[-3], n_times_output, media.shape[-1])


def hill(media, ec, slope):
  """Takes the place of `_hill` of `meridian.model.adstock_hill`."""
  out = _rust.hill(_batches(media, 3), _batches(ec, 1), _batches(slope, 1))
  return out.reshape(*slope.shape[:-1], *media.shape[-3:])


def grid_row(media, power, weight, half, multiplier_power, multiplier, is_hill):
  """What Rust sums by channel for a row of the grid of the optimizer."""
  arrays = (*(_batches(x, 3) for x in (media, power, weight)), *(_batches(x, 1) for x in (half, multiplier_power)))
  return np.array(_rust.grid_row(*arrays, multiplier.tolist(), is_hill.tolist()))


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


# Those of Meridian itself, as they don't use JAX.
_file = pathlib.Path(__file__).parent / "upstream/meridian/backend/__init__.py"
_functions = [f for f in ast.parse(_file.read_text("utf-8")).body
              if getattr(f, "name", None) in ("_jax_make_tensor_proto", "_jax_make_ndarray")]
exec(compile(ast.Module(_functions, []), _file, "exec"))
make_tensor_proto, make_ndarray = _jax_make_tensor_proto, _jax_make_ndarray  # noqa: F821


def xla_windowed_adaptive_nuts(**_):
  raise NotImplementedError("sampling is in Rust")


class ComputationBackend(enum.IntEnum):
  JAX = 2


class ComputationPrecision(enum.IntEnum):
  FLOAT64 = 2


# What a saved model says, and Meridian warns if it differs. The results are the same as with JAX.
computation_backend = lambda: ComputationBackend.JAX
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
    divide divide_no_nan einsum equal exp expand_dims fill gather get_indices_where hill is_finite is_nan
    log maximum minimum nanmean nanmedian nansum nanvar one_hot ones ones_like reduce_any reduce_max reduce_mean
    reduce_min reduce_std reduce_sum repeat reshape roll searchsorted squeeze stack tile to_tensor transpose
    vectorized_map where zeros zeros_like""".split():
  globals()[_name] = _of_tensors(globals()[_name])

_POOL = concurrent.futures.ThreadPoolExecutor(os.cpu_count())


def by_draws(f, n_dims, combine, n_draws=10):
  """`f`, but in parallel for a few draws at a time, so that its arrays also fit in the processor's cache.

  `n_dims` has the arguments that are `[chain, draw, ...]`, or an `ExtensionType` of such, and their number of
  dimensions. With fewer, they are the same for all draws. `combine` puts the results together, from them and
  their numbers of draws.
  """
  signature = inspect.signature(f)

  def part(x, n, draws):
    if isinstance(x, ExtensionType):
      x = copy.copy(x)
      vars(x).update({k: v[:, draws] for k, v in vars(x).items() if v is not None})
      return x
    return x[:, draws] if x.ndim == n else x

  @functools.wraps(f)
  def wrapped(*args, **kwargs):
    arguments = signature.bind(*args, **kwargs).arguments
    first = arguments[next(iter(n_dims))]
    arrays = [x for x in vars(first).values() if x is not None] if isinstance(first, ExtensionType) else [first]
    if any(x.ndim < 3 for x in arrays) or not arrays:
      return f(*args, **kwargs)  # Without chains, or without parameters.
    n = arrays[0].shape[1]
    parts = [slice(i, min(i + n_draws, n)) for i in range(0, n, n_draws)]
    of = lambda draws: arguments | {name: part(arguments[name], n, draws) for name, n in n_dims.items()}
    return combine(list(_POOL.map(lambda draws: f(**of(draws)), parts)), [x.stop - x.start for x in parts])

  return wrapped
