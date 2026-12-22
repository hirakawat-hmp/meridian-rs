//! The pages of the two reports, from the JSON that a report holds.
//!
//! What they say depends on the data alone: an effect counts as shown only if the whole 90%
//! interval says so, and nothing here claims to know why something happened.

pub mod eda;
pub mod results;

use std::collections::BTreeMap;

use meridian::data::{Columns, day_number};
use serde::{Deserialize, Deserializer};

use crate::slide::{Color, Item, LEFT, Page, Point, RIGHT, Table, Text, fit, text, text_width};

/// JSON has no NaN, so it comes as null.
fn number<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or(f64::NAN))
}

/// With a 90% interval.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Stat {
    #[serde(deserialize_with = "number")]
    pub mean: f64,
    #[serde(deserialize_with = "number")]
    pub ci_low: f64,
    #[serde(deserialize_with = "number")]
    pub ci_high: f64,
}

#[derive(Deserialize)]
pub struct Finding {
    pub check: String,
    pub severity: String,
}

#[derive(Deserialize)]
pub struct Outliers {
    pub variable: String,
    pub kind: String,
    /// Places in the list of geos.
    pub geos: Vec<usize>,
    pub geos_by_date: BTreeMap<String, usize>,
}

impl Outliers {
    pub fn count(&self) -> usize {
        self.geos_by_date.values().sum()
    }
    /// The date with the most geos, and their number.
    pub fn peak(&self) -> Option<(&str, usize)> {
        // Of equal ones the first.
        self.geos_by_date.iter().rev().max_by_key(|d| *d.1).map(|(date, n)| (date.as_str(), *n))
    }
}

#[derive(Deserialize)]
pub struct Cost {
    pub channel: String,
    #[serde(deserialize_with = "number")]
    pub median: f64,
    #[serde(deserialize_with = "number")]
    pub min: f64,
    #[serde(deserialize_with = "number")]
    pub max: f64,
    pub n_outliers: usize,
    pub n_inconsistent: usize,
}

#[derive(Deserialize)]
pub struct GeoStatistics {
    pub variable: String,
    #[serde(deserialize_with = "number")]
    pub r_squared_geo: f64,
    #[serde(deserialize_with = "number")]
    pub r_squared_time: f64,
    #[serde(deserialize_with = "number")]
    pub population_correlation: f64,
}

#[derive(Deserialize)]
pub struct Priors {
    #[serde(deserialize_with = "number")]
    pub negative_baseline_probability: f64,
    pub contributions: Vec<(String, Option<f64>)>,
}

/// The EDA of one model.
#[derive(Deserialize)]
pub struct Explored {
    pub findings: Vec<Finding>,
    pub n_data_points: usize,
    pub n_parameters: usize,
    pub n_knots: usize,
    pub priors: Option<Priors>,
    pub variables: Vec<String>,
    pub correlation: Vec<Vec<Option<f64>>>,
    pub max_correlation_in_a_geo: Option<f64>,
    pub vif: Vec<Option<f64>>,
    pub outliers: Vec<Outliers>,
    pub cost_per_unit: Vec<Cost>,
    pub geo_statistics: Vec<GeoStatistics>,
}

/// How to write numbers, names and dates.
pub struct Words {
    /// Such as `円`. Empty if the user has not told it.
    pub currency: String,
    /// What to call the names of the data.
    pub names: BTreeMap<String, String>,
    pub columns: Columns,
    pub revenue: bool,
    pub geos: usize,
    /// Those of the results, if not all.
    pub chosen_geos: Vec<String>,
    /// Those of the report.
    pub dates: Vec<String>,
}

impl Words {
    pub fn name(&self, raw: &str) -> String {
        self.names.get(raw).cloned().unwrap_or_else(|| raw.to_string())
    }
    /// Cut to the place that a figure has. A table has the full name.
    pub fn short(&self, raw: &str, size: f64, width: f64) -> String {
        fit(&self.name(raw), size, width)
    }
    /// For a sentence: one or two names, or one and the number of all.
    pub fn who<'a>(&self, raw: impl IntoIterator<Item = &'a str>) -> String {
        let names: Vec<String> = raw.into_iter().map(|n| self.short(n, 1.0, 10.0)).collect();
        match &names[..] {
            [] => String::new(),
            [a] => a.clone(),
            [a, b] => format!("{a}と{b}"),
            [a, ..] => format!("{a}など{}チャネル", names.len()),
        }
    }
    /// The KPI as the data has it.
    pub fn kpi(&self) -> String {
        self.names.get(&self.columns.kpi).cloned().unwrap_or_else(|| "KPI".into())
    }
    /// What the results count.
    pub fn outcome(&self) -> String {
        let own = self.names.get(&self.columns.kpi).filter(|_| !self.revenue || self.is_plain_revenue());
        own.cloned().unwrap_or_else(|| if self.revenue { "売上" } else { "成果" }.into())
    }
    fn is_plain_revenue(&self) -> bool {
        self.columns.revenue_per_kpi.is_none()
    }
    /// A variable of the EDA, whose names are those of the channels.
    pub fn variable(&self, raw: &str, kind: &str) -> String {
        match kind {
            "kpi" => self.kpi(),
            "reach" => format!("{} リーチ", self.name(raw)),
            "frequency" => format!("{} 頻度", self.name(raw)),
            _ => self.name(raw),
        }
    }
    pub fn money(&self, x: f64) -> String {
        with_unit(scaled(x), &self.currency)
    }
    /// Of the outcome.
    pub fn amount(&self, x: f64) -> String {
        with_unit(scaled(x), if self.revenue { &self.currency } else { "" })
    }
    pub fn amount_range(&self, s: &Stat) -> String {
        range(s, if self.revenue { &self.currency } else { "" })
    }
    /// On an axis of money.
    pub fn tick(&self, x: f64) -> String {
        let (value, unit) = match x {
            1e8.. => (x / 1e8, "億"),
            1e4.. => (x / 1e4, "万"),
            _ => (x, ""),
        };
        let digits = if value < 100.0 { (value * 100.0).round() / 100.0 } else { value.round() };
        if x == 0.0 { "0".into() } else { format!("{}{unit}", commas(digits)) }
    }
    /// An ROI, or the spend per unit of the KPI.
    pub fn rate(&self, x: f64) -> String {
        let text = match x.abs() {
            _ if !x.is_finite() => return "–".into(),
            1e4.. => scaled(x),
            100.0.. => commas(x.round()),
            0.1.. => format!("{x:.2}"),
            0.0 => "0.00".into(),
            // The ROI needs no more, but a cost per unit can be tiny.
            _ if self.revenue => format!("{x:.2}"),
            small => format!("{x:.*}", (1 - small.log10().floor() as i32) as usize),
        };
        format!("{}{}", text.replace('-', "−"), self.currency)
    }
    /// The same on an axis.
    pub fn rate_tick(&self, x: f64) -> String {
        if x == 0.0 {
            return "0".into();
        }
        format!("{}{}", if x < 1.0 { commas(x) } else { self.tick(x) }, self.currency)
    }
    pub fn rate_range(&self, s: &Stat) -> String {
        let low = self.rate(s.ci_low);
        format!("{}〜{}", low.strip_suffix(&self.currency).unwrap_or(&low), self.rate(s.ci_high))
    }
    pub fn rate_and_range(&self, s: &Stat) -> String {
        format!("{}（{}）", self.rate(s.mean), self.rate_range(s))
    }
    /// One unit of money.
    pub fn one(&self) -> String {
        format!("1{}", self.currency)
    }
    /// The unit after those spent so far.
    pub fn next_one(&self) -> String {
        if self.currency.is_empty() { "次の広告費1".into() } else { format!("次の{}", self.one()) }
    }
    pub fn per_one(&self) -> String {
        if self.currency.is_empty() {
            "広告費1あたり".into()
        } else {
            format!("{}あたり", self.one())
        }
    }
    /// The step between dates.
    pub fn every(&self) -> &'static str {
        match self.dates.get(..2).map(|d| day(&d[1]) - day(&d[0])) {
            Some(1) => "日",
            Some(7) => "週",
            Some(28..=31) => "月",
            Some(90..=92) => "四半期",
            Some(365..=366) => "年",
            _ => "期",
        }
    }
    pub fn place(&self) -> String {
        match self.chosen_geos.len() {
            _ if self.columns.geo.is_none() => "全国".into(),
            0 => format!("{}地域", self.geos),
            n => format!("{}地域のうち{n}地域", self.geos),
        }
    }
    pub fn period(&self) -> String {
        match (self.dates.first(), self.dates.last()) {
            (Some(first), Some(last)) => format!("{}〜{}", date(first), date(last)),
            _ => String::new(),
        }
    }
    /// The CSV columns by name, for the page that a reader looks them up on.
    pub fn columns(&self) -> Vec<Vec<String>> {
        let c = &self.columns;
        let mut out = vec![vec![self.kpi(), c.kpi.clone()]];
        out.extend(c.revenue_per_kpi.iter().map(|r| vec!["KPI1件あたりの売上".into(), r.clone()]));
        let join = |parts: &[Option<&String>]| {
            parts.iter().flatten().map(|p| p.as_str()).collect::<Vec<_>>().join("、")
        };
        for x in &c.channels {
            let total = "広告費は合計だけを入力".to_string();
            let spend = x.spend.name().unwrap_or(&total);
            out.push(vec![self.name(&x.name), join(&[Some(&x.media), x.frequency.as_ref(), Some(spend)])]);
        }
        for x in &c.organic_media {
            let columns = join(&[Some(&x.media), x.frequency.as_ref()]);
            out.push(vec![format!("{}（費用なし）", self.name(&x.name)), columns]);
        }
        let treatments = c.non_media_treatments.iter();
        out.extend(treatments.map(|x| vec![format!("{}（施策）", self.name(x)), x.clone()]));
        out.extend(c.controls.iter().map(|x| vec![format!("{}（外部要因）", self.name(x)), x.clone()]));
        out.extend(c.population.iter().map(|p| vec!["人口".into(), p.clone()]));
        out
    }
}

fn with_unit(number: String, unit: &str) -> String {
    if number == "–" { number } else { number + unit }
}

fn range(s: &Stat, unit: &str) -> String {
    if !(s.ci_low.is_finite() && s.ci_high.is_finite()) {
        return "–".into();
    }
    let (by, name) = match s.ci_high.abs().max(s.ci_low.abs()) {
        1e8.. => (1e8, "億"),
        1e4.. => (1e4, "万"),
        _ => (1.0, ""),
    };
    let f = |x: f64| {
        let x = x / by;
        let digits = if by == 1e8 && x.abs() < 100.0 {
            100.0
        } else if x.abs() < 100.0 && by > 1.0 || x.abs() < 10.0 {
            10.0
        } else {
            1.0
        };
        commas((x * digits).round() / digits)
    };
    format!("{}〜{}{name}{unit}", f(s.ci_low), f(s.ci_high))
}

/// Three to four digits, in units of 10,000 or 100 million.
pub fn scaled(x: f64) -> String {
    let fixed = |x: f64, digits: usize| {
        let by = 10f64.powi(digits as i32);
        let text = commas((x * by).round() / by);
        // Keeps the zeros at the end.
        let have = text.split_once('.').map_or(0, |(_, d)| d.len());
        if digits > have {
            format!("{text}{}{}", if have == 0 { "." } else { "" }, "0".repeat(digits - have))
        } else {
            text
        }
    };
    match x.abs() {
        _ if !x.is_finite() => "–".into(),
        1e10.. => fixed(x / 1e8, 0) + "億",
        1e9.. => fixed(x / 1e8, 1) + "億",
        1e8.. => fixed(x / 1e8, 2) + "億",
        1e6.. => fixed(x / 1e4, 0) + "万",
        1e4.. => commas((x / 1e3).round() / 10.0) + "万",
        100.0.. => fixed(x, 0),
        10.0.. => fixed(x, 1),
        _ => commas((x * 100.0).round() / 100.0),
    }
}

/// `1,234.5`, with a minus as wide as a digit.
pub fn commas(x: f64) -> String {
    let text = x.abs().to_string();
    let (whole, rest) =
        text.split_once('.').map_or((text.as_str(), String::new()), |(w, r)| (w, format!(".{r}")));
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}{out}{rest}", if x < 0.0 { "−" } else { "" })
}

pub fn percent(x: f64, digits: usize) -> String {
    if x.is_finite() { format!("{:.digits$}%", x * 100.0).replace('-', "−") } else { "–".into() }
}

pub fn decimals(x: f64, digits: usize) -> String {
    if !x.is_finite() {
        return "–".into();
    }
    let text = format!("{x:.digits$}");
    match text.strip_prefix('-') {
        Some(zero) if !zero.contains(|c| ('1'..='9').contains(&c)) => zero.into(),
        Some(rest) => format!("−{rest}"),
        None => text,
    }
}

fn day(date: &str) -> i64 {
    day_number(date).unwrap_or_default()
}

/// `2021年1月25日`
pub fn date(iso: &str) -> String {
    let part = |r: std::ops::Range<usize>| iso.get(r).and_then(|p| p.parse::<u32>().ok()).unwrap_or_default();
    format!("{}年{}月{}日", part(0..4), part(5..7), part(8..10))
}

/// Where to put names of years, or of months if there are few years, below dates.
fn date_ticks(dates: &[String], x: impl Fn(usize) -> f64) -> Vec<(f64, String)> {
    let starts = |n: usize| -> Vec<usize> {
        (0..dates.len()).filter(|&i| i == 0 || dates[i][..n] != dates[i - 1][..n]).collect()
    };
    let (years, months) = (starts(4), starts(7));
    let by_year = years.len() > 2;
    let picked = if by_year { years } else { months };
    let mut out: Vec<(f64, String)> = vec![];
    for i in picked {
        let month: u32 = dates[i][5..7].parse().unwrap_or_default();
        let label = if by_year {
            format!("{}年", &dates[i][..4])
        } else {
            format!("{}年{month}月", &dates[i][..4])
        };
        // The first one may be close to the next.
        if by_year && out.len() == 1 && x(i) - out[0].0 < 56.0 {
            out.clear();
        }
        if out.last().is_none_or(|last| x(i) - last.0 >= text_width(&label, 13.0) + 12.0) {
            out.push((x(i), label));
        }
    }
    out
}

fn path(points: impl IntoIterator<Item = Point>) -> Vec<Point> {
    points.into_iter().map(|(x, y)| ((x * 10.0).round() / 10.0, (y * 10.0).round() / 10.0)).collect()
}

/// By page, so that the last one is not almost empty.
fn balanced<T>(items: &[T], most: usize) -> std::slice::Chunks<'_, T> {
    let n_pages = items.len().div_ceil(most).max(1);
    items.chunks(items.len().div_ceil(n_pages).max(1))
}

/// `label`, and which of several pages it is.
fn numbered(label: &str, i: usize, n: usize) -> String {
    let which = if n > 1 { format!("{}/{n}", i + 1) } else { String::new() };
    if label.is_empty() || which.is_empty() { format!("{label}{which}") } else { format!("{label} {which}") }
}

/// Makes room for the buttons of the views beside the titles.
fn finish(mut pages: Vec<Page>) -> Vec<Page> {
    let views: Vec<(&str, String)> = pages.iter().map(|p| (p.tab, p.view.clone())).collect();
    for page in &mut pages {
        let buttons: Vec<f64> =
            views.iter().filter(|v| v.0 == page.tab).map(|v| text_width(&v.1, 15.0) + 24.0).collect();
        let room = if buttons.len() > 1 { buttons.iter().sum::<f64>() + 12.0 } else { 0.0 };
        for item in &mut page.items {
            if let Item::Text(title @ Text { title: true, .. }) = item {
                title.w = RIGHT - LEFT - room;
                let wide = text_width(&title.text, title.size);
                if wide > title.w {
                    title.size = (title.size * title.w / wide).floor().max(18.0);
                }
            }
        }
    }
    pages
}

/// The outliers with the most geos on one date.
fn most_at_once(outliers: &[Outliers]) -> Option<(&Outliers, &str, usize)> {
    let peaks = outliers.iter().filter_map(|o| o.peak().map(|(date, n)| (o, date, n)));
    // Of equal ones the first.
    peaks.reduce(|best, x| if x.2 > best.2 { x } else { best })
}

/// At once in at least half of the geos.
fn everywhere<'a>(outliers: &'a [Outliers], w: &Words) -> Option<(&'a Outliers, &'a str, usize)> {
    most_at_once(outliers).filter(|(_, _, n)| w.geos > 2 && 2 * n >= w.geos)
}

fn outliers_title(outliers: &[Outliers], w: &Words) -> String {
    let n: usize = outliers.iter().map(Outliers::count).sum();
    if let Some((o, day, n)) = everywhere(outliers, w) {
        let name = fit(&w.variable(&o.variable, &o.kind), 1.0, 12.0);
        return format!("{name}の外れ値は、{}に{n}地域で同時に起きた", date(day));
    }
    match n {
        0 => "ふだんの動きから大きく離れた値はなかった".into(),
        n if w.geos == 1 => format!("外れ値が{n}件ある"),
        _ => format!("外れ値は、特定の{}に集中していない", w.every()),
    }
}

/// In place of figures without a mark in them.
fn no_outliers(e: &Explored, w: &Words) -> Table {
    let rows = vec![
        vec!["確かめた項目".into(), format!("{}項目", e.outliers.len())],
        vec!["外れ値".into(), "0件".into()],
        vec!["期間".into(), w.period()],
        vec!["データ点".into(), commas(e.n_data_points as f64)],
        vec!["推定する値".into(), commas(e.n_parameters as f64)],
    ];
    Table::new(LEFT, 136.0, &[("確認", 260.0, false), ("結果", 520.0, false)], rows)
        .size(16.0)
        .pages(52.0, 480.0)
        .swap_remove(0)
}

fn found<'a>(explored: &'a Explored, check: &str) -> Option<&'a Finding> {
    // A failure comes before what is only to look at.
    explored.findings.iter().find(|f| f.check == check)
}

/// What to look into before the fit, the most important first.
fn to_check(e: &Explored, w: &Words) -> Vec<(String, String)> {
    let fails = |check| found(e, check).is_some_and(|f| f.severity == "fail");
    let mut out: Vec<(String, String)> = vec![];
    let mut add = |head: String, body: String| out.push((head, body));
    if fails("kpi_variability") {
        add(format!("{}が一定", w.kpi()), "いつも同じ値なので、学習できない。列が合っているか。".into());
    }
    if fails("correlation") {
        add("ほぼ同じ動きの項目がある".into(), "1つにまとめるか、片方を外さないと学習できない。".into());
    }
    if fails("multicollinearity") {
        add(
            "ほかの項目で説明できてしまう項目がある".into(),
            "似た動きの項目を、まとめるか外す必要がある。".into(),
        );
    }
    if let Some((o, day, n)) = everywhere(&e.outliers, w) {
        let name = fit(&w.variable(&o.variable, &o.kind), 1.0, 12.0);
        let body =
            format!("{}に、{n}地域で同時に外れ値。計測の開始や、集計方法の変更がなかったか。", date(day));
        add(format!("{name}の外れ値"), body);
    }
    if found(e, "variability").is_some() {
        let body = "外れ値を除くと、いつも同じ値の地域がある。そこからは、効果を学べない。".into();
        add("動きのない項目がある".into(), body);
    }
    let n: usize = e.cost_per_unit.iter().map(|c| c.n_inconsistent).sum();
    if n > 0 {
        let body = format!("広告費と配信量の片方だけが0の{}がある。集計の漏れがないか。", w.every());
        add(format!("広告費と配信量の食い違い：{n}件"), body);
    }
    if let Some(kpi) = e.outliers.iter().find(|o| o.kind == "kpi" && o.count() > 0) {
        let body = format!("セール、欠品、計測の変更があった{}と重なっていないか。", w.every());
        let count =
            if w.geos > 1 { format!("{}地域", kpi.geos.len()) } else { format!("{}件", kpi.count()) };
        add(format!("{}：外れ値が{count}", w.kpi()), body);
    }
    if e.outliers.iter().any(|o| o.kind != "kpi" && o.count() > 0) {
        let body = "配信量などに、入力の誤りがないか。なければ、そのまま使ってよい。";
        add("ほかの項目の外れ値".into(), body.into());
    }
    let n: usize = e.cost_per_unit.iter().map(|c| c.n_outliers).sum();
    if n > 0 {
        add(format!("配信単価の外れ値：{n}件"), "請求の締めや、買い付け方法の変更がなかったか。".into());
    }
    let ratio = e.n_data_points as f64 / e.n_parameters.max(1) as f64;
    let few = if ratio < 5.0 {
        "少ないので、時間の区切りか項目を減らすことも考えたい。"
    } else {
        ""
    };
    add(
        "データの大きさ".into(),
        format!("推定する値1つにつき、{}個のデータがある。{few}", commas(ratio.round())),
    );
    out
}

/// Vertical lines and their labels.
fn grid(page: &mut Page, ticks: &[(f64, String)], y: f64, bottom: f64) {
    for (i, (x, label)) in ticks.iter().enumerate() {
        page.line(vec![(*x, y), (*x, bottom)], if i == 0 { Color::Ink } else { Color::Pale }, 1.0);
        page.add(text(x - 45.0, bottom + 4.0, 90.0, label).small().center());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(scaled(219_324_567.0), "2.19億");
        assert_eq!(scaled(130_000_000.0), "1.30億");
        assert_eq!(scaled(1_234_567_890.0), "12.3億");
        assert_eq!(scaled(98_541_445.0), "9,854万");
        assert_eq!(scaled(12_345.0), "1.2万");
        assert_eq!(scaled(142_345.0), "14.2万");
        assert_eq!(scaled(-600_000.0), "−60万");
        assert_eq!(scaled(-1234.4), "−1,234");
        assert_eq!(scaled(f64::NAN), "–");
        let s = Stat { mean: 0.0, ci_low: 44_007_213.0, ci_high: 181_704_399.0 };
        assert_eq!(range(&s, "円"), "0.44〜1.82億円");
        assert_eq!(date("2021-01-05"), "2021年1月5日");
    }
}
