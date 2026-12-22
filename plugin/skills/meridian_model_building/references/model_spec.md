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
| `knots` | `"default"`: 1 if national, one per date if geo | How freely the baseline moves over time. Too many overfit and slow down convergence, too few leave seasonality to media. `{"count": n}`, `{"at": [indices]}`, or `"automatic"` to put them where the KPI bends. That looks at the KPI alone, so a rise that media caused may get a knot too, and a noisy KPI gets many. `run_eda` lists the dates it chose: if there are more than about two a month, propose a count. |
| `max_lag` | 8 | How many periods an ad keeps working. |
| `adstock_decay` | `["geometric"]` | `binomial` if the effect lasts long. One for all, or one per channel: paid, then organic. |
| `hill_before_adstock` | false | Rarely. |
| `unsaturated_channels` | none | Channels whose effect is linear. |
| `population_scaled_controls` | none | Controls that grow with population, such as search volume. |
| `population_scaled_treatments` | none | Non-media treatments that grow with population, such as the number of coupons. |
| `treatment_baselines` | `"min"` | The value of each non-media treatment that its effect is measured against: `{"discount_rate": {"value": 0}, "price": "max"}`. Set it if the lowest value is unusual, or is not the normal state. Per capita if the treatment is scaled by population. |
| `media_effects` | `log_normal` | `normal` if a channel may have a negative effect in some geos. |
| `unique_sigma_for_each_geo` | false | If the noise differs much between geos. |
| `roi_calibration` | none: all dates | If what is known about the ROI, such as from an experiment, is about some dates only. Below. |
| `changepoints` | none | If the effect of a paid channel changed on a known date, such as with a new creative or agency. Below. |
| `positive_total_baseline` | false | If the `baseline` check fails after the controls and priors are right. It rules out a negative baseline in total, so that check then says nothing. Needs the default kind of prior on `knot_values`. |
| `holdout` | none | To see how well the model predicts data it was not fitted to. Below. |
| `priors` | Meridian's | Below. |
| `paid_prior_types` | `["roi"]` | What the prior of a paid channel is about, if not the ROI. Below. |
| `organic_prior_types`, `treatment_prior_types` | `["contribution"]` | `["coefficient"]` for a prior on the coefficients. Below. |

## ROI Calibration

`[{"channels": ["TV"], "start": "2024-04-01", "end": "2024-06-24"}]` makes the
`roi_m` prior of TV one on the ROI of its media and spend on these dates alone.
All dates still count for the fit, and the results are still of all dates.

*   Without `channels` it is for all paid channels. Channels that no period
    names keep a prior on the ROI of all dates. A channel may have several
    periods.
*   `start` and `end` must be dates of the data. The channel needs media and
    spend in between.
*   Set `roi_m` of the channel to what the experiment found, with a `sigma` that
    fits its uncertainty. The period alone, with the default prior, says little.
*   The ROI checks of `health` are about the ROI of these dates.

## Changepoints

`{"TV": ["2024-04-01"]}` gives TV one effect before this date and another from
then on. Only for paid channels.

*   Ask what happened on the date. Without a known reason, leave this out: each
    interval has less data than the whole.
*   The dates must be dates of the KPI data, other than the first.
*   Use few knots, and none on a changepoint (`{"at": [indices]}`). With the
    default of one per date, the baseline takes up the change. In a national
    model, a changepoint on a knot or on that of another channel is an error.
*   The prior on the ROI, or of another type, is still about all dates together.
*   `priors.zeta_m` is how much the effect may differ between intervals.
    `half_normal` with an `sd` of 0.5 by default.
*   `changepoint_effects` is the `media_effects` of these channels, `log_normal`
    by default.
*   Set `n_tune` of `sampling` to 3000. With fewer, some chains can stay at a
    different answer, and the model does not converge.
*   Not with `roi_calibration` of the same channel, nor in a full-funnel model.
*   For the ROI of an interval, call `get_results` with its dates as `period`.

## Holdout

Leaves some of the KPI out of the fit. Media, controls and treatments of those
dates still count.

*   `{"random": {"ratio": 0.2, "balanced": true}}` holds out the same number of
    dates in every geo, and with `balanced` about the same number of geos on
    every date. `seed` gives another draw. This is the usual choice.
*   `{"periods": [{"geos": ["Osaka"], "start": "2024-04-01", "end": "2024-06-24"}]}`
    holds out given dates of the KPI data. Without `geos` all of them, without
    `start` or `end` from the first or to the last date.
*   Do not hold out long periods in all geos, or whole dates with a knot per
    date: the baseline has nothing to go by there.
*   `get_results`, kind `time_series`, has the accuracy on both parts. Use it to
    compare specs with the same holdout. If the fit is much better on `train`
    than on `test`, the model overfits: use fewer knots.
*   Then fit the chosen spec again without the holdout, and take the results from
    that model.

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
*   `paid_prior_types` chooses the field that counts. It takes one type for all
    paid channels, or one per channel. The fields still have one prior for all or
    one per paid channel. A field that no channel's type uses is an error.

    | Type | Field | The prior is about |
    | :--- | :--- | :--- |
    | `roi` | `roi_m` | The ROI. |
    | `mroi` | `mroi_m` | The ROI of the next 1% of media. The same one for all channels pulls the optimized budget toward the present one. |
    | `contribution` | `contribution_m` | The share of the total outcome. For when the share is known, but not the ROI. |
    | `coefficient` | `beta_m` | The coefficient. Not recommended: hard to interpret, and the results are noisier. |

    `organic_prior_types` (`contribution_om` or `beta_om`) and
    `treatment_prior_types` (`contribution_n` or `gamma_n`) work the same way.
*   Without revenue per KPI, `mroi_m` has no default, nor has `roi_m` if some
    paid channels have another type. Set them.
*   Channels without an ROI prior are left out of the ROI checks of `health`.
*   Kinds: `fixed`, `normal`, `half_normal`, `log_normal`, `shifted_log_normal`,
    `uniform`, `truncated_normal`, `beta`, `gamma`.

## Experiments

`prior_from_experiments` turns the results of one or more experiments on a paid
channel into its `roi_m` prior.

*   Ask for the estimate and its standard error, the spend and the dates. With a
    confidence interval of 95% only, the standard error is its width / 3.92.
*   `estimate` is per unit of spend. If the report gives the total effect, divide
    it and its standard error by the spend. With conversions rather than
    revenue, `kpi_type` is `non_revenue`; the average revenue per KPI of the
    data converts it.
*   The standard error grows for experiments that are old, that ended before the
    effect did, or that ran at another level of spend per day. Show the user the
    adjusted ROI and standard error next to the original ones.
*   Put the prior in the place of the channel in `roi_m`, and give the default to
    the others: `{"log_normal": {"mu": 0.2, "sigma": 0.9}}`.
*   It is a prior on the ROI of all dates. Do not add `roi_calibration` for the
    same experiment.
*   Needs revenue per KPI, or a KPI that is revenue.
