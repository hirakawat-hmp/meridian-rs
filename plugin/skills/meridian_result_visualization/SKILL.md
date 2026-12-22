---
name: meridian-result-visualization
description: >-
  Shows the results of a fitted Meridian model with the meridian MCP tools: health, fit, channel
  contribution and ROI, response curves, and a report in HTML and PowerPoint.
  Use when the user wants to view or share the results of a model, or change the look of the report.
  Don't use for running budget optimization (use meridian-budget-optimization) or building/fitting the model (use meridian-model-building).
---

<!-- Changed from google/meridian (Apache-2.0) for the meridian-mcp tools. See UPSTREAM.md. -->

# Meridian Result Visualization

A skill for explaining a fitted model and writing its report.

## Core Workflow

### 1. Choose the Model

*   If the user did not name a model, call `list_items` with kind `models`. If
    several fit, ask which.

### 2. Check the Health First

*   Call `get_results` with kind `health`, and explain what did not pass. See
    [health_check.md](references/health_check.md).
*   If a model did not converge, stop: do not show ROI, and propose a new fit
    with the `meridian-model-building` skill.

### 3. Answer from the Results

*   Call `get_results` for what the user asks:

    | Kind | Answers |
    | :--- | :--- |
    | `channels` | What did each channel bring in, and at what ROI? |
    | `response_curves` | Which channels are saturated? |
    | `frequency` | How often should people see an ad? |
    | `full_funnel` | How much of the ROI goes through the brand metric? |
    | `time_series` | How well does the model fit over time? |

*   Use `period` for part of the dates. It must lie within those of the data,
    which `list_items` with kind `datasets` shows.
*   Use `geos` for some of the geos, by their names in the data. With few of
    them the intervals are wider, and `health` is still about the whole model.
*   Give the 90% credible interval with each mean. If two intervals overlap much,
    do not rank the channels.
*   ROI is about the past average, marginal ROI about the next unit of spend. For
    where to put more money, use the marginal ROI.
*   A ROI that hardly moved from its prior says little about the data. The check
    `prior_posterior_shift` lists such channels.

### 4. Write the Report

*   Call `create_report`, with `optimize` if a budget scenario was agreed on. It
    adds a file and overwrites none, so there is no need to ask first.
*   Pass `currency` (such as 円) if the user has said it, and `names` to show
    channels by the names that the user calls them.
*   Give the user both paths: the HTML file, which opens offline, and the
    PowerPoint file, whose texts, tables and shapes can be edited. They hold the
    results, but neither the CSV nor the draws.
*   For the data before the fit, call `create_eda_report` instead.
*   If the user wants to go on in Python, call `export_for_python` and show how
    to load the file.
*   To change its look or its chapters, see [report.md](references/report.md).
