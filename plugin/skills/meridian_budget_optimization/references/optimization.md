<!-- Changed from google/meridian (Apache-2.0) for the meridian-mcp tools. See UPSTREAM.md. -->

# Budget Optimization

Arguments of `optimize_budget`. `create_report` takes the same ones, without
`model_id`, in `optimize`.

## Examples

### 1. Fixed budget with bounds

```json
{
  "model_id": "...",
  "budget": 1000000,
  "bounds": [
    { "max_decrease": 0.5, "max_increase": 0.5 },
    { "channel": "TV", "max_decrease": 0, "max_increase": 0.2 }
  ]
}
```

A bound without `channel` is for all channels that have none of their own.

### 2. Target ROI

```json
{ "model_id": "...", "target_roi": 2.0 }
```

### 3. A period, with a limit on the frequency

```json
{
  "model_id": "...",
  "period": { "start": "2023-10-01", "end": "2023-12-31" },
  "max_frequency": 3.0
}
```

### 4. One budget over the models of two countries

```json
{ "model_id": "...", "other_model_ids": ["..."], "budget": 1000000 }
```

## Arguments

*   **`other_model_ids`**: only in `optimize_budget`. For models of other
    countries, brands or products that share the budget.
    *   All must be fitted on the same dates and measure the same outcome in the
        same currency. Ask the user about the currency: it cannot be checked.
    *   No spend may be in two of the models.
    *   Budget moves between channels, not between models. Channels of the same
        name count as one, and each model keeps its past share of it. A model
        gains budget only if it has a large share of the channels that gain.
    *   Defaults differ: `bounds` are 0.3 for a target too,
        `use_optimal_frequency` is false and `max_frequency` is 10. The best
        frequency is one per channel for all models.
    *   Not together with `plan_path`.
*   **`budget`**: total to split. Defaults to the spend of the period.
*   **`target_roi`** / **`target_mroi`**: spend as much as keeps the total, or
    the marginal, ROI at this value. Give at most one of `budget`, `target_roi`
    and `target_mroi`.
*   **`bounds`**: how far spend may move, as a fraction. Defaults to 0.3 both
    ways for a budget, and to 1 for a target.
*   **`plan_path`**: only in `optimize_budget`. A CSV with one row per date to
    come, or per geo and date, with the column names of the dataset. Dates must
    be as far apart as in the dataset.
    *   Each paid channel needs its media or its spend. With one of them, the
        other follows from the past average cost. With both, they set a new unit
        cost. Write 0 for a channel that does not run.
    *   Without a geo column, media and spend are split by population. Left out,
        frequency and revenue per KPI are the past averages.
    *   Other columns are ignored: the forecast is of the outcome that the paid
        channels add, not of the total.
    *   The effect of media before the first date is left out, and so is what
        the plan brings after its last date.
*   **`period`**: `start` and `end`, inclusive, as yyyy-mm-dd. Of the plan, if
    there is one.
*   **`geos`**: a list of names. The budget is split over the channels within
    these geos together, not between geos.
*   **`changing_effect`**: only for models with `changepoints`. `"latest"`, the
    default, takes the effect after the last changepoint for all dates, as if it
    will last. `before` then differs from `get_results`. `"history"` takes that
    of each date, `{"on": "2024-04-01"}` that of one date.
*   **`use_optimal_frequency`**: true by default. Only for channels with reach
    and frequency.
*   **`max_frequency`**: upper limit of the search for the best frequency.

## Result

*   `before` and `after`: by channel and in total, `spend`,
    `incremental_outcome`, `roi`, `mroi` and more. Spend is rounded to the steps
    of the search, so `before` can differ slightly from the past spend. With a
    plan, `before` is its forecast.
*   `frequency`: the frequency given to each channel, or null.
*   With `other_model_ids`, `before` and `after` are means without intervals.
    `models` has the part of each model, with intervals, by its ID. Pass on the
    `warnings`.
