<!-- Changed from google/meridian (Apache-2.0) for the meridian-mcp tools. See UPSTREAM.md. -->

# Model Spec

The `spec` argument of `run_eda` and `fit_model`. Everything has Meridian's
default, so give only what differs.

```json
{
  "model": {
    "knots": { "count": 36 },
    "max_lag": 8,
    "population_scaled_controls": ["GenericGQV"],
    "priors": {
      "roi_m": [
        { "log_normal": { "mu": 0.2, "sigma": 0.9 } },
        { "log_normal": { "mu": 0.7, "sigma": 0.4 } }
      ]
    }
  }
}
```

| Field | Default | When to change it |
| :--- | :--- | :--- |
| `knots` | `"default"`: 1 if national, one per date if geo | How freely the baseline moves over time. Too many overfit and slow down convergence, too few leave seasonality to media. `{"count": n}` or `{"at": [indices]}`. |
| `max_lag` | 8 | How many periods an ad keeps working. |
| `adstock_decay` | `["geometric"]` | `binomial` if the effect lasts long. One for all, or one per channel: paid, then organic. |
| `hill_before_adstock` | false | Rarely. |
| `unsaturated_channels` | none | Channels whose effect is linear. |
| `population_scaled_controls` | none | Controls that grow with population, such as search volume. |
| `population_scaled_treatments` | none | Non-media treatments that grow with population, such as the number of coupons. |
| `treatment_baselines` | `"min"` | The value of each non-media treatment that its effect is measured against: `{"discount_rate": {"value": 0}, "price": "max"}`. Set it if the lowest value is unusual, or is not the normal state. Per capita if the treatment is scaled by population. |
| `media_effects` | `log_normal` | `normal` if a channel may have a negative effect in some geos. |
| `unique_sigma_for_each_geo` | false | If the noise differs much between geos. |
| `priors` | Meridian's | Below. |

## Priors

*   Each field takes a list: one prior for all, or one per element in the order
    of the mapping.
*   Paid channels with and without frequency share the `_m` fields. Organic ones
    share the `_om` fields.
*   `roi_m` matters most. Its default, `log_normal` with `mu` 0.2 and `sigma`
    0.9, has a median of 1.2 and a 90% range of about 0.3 to 5.4. `mu` and
    `sigma` are of the logarithm: the median is exp(`mu`).
*   Without revenue per KPI, leave `roi_m` out: its default is then made from the
    total spend and KPI.
*   `alpha_m` is the adstock decay, `ec_m` the half-saturation point, `slope_m`
    the slope of the Hill curve, which is 1 by default for channels without
    frequency.
*   `contribution_n` is the share of the total outcome that each non-media
    treatment drives over its baseline. It may be negative.
*   Kinds: `fixed`, `normal`, `half_normal`, `log_normal`, `shifted_log_normal`,
    `uniform`, `truncated_normal`, `beta`.
