//! Meridian's simulated data; see `tests/data/README.md`.

use meridian::data::{ChannelColumns, Columns, InputData, KpiType};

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
                spend: format!("Channel{i}_spend"),
            })
            .collect(),
    };
    InputData::from_csv(blank_early_dates(&csv, media_only_dates).as_bytes(), &columns).unwrap()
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
