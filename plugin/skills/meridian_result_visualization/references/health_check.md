<!-- Changed from google/meridian (Apache-2.0) for the meridian-mcp tools. See UPSTREAM.md. -->

# Health Checks

`get_results` with kind `health` returns, for each model, a `status`, a `score`
out of 100, the `checks`, and `rhat` by parameter. A full-funnel model has two:
`kpi` and the brand metric.

| Check | Question | If it does not pass |
| :--- | :--- | :--- |
| `convergence` | Do the chains agree? | Use none of the results. Fewer knots, a higher `target_accept`, or more draws. |
| `baseline` | Can the KPI without media be negative? | Media gets too much credit. Look for a missing control, or lower the ROI priors. |
| `posterior_predictive` | Is the total outcome likely under the model? | The model misses something. Look at the data and the controls. |
| `goodness_of_fit` | Is the fit better than the plain average? | More knots, or a missing control. |
| `prior_posterior_shift` | Did the data move the ROI away from the prior? | The ROI of those channels is the prior, not evidence. |
| `roi_consistency` | Does the ROI fit the prior that the user set? | Ask if the prior or the data is wrong. Only with ROI priors of one's own. |
| `implausible_roi` | Is a ROI extreme for the share of spend? | Look at the spend and media data. An experiment would settle it. |
| `high_variance` | Is the ROI of a channel with much spend uncertain? | Do not decide on that channel by this model alone. |
| `potential_bias` | Does spend go along with some control? | A confounder may be missing. Without values by channel, the model has no controls at all. |

*   `fail` calls for a correction, `review` for a look.
*   The score means nothing if the model did not converge.
*   Divergences are not part of the checks. `n_divergent` is in the summary of
    `get_run`.
*   A high score does not prove that the ROI is causal. That depends on the
    controls.
