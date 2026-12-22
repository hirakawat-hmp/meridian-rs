<!-- Changed from google/meridian (Apache-2.0) for the meridian-mcp tools. See UPSTREAM.md. -->

# Column Mapping

The `mapping` argument of `register_dataset`. All values are column names of the
CSV, except `kpi_type` and the `name` of a channel, which is what results are
called by.

```json
{
  "time": "time",
  "geo": "geo",
  "population": "population",
  "kpi": "conversions",
  "kpi_type": "non_revenue",
  "revenue_per_kpi": "revenue_per_conversion",
  "controls": ["competitor_activity", "GenericGQV"],
  "channels": [
    { "name": "Search", "media": "Search_clicks", "spend": "Search_spend" },
    { "name": "Video", "media": "Video_reach", "frequency": "Video_frequency", "spend": "Video_spend" }
  ],
  "organic_media": [
    { "name": "Newsletter", "media": "Newsletter_sends" }
  ],
  "non_media_treatments": ["discount_rate"]
}
```

| Field | Notes |
| :--- | :--- |
| `geo`, `population` | Needed for geo data. Leave out both for national data. |
| `kpi_type` | `revenue` if the KPI is money, else `non_revenue`. |
| `revenue_per_kpi` | Money per unit of a `non_revenue` KPI. Without it, ROI is in units of KPI per unit of spend. |
| `controls` | Things that the advertiser does not control and that move both the KPI and the spend, such as search demand. May be negative. |
| `channels` | Paid media. `media` is impressions, clicks or the like. |
| `frequency` | Average number of times that a person saw the ad. `media` is then the reach. |
| `spend` | A column, or `{ "total": 120000 }` if only the total of a channel is known. |
| `non_media_treatments` | What the advertiser does besides media and can change, such as price or promotions. May be negative. Their contribution is reported. |
| `organic_media` | Media without spend. A full-funnel brand metric goes here. |

A treatment is something the advertiser decides, a control is not. The effect of a
treatment is linear and without lag, and has no ROI. In a full-funnel model, only
the model of the KPI has treatments.

A total is for the dates with a KPI, over all geos. It is split in proportion to
impressions, as if each cost the same. Ask for spend by date first. With a total,
tell the user that the spend and ROI of single periods or geos rest on this
assumption.
