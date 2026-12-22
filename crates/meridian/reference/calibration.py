"""Writes tests/data/calibration.json: priors that Meridian makes from experiments.

Run from this directory:
  MERIDIAN_BACKEND=jax uv run --python 3.12 --with google-meridian==2.3.0 calibration.py
"""

import json

import density
from meridian import backend
from meridian.model.calibration import prior_builder

tfd = backend.tfd
DATA = density.load_data(geo=True)
CHANNEL = "Channel1"
# estimate, standard error, KPI, share of the spend of the channel, dates and adjustments
SUMMER = (2.0, 0.6, "revenue", 0.05, "2022-06-06", "2022-07-18", 0.0, 0.0)
SHORT = (1.2, 0.5, "revenue", 0.02, "2023-03-06", "2023-03-16", 0.1, 0.5)
LONG = (40.0, 20.0,"non_revenue", 0.2, "2021-06-07", "2021-12-06", 0.0, 0.0)
WEAK = (0.1, 0.5, "revenue", 0.01, "2023-05-01", "2023-06-05", 0.0, 0.0)


def build(experiments, baseline=None, **options):
  spend = float(DATA.media_spend.sel(media_channel=CHANNEL).sum())
  estimate, error, kpi, share, start, end, by_estimate, by_error = map(list, zip(*experiments))
  shares = [s * spend for s in share]
  builder = prior_builder.CalibrationBuilder(DATA, baseline_prior=baseline, **options)
  builder.with_incrementality_experiment_result(
      CHANNEL, point_estimates=estimate, standard_errors=error, experiment_kpi_types=kpi,
      experiment_total_spends=shares, experiment_start_dates=start, experiment_end_dates=end,
      point_estimate_adjustments=by_estimate, standard_error_adjustments=by_error)
  roi_m = builder.build().roi_m
  i = list(DATA.media_channel.values).index(CHANNEL)
  prior = roi_m.distributions[i]
  while isinstance(prior, tfd.BatchBroadcast):
    prior = prior.distribution
  names = {"LogNormal": ["loc", "scale"], "Gamma": ["concentration", "rate"], "Normal": ["loc", "scale"]}
  kind = type(prior).__name__
  return {
      "experiments": [
          dict(estimate=e[0], standard_error=e[1], kpi_type=e[2], spend=s, start=e[4], end=e[5],
               estimate_adjustment=e[6], variance_adjustment=e[7])
          for e, s in zip(experiments, shares)
      ],
      "kind": kind,
      "parameters": [float(getattr(prior, name)) for name in names[kind]],
      "adjusted": [
          [e.adjusted_experiment_result.point_estimate, e.adjusted_experiment_result.standard_error,
           e.gamma_duration, e.tau_duration, e.tau_spend, e.tau_recency]
          for e in roi_m.calibration_outputs[i].experiments
      ],
  }


cases = {
    "one": build([SUMMER]),
    "several": build([SUMMER, SHORT, LONG], alpha=0.7, max_lag=4),
    "weak": build([WEAK]),
    "binomial": build([SHORT, LONG], adstock_decay_spec="binomial", alpha=0.3),
    "log_normal_baseline": build([SUMMER], tfd.LogNormal(0.2, 0.9)),
    "sure_baseline": build([WEAK], tfd.LogNormal(0.2, 0.3)),
    "normal_baseline": build([WEAK], tfd.Normal(0.5, 1.0)),
    "truncated_baseline": build([SUMMER], tfd.TruncatedNormal(1.0, 1.0, 0.0, 3.0)),
    "gamma_baseline": build([WEAK, SHORT], tfd.Gamma(2.0, 1.5)),
}
(density.DATA / "calibration.json").write_text(json.dumps(cases, indent=1))
for name, case in cases.items():
  print(name, case["kind"], case["parameters"], case["adjusted"])
