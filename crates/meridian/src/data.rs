//! Input data and the CSV loader.

use std::collections::{BTreeSet, HashMap};
use std::io::Read;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Result;

/// Model input. Every series is one `Vec` per variable, flattened as `[geo][time]`.
#[derive(Debug, Clone)]
pub struct InputData {
    pub geos: Vec<String>,
    pub times: Vec<String>,
    /// Ends with `times`. Earlier dates have media only, for lagged effects.
    pub media_times: Vec<String>,
    /// `[geo][time]`
    pub kpi: Vec<f64>,
    /// `[geo][time]`. `None` for a non-revenue KPI whose value is unknown.
    pub revenue_per_kpi: Option<Vec<f64>>,
    /// `[geo]`, 1 in a national model.
    pub population: Vec<f64>,
    pub controls: Vec<Series>,
    pub channels: Vec<Channel>,
    pub organic_media: Vec<OrganicChannel>,
    /// What the advertiser does besides media, such as price or promotions.
    pub non_media_treatments: Vec<Series>,
}

#[derive(Debug, Clone)]
pub struct Series {
    pub name: String,
    /// `[geo][time]`
    pub values: Vec<f64>,
}

#[derive(Debug, Clone)]
pub struct Channel {
    pub name: String,
    /// `[geo][media_time]`. Reach, if there is a frequency.
    pub media: Vec<f64>,
    /// Impressions per person reached, `[geo][media_time]`.
    pub frequency: Option<Vec<f64>>,
    /// `[geo][time]`
    pub spend: Vec<f64>,
}

/// A channel without spend.
#[derive(Debug, Clone)]
pub struct OrganicChannel {
    pub name: String,
    /// `[geo][media_time]`. Reach, if there is a frequency.
    pub media: Vec<f64>,
    /// Impressions per person reached, `[geo][media_time]`.
    pub frequency: Option<Vec<f64>>,
}

/// What paid and organic channels have in common.
#[derive(Clone, Copy)]
pub(crate) struct Media<'a> {
    pub name: &'a str,
    pub units: &'a [f64],
    pub frequency: Option<&'a [f64]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KpiType {
    Revenue,
    NonRevenue,
}

/// CSV column names of each variable.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Columns {
    /// `None` for national data.
    #[serde(default)]
    pub geo: Option<String>,
    pub time: String,
    pub kpi: String,
    pub kpi_type: KpiType,
    #[serde(default)]
    pub revenue_per_kpi: Option<String>,
    #[serde(default)]
    pub population: Option<String>,
    #[serde(default)]
    pub controls: Vec<String>,
    pub channels: Vec<ChannelColumns>,
    #[serde(default)]
    pub organic_media: Vec<OrganicColumns>,
    /// What the advertiser does besides media, such as price or promotions. Their effect is
    /// linear and without lag.
    #[serde(default)]
    pub non_media_treatments: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChannelColumns {
    pub name: String,
    /// Reach, if there is a frequency.
    pub media: String,
    pub frequency: Option<String>,
    pub spend: SpendColumn,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, expecting = "spend must be the name of a column, or an object with its `total`")]
pub enum SpendColumn {
    Name(String),
    /// All spend of the dates with a KPI, if it is not known by geo and date. It is split in
    /// proportion to media, as if each unit cost the same.
    Total {
        total: f64,
    },
}

impl SpendColumn {
    pub fn name(&self) -> Option<&String> {
        match self {
            SpendColumn::Name(name) => Some(name),
            SpendColumn::Total { .. } => None,
        }
    }
}

impl From<String> for SpendColumn {
    fn from(name: String) -> Self {
        SpendColumn::Name(name)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OrganicColumns {
    pub name: String,
    /// Reach, if there is a frequency.
    pub media: String,
    pub frequency: Option<String>,
}

impl InputData {
    /// Reads one row per geo and date. Dates on which every non-media value is
    /// empty in every geo are media-only and must come before all other dates.
    pub fn from_csv(reader: impl Read, columns: &Columns) -> Result<Self> {
        let mut csv = csv::Reader::from_reader(reader);
        let headers = csv.headers()?.clone();
        let index = |name: &str| {
            headers.iter().position(|h| h == name).ok_or_else(|| format!("column `{name}` is not in the CSV"))
        };
        let geo_col = columns.geo.as_deref().map(index).transpose()?;
        let time_col = index(&columns.time)?;
        let revenue_name = match columns.kpi_type {
            KpiType::Revenue => None,
            KpiType::NonRevenue => columns.revenue_per_kpi.as_deref(),
        };
        // Numeric columns: KPI, revenue per KPI, controls, treatments and spend, then population and media.
        let mut names = vec![columns.kpi.as_str()];
        names.extend(revenue_name);
        names.extend(columns.controls.iter().chain(&columns.non_media_treatments).map(String::as_str));
        names.extend(columns.channels.iter().filter_map(|c| c.spend.name()).map(String::as_str));
        let n_non_media = names.len();
        names.extend(columns.population.as_deref());
        let paid = columns.channels.iter().map(|c| (&c.media, &c.frequency));
        let organic = columns.organic_media.iter().map(|c| (&c.media, &c.frequency));
        for (media, frequency) in paid.chain(organic) {
            names.push(media);
            names.extend(frequency.as_deref());
        }
        let value_cols = names.iter().map(|n| index(n)).collect::<std::result::Result<Vec<_>, _>>()?;

        let mut geos = BTreeSet::new();
        let mut dates = BTreeSet::new();
        let mut with_outcome = BTreeSet::new();
        let mut rows: HashMap<(String, String), Vec<f64>> = HashMap::new();
        for record in csv.records() {
            let record = record?;
            let geo = geo_col.map_or("national_geo", |c| &record[c]).to_string();
            let time = record[time_col].to_string();
            let values = value_cols
                .iter()
                .zip(&names)
                .map(|(&c, name)| match &record[c] {
                    "" => Ok(f64::NAN),
                    s => s
                        .parse::<f64>()
                        .map_err(|_| format!("`{name}` is not a number at {geo}, {time}: `{s}`")),
                })
                .collect::<std::result::Result<Vec<_>, _>>()?;
            // A partly empty date stays among `times`, so that `validate` rejects it.
            if values[..n_non_media].iter().any(|v| !v.is_nan()) {
                with_outcome.insert(time.clone());
            }
            dates.insert(time.clone());
            geos.insert(geo.clone());
            if rows.insert((geo.clone(), time.clone()), values).is_some() {
                return Err(format!("more than one row for {geo}, {time}").into());
            }
        }

        let media_only: BTreeSet<_> = dates.difference(&with_outcome).cloned().collect();
        // Meridian's order: Geo2 comes before Geo10.
        let mut geos: Vec<String> = geos.into_iter().collect();
        geos.sort_by(|a, b| natural_key(a).cmp(&natural_key(b)));
        let media_times: Vec<String> = dates.into_iter().collect();
        if !media_only.iter().eq(media_times.iter().take(media_only.len())) {
            return Err(format!(
                "non-media values are missing on {media_only:?}; only the earliest dates may have media alone"
            )
            .into());
        }
        let times = media_times[media_only.len()..].to_vec();
        let series = |col: usize, dates: &[String]| -> Result<Vec<f64>> {
            let mut out = Vec::with_capacity(geos.len() * dates.len());
            for geo in &geos {
                for t in dates {
                    let row = rows
                        .get(&(geo.clone(), t.clone()))
                        .ok_or_else(|| format!("no row for {geo}, {t}"))?;
                    out.push(row[col]);
                }
            }
            Ok(out)
        };

        let mut col = 0..names.len();
        let mut next = || col.next().expect("one column per name");
        let kpi = series(next(), &times)?;
        let revenue_per_kpi = match columns.kpi_type {
            KpiType::Revenue => Some(vec![1.0; kpi.len()]),
            KpiType::NonRevenue => revenue_name.map(|_| series(next(), &times)).transpose()?,
        };
        let mut named = |names: &[String]| {
            names
                .iter()
                .map(|name| Ok(Series { name: name.clone(), values: series(next(), &times)? }))
                .collect::<Result<Vec<_>>>()
        };
        let controls = named(&columns.controls)?;
        let non_media_treatments = named(&columns.non_media_treatments)?;
        let spend = |c: &ChannelColumns| c.spend.name().map(|_| series(next(), &times)).transpose();
        let spend = columns.channels.iter().map(spend).collect::<Result<Vec<_>>>()?;
        // Meridian averages the population of each geo over time, without empty values.
        let population =
            columns.population.as_ref().map(|_| series(next(), &media_times)).transpose()?.map(|p| {
                let known = |geo: &[f64]| geo.iter().copied().filter(|v| !v.is_nan()).collect::<Vec<_>>();
                p.chunks(media_times.len()).map(|geo| mean(&known(geo))).collect::<Vec<_>>()
            });
        // Tuples are built in order, so media comes before frequency, as in `names`.
        let mut media = |frequency: &Option<String>| -> Result<_> {
            let units = series(next(), &media_times)?;
            Ok((units, frequency.as_ref().map(|_| series(next(), &media_times)).transpose()?))
        };
        let channels = columns
            .channels
            .iter()
            .zip(spend)
            .map(|(c, spend)| {
                let (media, frequency) = media(&c.frequency)?;
                let spend = match (&c.spend, spend) {
                    (SpendColumn::Total { total }, _) => {
                        let units = |i: usize| media[i] * frequency.as_ref().map_or(1.0, |f| f[i]);
                        let with_kpi = |i: &usize| i % media_times.len() >= media_only.len();
                        let units: Vec<f64> = (0..media.len()).filter(with_kpi).map(units).collect();
                        let all: f64 = units.iter().sum();
                        units.iter().map(|x| total * x / all).collect()
                    }
                    (_, by_date) => by_date.expect("read above"),
                };
                Ok(Channel { name: c.name.clone(), media, frequency, spend })
            })
            .collect::<Result<Vec<_>>>()?;
        let organic_media = columns
            .organic_media
            .iter()
            .map(|c| {
                let (media, frequency) = media(&c.frequency)?;
                Ok(OrganicChannel { name: c.name.clone(), media, frequency })
            })
            .collect::<Result<Vec<_>>>()?;

        let population = if geos.len() == 1 {
            vec![1.0]
        } else {
            population.ok_or("a geo model needs a population column")?
        };
        let data = InputData {
            geos,
            times,
            media_times,
            kpi,
            revenue_per_kpi,
            population,
            controls,
            channels,
            organic_media,
            non_media_treatments,
        };
        data.validate()?;
        Ok(data)
    }

    /// Names of the paid channels, then of the organic ones.
    pub fn channel_names(&self) -> Vec<&str> {
        self.media().map(|m| m.name).collect()
    }

    /// The paid channels, then the organic ones.
    pub(crate) fn media(&self) -> impl Iterator<Item = Media<'_>> {
        let paid = self.channels.iter().map(|c| (&c.name, &c.media, &c.frequency));
        let organic = self.organic_media.iter().map(|c| (&c.name, &c.media, &c.frequency));
        paid.chain(organic).map(|(name, units, frequency)| Media {
            name,
            units,
            frequency: frequency.as_deref(),
        })
    }

    /// The sum over all geos, for the dates with a KPI. Frequency becomes the average
    /// per person reached.
    pub fn aggregate_geos(&self) -> InputData {
        let n_times = self.times.len();
        let sum = |values: &[f64]| -> Vec<f64> {
            let n = values.len() / self.geos.len();
            (n - n_times..n).map(|t| values.iter().skip(t).step_by(n).sum()).collect()
        };
        let media = |units: &[f64], frequency: &Option<Vec<f64>>| {
            let total = sum(units);
            let frequency = frequency.as_ref().map(|f| {
                let impressions: Vec<f64> = units.iter().zip(f).map(|(x, f)| x * f).collect();
                let average = |(i, x): (f64, &f64)| if *x == 0.0 { 0.0 } else { i / x };
                sum(&impressions).into_iter().zip(&total).map(average).collect()
            });
            (total, frequency)
        };
        let series = |all: &[Series]| {
            all.iter().map(|c| Series { name: c.name.clone(), values: sum(&c.values) }).collect()
        };
        let kpi = sum(&self.kpi);
        InputData {
            geos: vec!["national_geo".into()],
            times: self.times.clone(),
            media_times: self.times.clone(),
            revenue_per_kpi: self.revenue_per_kpi.as_ref().map(|r| {
                let revenue: Vec<f64> = self.kpi.iter().zip(r).map(|(k, r)| k * r).collect();
                sum(&revenue).iter().zip(&kpi).map(|(r, k)| if *k == 0.0 { 0.0 } else { r / k }).collect()
            }),
            kpi,
            population: vec![1.0],
            controls: series(&self.controls),
            non_media_treatments: series(&self.non_media_treatments),
            channels: self
                .channels
                .iter()
                .map(|c| {
                    let (media, frequency) = media(&c.media, &c.frequency);
                    Channel { name: c.name.clone(), media, frequency, spend: sum(&c.spend) }
                })
                .collect(),
            organic_media: self
                .organic_media
                .iter()
                .map(|c| {
                    let (media, frequency) = media(&c.media, &c.frequency);
                    OrganicChannel { name: c.name.clone(), media, frequency }
                })
                .collect(),
        }
    }

    pub fn is_national(&self) -> bool {
        self.geos.len() == 1
    }

    /// Checks shapes and values. The model relies on these holding.
    pub fn validate(&self) -> Result<()> {
        let n = self.geos.len() * self.times.len();
        let n_media = self.geos.len() * self.media_times.len();
        if n == 0 {
            return Err("the data has no rows with a KPI".into());
        }
        if self.channels.is_empty() {
            return Err("at least one media channel is required".into());
        }
        if !self.media_times.ends_with(&self.times) {
            return Err("`media_times` must end with `times`".into());
        }
        check_dates(&self.media_times)?;
        for (what, names) in [
            ("geo", self.geos.iter().map(String::as_str).collect::<Vec<_>>()),
            ("control", self.controls.iter().map(|c| c.name.as_str()).collect()),
            (
                "channel and treatment",
                self.media()
                    .map(|m| m.name)
                    .chain(self.non_media_treatments.iter().map(|t| t.name.as_str()))
                    .collect(),
            ),
        ] {
            if names.iter().collect::<BTreeSet<_>>().len() != names.len() {
                return Err(format!("{what} names must be unique").into());
            }
        }

        let check = |name: &str, values: &[f64], len: usize, min: f64| -> Result<()> {
            if values.len() != len {
                return Err(format!("{name} has {} values, expected {len}", values.len()).into());
            }
            match values.iter().find(|v| !v.is_finite() || **v < min) {
                Some(v) if v.is_finite() => Err(format!("{name} must not be negative, found {v}").into()),
                Some(_) => Err(format!("{name} has missing or infinite values").into()),
                None => Ok(()),
            }
        };
        check("KPI", &self.kpi, n, 0.0)?;
        check("population", &self.population, self.geos.len(), 0.0)?;
        if self.population.contains(&0.0) {
            return Err("population must be positive in every geo".into());
        }
        if let Some(r) = &self.revenue_per_kpi {
            check("revenue per KPI", r, n, 0.0)?;
            if r.iter().all(|v| *v == 0.0) {
                return Err("revenue per KPI is 0 everywhere".into());
            }
        }
        for c in &self.controls {
            check(&format!("control `{}`", c.name), &c.values, n, f64::NEG_INFINITY)?;
        }
        for t in &self.non_media_treatments {
            check(&format!("treatment `{}`", t.name), &t.values, n, f64::NEG_INFINITY)?;
        }
        for Media { name, units, frequency } in self.media() {
            check(&format!("media of `{name}`"), units, n_media, 0.0)?;
            let mut impressions = units.to_vec();
            if let Some(frequency) = frequency {
                check(&format!("frequency of `{name}`"), frequency, n_media, 0.0)?;
                impressions.iter_mut().zip(frequency).for_each(|(i, f)| *i *= f);
            }
            if impressions.iter().all(|v| *v == 0.0) {
                return Err(format!("media of `{name}` is 0 everywhere").into());
            }
        }
        for c in &self.channels {
            check(&format!("spend of `{}`", c.name), &c.spend, n, 0.0)?;
            if c.spend.iter().all(|v| *v == 0.0) {
                return Err(format!("spend of `{}` is 0 everywhere", c.name).into());
            }
        }
        Ok(())
    }
}

pub(crate) fn mean(x: &[f64]) -> f64 {
    x.iter().sum::<f64>() / x.len() as f64
}

/// Splits off runs of digits, so that they compare as numbers.
fn natural_key(name: &str) -> Vec<(bool, u64, &[u8])> {
    name.as_bytes()
        .chunk_by(|a, b| a.is_ascii_digit() == b.is_ascii_digit())
        .map(|run| match str::from_utf8(run).ok().and_then(|s| s.parse().ok()) {
            Some(number) => (false, number, run),
            None => (true, 0, run),
        })
        .collect()
}

/// Dates must be `yyyy-mm-dd`, ascending and evenly spaced. Like Meridian, this
/// accepts calendar months, quarters and years as even.
pub(crate) fn check_dates(dates: &[String]) -> Result<()> {
    let days = dates
        .iter()
        .map(|d| day_number(d).ok_or_else(|| format!("`{d}` is not a yyyy-mm-dd date")))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let gaps: Vec<i64> = days.windows(2).map(|w| w[1] - w[0]).collect();
    let within = |lo, hi| gaps.iter().all(|g| (lo..=hi).contains(g));
    let even = gaps.iter().all(|g| *g == gaps[0] && *g > 0);
    if even || within(28, 31) || within(90, 92) || within(365, 366) {
        Ok(())
    } else {
        Err("dates must be evenly spaced".into())
    }
}

/// Days since a fixed epoch in the Gregorian calendar, for a `yyyy-mm-dd` date.
pub fn day_number(date: &str) -> Option<i64> {
    let b = date.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let part = |r: std::ops::Range<usize>| -> Option<i64> { date.get(r)?.parse::<u32>().ok().map(i64::from) };
    let (y, m, d) = (part(0..4)?, part(5..7)?, part(8..10)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let month_len = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=12).contains(&m) || d < 1 || d > month_len[m as usize - 1] {
        return None;
    }
    let before = y - 1;
    let day_of_year = month_len[..m as usize - 1].iter().sum::<i64>() + d;
    Some(before * 365 + before / 4 - before / 100 + before / 400 + day_of_year)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns() -> Columns {
        Columns {
            geo: Some("geo".into()),
            time: "time".into(),
            kpi: "kpi".into(),
            kpi_type: KpiType::NonRevenue,
            revenue_per_kpi: None,
            population: Some("pop".into()),
            controls: vec![],
            channels: vec![ChannelColumns {
                name: "tv".into(),
                media: "tv".into(),
                frequency: None,
                spend: SpendColumn::Name("tv_spend".into()),
            }],
            organic_media: vec![],
            non_media_treatments: vec![],
        }
    }

    #[test]
    fn leading_rows_without_kpi_are_media_only() {
        // Rows are deliberately out of order.
        let csv = "geo,time,kpi,pop,tv,tv_spend\n\
                   a,2024-01-15,3,10,5,1\na,2024-01-01,,,7,\na,2024-01-08,2,10,6,1\n\
                   b,2024-01-01,,,1,\nb,2024-01-08,4,20,2,1\nb,2024-01-15,5,20,3,1\n";
        let data = InputData::from_csv(csv.as_bytes(), &columns()).unwrap();
        assert_eq!(data.times, ["2024-01-08", "2024-01-15"]);
        assert_eq!(data.kpi, [2.0, 3.0, 4.0, 5.0]);
        assert_eq!(data.channels[0].media, [7.0, 6.0, 5.0, 1.0, 2.0, 3.0]);
        assert_eq!(data.population, [10.0, 20.0]);
    }

    #[test]
    fn total_spend_follows_impressions() {
        let mut columns = columns();
        columns.channels[0].frequency = Some("times".into());
        columns.channels[0].spend = serde_json::from_str(r#"{"total": 100}"#).unwrap();
        let csv = "geo,time,kpi,pop,tv,times\n\
                   a,2024-01-01,,,9,9\na,2024-01-08,2,10,1,2\na,2024-01-15,3,10,2,1\n\
                   b,2024-01-01,,,9,9\nb,2024-01-08,4,20,0,0\nb,2024-01-15,5,20,2,3\n";
        let data = InputData::from_csv(csv.as_bytes(), &columns).unwrap();
        assert_eq!(data.channels[0].spend, [20.0, 20.0, 0.0, 60.0]);
        columns.channels[0].spend = SpendColumn::Total { total: -1.0 };
        let negative = InputData::from_csv(csv.as_bytes(), &columns).unwrap_err().to_string();
        assert!(negative.contains("spend of `tv` must not be negative"), "{negative}");
    }

    #[test]
    fn geos_sort_naturally() {
        let mut names = ["Geo10", "Geo2", "Geo1", "7", "East"];
        names.sort_by(|a, b| natural_key(a).cmp(&natural_key(b)));
        assert_eq!(names, ["7", "East", "Geo1", "Geo2", "Geo10"]);
    }

    #[test]
    fn rejects_bad_input() {
        let load = |rows: &str| {
            let csv = format!("geo,time,kpi,pop,tv,tv_spend\n{rows}");
            InputData::from_csv(csv.as_bytes(), &columns()).unwrap_err().to_string()
        };
        let gap = load("a,2024-01-01,1,1,1,1\na,2024-01-08,,1,1,\na,2024-01-15,1,1,1,1\n");
        assert!(gap.contains("only the earliest dates"), "{gap}");
        let partial =
            load("a,2024-01-01,1,1,1,\na,2024-01-08,1,1,1,1\nb,2024-01-01,1,1,1,1\nb,2024-01-08,1,1,1,1\n");
        assert!(partial.contains("spend of `tv` has missing"), "{partial}");
        let one_geo =
            load("a,2024-01-01,,1,1,\na,2024-01-08,1,1,1,1\nb,2024-01-01,1,1,1,1\nb,2024-01-08,1,1,1,1\n");
        assert!(one_geo.contains("KPI has missing"), "{one_geo}");
        let missing = load("a,2024-01-01,1,1,1,1\na,2024-01-08,1,1,1,1\nb,2024-01-01,1,1,1,1\n");
        assert!(missing.contains("no row for b, 2024-01-08"), "{missing}");
        let uneven = load("a,2024-01-01,1,1,1,1\na,2024-01-08,1,1,1,1\na,2024-01-16,1,1,1,1\n");
        assert!(uneven.contains("evenly spaced"), "{uneven}");
        let negative = load("a,2024-01-01,-1,1,1,1\n");
        assert!(negative.contains("KPI must not be negative"), "{negative}");
        let text = load("a,2024-01-01,x,1,1,1\n");
        assert!(text.contains("not a number"), "{text}");
    }

    #[test]
    fn day_numbers_follow_the_calendar() {
        let gap = |a, b| day_number(b).unwrap() - day_number(a).unwrap();
        assert_eq!(gap("2023-12-31", "2024-01-01"), 1);
        assert_eq!(gap("2024-02-28", "2024-03-01"), 2);
        assert_eq!(gap("2100-02-28", "2100-03-01"), 1);
        assert_eq!(day_number("2023-02-29"), None);
        assert_eq!(day_number("2024-1-01"), None);
    }
}
