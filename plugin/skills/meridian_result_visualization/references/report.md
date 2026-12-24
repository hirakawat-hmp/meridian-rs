<!-- Changed from google/meridian (Apache-2.0) for the meridian-mcp tools. See UPSTREAM.md. -->

# Report

```json
{
  "model_id": "...",
  "period": { "start": "2023-01-01", "end": "2023-12-31" },
  "optimize": { "bounds": [{ "max_decrease": 0.3, "max_increase": 0.3 }] },
  "currency": "円",
  "names": { "tv_brand": "テレビ" },
  "template_path": "/path/to/project/own.html"
}
```

Only `model_id` is needed. `geos` limits the results to some geos, but not the
pages on the data and the checks. `optimize` is for the same geos, and for the
same period unless it has its own. `names` maps names in the data to those to show.

The result has the `path` of the HTML file and the `pptx_path` of the PowerPoint
file with the same pages. With a `template_path`, there is only the HTML file.

## Own Template

1.  Copy `reports/template.html` from the Meridian folder (`~/Meridian` unless
    `MERIDIAN_HOME` is set) into the project. Do not edit the original: it is
    written anew at each start.
2.  Change the copy, and pass it as `template_path`.
3.  Open the report and look at it.

If you cannot reach files on the user's computer, as in a chat in Claude Desktop,
ask the user to attach `template.html` to the chat. It holds no data. Give your
copy a name that starts with `meridian-`, have the user save it in the downloads
folder, ask for its full path, and let the user look at the report.

Rules:

*   `{{MERIDIAN_DATA}}` must appear exactly once. It is replaced with JSON, so
    keep it inside `<script type="application/json" id="meridian-data">`.
*   Everything must be in the one file. Fonts, scripts and images from elsewhere
    are blocked, except images as `data:`.
*   Put names from the data on the page with `textContent`, never `innerHTML`.
*   The scripts of a template can read the results. Use only templates from
    people that the user trusts.

## Fields of the JSON

| Field | Content |
| :--- | :--- |
| `project`, `dataset`, `model`, `created_at`, `engine` | Names and dates. `dataset` has `summary` and `mapping`. |
| `outcome` | `revenue` or `kpi`: the unit of all outcomes. |
| `period`, `geos`, `spec`, `sampling`, `optimize` | The settings. |
| `pages` | The pages as drawn, 1280 by 720: what the original template shows. A template with a layout of its own can ignore it. |
| `eda` | `models[].findings[]`, as from `run_eda`. |
| `channels`, `response_curves`, `time_series`, `health` | As from `get_results`. |
| `frequency` | Only if a channel has a frequency. |
| `full_funnel` | Only for a full-funnel model. |
| `optimization` | Only with `optimize`. As from `optimize_budget`. |

*   Estimates are `{ mean, median, ci_low, ci_high }`, with a 90% interval.
*   The last item of `channels.paid` is the total. Ratios that a total cannot
    have are left out of it, and values that cannot be computed are null.
