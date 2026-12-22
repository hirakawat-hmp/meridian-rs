//! The report on the results of a model.

use std::f64::consts::PI;

use meridian::analysis::ChangingEffect;
use serde::Deserialize;
use serde_json::Value;

use super::{
    Explored, Stat, Words, balanced, commas, date, date_ticks, decimals, everywhere, finish, fit, grid,
    no_outliers, number, numbered, outliers_title, path, percent, to_check,
};
use crate::error::Result;
use crate::slide::{Chart, Color, LEFT, Page, RIGHT, Table, text, text_width, ticks};

#[derive(Deserialize)]
struct Paid {
    channel: String,
    #[serde(deserialize_with = "number")]
    spend: f64,
    #[serde(deserialize_with = "number")]
    pct_of_spend: f64,
    incremental_outcome: Stat,
    pct_of_contribution: Stat,
    roi: Stat,
    cpik: Stat,
    mroi: Option<Stat>,
    mcpik: Option<Stat>,
}

#[derive(Deserialize)]
struct Organic {
    channel: String,
    incremental_outcome: Stat,
    pct_of_contribution: Stat,
}

#[derive(Deserialize)]
struct Baseline {
    pct_of_contribution: Stat,
}

#[derive(Deserialize)]
struct Channels {
    /// The last is the total.
    paid: Vec<Paid>,
    organic: Vec<Organic>,
    /// Non-media treatments, against their baseline.
    treatments: Vec<Organic>,
    baseline: Baseline,
}

#[derive(Deserialize)]
struct Curve {
    channel: String,
    points: Vec<(Option<f64>, Stat)>,
}

#[derive(Deserialize)]
struct Curves {
    curves: Vec<Curve>,
}

#[derive(Deserialize)]
struct Day {
    time: String,
    #[serde(deserialize_with = "number")]
    actual: f64,
    expected: Stat,
}

#[derive(Deserialize)]
struct Gap {
    #[serde(deserialize_with = "number")]
    mape: f64,
    #[serde(deserialize_with = "number")]
    wmape: f64,
}

#[derive(Deserialize)]
struct Fit {
    geo: Gap,
}

#[derive(Deserialize)]
struct Holdout {
    train: Fit,
    test: Fit,
}

#[derive(Deserialize)]
struct Accuracy {
    national: Gap,
    holdout: Option<Holdout>,
}

#[derive(Deserialize)]
struct TimeSeries {
    accuracy: Accuracy,
    dates: Vec<Day>,
}

#[derive(Deserialize)]
struct ChannelCheck {
    channel: String,
    status: String,
}

#[derive(Deserialize)]
struct Check {
    check: String,
    status: String,
    value: Option<f64>,
    channels: Vec<ChannelCheck>,
}

#[derive(Deserialize)]
struct Health {
    checks: Vec<Check>,
}

#[derive(Deserialize)]
struct ModelHealth {
    model: String,
    health: Health,
}

#[derive(Deserialize)]
struct Models<T> {
    models: Vec<T>,
}

#[derive(Deserialize)]
struct FrequencyCurve {
    channel: String,
    points: Vec<(f64, Stat)>,
    current: f64,
    optimal: f64,
    at_optimal: Paid,
}

#[derive(Deserialize)]
struct Frequencies {
    channels: Vec<FrequencyCurve>,
}

#[derive(Deserialize)]
struct Split {
    channel: String,
    indirect: Stat,
    remaining: Stat,
    total: Stat,
}

#[derive(Deserialize)]
struct Mediator {
    name: String,
    paid: Vec<Paid>,
}

#[derive(Deserialize)]
struct Funnel {
    roi: Vec<Split>,
    mediator: Mediator,
}

#[derive(Deserialize)]
struct Budget {
    before: Vec<Paid>,
    after: Vec<Paid>,
    frequency: Vec<Option<f64>>,
}

#[derive(Deserialize)]
struct Asked {
    budget: Option<f64>,
    target_roi: Option<f64>,
    target_mroi: Option<f64>,
    /// How far each channel may fall and rise.
    max_change: Vec<(f64, f64)>,
    changing_effect: ChangingEffect,
    /// The first and the last one.
    dates: [String; 2],
}

impl Asked {
    /// The period, if it is not that of the report.
    fn period(&self, w: &Words) -> String {
        let [first, last] = &self.dates;
        if w.dates.first() == Some(first) && w.dates.last() == Some(last) {
            return String::new();
        }
        format!("対象は{}〜{}。", date(first), date(last))
    }
}

#[derive(Deserialize)]
struct Data {
    channels: Channels,
    response_curves: Curves,
    time_series: TimeSeries,
    health: Models<ModelHealth>,
    eda: Models<Explored>,
    frequency: Option<Frequencies>,
    full_funnel: Option<Funnel>,
    optimization: Option<Budget>,
    optimize: Option<Asked>,
    spec: Value,
    dataset: Value,
    sampling: Value,
    engine: String,
}

/// Above 1, the spend comes back.
#[derive(Clone, Copy, PartialEq)]
enum Verdict {
    Yes,
    Open,
    No,
}

fn verdict(roi: &Stat) -> Verdict {
    match roi {
        s if s.ci_low > 1.0 => Verdict::Yes,
        s if s.ci_high < 1.0 => Verdict::No,
        _ => Verdict::Open,
    }
}

impl Verdict {
    fn text(self) -> String {
        match self {
            Verdict::Yes => "回収できている",
            Verdict::Open => "言い切れない",
            Verdict::No => "回収できていない",
        }
        .into()
    }
}

impl Paid {
    /// The ROI, or the spend per unit of a KPI that is not revenue.
    fn rate(&self, w: &Words) -> Stat {
        if w.revenue { self.roi } else { self.cpik }
    }
    /// The same for the next unit of money.
    fn next(&self, w: &Words) -> Option<Stat> {
        if w.revenue { self.mroi } else { self.mcpik }
    }
}

pub fn pages(data: &Value, w: &Words) -> Result<Vec<Page>> {
    let d = Data::deserialize(data)?;
    let mut out = vec![summary(&d, w)];
    if let Some(e) = d.eda.models.first() {
        outliers(e, w, &mut out);
    }
    health(&d, w, &mut out);
    out.push(accuracy(&d, w));
    out.push(contributions(&d.channels, w));
    treatments(&d, w, &mut out);
    efficiency(&d.channels, w, &mut out);
    response(&d, w, &mut out);
    for (i, curve) in d.frequency.iter().flat_map(|f| f.channels.iter().enumerate()) {
        let n = d.frequency.as_ref().map_or(0, |f| f.channels.len());
        out.push(frequency(curve, numbered("", i, n), &d.channels, w));
    }
    if let Some(funnel) = &d.full_funnel {
        full_funnel(funnel, &d.channels, w, &mut out);
    }
    if let (Some(budget), Some(asked)) = (&d.optimization, &d.optimize) {
        let changes = d.spec["model"]["changepoints"].as_object().is_some_and(|c| !c.is_empty());
        optimization(budget, asked, changes, w, &mut out);
    }
    settings(&d, w, &mut out);
    Ok(finish(out))
}

/// A model with a failed check. Its results are not to be used as they are.
pub fn is_doubtful(data: &Value) -> bool {
    let models = data["health"]["models"].as_array().into_iter().flatten();
    models.flat_map(|m| m["health"]["checks"].as_array().into_iter().flatten()).any(|c| c["status"] == "fail")
}

/// Knots of the time effect, and whether there is one for each date.
fn sections(d: &Data) -> (usize, bool) {
    let n = d.eda.models[0].n_knots;
    (n, n > 1 && Some(n as u64) == d.dataset["summary"]["n_dates"].as_u64())
}

/// The channels among `raw` whose spend varies the reach alone, which has no saturation.
fn linear<'a>(raw: impl IntoIterator<Item = &'a str>, w: &Words) -> String {
    let has_frequency =
        |name: &&str| w.columns.channels.iter().any(|c| c.name == **name && c.frequency.is_some());
    let names: Vec<&str> = raw.into_iter().filter(has_frequency).collect();
    if names.is_empty() {
        return String::new();
    }
    format!("{}は、頻度を過去のままにして届く人数だけを増やす計算なので、伸びの鈍りが出ない。", w.who(names))
}

/// Runs of channels, from the largest mean, whose intervals hang together: only within one
/// can the order change.
fn ties(ranked: &[Stat]) -> Vec<std::ops::Range<usize>> {
    let mut out = vec![];
    let mut start = 0;
    for end in 1..=ranked.len() {
        let low = ranked[..end].iter().map(|s| s.ci_low).fold(f64::INFINITY, f64::min);
        if ranked[end..].iter().all(|s| s.ci_high <= low) {
            if end - start > 1 {
                out.push(start..end);
            }
            start = end;
        }
    }
    out
}

fn checks(d: &Data) -> impl Iterator<Item = &Check> {
    d.health.models.iter().flat_map(|m| &m.health.checks)
}

fn summary(d: &Data, w: &Words) -> Page {
    let Some((total, paid)) = d.channels.paid.split_last() else {
        return Page::new("要約", "", "有料のチャネルがない".into(), String::new());
    };
    let gain = &total.incremental_outcome;
    let failed: Vec<&Check> = checks(d).filter(|c| c.status == "fail").collect();
    let title = if failed.iter().any(|c| c.check == "convergence") {
        "学習が収束していないので、この結果はまだ使えない".into()
    } else if !failed.is_empty() {
        "モデルの確認に不合格があり、この結果はまだ使えない".into()
    } else if gain.ci_low > 0.0 {
        format!("広告費{}で、{}が{}増えた", w.money(total.spend), w.outcome(), w.amount(gain.mean))
    } else {
        format!("広告費{}で{}が増えたとは、言い切れない", w.money(total.spend), w.outcome())
    };
    let (mean, one) = (w.rate(total.rate(w).mean), w.per_one());
    let lead = if !failed.is_empty() {
        "先に「信頼性」のページを見て、学習し直す。下の値と見立ては、参考にとどめる。".into()
    } else if !w.revenue {
        let range = w.rate_range(&total.cpik);
        format!("{}1件あたりの広告費は、平均{mean}（{range}）。", w.outcome())
    } else {
        match verdict(&total.roi) {
            Verdict::Yes => format!(
                "{one}{mean}。推定の幅の下限でも{}で、全体では広告費を回収できた見込み。",
                w.rate(total.roi.ci_low)
            ),
            Verdict::No => format!(
                "{one}{mean}。推定の幅の上限でも{}で、全体では広告費を回収できていない見込み。",
                w.rate(total.roi.ci_high)
            ),
            Verdict::Open => format!(
                "{one}{mean}。推定の幅は{}で{}をまたぐので、全体で回収できたとは言い切れない。",
                w.rate_range(&total.roi),
                w.one()
            ),
        }
    };
    let mut page = Page::new("要約", "", title, lead);

    // The channels with the most spend, in their usual order.
    let mut shown: Vec<usize> = (0..paid.len()).collect();
    shown.sort_by(|a, b| paid[*b].spend.total_cmp(&paid[*a].spend));
    shown.truncate(5);
    shown.sort();
    let rows: Vec<&Paid> = std::iter::once(total).chain(shown.iter().map(|i| &paid[*i])).collect();
    let step = (440.0 / rows.len() as f64).min(110.0);
    let high = |p: &&Paid| p.incremental_outcome.ci_high.max(if w.revenue { p.spend } else { 0.0 });
    let max = rows.iter().map(high).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
    let x = |v: f64| 188.0 + 520.0 * v.max(0.0) / max;
    let marks: Vec<_> = ticks(max).iter().map(|t| (x(*t), w.tick(*t))).collect();
    let bottom = 150.0 + step * rows.len() as f64;
    grid(&mut page, &marks, 150.0, bottom);
    for (k, p) in rows.iter().enumerate() {
        let y = 150.0 + step * k as f64 + (step - 66.0) / 2.0;
        let name = if k == 0 {
            format!("{}チャネルの合計", paid.len())
        } else {
            w.short(&p.channel, 15.0, 134.0)
        };
        page.add(text(LEFT, y + 22.0, 136.0, name).bold());
        let spend = format!("広告費 {}", w.money(p.spend));
        let from = if w.revenue {
            page.rect(x(0.0), y, x(p.spend) - x(0.0), 14.0, Color::Ink);
            x(p.spend)
        } else {
            x(0.0)
        };
        page.add(text(from + 8.0, y - 3.0, 200.0, spend).small().color(Color::Ink));
        let s = &p.incremental_outcome;
        let (color, band) = if k == 0 { (Color::Red, Color::Pink) } else { (Color::Ink, Color::Pale) };
        page.band([x(s.ci_low), x(s.mean), x(s.ci_high)], y + 32.0, 28.0, color, band);
        let size = if k == 0 { 18.0 } else { 16.0 };
        page.add(text(x(s.ci_high) + 10.0, y + 33.0, 130.0, w.amount(s.mean)).size(size).bold().color(color));
    }
    page.add(text(860.0, 136.0, 372.0, "チャネルごとの見立て").size(18.0).bold());
    page.points(860.0, 172.0, 372.0, 114.0, &findings(paid, d, w));
    let n = checks(d).count();
    let open = checks(d).filter(|c| c.status == "review").count();
    let model = match (failed.len(), open) {
        (0, 0) => format!("モデルの確認{n}項目は、すべて基準内。"),
        (0, open) => format!("モデルの確認{n}項目のうち、{open}項目は確かめたい。"),
        (failed, _) => format!("モデルの確認{n}項目のうち、{failed}項目が不合格。"),
    };
    let rest = if paid.len() > 5 { "広告費の多い5チャネルを載せた。" } else { "" };
    page.note(format!("縦線は推定の平均、帯は90%の確率で値が入る範囲。{model}{rest}"));
    page
}

/// What the intervals allow to say about the channels, at most four points.
fn findings(paid: &[Paid], d: &Data, w: &Words) -> Vec<(String, String)> {
    let mut out = vec![];
    if w.revenue {
        for kind in [Verdict::Yes, Verdict::Open, Verdict::No] {
            let of_kind: Vec<&Paid> = paid.iter().filter(|p| verdict(&p.roi) == kind).collect();
            let who = w.who(of_kind.iter().map(|p| p.channel.as_str()));
            let one = w.one();
            let (head, body) = match (kind, &of_kind[..]) {
                (_, []) => continue,
                (Verdict::Yes, [p]) => (
                    format!("{who}は回収できている"),
                    format!("推定の幅の下限でも、{}{}。", w.per_one(), w.rate(p.roi.ci_low)),
                ),
                (Verdict::Yes, _) => (
                    format!("{who}は回収できている"),
                    format!("推定の幅の下限でも、{}{one}を上回る。", w.per_one()),
                ),
                (Verdict::Open, [p]) => (
                    format!("{who}は、まだ言い切れない"),
                    format!(
                        "平均は{}だが、幅は{}で{one}をまたぐ。",
                        w.rate(p.roi.mean),
                        w.rate_range(&p.roi)
                    ),
                ),
                (Verdict::Open, _) => {
                    (format!("{who}は、まだ言い切れない"), format!("推定の幅が{one}をまたぐ。"))
                }
                (Verdict::No, [p]) => (
                    format!("{who}は回収できていない"),
                    format!("推定の幅の上限でも、{}{}。", w.per_one(), w.rate(p.roi.ci_high)),
                ),
                (Verdict::No, _) => (
                    format!("{who}は回収できていない"),
                    format!("推定の幅の上限でも、{}{one}を下回る。", w.per_one()),
                ),
            };
            out.push((head, body));
        }
    } else {
        let by_cost = |p: &&Paid| p.cpik.mean.is_finite();
        let order = |a: &&Paid, b: &&Paid| a.cpik.mean.total_cmp(&b.cpik.mean);
        let (low, high) =
            (paid.iter().filter(by_cost).min_by(order), paid.iter().filter(by_cost).max_by(order));
        for (p, what) in [(low, "低い"), (high, "高い")] {
            if let Some(p) = p.filter(|_| paid.len() > 1) {
                let head = format!("1件の費用が最も{what}のは{}", w.who([p.channel.as_str()]));
                out.push((head, format!("平均で{}。", w.rate_and_range(&p.cpik))));
            }
        }
    }
    if let (Some(budget), Some(asked)) = (&d.optimization, &d.optimize)
        && let (Some(before), Some(after)) = (budget.before.last(), budget.after.last())
    {
        let gain = after.incremental_outcome.mean - before.incremental_outcome.mean;
        if gain > 0.0 {
            let (spend, period) = (w.money(after.spend), asked.period(w));
            let body = format!("広告費{spend}の場合。{period}「予算配分」のページに載せた。");
            out.push((format!("配分を変えると約{}増える見込み", w.amount(gain)), body));
        }
    }
    out
}

/// A note for pages that the choice of geos does not change. Empty without one.
fn about_all_geos(w: &Words) -> String {
    if w.chosen_geos.is_empty() {
        return String::new();
    }
    format!("この確認は、全{}地域が対象。", w.geos)
}

fn outliers(e: &Explored, w: &Words, out: &mut Vec<Page>) {
    let every = w.every();
    let title = outliers_title(&e.outliers, w);
    let checks = to_check(e, w);
    let national = w.geos == 1;
    let about = about_all_geos(w);
    let lead = if national {
        format!("学習の前に行った確認。ふだんの動きから大きく離れた{every}の数を、項目ごとに数えた。")
    } else {
        format!("学習の前に行った確認。色のついた地域に、ふだんの動きから大きく離れた{every}がある。")
    };
    if e.outliers.iter().all(|o| o.count() == 0) {
        let lead = "学習の前に行った確認。ふだんの動きから大きく離れた値を、項目ごとに探した。".into();
        let mut page = Page::new("データ", "", title, lead);
        page.add(no_outliers(e, w));
        page.add(text(976.0, 136.0, 256.0, "確かめること").size(18.0).bold());
        page.points(976.0, 172.0, 256.0, 152.0, &checks[..checks.len().min(3)]);
        page.note(about);
        out.push(page);
        return;
    }
    // That of the title.
    let named = everywhere(&e.outliers, w).map(|(o, ..)| (&o.variable, &o.kind));
    let n_pages = e.outliers.len().div_ceil(12);
    for (k, part) in balanced(&e.outliers, 12).enumerate() {
        let mut page = Page::new("データ", numbered("", k, n_pages), title.clone(), lead.clone());
        if national {
            let row = |o: &super::Outliers| {
                let first = o.peak().map_or("–".into(), |p| super::date(p.0));
                vec![w.variable(&o.variable, &o.kind), format!("{}件", o.count()), first]
            };
            let columns = [("項目", 400.0, false), ("外れ値", 140.0, true), ("最初の日付", 240.0, true)];
            let table = Table::new(LEFT, 136.0, &columns, part.iter().map(row).collect()).size(16.0);
            page.add(table.pages(46.0, 490.0).swap_remove(0));
        } else {
            let step = (340.0 / part.len() as f64).min(46.0);
            let cell = 660.0 / w.geos as f64;
            let gap = if cell > 8.0 { 2.0 } else { 0.0 };
            // Numbers above the columns, as many as there is room for.
            let every_n =
                [1, 5, 10, 50, 100, 500].into_iter().find(|n| cell * *n as f64 >= 26.0).unwrap_or(1000);
            for g in (0..w.geos).filter(|g| (g + 1) % every_n == 0 || (*g == 0 && every_n < 20)) {
                let center = 196.0 + cell * (g as f64 + 0.5);
                page.add(text(center - 20.0, 148.0, 40.0, (g + 1).to_string()).small().center());
            }
            for (i, o) in part.iter().enumerate() {
                let y = 176.0 + step * i as f64;
                let name = fit(&w.variable(&o.variable, &o.kind), 15.0, 140.0);
                page.add(text(LEFT, y + step / 2.0 - 11.0, 144.0, name).bold());
                let red = named == Some((&o.variable, &o.kind));
                page.rect(196.0, y + 1.0, 660.0 - gap, step - 2.0, Color::Face);
                for g in &o.geos {
                    let color = if red { Color::Red } else { Color::Ink };
                    page.rect(196.0 + cell * *g as f64, y + 1.0, cell - gap, step - 2.0, color);
                }
                let count = text(866.0, y + step / 2.0 - 11.0, 86.0, format!("{}地域", o.geos.len())).bold();
                page.add(if red { count.color(Color::Red) } else { count });
            }
            let below = 176.0 + step * part.len() as f64 + 4.0;
            page.add(text(196.0, below, 660.0, format!("地域番号（1〜{}）", w.geos)).small());
            let n = commas(e.n_data_points as f64);
            let sizes = vec![vec![w.period(), n, commas(e.n_parameters as f64)]];
            let columns = [("期間", 360.0, false), ("データ点", 150.0, false), ("推定する値", 150.0, false)];
            page.add(Table { row_height: 36.0, ..Table::new(196.0, 560.0, &columns, sizes).size(16.0) });
            page.note(format!("{about}地域番号は、データの並び順。"));
        }
        page.add(text(976.0, 136.0, 256.0, "確かめること").size(18.0).bold());
        page.points(976.0, 172.0, 256.0, 152.0, &checks[..checks.len().min(3)]);
        out.push(page);
    }
}

fn health(d: &Data, w: &Words, out: &mut Vec<Page>) {
    let bad = |m: &ModelHealth| m.health.checks.iter().filter(|c| c.status != "pass").count();
    for (i, m) in d.health.models.iter().enumerate() {
        // That of the mediator is a remark, unless something is wrong with it.
        if i > 0 && bad(m) == 0 {
            continue;
        }
        let n = m.health.checks.len();
        let failed = m.health.checks.iter().filter(|c| c.status == "fail").count();
        let title = match (failed, bad(m)) {
            (0, 0) => format!("モデルの確認{n}項目は、すべて基準内"),
            (0, open) => format!("不合格はないが、{open}項目は確かめたい"),
            (failed, _) => format!("モデルの確認で、{failed}項目が不合格"),
        };
        let lead = if failed > 0 {
            "不合格の項目があるうちは、結果を判断に使わない。設定かデータを見直して、学習し直す。"
        } else {
            "基準を満たすことは、答えが正しいことの証明ではない。モデルに入れていない要因がないかは、あわせて確かめる。"
        };
        let view = if i == 0 {
            "確認の結果".into()
        } else {
            format!("{}の確認", w.short(&m.model, 1.0, 6.0))
        };
        let mut page = Page::new("信頼性", view, title, lead.into());
        let mut checks: Vec<&Check> = m.health.checks.iter().collect();
        checks.sort_by_key(|c| match c.status.as_str() {
            "fail" => 0,
            "review" => 1,
            _ => 2,
        });
        let spec = if i == 0 { &d.spec["model"] } else { &d.spec["full_funnel"]["model"] };
        let rows = checks.iter().map(|c| check_row(c, spec, w)).collect();
        let columns = [
            ("確認", 160.0, false),
            ("判定", 100.0, false),
            ("結果", 280.0, false),
            ("基準", 200.0, false),
            ("分かること", 444.0, false),
        ];
        let table = Table::new(LEFT, 136.0, &columns, rows).size(15.0).red(failed);
        page.add(table.pages(52.0, 500.0).swap_remove(0));
        let mut note = about_all_geos(w);
        if let Some(other) = d.health.models.get(1).filter(|m| i == 0 && bad(m) == 0) {
            let n = other.health.checks.len();
            note += &format!(
                "{}のモデルの結果。{}のモデル（「フルファネル」で使用）も、{n}項目すべてが基準内。",
                w.outcome(),
                w.name(&other.model)
            );
        }
        page.note(note);
        out.push(page);
    }
}

fn check_row(c: &Check, spec: &Value, w: &Words) -> Vec<String> {
    let value = |f: fn(f64) -> String| c.value.map_or("計算できない".into(), f);
    let (name, result, limit, meaning) = match c.check.as_str() {
        "convergence" => (
            "収束",
            value(|v| format!("R-hatの最大 {}", decimals(v, 2))),
            "1.2未満",
            "学習を繰り返しても、同じ答えになるか",
        ),
        "baseline" if spec["positive_total_baseline"] == true => {
            ("ベースライン", "合計が負にならない設定".into(), "–", "設定で防いでいるので、確認にはならない")
        }
        "baseline" => (
            "ベースライン",
            value(|v| format!("負になる確率 {}", percent(v, 0))),
            "20%未満",
            "広告がないときの成果が、負になっていないか",
        ),
        "posterior_predictive" => (
            "事後予測",
            value(|v| format!("p値 {}", decimals(v, 3))),
            "0.05以上",
            "成果の合計を再現できているか",
        ),
        "goodness_of_fit" if !spec["holdout"].is_null() => (
            "当てはまり",
            value(|v| format!("R²の最小 {}", decimals(v, 2))),
            "0より大きい",
            "学習に使ったデータと外したデータの、両方に合うか",
        ),
        "goodness_of_fit" => (
            "当てはまり",
            value(|v| format!("R² {}", decimals(v, 2))),
            "0より大きい",
            "時期ごとの動きを説明できているか",
        ),
        "prior_posterior_shift" => {
            ("ROIの学習", String::new(), "事前分布から動いた", "想定ではなく、データから学べているか")
        }
        "roi_consistency" => (
            "想定との整合",
            String::new(),
            "事前分布の端にない",
            "事前に置いたROIの想定と、かけ離れていないか",
        ),
        "implausible_roi" => {
            ("ROIの妥当性", String::new(), "極端でない", "広告費の割に、大きすぎたり小さすぎたりしないか")
        }
        "high_variance" => {
            ("ROIの幅", String::new(), "広すぎない", "広告費の大きいチャネルの幅が、広すぎないか")
        }
        "potential_bias" if c.channels.is_empty() => (
            "偏りの恐れ",
            "外部要因が1つもない".into(),
            "要因が入っている",
            "需要などの要因が抜けると、ROIが偏ることがある",
        ),
        "potential_bias" => {
            ("偏りの恐れ", String::new(), "要因が入っている", "配信量と動きの似た外部要因が、モデルにあるか")
        }
        other => (other, String::new(), "", ""),
    };
    let result = if result.is_empty() {
        let bad: Vec<&str> =
            c.channels.iter().filter(|c| c.status != "pass").map(|c| c.channel.as_str()).collect();
        if bad.is_empty() {
            "基準外のチャネルはない".into()
        } else {
            format!("基準外：{}", w.who(bad))
        }
    } else {
        result
    };
    let status = match c.status.as_str() {
        "pass" => "基準内",
        "review" => "要確認",
        _ => "不合格",
    };
    vec![name.into(), status.into(), result, limit.into(), meaning.into()]
}

fn accuracy(d: &Data, w: &Words) -> Page {
    let series = &d.time_series;
    let days = &series.dates;
    let every = w.every();
    // The period of the report may have only one of the two kinds of data.
    let holdout = series.accuracy.holdout.as_ref().map(|h| (h.test.geo.wmape, h.train.geo.wmape));
    let holdout = holdout.filter(|(test, train)| test.is_finite() && train.is_finite());
    let title = match holdout {
        Some((test, train)) => format!(
            "学習から外したデータでのずれは{}、使ったデータでは{}",
            percent(test, 1),
            percent(train, 1)
        ),
        None => format!("推定と実績のずれは、{every}の平均で{}", percent(series.accuracy.national.mape, 1)),
    };
    let max = days.iter().map(|d| d.actual.max(d.expected.mean)).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
    let (by, unit) = match max {
        1e10.. => (1e8, "億"),
        1e6.. => (1e4, "万"),
        _ => (1.0, ""),
    };
    let unit = format!("{unit}{}", if w.revenue { w.currency.as_str() } else { "" });
    let lead = if unit.is_empty() { String::new() } else { format!("（{unit}）") };
    let lead = format!("{every}ごとの{}{lead}。灰色の太い線が実績、朱がモデルの推定。", w.outcome());
    let mut page = Page::new("信頼性", "推定と実績", title, lead);
    let start = page.items.len();
    let marks = ticks(max);
    let top = max.max(*marks.last().unwrap_or(&max));
    let x = |i: usize| 96.0 + 1030.0 * i as f64 / (days.len().max(2) - 1) as f64;
    let y = |v: f64| 600.0 - 450.0 * v.max(0.0) / top;
    for t in &marks {
        page.line(
            vec![(96.0, y(*t)), (1126.0, y(*t))],
            if *t == 0.0 { Color::Ink } else { Color::Pale },
            1.0,
        );
        page.add(text(8.0, y(*t) - 10.0, 80.0, commas((t / by * 10.0).round() / 10.0)).small().right());
    }
    let dates: Vec<String> = days.iter().map(|d| d.time.clone()).collect();
    for (x, label) in date_ticks(&dates, x) {
        page.line(vec![(x, 600.0), (x, 608.0)], Color::Ink, 1.0);
        page.add(text(x, 610.0, 90.0, label).small());
    }
    let line = |of: fn(&Day) -> f64| path(days.iter().enumerate().map(|(i, d)| (x(i), y(of(d)))));
    // The two may be almost the same.
    page.line(line(|d| d.actual), Color::Mid, 5.0);
    page.line(line(|d| d.expected.mean), Color::Red, 1.75);
    let values = |of: fn(&Day) -> f64| days.iter().map(|d| (of(d) / by * 100.0).round() / 100.0).collect();
    let label = |name: &str| if unit.is_empty() { name.to_string() } else { format!("{name}（{unit}）") };
    page.chart = (days.len() > 1).then(|| Chart {
        items: start..page.items.len(),
        place: [36.0, 136.0, 1100.0, 500.0],
        name: format!("{every}ごとの{}", w.outcome()),
        dates,
        series: vec![
            (label("実績"), Color::Mid, 5.0, values(|d| d.actual)),
            (label("モデル"), Color::Red, 1.75, values(|d| d.expected.mean)),
        ],
        max: top / by,
        step: marks.get(1).map_or(top, |t| *t) / by,
    });
    if let Some(last) = days.last() {
        let (actual, model) = (y(last.actual), y(last.expected.mean));
        // Side by side, the higher one on top.
        let (up, down) = if actual <= model { (-24.0, 2.0) } else { (2.0, -24.0) };
        page.add(text(1138.0, actual.min(model + 24.0) + up, 94.0, "実績").bold().color(Color::Sub));
        page.add(text(1138.0, model.min(actual + 24.0) + down, 94.0, "モデル").bold().color(Color::Red));
    }
    let loose = if holdout.is_some() {
        let each = if w.geos > 1 { format!("地域と{every}") } else { every.to_string() };
        format!("ずれは、{each}ごとの差の合計を、実績の合計で割った値。")
    } else if sections(d).1 {
        format!(
            "時間の区切りが{every}ごとにあるので、全国の合計は合いやすい。ずれの小ささは、予測の正しさを示さない。"
        )
    } else {
        String::new()
    };
    page.note(format!("{loose}線はモデルの推定の平均。90%区間は平均的な水準についての幅で、{every}ごとの偶然のばらつきを含まないため、描いていない。"));
    page
}

fn contributions(c: &Channels, w: &Words) -> Page {
    let Some((total, paid)) = c.paid.split_last() else {
        return Page::new("内訳", "", "有料のチャネルがない".into(), String::new());
    };
    let (base, ads) = (c.baseline.pct_of_contribution, total.pct_of_contribution);
    let sum = |rows: &[Organic]| rows.iter().map(|o| o.pct_of_contribution.mean).sum::<f64>();
    let (organic, treated) = (sum(&c.organic), sum(&c.treatments));
    let has_treatments = !c.treatments.is_empty();
    let share = |s: &Stat| format!("{:.0}〜{:.0}%", s.ci_low, s.ci_high).replace('-', "−");
    let title = if base.ci_low < 0.0 {
        "ベースラインが負の可能性があり、内訳は参考にとどめる".into()
    } else {
        let without = if has_treatments { "広告や施策" } else { "広告" };
        format!("{}の{:.0}%は、{without}がなくても生まれていた", w.outcome(), base.mean)
    };
    let lead =
        format!("推定の幅は{}。広告が積み上げたのは{:.0}%（{}）。", share(&base), ads.mean, share(&ads));
    let mut page = Page::new("内訳", if has_treatments { "全体" } else { "" }, title, lead);
    let parts = [base.mean.max(0.0), organic.max(0.0), treated.max(0.0), ads.mean.max(0.0)];
    let sum: f64 = parts.iter().sum::<f64>().max(f64::MIN_POSITIVE);
    let width = parts.map(|p| 1184.0 * p / sum);
    let cut_at = RIGHT - width[3];
    let treated_at = cut_at - width[2];
    page.rect(LEFT, 176.0, width[0], 84.0, Color::Pale);
    page.rect(LEFT + width[0], 176.0, width[1], 84.0, Color::Band);
    page.rect(treated_at, 176.0, width[2], 84.0, Color::Face);
    page.rect(cut_at, 176.0, width[3], 84.0, Color::Red);
    // Beside its part if there is no room in it.
    let names = [
        (format!("ベースライン {:.0}%", base.mean), LEFT, width[0]),
        (format!("費用のない媒体 {organic:.0}%"), LEFT + width[0], width[1]),
        (format!("施策 {treated:.0}%"), treated_at, width[2]),
        (format!("広告 {:.0}%", ads.mean), cut_at, width[3]),
    ];
    // From the right, where the small parts are, so that none is pushed off the page.
    let mut above_from = RIGHT;
    for (i, (label, x, room)) in names.into_iter().enumerate().rev() {
        if parts[i] == 0.0 {
            continue;
        }
        let wide = text_width(&label, 16.0);
        let color = if i == 3 { Color::Paper } else { Color::Ink };
        if wide + 24.0 <= room {
            page.add(text(x + 12.0, 206.0, room - 12.0, label).size(16.0).bold().color(color));
        } else {
            let x = x.min(above_from - wide - 4.0);
            above_from = x - 12.0;
            page.add(text(x, 146.0, wide + 4.0, label).size(16.0).bold());
        }
    }
    page.shape(vec![(cut_at, 262.0), (RIGHT, 262.0), (RIGHT, 356.0), (LEFT, 356.0)], Color::Panel, 1.0);
    let label = format!("広告が生んだ{} {}", w.outcome(), w.amount(total.incremental_outcome.mean));
    page.add(text(700.0, 322.0, 518.0, label).size(16.0).bold().right());

    // The largest ones, as long as there is room to name them. The rest is one part.
    let mut order: Vec<&Paid> = paid.iter().filter(|p| p.incremental_outcome.mean > 0.0).collect();
    order.sort_by(|a, b| b.incremental_outcome.mean.total_cmp(&a.incremental_outcome.mean));
    let sum: f64 = order.iter().map(|p| p.incremental_outcome.mean).sum::<f64>().max(f64::MIN_POSITIVE);
    let room = |p: &&&Paid| 1184.0 * p.incremental_outcome.mean / sum >= 170.0;
    let n = order.iter().take_while(room).count().min(5);
    let colors = [
        (Color::Red, Color::Paper),
        (Color::Rose, Color::Ink),
        (Color::Pink, Color::Ink),
        (Color::Band, Color::Ink),
        (Color::Pale, Color::Ink),
    ];
    let mut x = LEFT;
    for (p, (color, ink)) in order[..n].iter().zip(colors) {
        let s = &p.incremental_outcome;
        let wide = 1184.0 * s.mean / sum;
        page.rect(x, 358.0, wide - 2.0, 84.0, color);
        page.add(
            text(x + 14.0, 386.0, wide - 20.0, w.short(&p.channel, 18.0, wide - 24.0))
                .size(18.0)
                .bold()
                .color(ink),
        );
        page.add(text(x, 456.0, wide - 8.0, w.amount(s.mean)).size(26.0).bold());
        page.add(
            text(x, 498.0, wide - 8.0, fit(&w.amount_range(s), 14.0, wide - 8.0))
                .size(14.0)
                .color(Color::Sub),
        );
        let part = format!("全体の{:.1}%", p.pct_of_contribution.mean);
        page.add(text(x, 522.0, wide - 8.0, part).size(14.0).color(Color::Sub));
        x += wide;
    }
    let rest: f64 = order[n..].iter().map(|p| p.incremental_outcome.mean).sum();
    if rest > 0.0 {
        page.rect(x, 358.0, RIGHT - x, 84.0, Color::Face);
        let who = match order[n..] {
            [p] => w.short(&p.channel, 15.0, 200.0),
            _ => format!("ほか{}チャネル", order.len() - n),
        };
        let label = format!("{who} {}", w.amount(rest));
        let wide = text_width(&label, 15.0) + 4.0;
        if x + wide + 14.0 < RIGHT {
            page.add(text(x + 14.0, 388.0, wide, label).bold());
        } else {
            page.add(text(RIGHT - wide, 556.0, wide, label).bold().right());
        }
    }
    let ranked: Vec<Stat> = order.iter().map(|p| p.incremental_outcome).collect();
    let tied: Vec<String> = ties(&ranked)
        .into_iter()
        .filter(|t| t.start < n)
        .map(|t| {
            if t.len() == order.len() {
                return "どのチャネルも、推定の幅がほかと重なるので、順位は入れ替わる可能性がある。".into();
            }
            let who = w.who(order[t].iter().map(|p| p.channel.as_str()));
            format!("{who}は、推定の幅が重なるので、その中の順位は入れ替わる可能性がある。")
        })
        .collect();
    let overlap = tied.concat();
    let free = match &c.organic[..] {
        [] => String::new(),
        [o] => format!(
            "費用のない媒体は{}で、{}（{}）。",
            w.name(&o.channel),
            w.amount(o.incremental_outcome.mean),
            w.amount_range(&o.incremental_outcome)
        ),
        all => format!("費用のない媒体は{}つの合計。", all.len()),
    };
    let minus = if treated < 0.0 {
        format!("施策は、合わせて{}を{:.1}%減らしたので、帯に入れていない。", w.outcome(), -treated)
    } else {
        String::new()
    };
    page.note(format!("{overlap}{free}{minus}幅は90%区間。"));
    page
}

/// What the advertiser did besides media, such as price or promotions.
fn treatments(d: &Data, w: &Words, out: &mut Vec<Page>) {
    let all = &d.channels.treatments;
    if all.is_empty() {
        return;
    }
    let of = |test: fn(&Stat) -> bool| -> Vec<&str> {
        all.iter().filter(|t| test(&t.incremental_outcome)).map(|t| t.channel.as_str()).collect()
    };
    let who = |names: &[&str]| match names.len() {
        0..=2 => w.who(names.iter().copied()),
        n => format!("{n}つの施策"),
    };
    let (up, down) = (of(|s| s.ci_low > 0.0), of(|s| s.ci_high < 0.0));
    let outcome = w.outcome();
    let title = match (&up[..], &down[..]) {
        ([], []) => format!("施策が{outcome}を動かしたとは、まだ言い切れない"),
        (up, []) => format!("{}は、{outcome}を増やしていた", who(up)),
        ([], down) => format!("{}は、{outcome}を減らしていた", who(down)),
        (up, down) => format!("{}は{outcome}を増やし、{}は減らしていた", who(up), who(down)),
    };
    let share = |x: f64| format!("{x:.1}%").replace('-', "−");
    let row = |t: &Organic| {
        let (s, part) = (&t.incremental_outcome, &t.pct_of_contribution);
        let baseline = &d.spec["model"]["treatment_baselines"][&t.channel];
        let baseline = match baseline["value"].as_f64() {
            Some(v) => format!("{v}"),
            None if baseline == "max" => "データの最大値".into(),
            None => "データの最小値".into(),
        };
        let verdict = match s {
            s if s.ci_low > 0.0 => "増やした",
            s if s.ci_high < 0.0 => "減らした",
            _ => "言い切れない",
        };
        vec![
            w.name(&t.channel),
            baseline,
            w.amount(s.mean),
            w.amount_range(s),
            share(part.mean),
            verdict.into(),
        ]
    };
    let columns = [
        ("施策", 260.0, false),
        ("基準", 190.0, false),
        ("増減の平均", 190.0, true),
        ("推定の幅", 230.0, true),
        ("全体に占める割合", 164.0, true),
        ("見立て", 150.0, true),
    ];
    let tables =
        Table::new(LEFT, 136.0, &columns, all.iter().map(row).collect()).size(16.0).pages(56.0, 480.0);
    let n = tables.len();
    for (k, table) in tables.into_iter().enumerate() {
        let lead = format!("値が「基準」のままだったときと比べた、{outcome}の増減。");
        let mut page = Page::new("内訳", numbered("施策", k, n), title.clone(), lead);
        page.add(table);
        page.note("幅は90%区間。幅が0をまたぐ施策は、増やしたとも減らしたとも言い切れない。基準がまれな値だと、増減は大きく出る。");
        out.push(page);
    }
}

fn efficiency(c: &Channels, w: &Words, out: &mut Vec<Page>) {
    let Some((total, paid)) = c.paid.split_last() else { return };
    let one = w.one();
    // Whom the title is about.
    let mut named: Vec<&str> = vec![];
    let (title, lead) = if w.revenue {
        let of = |test: fn(&Stat) -> bool| -> Vec<&Paid> {
            paid.iter().filter(|p| p.mroi.as_ref().is_some_and(test)).collect()
        };
        let (low, high) = (of(|s| s.ci_high < 1.0), of(|s| s.ci_low > 1.0));
        let next = format!("{}が生む{}（mROI）", w.next_one(), w.outcome());
        let about = |ps: &[&Paid], edge: fn(&Stat) -> f64, side: &str, end: &str| match ps {
            [p] => p.mroi.map_or(String::new(), |s| {
                format!("{next}は平均{}で、推定の幅の{side}でも{}。", w.rate(s.mean), w.rate(edge(&s)))
            }),
            _ => format!("{next}が、推定の幅の{side}でも{one}{end}。"),
        };
        if !low.is_empty() {
            named = low.iter().map(|p| p.channel.as_str()).collect();
            (
                format!("{}は、これ以上増やしても元が取れない見込み", w.who(named.iter().copied())),
                about(&low, |s| s.ci_high, "上限", "に届かない"),
            )
        } else if !high.is_empty() {
            named = high.iter().map(|p| p.channel.as_str()).collect();
            (
                format!("{}は、増やしても元が取れる見込み", w.who(named.iter().copied())),
                about(&high, |s| s.ci_low, "下限", "を上回る"),
            )
        } else {
            (
                format!("{}で元が取れるかは、まだ言い切れない", w.next_one()),
                format!("{next}の推定の幅が、どのチャネルも{one}をまたぐ。"),
            )
        }
    } else {
        let mut order: Vec<&Paid> = paid.iter().filter(|p| p.cpik.mean.is_finite()).collect();
        order.sort_by(|a, b| a.cpik.mean.total_cmp(&b.cpik.mean));
        named = order.first().map(|p| p.channel.as_str()).into_iter().collect();
        let who = w.who(named.iter().copied());
        let title = match &order[..] {
            [a, rest @ ..] if rest.iter().all(|b| a.cpik.ci_high < b.cpik.ci_low) => {
                format!("{}1件の費用は、{who}が最も低い", w.outcome())
            }
            [] => "1件あたりの費用は計算できない".into(),
            _ => format!("平均では{who}が安いが、差は言い切れない"),
        };
        (title, format!("{}1件あたりの広告費。左にあるほど効率がよい。", w.outcome()))
    };
    let stats = || paid.iter().flat_map(|p| [Some(p.rate(w)), p.next(w)]).flatten();
    let (high, mean) = stats().fold((0.0f64, 0.0f64), |(h, m), s| (h.max(s.ci_high), m.max(s.mean)));
    // A single wide interval must not hide the others.
    let max = high.min(4.0 * mean).max(f64::MIN_POSITIVE);
    let x = |v: f64| 300.0 + 800.0 * v.clamp(0.0, max) / max;
    let n_pages = paid.len().div_ceil(4);
    for (k, part) in balanced(paid, 4).enumerate() {
        let mut page = Page::new("効率", numbered("図", k, n_pages), title.clone(), lead.clone());
        let step = (440.0 / part.len() as f64).min(138.0);
        let bottom = 160.0 + step * part.len() as f64;
        let marks: Vec<_> = ticks(max).iter().map(|t| (x(*t), w.rate_tick(*t))).collect();
        grid(&mut page, &marks, 150.0, bottom);
        if w.revenue && max > 1.0 {
            page.line(vec![(x(1.0), 140.0), (x(1.0), bottom)], Color::Ink, 2.0);
            page.add(
                text(x(1.0) + 8.0, 130.0, 300.0, format!("{one}：使った分だけ戻る"))
                    .small()
                    .color(Color::Ink)
                    .bold(),
            );
        }
        for (k, p) in part.iter().enumerate() {
            let y = 160.0 + step * k as f64;
            if k > 0 {
                page.line(vec![(LEFT, y), (RIGHT, y)], Color::Pale, 1.0);
            }
            let y = y + (step - 78.0) / 2.0;
            let red = named.contains(&p.channel.as_str());
            page.add(text(LEFT, y + 27.0, 140.0, w.short(&p.channel, 17.0, 140.0)).size(17.0).bold());
            let next = if w.revenue { w.next_one() } else { "次の1件".into() };
            for (i, s) in [Some(p.rate(w)), p.next(w)].into_iter().enumerate() {
                let y = y + 50.0 * i as f64;
                let (color, band) = match (i, red) {
                    (0, _) => (Color::Mid, Color::Face),
                    (_, true) => (Color::Red, Color::Pink),
                    _ => (Color::Ink, Color::Band),
                };
                let label = if i == 0 {
                    text(176.0, y + 3.0, 116.0, "これまでの平均").small()
                } else {
                    text(176.0, y + 3.0, 116.0, &next).small().color(Color::Ink).bold()
                };
                page.add(label.right());
                let Some(s) = s.filter(|s| s.mean.is_finite()) else {
                    page.add(text(308.0, y, 200.0, "計算できない").small());
                    continue;
                };
                page.band([x(s.ci_low), x(s.mean), x(s.ci_high)], y, 26.0, color, band);
                let beyond = if s.ci_high > max { "→" } else { "" };
                let ink = if i == 0 { Color::Sub } else { color };
                page.add(
                    text(x(s.ci_high) + 10.0, y - 1.0, 122.0, format!("{beyond}{}", w.rate(s.mean)))
                        .size(18.0)
                        .bold()
                        .color(ink),
                );
            }
        }
        let beyond = if high > max { "→は、帯が図の外まで続くことを示す。" } else { "" };
        page.note(format!(
            "縦線は推定の平均、帯は90%区間。予算を増やすか減らすかは「{}」で決める。{}{beyond}",
            if w.revenue { w.next_one() } else { "次の1件".into() },
            linear(part.iter().map(|p| p.channel.as_str()), w)
        ));
        out.push(page);
    }

    let of = |kind| {
        paid.iter().filter(|p| verdict(&p.roi) == kind).map(|p| p.channel.as_str()).collect::<Vec<_>>()
    };
    let (yes, no) = (of(Verdict::Yes), of(Verdict::No));
    let (title, lead) = if w.revenue {
        let title = match (yes.len(), no.len()) {
            (n, _) if n == paid.len() => "どのチャネルも、広告費を回収できている".into(),
            (_, n) if n == paid.len() => "どのチャネルも、広告費を回収できていない".into(),
            (0, _) => "広告費を回収できたと言い切れるチャネルはない".into(),
            _ => format!("回収できたと言えるのは、{}", w.who(yes)),
        };
        (
            title,
            format!(
                "推定の幅の下限が{one}を超えれば「回収できている」、幅が{one}をまたげば「言い切れない」とした。"
            ),
        )
    } else {
        (
            "チャネルごとの費用と効率".into(),
            format!("{}1件あたりの広告費を、これまでの平均と、次の1件で比べる。", w.outcome()),
        )
    };
    let share = |p: &Paid| format!("{:.0}%", p.pct_of_spend);
    let row = |p: &Paid, name: String| {
        let next = p.next(w).map_or("—".into(), |s| w.rate_and_range(&s));
        let mut row = vec![name, w.money(p.spend), share(p), w.rate_and_range(&p.rate(w)), next];
        row.push(if w.revenue { verdict(&p.roi).text() } else { w.amount(p.incremental_outcome.mean) });
        row
    };
    let mut rows: Vec<_> = paid.iter().map(|p| row(p, w.name(&p.channel))).collect();
    rows.push(row(total, "合計".into()));
    let (now, next) = if w.revenue {
        ("ROI（これまでの平均）".to_string(), format!("mROI（{}）", w.next_one()))
    } else {
        ("1件あたりの費用".to_string(), "次の1件の費用".to_string())
    };
    let last = if w.revenue {
        "広告費の回収".to_string()
    } else {
        format!("広告が生んだ{}", w.outcome())
    };
    let columns = [
        ("チャネル", 230.0, false),
        ("広告費", 140.0, true),
        ("構成比", 90.0, true),
        (now.as_str(), 270.0, true),
        (next.as_str(), 270.0, true),
        (last.as_str(), 184.0, true),
    ];
    let tables = Table::new(LEFT, 150.0, &columns, rows).size(16.0).foot().pages(64.0, 480.0);
    let n = tables.len();
    for (k, table) in tables.into_iter().enumerate() {
        let mut page = Page::new("効率", numbered("表", k, n), title.clone(), lead.clone());
        page.add(table);
        page.note(format!(
            "かっこ内は90%区間。合計の「次の」値は、チャネルへの配り方で変わるため出していない。{}",
            linear(paid.iter().map(|p| p.channel.as_str()), w)
        ));
        out.push(page);
    }
}

fn response(d: &Data, w: &Words, out: &mut Vec<Page>) {
    let paid = &d.channels.paid;
    let mut curves: Vec<&Curve> = d.response_curves.curves.iter().filter(|c| c.points.len() > 2).collect();
    // Of similar size on a page, as they share a scale.
    let now = |c: &Curve| c.points[c.points.len() / 2].0.unwrap_or(0.0);
    curves.sort_by(|a, b| now(b).total_cmp(&now(a)));
    let slows = |c: &&&Curve| {
        paid.iter()
            .find(|p| p.channel == c.channel)
            .is_some_and(|p| p.mroi.is_some_and(|m| m.mean < 0.98 * p.roi.mean))
    };
    let title = match curves.iter().filter(slows).count() {
        n if n == curves.len() => "どのチャネルも、使うほど伸びが鈍る".into(),
        0 => "過去の2倍までは、使った分だけ伸びる見込み".into(),
        n => format!("{}チャネルのうち{n}つは、使うほど伸びが鈍る", curves.len()),
    };
    let n_pages = curves.len().div_ceil(3);
    for (k, part) in balanced(&curves, 3).enumerate() {
        let same = if part.len() > 1 { "このページの図は同じ目盛り。" } else { "" };
        let lead = format!("縦軸は広告が生んだ{}、横軸は広告費。{same}", w.outcome());
        let mut page = Page::new("応答曲線", numbered("", k, n_pages), title.clone(), lead);
        let points = || part.iter().flat_map(|c| &c.points);
        let most = points().filter_map(|p| p.0).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
        let top = points().map(|p| p.1.ci_high).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
        // The figures fill the page, however many they are.
        let wide = (1114.0 - 62.0 * (part.len() - 1) as f64) / part.len() as f64;
        for (k, c) in part.iter().enumerate() {
            let x0 = 96.0 + (wide + 62.0) * k as f64;
            let x = |v: f64| x0 + wide * v / most;
            let y = |v: f64| 580.0 - 400.0 * v.max(0.0) / top;
            page.add(text(x0, 136.0, wide, w.short(&c.channel, 18.0, wide)).size(18.0).bold());
            for t in ticks(top) {
                page.line(
                    vec![(x0, y(t)), (x0 + wide, y(t))],
                    if t == 0.0 { Color::Ink } else { Color::Pale },
                    1.0,
                );
                page.add(text(x0 - 62.0, y(t) - 10.0, 56.0, w.tick(t)).small().right());
            }
            // At most three, for the width of their labels.
            let marks = ticks(most);
            for t in marks.iter().skip(1).step_by(marks.len().div_ceil(4)) {
                page.add(text((x(*t) - 45.0).min(1190.0), 584.0, 90.0, w.tick(*t)).small().center());
            }
            let on =
                |of: fn(&Stat) -> f64| path(c.points.iter().map(|(a, s)| (x(a.unwrap_or(0.0)), y(of(s)))));
            let mut band = on(|s| s.ci_low);
            band.extend(on(|s| s.ci_high).into_iter().rev());
            page.shape(band, Color::Pale, 0.75);
            if w.revenue {
                let end = most.min(top);
                page.dashes(vec![(x(0.0), y(0.0)), (x(end), y(end))], Color::Sub, 1.0);
            }
            let line = on(|s| s.mean);
            let half = line.len() / 2;
            page.line(line[..=half].to_vec(), Color::Ink, 3.0);
            page.dashes(line[half..].to_vec(), Color::Ink, 2.0);
            let (at_x, at_y) = line[half];
            page.line(vec![(at_x, at_y - 9.0), (at_x, y(0.0))], Color::Red, 2.0);
            let label = format!("今 {}", w.money(now(c)));
            let long = text_width(&label, 14.0) + 4.0;
            let at = if at_x + 7.0 + long <= x0 + wide { at_x + 7.0 } else { at_x - 7.0 - long };
            page.add(text(at, y(0.0) - 26.0, long, label).size(14.0).bold().color(Color::Red));
        }
        let equal = if w.revenue {
            "細い破線は広告費と同額の線で、それより上なら広告費を回収できている。"
        } else {
            ""
        };
        page.note(format!(
            "実線は過去の広告費まで、破線はその2倍までの見込み。帯は90%区間。{equal}{}",
            linear(part.iter().map(|c| c.channel.as_str()), w)
        ));
        out.push(page);
    }
}

fn frequency(c: &FrequencyCurve, view: String, channels: &Channels, w: &Words) -> Page {
    let every = w.every();
    let times = |v: f64| format!("{every}{}回", decimals(v, 1).trim_end_matches(".0"));
    let title = format!(
        "{}は、1人に{}見せるのが最も効率がよい見込み",
        w.short(&c.channel, 1.0, 10.0),
        times(c.optimal)
    );
    let past = channels.paid.iter().find(|p| p.channel == c.channel);
    let gain = past.map(|p| c.at_optimal.roi.mean / p.roi.mean - 1.0).filter(|g| g.is_finite());
    let gain =
        gain.map_or(String::new(), |g| format!("そろえると、ROIの平均は{}上がる見込み。", percent(g, 0)));
    let mut page = Page::new("頻度", view, title, format!("過去の平均は{}。{gain}", times(c.current)));
    let (first, last) = (c.points[0].0, c.points[c.points.len() - 1].0.max(c.points[0].0 + 0.1));
    let top = c.points.iter().map(|p| p.1.ci_high).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
    let x = |v: f64| 96.0 + 720.0 * (v.clamp(first, last) - first) / (last - first);
    let y = |v: f64| 580.0 - 420.0 * v.max(0.0) / top;
    for t in ticks(top) {
        page.line(vec![(96.0, y(t)), (816.0, y(t))], if t == 0.0 { Color::Ink } else { Color::Pale }, 1.0);
        page.add(text(8.0, y(t) - 10.0, 80.0, w.rate_tick(t)).small().right());
    }
    let step = ((last - first) / 6.0).ceil().max(1.0);
    let marks = (0..).map(|i| first.ceil() + step * i as f64).take_while(|v| *v <= last);
    marks.for_each(|v| page.add(text(x(v) - 40.0, 584.0, 80.0, times(v)).small().center()));
    let on = |of: fn(&Stat) -> f64| path(c.points.iter().map(|(a, s)| (x(*a), y(of(s)))));
    let mut band = on(|s| s.ci_low);
    band.extend(on(|s| s.ci_high).into_iter().rev());
    page.shape(band, Color::Pale, 0.8);
    page.line(on(|s| s.mean), Color::Ink, 3.0);
    let near = |v: f64| {
        c.points.iter().min_by(|a, b| (a.0 - v).abs().total_cmp(&(b.0 - v).abs())).map_or(0.0, |p| p.1.mean)
    };
    page.line(vec![(x(c.optimal), y(near(c.optimal)) - 10.0), (x(c.optimal), y(0.0))], Color::Red, 2.0);
    page.line(vec![(x(c.current), y(near(c.current))), (x(c.current), y(0.0))], Color::Ink, 1.0);
    // The labels are on the outer sides of the two lines.
    for (value, other, name, color) in
        [(c.optimal, c.current, "最適", Color::Red), (c.current, c.optimal + 1e-9, "過去の平均", Color::Ink)]
    {
        let label = format!("{name} {}", times(value));
        let wide = text_width(&label, 16.0) + 4.0;
        let left = value < other && x(value) - 8.0 - wide > 96.0;
        let lower =
            if value < other || x(c.optimal.max(c.current)) + 8.0 + wide < 840.0 { 0.0 } else { 26.0 };
        let at = if left { x(value) - 8.0 - wide } else { (x(value) + 8.0).min(840.0 - wide) };
        // Both on the same side need a line each.
        let lower = if !left && value < other { 30.0 } else { lower };
        page.add(text(at, y(0.0) - 60.0 + lower, wide, label).size(16.0).bold().color(color));
    }
    let what = if w.revenue { "（ROI）" } else { "" };
    page.add(text(LEFT, 120.0, 400.0, format!("{}の{}{what}", w.per_one(), w.outcome())).size(14.0).bold());
    page.add(text(876.0, 136.0, 356.0, "過去の配信と、そろえた場合").size(18.0).bold());
    let row = |name: String, s: &Stat| vec![name, w.rate(s.mean), w.rate_range(s)];
    let mut rows: Vec<_> = past.iter().map(|p| row("過去の配信".into(), &p.roi)).collect();
    rows.push(row(format!("{}にそろえる", times(c.optimal)), &c.at_optimal.roi));
    let columns = [("", 146.0, false), ("平均", 80.0, true), ("90%区間", 130.0, true)];
    page.add(Table::new(876.0, 172.0, &columns, rows).pages(46.0, 200.0).swap_remove(0));
    let body = format!(
        "広告費と延べ表示回数は変えず、届ける人数と回数の配分だけを変えた比較。過去の配信は{every}ごとに回数がばらつくので、曲線上の値とは一致しない。"
    );
    page.add(text(876.0, 350.0, 356.0, body).body());
    page.note("曲線は推定の平均、帯は90%区間。");
    page
}

fn ribbon(page: &mut Page, (x1, a1, b1): (f64, f64, f64), (x2, a2, b2): (f64, f64, f64), color: Color) {
    const N: usize = 28;
    let at = |from: f64, to: f64, i: usize| {
        let t = i as f64 / N as f64;
        (x1 + (x2 - x1) * t, from + (to - from) * (1.0 - (PI * t).cos()) / 2.0)
    };
    let points = (0..=N).map(|i| at(a1, a2, i)).chain((0..=N).rev().map(|i| at(b1, b2, i)));
    page.shape(path(points), color, 1.0);
}

fn full_funnel(f: &Funnel, c: &Channels, w: &Words, out: &mut Vec<Page>) {
    let through = w.short(&f.mediator.name, 1.0, 10.0);
    // A total of 0 or less cannot be split into parts.
    let has_path = |s: &&Split| s.indirect.mean > 0.0;
    let paths: Vec<&Split> = f.roi.iter().filter(has_path).collect();
    let drawn: Vec<&&Split> = paths.iter().filter(|s| s.remaining.mean > 0.0).collect();
    let value = |s: &Stat| w.rate(s.mean);
    let within = |s: &Stat| format!("（{}）", w.rate_range(s));
    for (i, s) in drawn.iter().enumerate() {
        let who = w.short(&s.channel, 1.0, 10.0);
        let share = percent(s.indirect.mean / s.total.mean, 0);
        let title = format!("{who}の効果のうち、平均で{share}は{through}を経由している");
        let lead = format!(
            "{who}が{through}を増やし、それが{}につながる分。直接の効果だけを見ると、{who}を低く評価してしまう。",
            w.outcome()
        );
        let mut page = Page::new("フルファネル", numbered("図", i, drawn.len()), title, lead);
        let unit = 240.0 / s.total.mean;
        let (direct, indirect) = (s.remaining.mean * unit, s.indirect.mean * unit);
        let (y0, y1) = (190.0, 190.0 + direct + indirect);
        let (m0, m1) = (y1 + 60.0 - indirect * 0.2, y1 + 60.0 + indirect * 0.8);
        ribbon(&mut page, (250.0, y0, y0 + direct), (1000.0, y0, y0 + direct), Color::Pale);
        ribbon(&mut page, (250.0, y0 + direct, y1), (600.0, m0, m1), Color::Pink);
        ribbon(&mut page, (612.0, m0, m1), (1000.0, y0 + direct, y1), Color::Pink);
        page.rect(238.0, y0, 12.0, direct + indirect, Color::Ink);
        page.rect(600.0, m0, 12.0, indirect, Color::Red);
        page.rect(1000.0, y0, 12.0, direct + indirect, Color::Ink);
        let gray = |x, y, wide, t: String| text(x, y, wide, t).size(14.0).color(Color::Sub);
        page.add(text(LEFT, 260.0, 182.0, w.short(&s.channel, 18.0, 182.0)).size(18.0).bold());
        if let Some(p) = c.paid.iter().find(|p| p.channel == s.channel) {
            page.add(gray(LEFT, 290.0, 182.0, format!("広告費 {}", w.money(p.spend))));
        }
        page.add(text(1030.0, 260.0, 202.0, w.outcome()).size(18.0).bold());
        page.add(gray(1030.0, 290.0, 202.0, format!("{}{}", w.per_one(), value(&s.total))));
        page.add(gray(1030.0, 312.0, 202.0, within(&s.total)));
        // Inside the ribbon if it is thick enough, else above it.
        let y = if direct >= 60.0 { y0 + direct / 2.0 - 28.0 } else { y0 - 58.0 };
        page.add(text(430.0, y, 400.0, format!("直接 {}", value(&s.remaining))).size(22.0).bold().center());
        page.add(gray(430.0, y + 32.0, 400.0, within(&s.remaining)).center());
        page.add(
            text(630.0, m1 + 10.0, 420.0, format!("{through}を経由 {}", value(&s.indirect)))
                .size(18.0)
                .bold()
                .color(Color::Red),
        );
        page.add(gray(630.0, m1 + 38.0, 420.0, within(&s.indirect)));
        page.add(
            text(292.0, m1 + 10.0, 300.0, w.short(&f.mediator.name, 18.0, 300.0)).size(18.0).bold().right(),
        );
        if let Some(p) = f.mediator.paid.iter().find(|p| p.channel == s.channel) {
            let s = &p.pct_of_contribution;
            let made = format!("全体の{:.0}%を{who}が生んだ（{:.0}〜{:.0}%）", s.mean, s.ci_low, s.ci_high);
            page.add(gray(172.0, m1 + 38.0, 420.0, made).right());
        }
        page.note(format!("帯の太さは、{}の{}に比例する。かっこ内は90%区間。", w.per_one(), w.outcome()));
        out.push(page);
    }
    let title = match paths.len() {
        0 => format!("{through}を経由した効果は見られない"),
        _ => {
            format!("{through}を経由した効果があるのは、{}", w.who(paths.iter().map(|s| s.channel.as_str())))
        }
    };
    let cell =
        |s: &Stat| if s.mean == 0.0 && s.ci_high == 0.0 { "なし".into() } else { w.rate_and_range(s) };
    let row = |s: &Split| vec![w.name(&s.channel), cell(&s.remaining), cell(&s.indirect), cell(&s.total)];
    let via = format!("{through}を経由");
    let columns = [
        ("チャネル", 284.0, false),
        ("直接", 300.0, true),
        (via.as_str(), 300.0, true),
        ("合計", 300.0, true),
    ];
    let tables =
        Table::new(LEFT, 150.0, &columns, f.roi.iter().map(row).collect()).size(17.0).pages(64.0, 480.0);
    let n = tables.len();
    for (k, table) in tables.into_iter().enumerate() {
        let lead =
            format!("{}の{}を、直接の効果と、{through}を経由した効果に分けた。", w.per_one(), w.outcome());
        let mut page = Page::new("フルファネル", numbered("表", k, n), title.clone(), lead);
        page.add(table);
        page.note(format!("かっこ内は90%区間。直接は、合計から{through}の経由分を引いた残り。ほかのページの値は、すべて合計を使っている。"));
        out.push(page);
    }
}

fn optimization(b: &Budget, asked: &Asked, changes: bool, w: &Words, out: &mut Vec<Page>) {
    let effect = match &asked.changing_effect {
        ChangingEffect::Latest if changes => "途中で変わる広告効果は、最後の値を使った。".into(),
        ChangingEffect::On(day) if changes => {
            format!("途中で変わる広告効果は、{}の値を使った。", date(day))
        }
        _ => String::new(),
    };
    let (Some((before, from)), Some((after, to))) = (b.before.split_last(), b.after.split_last()) else {
        return;
    };
    let (old, new) = (&before.incremental_outcome, &after.incremental_outcome);
    let gain = new.mean - old.mean;
    let same = (after.spend / before.spend - 1.0).abs() < 0.005;
    let small = gain.abs() < 0.005 * old.mean.abs();
    let more = if gain < 0.0 { "減る" } else { "増える" };
    let change = format!("{}が約{}{more}見込み", w.outcome(), w.amount(gain.abs()));
    let title = match (same, small) {
        (true, true) => format!("配分を変えても、{}はほとんど変わらない見込み", w.outcome()),
        (true, false) => format!("総額を変えずに配分を変えると、{change}"),
        (false, _) => format!("総額を{}にして配分を変えると、{change}", w.money(after.spend)),
    };
    let goal = match (asked.budget, asked.target_roi, asked.target_mroi) {
        (Some(b), ..) => format!("総額{}を配る。", w.money(b)),
        (_, Some(t), _) => format!("全体のROIを{}以上に保てるところまで使う。", w.rate(t)),
        (.., Some(t)) => format!("次の1単位のROIを{}以上に保てるところまで使う。", w.rate(t)),
        _ => format!("総額{}は変えない。", w.money(before.spend)),
    };
    let caution = if !small && gain.abs() < (new.ci_high - new.ci_low) / 2.0 {
        "見込みの差は推定の幅に比べて小さいので、一度に動かさず、段階的に確かめたい。"
    } else {
        ""
    };
    let lead = format!("{}{goal}{caution}", asked.period(w));
    let n = from.len();
    let range = |i: usize| {
        let (down, up) = asked.max_change.get(i).copied().unwrap_or_default();
        (from[i].spend * (1.0 - down).max(0.0), from[i].spend * (1.0 + up))
    };
    let max = (0..n).map(|i| range(i).1.max(to[i].spend)).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
    let x = |v: f64| 220.0 + 560.0 * v / max;
    let order: Vec<usize> = (0..n).collect();
    let n_pages = n.div_ceil(4);
    for (k, part) in balanced(&order, 4).enumerate() {
        let mut page = Page::new("予算配分", numbered("図", k, n_pages), title.clone(), lead.clone());
        let step = (430.0 / part.len() as f64).min(130.0);
        let bottom = 146.0 + step * part.len() as f64;
        let marks: Vec<_> = ticks(max).iter().map(|t| (x(*t), w.tick(*t))).collect();
        grid(&mut page, &marks, 146.0, bottom);
        for (k, &i) in part.iter().enumerate() {
            let y = 146.0 + step * (k as f64 + 0.5);
            let (a, z) = (from[i].spend, to[i].spend);
            let (low, high) = range(i);
            let color = if z < a { Color::Red } else { Color::Ink };
            page.add(text(LEFT, y - 13.0, 160.0, w.short(&from[i].channel, 17.0, 160.0)).size(17.0).bold());
            page.line(vec![(x(low), y), (x(high), y)], Color::Mid, 1.0);
            for end in [low, high] {
                page.line(vec![(x(end), y - 9.0), (x(end), y + 9.0)], Color::Mid, 1.0);
            }
            page.rect(x(a) - 2.0, y - 14.0, 4.0, 28.0, Color::Mid);
            // An arrow shorter than its head would point the wrong way.
            if (x(z) - x(a)).abs() > 20.0 {
                page.arrow((x(a), y), (x(z), y), color, 7.0);
            } else if z != a {
                page.rect(x(a).min(x(z)), y - 3.5, (x(z) - x(a)).abs().max(1.0), 7.0, color);
            }
            page.add(
                text((x(a) - 70.0).max(212.0), y + 16.0, 140.0, format!("今 {}", w.money(a)))
                    .small()
                    .center(),
            );
            let sign = if z > a { "+" } else { "−" };
            let change = if (z / a - 1.0).abs() < 0.001 {
                "変えない".into()
            } else {
                format!("{sign}{}", w.money((z - a).abs()))
            };
            let middle = ((x(a) + x(z)) / 2.0).clamp(290.0, 790.0);
            page.add(text(middle - 70.0, y - 42.0, 140.0, change).size(17.0).bold().center().color(color));
        }
        page.add(text(876.0, 136.0, 356.0, format!("広告が生む{}", w.outcome())).size(18.0).bold());
        let row = |name: &str, s: &Stat| vec![name.into(), w.amount(s.mean), w.amount_range(s)];
        let columns = [("", 60.0, false), ("平均", 126.0, true), ("90%区間", 170.0, true)];
        let table = Table::new(876.0, 172.0, &columns, vec![row("今", old), row("提案", new)]);
        page.add(table.pages(46.0, 200.0).swap_remove(0));
        let next = || to.iter().filter_map(|p| p.mroi);
        let below = w.revenue && next().next().is_some() && next().all(|s| s.mean < 1.0);
        let capped: Vec<&str> = (0..n)
            .filter(|&i| {
                let ((low, high), z, a) = (range(i), to[i].spend, from[i].spend);
                a > 0.0 && (z - low).abs().min((z - high).abs()) < 0.005 * a
            })
            .map(|i| from[i].channel.as_str())
            .collect();
        let mut notes = vec![];
        if below {
            let body = format!(
                "提案どおりに配っても、{}が生む{}は、どのチャネルも平均で{}を下回る。",
                w.next_one(),
                w.outcome(),
                w.one()
            );
            notes.push(("総額を減らす案も比べたい".to_string(), body));
        }
        if !capped.is_empty() {
            let body = format!(
                "{}は、動かせる幅の端に達している。幅を広げると、結果が変わる可能性がある。",
                w.who(capped)
            );
            notes.push(("動かせる幅を変えて比べたい".to_string(), body));
        }
        page.points(876.0, 340.0, 356.0, 130.0, &notes);
        page.note(format!(
            "細い線は、動かせる範囲。灰色の縦線が今の広告費。地域と時期の配り方は過去と同じとした。{effect}"
        ));
        out.push(page);
    }
    let has_frequency = b.frequency.iter().any(Option::is_some);
    let after_rate = |p: &Paid| p.next(w).map_or("—".into(), |s| w.rate(s.mean));
    let row = |a: &Paid, z: &Paid, name: String| {
        vec![
            name,
            w.money(a.spend),
            w.money(z.spend),
            w.amount(a.incremental_outcome.mean),
            w.amount(z.incremental_outcome.mean),
            after_rate(z),
        ]
    };
    let mut rows: Vec<Vec<String>> =
        from.iter().zip(to).map(|(a, z)| row(a, z, w.name(&a.channel))).collect();
    rows.push(row(before, after, "合計".into()));
    if has_frequency {
        let times = |f: &Option<f64>| f.map_or("—".into(), |f| format!("{}回", decimals(f, 1)));
        let cells = b.frequency.iter().map(times).chain(["—".to_string()]);
        rows.iter_mut().zip(cells).for_each(|(row, cell)| row.push(cell));
    }
    let next = if w.revenue { "提案後のmROI" } else { "提案後の次の1件" };
    let mut columns = vec![
        ("チャネル", if has_frequency { 234.0 } else { 344.0 }, false),
        ("今の広告費", 170.0, true),
        ("提案の広告費", 170.0, true),
        ("今の成果", 170.0, true),
        ("提案の成果", 170.0, true),
        (next, 160.0, true),
    ];
    if has_frequency {
        columns.push(("頻度", 110.0, true));
    }
    let tables = Table::new(LEFT, 150.0, &columns, rows).size(17.0).foot().pages(64.0, 480.0);
    let n = tables.len();
    for (k, table) in tables.into_iter().enumerate() {
        let mut page = Page::new("予算配分", numbered("表", k, n), title.clone(), lead.clone());
        page.add(table);
        page.note(format!(
            "成果は、広告が生んだ{}の平均。推定の幅は、図のページの合計に載せた。",
            w.outcome()
        ));
        out.push(page);
    }
}

fn settings(d: &Data, w: &Words, out: &mut Vec<Page>) {
    let model = &d.spec["model"];
    let sampling = |key: &str| d.sampling[key].as_f64().map_or("–".into(), commas);
    let (n_sections, by_date) = sections(d);
    let how = match &model["knots"] {
        Value::String(s) if s == "automatic" => "（KPIの動きから自動で選択）".into(),
        Value::Object(o) if !o.contains_key("count") => "（時期を指定）".into(),
        _ if by_date => format!("（{}ごと）", w.every()),
        _ if n_sections == 1 => "（時期による変化なし）".into(),
        _ => String::new(),
    };
    let knots = format!("{n_sections}{how}");
    let decay = match model["adstock_decay"].as_array().map(|a| a.iter().any(|x| *x != a[0])) {
        Some(true) => "減衰はチャネルごと",
        _ if model["adstock_decay"][0] == "binomial" => "二項で減衰",
        _ => "等比で減衰",
    };
    let roi_default = if w.revenue {
        "既定の対数正規（0.2、0.9）"
    } else {
        "既定（KPIに合わせて計算）"
    };
    // Models from before there were types have none.
    let types = model["paid_prior_types"].as_array().map_or(&[][..], Vec::as_slice);
    let (name, field, default) = match types.first().and_then(Value::as_str) {
        _ if types.iter().any(|t| *t != types[0]) => ("広告の事前分布", "", "種類をチャネルごとに指定"),
        Some("mroi") => ("限界ROIの事前分布", "mroi_m", "既定の対数正規（0、0.5）"),
        Some("contribution") => ("寄与度の事前分布", "contribution_m", ""),
        Some("coefficient") => ("係数の事前分布", "beta_m", ""),
        _ => ("ROIの事前分布", "roi_m", roi_default),
    };
    let mut rows = vec![
        vec![name.into(), prior(&model["priors"][field], default)],
        vec!["効果が続く期間".into(), format!("最長{}{}（{decay}）", model["max_lag"], w.every())],
        vec!["時間の区切り".into(), knots],
        vec![
            "学習".into(),
            format!(
                "{}系列 × {}回（準備{}回）",
                sampling("n_chains"),
                sampling("n_keep"),
                sampling("n_tune")
            ),
        ],
        vec!["受容率の目標".into(), sampling("target_accept")],
        vec!["乱数の種".into(), d.sampling["seed"].to_string()],
        vec!["対象の期間".into(), w.period()],
        vec!["エンジン".into(), d.engine.clone()],
    ];
    if !w.chosen_geos.is_empty() {
        let names = fit(&w.chosen_geos.join("、"), 16.0, 380.0);
        rows.insert(rows.len() - 1, vec!["対象の地域".into(), format!("{}（{names}）", w.place())]);
    }
    if model["positive_total_baseline"] == true {
        rows.insert(3, vec!["ベースライン".into(), "合計が負にならないように制限".into()]);
    }
    let holdout = &model["holdout"];
    if !holdout.is_null() {
        let what = match (holdout["random"]["ratio"].as_f64(), holdout["periods"].as_array()) {
            (Some(ratio), _) => {
                format!("{}（無作為に選択、種 {}）", percent(ratio, 0), holdout["random"]["seed"])
            }
            (_, periods) => format!("指定した期間{}件", periods.map_or(0, Vec::len)),
        };
        rows.insert(3, vec!["学習から外した分".into(), what]);
    }
    if let Some(periods) = model["roi_calibration"].as_array().filter(|p| !p.is_empty()) {
        let what = format!("指定した期間{}件（指定のないチャネルは全期間）", periods.len());
        rows.insert(1, vec!["ROIの想定の対象".into(), what]);
    }
    if let Some(changes) = model["changepoints"].as_object().filter(|c| !c.is_empty()) {
        let one = |(channel, dates): (&String, &Value)| {
            let dates = dates.as_array().into_iter().flatten().filter_map(Value::as_str).map(date);
            format!("{}（{}）", w.name(channel), dates.collect::<Vec<_>>().join("、"))
        };
        let what = changes.iter().map(one).collect::<Vec<_>>().join("、");
        rows.insert(1, vec!["効果が変わる日".into(), fit(&what, 16.0, 760.0)]);
    }
    let columns = [("レポートでの名前", 230.0, false), ("CSVの列", 330.0, false)];
    let tables = Table::new(LEFT, 136.0, &columns, w.columns()).pages(48.0, 500.0);
    let n = tables.len();
    for (k, table) in tables.into_iter().enumerate() {
        let mut page = Page::new(
            "前提",
            numbered("", k, n),
            "前提と設定".into(),
            "同じ結果を再現するための記録。".into(),
        );
        page.add(table);
        let columns = [("設定", 180.0, false), ("値", 400.0, false)];
        let table = Table::new(652.0, 136.0, &columns, rows.clone()).pages(48.0, 500.0);
        table.into_iter().for_each(|t| page.add(t));
        if let Some(f) = d.spec["full_funnel"].as_object() {
            let mediator = f["mediator"].as_str().unwrap_or_default();
            page.note(format!("{}を中間指標とした、2段階のモデル。", w.name(mediator)));
        }
        out.push(page);
    }
}

fn prior(value: &Value, default: &str) -> String {
    let one = |p: &Value| {
        let (name, of) = p.as_object().and_then(|o| o.iter().next())?;
        let name = match name.as_str() {
            "log_normal" => "対数正規",
            "normal" => "正規",
            "half_normal" => "半正規",
            "uniform" => "一様",
            "beta" => "ベータ",
            "gamma" => "ガンマ",
            "fixed" => "固定",
            "truncated_normal" => "切断正規",
            "shifted_log_normal" => "ずらした対数正規",
            other => other,
        };
        let numbers: Vec<String> = match of {
            Value::Object(o) => o.values().map(Value::to_string).collect(),
            other => vec![other.to_string()],
        };
        Some(format!("{name}（{}）", numbers.join("、")))
    };
    match value.as_array().map(Vec::as_slice) {
        None | Some([]) => default.into(),
        Some([p]) => one(p).unwrap_or_else(|| "–".into()),
        Some(_) => "チャネルごとに指定".into(),
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_overlapping_channels_are_tied() {
        let stat = |ci_low, ci_high| Stat { mean: (ci_low + ci_high) / 2.0, ci_low, ci_high };
        let first_alone = [stat(93.0, 106.0), stat(68.0, 86.0), stat(55.0, 84.0), stat(46.0, 90.0)];
        assert_eq!(ties(&first_alone), vec![1..4]);
        // The last reaches the first, though its neighbor does not.
        assert_eq!(ties(&[stat(9.0, 11.0), stat(7.0, 8.0), stat(2.0, 10.0)]), vec![0..3]);
        assert_eq!(ties(&[stat(5.0, 6.0), stat(3.0, 4.0)]), []);
    }

    /// Small parts at the right edge have their names side by side above them.
    #[test]
    fn small_contributions_stay_on_the_page() {
        let columns = json!({ "time": "t", "kpi": "k", "kpi_type": "non_revenue", "channels": [] });
        let w = Words {
            currency: String::new(),
            names: Default::default(),
            columns: serde_json::from_value(columns).unwrap(),
            revenue: false,
            geos: 1,
            chosen_geos: vec![],
            dates: vec![],
        };
        let stat = |mean: f64| json!({ "mean": mean, "ci_low": mean, "ci_high": mean });
        let part = |share: f64| json!({ "channel": "a", "incremental_outcome": stat(share), "pct_of_contribution": stat(share) });
        for [organic, treated, ads] in [[0.0, 2.0, 6.0], [1.0, 1.0, 1.0], [30.0, 0.5, 0.5]] {
            let mut paid = part(ads);
            for (key, value) in
                [("spend", json!(1)), ("pct_of_spend", json!(100)), ("roi", stat(1.0)), ("cpik", stat(1.0))]
            {
                paid[key] = value;
            }
            let channels = json!({
                "paid": [paid, paid], "organic": [part(organic)], "treatments": [part(treated)],
                "baseline": { "pct_of_contribution": stat(100.0 - organic - treated - ads) },
            });
            crate::slide::check(&[contributions(&serde_json::from_value(channels).unwrap(), &w)]);
        }
    }
}
