"""Compares posterior draws of the Rust model with Meridian's.

Run from this directory:
  uv run --python 3.12 --with google-meridian==2.3.0 posterior.py {national,geo}
"""

import json
import subprocess
import sys
import time

import arviz as az
import numpy as np

import density
from meridian.model import model, spec

PARAMETERS = ["roi_m", "alpha_m", "ec_m", "eta_m", "gamma_c", "sigma"]

kind = sys.argv[1]
start = time.time()
draws = subprocess.run(
    ["cargo", "run", "--release", "-q", "--example", "fit", kind], check=True, capture_output=True, text=True)
rust = {k: np.array(v) for k, v in json.loads(draws.stdout).items()}
rust_seconds = rust.pop("seconds")
print(draws.stderr, end="")

mmm = model.Meridian(input_data=density.load_data(geo=kind == "geo"), model_spec=spec.ModelSpec())
start = time.time()
mmm.sample_posterior(n_chains=4, n_adapt=1000, n_burnin=500, n_keep=1000, seed=1)
print(f"seconds: Rust {rust_seconds:.1f}, Meridian {time.time() - start:.1f}")
posterior = mmm.inference_data.posterior
print("Meridian divergences:", int(mmm.inference_data.sample_stats.diverging.sum()))

print(f"{'':12}{'Rust mean [90% interval]':>30}{'Meridian mean [90% interval]':>32}{'z':>7}{'R-hat':>14}{'ESS':>12}")
for name in PARAMETERS:
  ours = rust[name]
  theirs = np.asarray(posterior[name]).reshape(4, 1000, -1)
  for i in range(ours.shape[-1]):
    row, stats = "", []
    for x in (ours[..., i], theirs[..., i]):
      low, high = np.quantile(x, [0.05, 0.95])
      row += f"{x.mean():12.3f} [{low:6.3f}, {high:6.3f}]  "
      stats.append((x.mean(), az.mcse(x), az.rhat(x), az.ess(x)))
    (m1, e1, r1, n1), (m2, e2, r2, n2) = stats
    if np.std(ours[..., i]) == 0:
      continue  # Fixed, as eta_m is in a national model.
    z = (m1 - m2) / np.hypot(e1, e2)
    print(f"{name}[{i}]".ljust(12) + f"{row}{z:6.1f}  {r1:.3f} {r2:.3f} {n1:6.0f} {n2:6.0f}")
