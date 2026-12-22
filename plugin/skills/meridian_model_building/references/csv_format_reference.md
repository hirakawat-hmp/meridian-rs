<!-- Changed from google/meridian (Apache-2.0) for the meridian-mcp tools. See UPSTREAM.md. -->

# CSV Data Format Reference

This document describes the expected tabular structure and guardrails for CSV
data files used with the `meridian-model-building` skill.

## General Structure

*   **Headers**: The first row of the CSV file MUST contain the column headers
    (variable names). Do NOT place headers in the first column.
*   **One Variable Per Column**: Each column must represent a single variable
    (e.g., KPI, a specific media channel's impressions, or a control variable).
*   **One Observation Per Row**: Each row represents a specific combination of
    `time` and `geo` (for geo-level models).

## Data Quality Guardrails

`register_dataset` refuses a file with these problems and lists them:

1.  **Encoding**: not UTF-8. Japanese files from Excel are often Shift_JIS.
2.  **Date Format**: dates other than `YYYY-MM-DD`.
3.  **Numeric Values**: currency symbols, thousands separators, units or `%`.
4.  **Negative Values**: allowed for controls and non-media treatments
    only.
5.  **Missing Values**: allowed only for the KPI, the controls, the non-media
    treatments and the spend, on early dates where all of these are empty. Such dates give media a history
    before the first KPI.
6.  **Duplicate Records**: more than one row for a `geo` and `time`.
7.  **Uneven Dates**: a date is missing for some geo, or the steps between dates
    differ, as with calendar months. Use weeks.

It cannot see these. Check them yourself:

1.  **Summable Metrics**: the KPI and media must be counts or sums, not rates.
2.  **Zeros**: a zero that means "not measured" is wrong data.
3.  **Units**: spend and revenue are in the same currency.
4.  **Missing Values**: for media and spend, empty often means none. For the KPI
    and controls it rarely does. Ask before you fill in anything.

## Reshaping

If the file is wide, split over several files, in Excel, or has any problem
above:

1.  Write a short script that reads the original and writes a new CSV. Leave the
    original as it is.
2.  Name the new file `meridian-<what it is>.csv` and put it in the project.
3.  If your code runs in the cloud or in a sandbox, as in a chat in Claude
    Desktop, it sees no files on the user's computer.
    *   Ask the user to attach the original to the chat. Say first that this
        sends the whole file to Claude. If they do not want that, tell them what
        to change in the file themselves.
    *   Give the new file to the user to save in the downloads folder, where
        files whose name starts with `meridian-` can be read. Then call
        `find_csv`.
4.  Compare the totals of the KPI and of each spend column with the original, and
    tell the user what you changed.

## Example Format (Geo-Level Data)

Here is an example of a valid CSV structure:

```csv
geo,time,Channel0_impression,Channel0_spend,conversions,revenue_per_conversion,population
Geo0,2021-01-25,280668,2058.06,1954576,0.02,136670
Geo0,2021-02-01,366206,3667.39,2000000,0.02,136670
Geo1,2021-01-25,150000,1000.00,500000,0.05,50000
```
