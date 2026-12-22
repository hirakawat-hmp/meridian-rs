//! Paid media on dates to come, to forecast and to optimize.

use std::collections::{BTreeSet, HashMap};
use std::io::Read;

use crate::Result;
use crate::data::{Channel, ChannelColumns, Columns, InputData, KpiType, check_dates, day_number};

#[derive(Debug, Clone)]
pub struct Plan {
    pub times: Vec<String>,
    /// The paid channels of the data, each `[geo][time]` for its geos.
    pub channels: Vec<Channel>,
    /// `[geo][time]`. `None` if it is unknown in the data too.
    pub revenue_per_kpi: Option<Vec<f64>>,
}

impl Plan {
    /// Reads one row per date, or per geo and date, with the columns of the data. Without geos,
    /// media and spend are split by population. Each channel needs its media, its spend or both: the
    /// other then follows from its average cost in `past`. Frequency and revenue per KPI are the
    /// averages of `past` if they are left out.
    pub fn from_csv(reader: impl Read, columns: &Columns, past: &InputData) -> Result<Self> {
        let mut csv = csv::Reader::from_reader(reader);
        let headers = csv.headers()?.clone();
        let index = |name: &String| headers.iter().position(|h| h == name);
        let time_col =
            index(&columns.time).ok_or_else(|| format!("column `{}` is not in the plan", columns.time))?;
        let geo_col = columns.geo.as_ref().and_then(index);
        let mut dates = BTreeSet::new();
        let mut rows = HashMap::new();
        for record in csv.records() {
            let record = record?;
            let (geo, time) = (geo_col.map_or("", |c| &record[c]).to_string(), record[time_col].to_string());
            if geo_col.is_some() && !past.geos.contains(&geo) {
                return Err(format!("the plan has a geo that the data lacks: `{geo}`").into());
            }
            dates.insert(time.clone());
            if rows.insert((geo.clone(), time.clone()), record).is_some() {
                return Err(format!("the plan has more than one row for {geo} {time}").into());
            }
        }
        let times: Vec<String> = dates.into_iter().collect();
        if times.is_empty() {
            return Err("the plan has no rows".into());
        }
        check_dates(&times)?;
        // The lag of media is in periods of the data.
        let gap = |t: &[String]| Some(day_number(t.get(1)?)? - day_number(&t[0])?);
        // Months are 28 to 31 days long.
        let differ = |(a, b): (i64, i64)| if b < 28 { a != b } else { (a - b).abs() > 3 };
        if gap(&times).zip(gap(&past.times)).is_some_and(differ) {
            return Err("the dates of the plan must be as far apart as those of the data".into());
        }

        let people: f64 = past.population.iter().sum();
        // `None` if the column is not there. Amounts are split over geos, rates are not.
        let read = |name: &String, is_amount: bool| -> Result<Option<Vec<f64>>> {
            let Some(col) = index(name) else { return Ok(None) };
            let mut out = Vec::with_capacity(past.geos.len() * times.len());
            for (geo, population) in past.geos.iter().zip(&past.population) {
                let share = if geo_col.is_none() && is_amount { population / people } else { 1.0 };
                let geo = if geo_col.is_some() { geo.as_str() } else { "" };
                for time in &times {
                    let row = rows
                        .get(&(geo.to_string(), time.clone()))
                        .ok_or_else(|| format!("the plan has no row for {geo} {time}"))?;
                    let value = row[col].parse().ok().filter(|v: &f64| v.is_finite() && *v >= 0.0);
                    let value = value.ok_or_else(|| {
                        format!(
                            "`{name}` must be a number of at least 0 at {geo} {time}, found `{}`",
                            &row[col]
                        )
                    })?;
                    out.push(value * share);
                }
            }
            Ok(Some(out))
        };

        let channel = |(c, names): (&Channel, &ChannelColumns)| -> Result<Channel> {
            let (cost, average_frequency) = past_averages(c, past);
            let frequency = match (&c.frequency, &names.frequency) {
                (Some(_), Some(name)) => {
                    let n = past.geos.len() * times.len();
                    Some(read(name, false)?.unwrap_or_else(|| vec![average_frequency; n]))
                }
                _ => None,
            };
            let frequency_at = |i: usize| frequency.as_ref().map_or(1.0, |f| f[i]);
            let spend_name = names.spend.name();
            let spend = spend_name.map(|name| read(name, true)).transpose()?.flatten();
            let (media, spend) = match (read(&names.media, true)?, spend) {
                (Some(media), Some(spend)) => (media, spend),
                (Some(media), None) => {
                    let spend = media.iter().enumerate().map(|(i, x)| x * frequency_at(i) * cost).collect();
                    (media, spend)
                }
                (None, Some(spend)) => {
                    let reach = |(i, x): (usize, &f64)| {
                        let f = frequency_at(i);
                        if f == 0.0 { 0.0 } else { x / cost / f }
                    };
                    (spend.iter().enumerate().map(reach).collect(), spend)
                }
                (None, None) => {
                    let or_spend = spend_name.map_or(String::new(), |name| format!(" or `{name}`"));
                    return Err(format!(
                        "the plan needs `{}`{or_spend} for `{}`; write 0 if it does not run",
                        names.media, c.name
                    )
                    .into());
                }
            };
            Ok(Channel { name: c.name.clone(), media, frequency, spend })
        };
        let channels =
            past.channels.iter().zip(&columns.channels).map(channel).collect::<Result<Vec<_>>>()?;
        let revenue_per_kpi = match &past.revenue_per_kpi {
            None => None,
            Some(r) => {
                // As for the data, the column does not count if the KPI is revenue.
                let name = columns.revenue_per_kpi.as_ref().filter(|_| columns.kpi_type != KpiType::Revenue);
                let given = name.map(|name| read(name, false)).transpose()?;
                let revenue: f64 = past.kpi.iter().zip(r).map(|(kpi, r)| kpi * r).sum();
                let average = revenue / past.kpi.iter().sum::<f64>();
                Some(given.flatten().unwrap_or_else(|| vec![average; past.geos.len() * times.len()]))
            }
        };
        Ok(Plan { times, channels, revenue_per_kpi })
    }
}

/// Spend per impression, and impressions per person reached.
fn past_averages(c: &Channel, past: &InputData) -> (f64, f64) {
    let (n_times, n_media_times) = (past.times.len(), past.media_times.len());
    let (mut reach, mut impressions) = (0.0, 0.0);
    // Spend is only known on the dates with a KPI.
    for i in (0..c.media.len()).filter(|i| i % n_media_times >= n_media_times - n_times) {
        reach += c.media[i];
        impressions += c.media[i] * c.frequency.as_ref().map_or(1.0, |f| f[i]);
    }
    (c.spend.iter().sum::<f64>() / impressions, impressions / reach)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns() -> Columns {
        let channel = |name: &str, frequency: Option<&str>| ChannelColumns {
            name: name.into(),
            media: name.into(),
            frequency: frequency.map(String::from),
            spend: format!("{name}_spend").into(),
        };
        Columns {
            geo: Some("geo".into()),
            time: "time".into(),
            kpi: "kpi".into(),
            kpi_type: KpiType::NonRevenue,
            revenue_per_kpi: Some("value".into()),
            population: Some("pop".into()),
            controls: vec![],
            channels: vec![channel("tv", None), channel("web", Some("web_f"))],
            organic_media: vec![],
            non_media_treatments: vec![],
        }
    }

    fn past() -> InputData {
        let csv = "geo,time,kpi,value,pop,tv,tv_spend,web,web_f,web_spend\n\
                   a,2024-01-01,1,2,10,5,10,1,2,8\na,2024-01-08,1,2,10,5,10,1,2,8\n\
                   b,2024-01-01,1,4,30,5,10,1,2,8\nb,2024-01-08,1,4,30,5,10,1,2,8\n";
        InputData::from_csv(csv.as_bytes(), &columns()).unwrap()
    }

    #[test]
    fn fills_in_what_is_left_out() {
        let csv = "time,tv_spend,web\n2024-01-15,80,4\n2024-01-22,0,8\n";
        let plan = Plan::from_csv(csv.as_bytes(), &columns(), &past()).unwrap();
        assert_eq!(plan.times, ["2024-01-15", "2024-01-22"]);
        assert_eq!(plan.channels[0].spend, [20.0, 0.0, 60.0, 0.0]);
        assert_eq!(plan.channels[0].media, [10.0, 0.0, 30.0, 0.0]);
        assert_eq!(plan.channels[1].media, [1.0, 2.0, 3.0, 6.0]);
        assert_eq!(plan.channels[1].frequency, Some(vec![2.0; 4]));
        assert_eq!(plan.channels[1].spend, [8.0, 16.0, 24.0, 48.0]);
        assert_eq!(plan.revenue_per_kpi, Some(vec![3.0; 4]));
    }

    #[test]
    fn a_kpi_in_revenue_has_no_other_value() {
        let columns = Columns { kpi_type: KpiType::Revenue, ..columns() };
        let past = InputData { revenue_per_kpi: Some(vec![1.0; 4]), ..past() };
        let csv = "time,tv,web,value\n2024-01-15,1,1,5\n";
        let plan = Plan::from_csv(csv.as_bytes(), &columns, &past).unwrap();
        assert_eq!(plan.revenue_per_kpi, Some(vec![1.0; 2]));
    }

    #[test]
    fn rejects_a_plan_that_does_not_fit() {
        let error = |csv: &str| Plan::from_csv(csv.as_bytes(), &columns(), &past()).unwrap_err().to_string();
        for (csv, message) in [
            ("time,tv\n2024-01-15,1\n", "needs `web` or `web_spend`"),
            ("time,tv,web\n2024-01-15,1,\n", "`web` must be a number"),
            ("time,tv,web\n2024-01-15,1,1\n2024-01-20,1,1\n", "as far apart"),
            ("geo,time,tv,web\na,2024-01-15,1,1\n", "no row for b"),
            ("geo,time,tv,web\nc,2024-01-15,1,1\n", "`c`"),
        ] {
            let found = error(csv);
            assert!(found.contains(message), "{found}");
        }
    }
}
