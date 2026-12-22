# Differences from Meridian

The documentation site is about the Python package. The meridian MCP tools are a
separate implementation of version 2.3.0 in Rust, not made by Google. The model,
its priors and its results follow Meridian. How to use it differs.

## Not Supported

If the documentation recommends one of these, say that it is not available here.

*   Meridian GeoX, Scenario Planner in Looker Studio, and loading models saved
    by the Python package

## Instead of Python

| Python | Tool |
| :--- | :--- |
| `DataFrameInputDataBuilder`, `CoordToColumns` | `register_dataset` |
| `ModelSpec`, `PriorDistribution` | `spec` of `run_eda` and `fit_model` |
| `CalibrationBuilder` | `prior_from_experiments`, one channel at a time. Results of Meridian GeoX are passed as numbers. |
| `sample_prior`, `MeridianEDA` | `run_eda` |
| `sample_posterior` | `fit_model`, `get_run` |
| `ModelReviewer` | `get_results`, kind `health` |
| `Analyzer`, `MediaSummary`, `ModelFit` | `get_results` |
| `Summarizer` | `create_report`, and `create_eda_report` before the fit |
| `BudgetOptimizer` | `optimize_budget` |
| `MultiModelBudgetOptimizer` | `optimize_budget` with `other_model_ids`. There are no weekly grids to build, so spend may move as far as `bounds` say. |
| `save_meridian` | Models are kept. `list_items` finds them. `export_for_python` writes one, or a dataset before the fit, as a file for `load_meridian` in Python. |

## Names and Defaults

*   `non_media_baseline_values` is `treatment_baselines` here, and
    `population_scaled_non_media_channels` is `population_scaled_treatments`.
*   `media_spend` or `rf_spend` without geos and dates is `{ "total": ... }` as the
    `spend` of a channel here, and each channel may differ.
*   `roi_calibration` is a list of periods here, also for channels with reach and
    frequency (`rf_roi_calibration` in Python).
*   `holdout` takes `random` or `periods`. With `geos`, a period is a
    `GeoHoldoutSpec`, without them a `DateRange`.
*   `media_prior_type` and `rf_prior_type` are `paid_prior_types` here, one for
    all channels or one per channel. `organic_media_prior_type` and
    `organic_rf_prior_type` are `organic_prior_types`, and
    `non_media_treatments_prior_type` is `treatment_prior_types`.
*   `enable_aks` is `"knots": "automatic"` here.
    `allows_negative_aggregate_baseline=False` is
    `"positive_total_baseline": true`.
*   `changepoint_media_effects_dist` is `changepoint_effects` here. Channels with
    `changepoints` have the prior type that `paid_prior_types` gives them. The
    `changepoint_effect` of a budget is `changing_effect`, the same for all
    channels.
*   `new_data` is a CSV file here, `plan_path` of `optimize_budget`. It is only for
    paid channels: the baseline and the total outcome of future dates are not
    forecast.
*   `n_adapt` and `n_burnin` are one number here, `n_tune`. Defaults: 4 chains,
    1,000 draws to tune, 4,000 to keep.
*   Channels with reach and frequency share the prior fields of the others: what
    is `roi_rf` in Python is in `roi_m` here, and `alpha_orf` is in `alpha_om`.
*   Severities of the EDA are `fail` and `review` (ERROR and ATTENTION in
    Meridian).
*   Intervals are always 90% credible intervals.
*   Draws differ from those of Python even with the same seed. Estimates agree
    within sampling error.
*   A GPU is neither needed nor used.
