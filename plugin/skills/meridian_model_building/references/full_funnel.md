# Full-Funnel Models

Upper-funnel media may work through a brand metric, such as branded search: ads
raise the metric, and the metric raises the KPI. A plain model misses that part.
With `full_funnel`, one run fits two models, and all results and budgets count
both ways.

Check with the user that both hold:

*   Media drives the metric, and the metric drives the KPI, not the reverse.
*   The metric is mapped as `organic_media`, not as a control.

```json
{
  "model": {
    "knots": { "count": 36 },
    "population_scaled_controls": ["GenericGQV"]
  },
  "full_funnel": {
    "mediator": "BrandedSearch",
    "channels": ["Video"],
    "controls": [],
    "model": { "knots": { "count": 36 } }
  }
}
```

*   `mediator` is the `name` in `organic_media`. Its own effect is made linear.
*   `channels` are the paid channels that drive it, `controls` the controls of
    its model.
*   `full_funnel.model` has settings of its own. Those of the KPI model, knots
    included, are not carried over.
*   Both models must converge: the health of each is listed apart. The KPI model
    has a harder shape, so propose `target_accept` 0.95 from the start.
*   `get_results` of kind `full_funnel` splits the ROI into `indirect` (through
    the metric) and `remaining`.
