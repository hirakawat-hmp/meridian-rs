---
name: meridian-model-building
description: >-
  Guides users through building a Meridian Marketing Mix Modeling (MMM) model with the meridian MCP tools. Use when a user wants to load data, map columns, configure the model, run Exploratory Data Analysis (EDA), or fit a model, including full-funnel models. Don't use for viewing results or optimizing a budget.
---

<!-- Changed from google/meridian (Apache-2.0) for the meridian-mcp tools. See UPSTREAM.md. -->

# Meridian Model Building Skill

This skill guides the user from a CSV file to a fitted model. The meridian MCP
tools do all the work on the user's computer. Do not write Python that uses
`google-meridian`.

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

### Data Safety

*   Refer to data by its path. Never copy rows into arguments or into chat.
*   Never change the user's file. If it must be reshaped, write a new one.

--------------------------------------------------------------------------------

### 1. Find the Data

*   If the user did not name a file, call `find_csv`. If several fit, ask which.
*   Call `preview_file` and read the columns, ranges, missing values and first
    rows.
*   If a path is refused, tell the user which folders can be read. The refusal
    lists them.

### 2. Map the Columns

*   Check the format against
    [csv_format_reference.md](references/csv_format_reference.md). If the file
    must be reshaped, follow the steps there.
*   Propose the role of each column from its name and values. See
    [column_mapping.md](references/column_mapping.md). Infer `kpi_type`:
    `revenue` if the KPI is money, else `non_revenue`.
*   If the user names a column that is not in the file, look for the one that
    fits the description, and show which you took.
*   Say which columns you leave out and why.
*   For which variables to use as controls, use the `meridian-doc-consultant`
    skill: a missing confounder biases the ROI, and a mediator used as a control
    hides part of the effect.
*   **CHECKPOINT**: the project, the KPI, and the role of each column.
*   Call `register_dataset`. If it lists problems, correct them in a new file
    and call again. Ask before you fill in a value that is missing.

### 3. Configure the Model

*   Start from the defaults and change only what the data or the user's knowledge
    calls for. See [model_spec.md](references/model_spec.md).
*   With geo data, propose about one knot a month. The default of one per date
    often fails to converge.
*   If there is a brand metric that media drives and that drives the KPI, such as
    branded search, propose a full-funnel model. See
    [full_funnel.md](references/full_funnel.md).
*   Pass on experiments or past results as priors only if the user has them. For
    experiments, call `prior_from_experiments`.

### 4. Run the EDA

*   Call `run_eda` with the very `spec` that you will fit.
*   Findings of severity `fail` stop the fit: change the data or the spec. Those
    of severity `review` need a look: say what each means for this data, and
    group those that are alike.
*   Compare `n_parameters` with `n_data_points`, and read `priors`: a high
    `negative_baseline_probability` means that the priors give media too much.
*   If the user wants to share the state of the data, call `create_eda_report`
    with the same `spec`.
*   **CHECKPOINT**: the model settings and the findings that matter, with what
    you propose for each.

### 5. Fit the Model

*   Propose the default sampling: 4 chains, 1,000 draws to tune and 4,000 to
    keep. Fewer draws only serve to try things out.
*   For a full-funnel model, or one with search query volume (GQV) as a control,
    propose `target_accept` 0.95. Their chains get stuck more easily.
*   Call `fit_model` with a name that tells this run from others. Agreement in
    step 4 covers this call.
*   Call `get_run` until the status is no longer `starting` or `running`. Each
    call waits up to 30 seconds. The fit goes on if Claude is closed, so the user
    can come back later and ask for it.
*   Use `cancel_run` only if the user wants to stop.

### 6. Check the Fit

*   Read `max_rhat`, `n_divergent` and `warnings` in the summary.
*   If it did not converge, do not report ROI. In this order, propose: fewer
    knots, `target_accept` 0.95, more draws, then fewer or merged channels. Fit
    again only after the user agrees.
*   If it converged but `n_divergent` is not 0, say so: the health score does not
    count divergences. If there are more than a few, propose a fit with
    `target_accept` 0.95 and see if the ROI stays the same.
*   Go on with the `meridian-result-visualization` skill.
