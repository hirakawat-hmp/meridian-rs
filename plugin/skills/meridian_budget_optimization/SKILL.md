---
name: meridian-budget-optimization
description: >-
  Runs budget optimization scenarios on a fitted Meridian model with the meridian MCP tools.
  Use when the user wants the best budget allocation, or the spend that meets a target ROI.
  Don't use for viewing model performance (use meridian-result-visualization) or building/fitting the model (use meridian-model-building).
---

<!-- Changed from google/meridian (Apache-2.0) for the meridian-mcp tools. See UPSTREAM.md. -->

# Meridian Budget Optimization

A skill for finding a budget allocation with a fitted model.

## Core Workflow

### Interactivity Checkpoint Rule

At each **CHECKPOINT** below:

1.  Present the proposal in the user's language, with your recommendation and
    its reason.
2.  Ask with the user-interaction tool if there is one, else in chat.
3.  Wait for the answer. Skip the wait only if the user already approved that
    very decision, or told you to go ahead with your own proposals. A generic
    approval ("proceed") accepts the proposed values.

There is no code to write and no file path to agree on, so do not ask about
anything else.

--------------------------------------------------------------------------------

### 1. Choose the Model

*   If the user did not name a model, call `list_items` with kind `models`. If
    several fit, ask which.
*   To split one budget over several models, such as those of two countries, pass
    the others as `other_model_ids`.
*   Call `get_results` with kind `health` for each. If a model did not converge, stop and
    say so: its response curves cannot be trusted.

### 2. Configure the Scenario

*   See [optimization.md](references/optimization.md) for all arguments. Settle:
    *   **Goal**: split a fixed total (default: the past spend), or find the
        spend that meets a target ROI or marginal ROI.
    *   **Bounds**: how far each channel may move. Ask for contracts and minimum
        spends.
    *   **Period**: whose spend and response to use (default: all dates). For a
        plan of a quarter, a recent or similar period is often better. If the
        user has planned media, spend or unit costs for dates to come, write
        them to `meridian-plan.csv` in the project and pass it as `plan_path`.
        If your code runs in the cloud or in a sandbox, as in a chat in Claude
        Desktop, give the file to the user to save in the downloads folder, and
        find its path with `find_csv`.
    *   **Geos**: whose spend to split (default: all geos).
    *   **Frequency**: whether channels with reach and frequency also move to
        their best frequency (default: yes).
*   **CHECKPOINT**: the scenario.

### 3. Run and Explain

*   Call `optimize_budget`. It changes nothing, so scenarios can be compared
    freely.
*   Show spend before and after by channel, the incremental outcome, and the ROI.
*   Always say:
    *   The best split rests on the mean response, so the split itself has no
        interval. Compare the gain with the width of the intervals of the
        outcome.
    *   Which channels stopped at a bound.
    *   It assumes the same unit costs, and the same spread over geos and dates,
        as in the period.
    *   A result far beyond past spend is extrapolation.
*   If the user wants to try out spends themselves, call `open_dashboard` with
    the `model_id`. It opens a scenario planner with a slider for each channel.
*   For a file to share, call `create_report` with the same scenario in
    `optimize`.
