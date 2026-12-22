//! Meridian's simulated data; see `tests/data/README.md`.

use std::collections::BTreeMap;

use meridian::data::{ChannelColumns, Columns, InputData, KpiType, OrganicColumns, SpendColumn};
use meridian::holdout::{HeldOutPeriod, Holdout};
use meridian::model::{MediaEffects, ModelSpec, TreatmentBaseline};

pub const CONTROLS: [&str; 2] = ["competitor_activity_score_control", "sentiment_score_control"];

pub fn load(geo: bool, revenue: bool, media_only_dates: usize) -> InputData {
    let file = if geo { "geo_media.csv" } else { "national_media.csv" };
    let csv = std::fs::read_to_string(format!("{}/tests/data/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let columns = Columns {
        geo: geo.then(|| "geo".into()),
        time: "time".into(),
        kpi: "conversions".into(),
        kpi_type: KpiType::NonRevenue,
        revenue_per_kpi: revenue.then(|| "revenue_per_conversion".into()),
        population: geo.then(|| "population".into()),
        controls: CONTROLS.map(String::from).to_vec(),
        channels: (0..4)
            .map(|i| ChannelColumns {
                name: format!("Channel{i}"),
                media: format!("Channel{i}_impression"),
                frequency: None,
                spend: format!("Channel{i}_spend").into(),
            })
            .collect(),
        organic_media: vec![],
        non_media_treatments: vec![],
    };
    InputData::from_csv(blank_early_dates(&csv, media_only_dates).as_bytes(), &columns).unwrap()
}

/// With the last `n` controls taken for non-media treatments.
#[allow(dead_code)]
pub fn load_treatments(geo: bool, media_only_dates: usize, n: usize) -> InputData {
    let mut data = load(geo, true, media_only_dates);
    data.non_media_treatments = data.controls.split_off(CONTROLS.len() - n);
    data
}

/// The other settings of the reference's `TREATMENT_OPTIONS`.
#[allow(dead_code)]
pub fn set_treatment_options(spec: &mut ModelSpec) {
    spec.media_effects = MediaEffects::Normal;
    spec.population_scaled_treatments = vec![CONTROLS[0].into()];
    let baselines = [TreatmentBaseline::Max, TreatmentBaseline::Value(0.3)];
    spec.treatment_baselines = CONTROLS.map(String::from).into_iter().zip(baselines).collect();
}

/// The reference's `HOLDOUT`.
#[allow(dead_code)]
pub fn holdout() -> Holdout {
    Holdout::Periods(vec![
        HeldOutPeriod {
            geos: Some(vec!["Geo3".into(), "Geo17".into()]),
            start: Some("2021-03-01".into()),
            end: Some("2021-08-30".into()),
        },
        HeldOutPeriod { start: Some("2023-10-02".into()), ..Default::default() },
    ])
}

#[allow(dead_code)]
pub fn changepoints(by_channel: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
    let owned = |(channel, dates): &(&str, &[&str])| {
        (channel.to_string(), dates.iter().map(|d| d.to_string()).collect())
    };
    by_channel.iter().map(owned).collect()
}

/// The data of a stage of Meridian's full-funnel notebook.
#[allow(dead_code)]
pub fn load_funnel(stage: usize) -> InputData {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/geo_full_funnel_data.csv");
    let channels: &[&str] = if stage == 1 {
        &["AwarenessVideo"]
    } else {
        &["PerformanceNative", "PerformanceDisplay", "AwarenessVideo"]
    };
    let final_only = |name: &str| (stage == 2).then(|| name.to_string());
    let columns = Columns {
        geo: Some("geo".into()),
        time: "time".into(),
        kpi: if stage == 1 { "BrandedGQV_control" } else { "conversions" }.into(),
        kpi_type: KpiType::NonRevenue,
        revenue_per_kpi: final_only("revenue_per_conversion"),
        population: Some("population".into()),
        controls: final_only("GenericGQV_control").into_iter().collect(),
        channels: channels
            .iter()
            .map(|name| ChannelColumns {
                name: name.to_string(),
                media: format!("{name}_impression"),
                frequency: None,
                spend: format!("{name}_spend").into(),
            })
            .collect(),
        organic_media: final_only("BrandedGQV_control")
            .map(|media| OrganicColumns { name: media.clone(), media, frequency: None })
            .into_iter()
            .collect(),
        non_media_treatments: vec![],
    };
    InputData::from_csv(std::fs::File::open(path).unwrap(), &columns).unwrap()
}

/// The last channel has a reach and a frequency. If `organic`, the last two have no spend.
#[allow(dead_code)]
pub fn load_frequency(organic: bool) -> InputData {
    load_spend(organic, |i| SpendColumn::Name(format!("Channel{i}_spend")))
}

/// `load_frequency(false)`, but with the spend known only in total.
#[allow(dead_code)]
pub fn load_total_spend() -> InputData {
    let by_date = load_frequency(false);
    load_spend(false, |i| SpendColumn::Total { total: by_date.channels[i].spend.iter().sum() })
}

fn load_spend(organic: bool, spend: impl Fn(usize) -> SpendColumn) -> InputData {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/geo_media_rf.csv");
    let media = |i: usize| format!("Channel{i}_{}", if i == 3 { "reach" } else { "impression" });
    let frequency = |i: usize| (i == 3).then(|| "Channel3_frequency".to_string());
    let n_paid = if organic { 2 } else { 4 };
    let columns = Columns {
        geo: Some("geo".into()),
        time: "time".into(),
        kpi: "conversions".into(),
        kpi_type: KpiType::NonRevenue,
        revenue_per_kpi: Some("revenue_per_conversion".into()),
        population: Some("population".into()),
        controls: CONTROLS.map(String::from).to_vec(),
        channels: (0..n_paid)
            .map(|i| ChannelColumns {
                name: format!("Channel{i}"),
                media: media(i),
                frequency: frequency(i),
                spend: spend(i),
            })
            .collect(),
        organic_media: (n_paid..4)
            .map(|i| OrganicColumns { name: format!("Channel{i}"), media: media(i), frequency: frequency(i) })
            .collect(),
        non_media_treatments: vec![],
    };
    InputData::from_csv(std::fs::File::open(path).unwrap(), &columns).unwrap()
}

/// Empties the KPI, controls and spend on the first `n` dates.
fn blank_early_dates(csv: &str, n: usize) -> String {
    let mut lines = csv.lines();
    let header: Vec<&str> = lines.next().unwrap().split(',').collect();
    let time = header.iter().position(|h| *h == "time").unwrap();
    let mut dates: Vec<&str> = lines.clone().map(|l| l.split(',').nth(time).unwrap()).collect();
    dates.sort_unstable();
    dates.dedup();
    let mut out = header.join(",") + "\n";
    for line in lines {
        let mut row: Vec<&str> = line.split(',').collect();
        if dates[..n].contains(&row[time]) {
            for (value, name) in row.iter_mut().zip(&header) {
                if name.contains("conversion") || name.contains("control") || name.contains("spend") {
                    *value = "";
                }
            }
        }
        out += &(row.join(",") + "\n");
    }
    out
}
