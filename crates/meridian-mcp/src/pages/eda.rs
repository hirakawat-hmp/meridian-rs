//! The report on the data before the fit.

use serde::Deserialize;
use serde_json::Value;

use super::{
    Explored, Words, balanced, commas, date, date_ticks, decimals, finish, fit, found, grid, no_outliers,
    numbered, outliers_title, path, percent, scaled, to_check,
};
use crate::error::Result;
use crate::slide::{Color, LEFT, Page, RIGHT, Table, text};

#[derive(Deserialize)]
struct Series {
    role: String,
    name: String,
    values: Vec<Option<f64>>,
}

#[derive(Deserialize)]
struct Data {
    models: Vec<Explored>,
    series: Vec<Series>,
    spec: Value,
}

pub fn pages(data: &Value, w: &Words) -> Result<Vec<Page>> {
    let data = Data::deserialize(data)?;
    let e = &data.models[0];
    let mut out = vec![summary(&data, w)];
    trends(&data.series, w, &mut out);
    outliers(e, w, &mut out);
    if e.variables.len() > 1 {
        out.push(overlap(e, w));
    }
    if !e.geo_statistics.is_empty() {
        geo_and_time(&data, w, &mut out);
    }
    cost(e, w, &mut out);
    if let Some(priors) = &e.priors {
        expectations(priors, &data.spec, w, &mut out);
    }
    contents(&data, w, &mut out);
    Ok(finish(out))
}

/// The largest correlation of two variables, and which they are.
fn most_alike(e: &Explored) -> Option<(usize, usize, f64)> {
    let pairs = (0..e.variables.len()).flat_map(|i| (0..i).map(move |j| (i, j)));
    let values = pairs.filter_map(|(i, j)| e.correlation[i][j].map(|r| (i, j, r)));
    values.reduce(|best, x| if x.2.abs() > best.2.abs() { x } else { best })
}

fn summary(data: &Data, w: &Words) -> Page {
    let e = &data.models[0];
    let checks = to_check(e, w);
    let stops = e.findings.iter().filter(|f| f.severity == "fail").count();
    // The size of the data is always among them and is no finding.
    let n = (checks.len() - 1).min(3);
    let title = match (stops, n) {
        (0, 0) => "学習を始めてよい".into(),
        (0, n) => format!("学習を始めてよい。先に、{n}点を確かめたい"),
        _ => "このままでは学習できない".into(),
    };
    let lead = if stops > 0 {
        "学習を止める問題がある。朱の項目を直してから始める。"
    } else {
        "学習を止める問題はなかった。"
    };
    let mut page = Page::new("要約", "", title, lead.into());

    let alike = most_alike(e).map_or("–".into(), |x| format!("最大 {}", decimals(x.2.abs(), 2)));
    let vif = e.vif.iter().flatten().fold(f64::NAN, |a, b| a.max(*b));
    let sum = |of: fn(&super::Cost) -> usize| {
        format!("{}件", commas(e.cost_per_unit.iter().map(of).sum::<usize>() as f64))
    };
    let n_outliers: usize = e.outliers.iter().map(|o| o.count()).sum();
    let moves =
        |check, bad: &str| if found(e, check).is_some() { bad.to_string() } else { "十分にある".into() };
    let mut rows = vec![
        (
            "kpi_variability",
            format!("{}の変動", w.kpi()),
            moves("kpi_variability", "一定"),
            "一定ではない".into(),
        ),
        (
            "variability",
            "広告と要因の変動".into(),
            moves("variability", "一部の地域で一定"),
            "外れ値を除いても一定ではない".into(),
        ),
        ("correlation", "動きの重なり（相関）".into(), alike, "0.999以下".into()),
        (
            "multicollinearity",
            "動きの重なり（VIF）".into(),
            format!("最大 {}", if vif < 100.0 { decimals(vif, 2) } else { scaled(vif) }),
            "1,000以下".into(),
        ),
        (
            "spend_without_media",
            "広告費と配信量の食い違い".into(),
            sum(|c| c.n_inconsistent),
            format!("片方だけが0の{}がない", w.every()),
        ),
        (
            "outliers",
            "外れ値".into(),
            format!("{}件", commas(n_outliers as f64)),
            "四分位範囲の1.5倍より外".into(),
        ),
        ("cost_outliers", "配信単価の外れ値".into(), sum(|c| c.n_outliers), "同じ".into()),
    ];
    let failed = |check: &str| found(e, check).is_some_and(|f| f.severity == "fail");
    rows.sort_by_key(|r| !failed(r.0));
    let n_red = rows.iter().filter(|r| failed(r.0)).count();
    let rows = rows.into_iter().map(|(_, name, result, limit)| vec![name, result, limit]).collect();
    let columns = [("確認", 230.0, false), ("結果", 190.0, false), ("基準", 300.0, false)];
    let table = Table::new(LEFT, 136.0, &columns, rows).size(16.0).red(n_red);
    table.pages(56.0, 500.0).into_iter().for_each(|t| page.add(t));
    page.add(text(816.0, 136.0, 416.0, "学習の前に確かめること").size(18.0).bold());
    page.points(816.0, 172.0, 416.0, 140.0, &checks[..checks.len().min(3)]);
    let mut note = String::new();
    if w.geos > 1 {
        note += &format!("外れ値は地域ごとに判定し、地域と{}の組を1件と数えた。", w.every());
    }
    if data.models[1..].iter().any(|m| m.findings.iter().any(|f| f.severity == "fail")) {
        note += "中間指標のモデルには、学習を止める問題がある。";
    }
    page.note(note);
    page
}

fn trends(series: &[Series], w: &Words, out: &mut Vec<Page>) {
    let gap = |s: &Series| s.values.iter().filter(|v| v.is_none_or(|v| v <= 0.0)).count();
    let of_money = |s: &&Series| s.role == "outcome" || s.role == "spend";
    let name = |s: &Series| if s.role == "outcome" { w.outcome() } else { w.name(&s.name) };
    let gaps: Vec<&Series> = series.iter().filter(of_money).filter(|s| gap(s) > 0).collect();
    let title = match gaps.iter().max_by_key(|s| gap(s)) {
        None => format!("{}にも広告費にも、途切れはない", w.outcome()),
        Some(s) => format!("{}は、{}{}分が0になっている", fit(&name(s), 1.0, 10.0), gap(s), w.every()),
    };
    let n_pages = series.len().div_ceil(6);
    for (k, part) in balanced(series, 6).enumerate() {
        let whole = if w.geos > 1 { "全地域の" } else { "" };
        let lead = format!("{whole}{}ごとの合計。縦の目盛りは、それぞれ0から最大まで。", w.every());
        let mut page = Page::new("推移", numbered("", k, n_pages), title.clone(), lead);
        let n = w.dates.len();
        let x = |i: usize| 200.0 + 880.0 * i as f64 / (n.max(2) - 1) as f64;
        let step = (470.0 / part.len() as f64).min(94.0);
        let bottom = 136.0 + step * part.len() as f64;
        for (x, label) in date_ticks(&w.dates, x) {
            page.line(vec![(x, 136.0), (x, bottom)], Color::Pale, 1.0);
            page.add(text(x, bottom + 4.0, 90.0, label).small());
        }
        for (k, s) in part.iter().enumerate() {
            let y0 = 132.0 + step * (k + 1) as f64;
            let values: Vec<f64> = s.values.iter().map(|v| v.unwrap_or(0.0)).collect();
            let max = values.iter().copied().fold(0.0, f64::max);
            let min = values.iter().copied().fold(0.0, f64::min);
            let y = |v: f64| y0 - (step - 16.0) * (v - min) / (max - min).max(f64::MIN_POSITIVE);
            let kind = match s.role.as_str() {
                "outcome" => format!("{}ごとの{}", w.every(), w.outcome()),
                "spend" => "広告費".into(),
                "organic_media" => "費用のない配信量".into(),
                "treatment" => "施策".into(),
                _ => "外部要因".into(),
            };
            let number = |v| {
                if s.role == "spend" {
                    w.money(v)
                } else if s.role == "outcome" {
                    w.amount(v)
                } else {
                    scaled(v)
                }
            };
            page.add(text(LEFT, y0 - 56.0, 146.0, fit(&name(s), 16.0, 146.0)).size(16.0).bold());
            page.add(text(LEFT, y0 - 32.0, 146.0, kind).small());
            page.line(vec![(200.0, y(0.0)), (1080.0, y(0.0))], Color::Mid, 1.0);
            let color = if s.role == "outcome" { Color::Red } else { Color::Ink };
            page.line(path(values.iter().enumerate().map(|(i, v)| (x(i), y(*v)))), color, 1.75);
            let mean = values.iter().sum::<f64>() / values.len().max(1) as f64;
            page.add(text(1096.0, y0 - step + 10.0, 136.0, format!("最大 {}", number(max))).small());
            page.add(text(1096.0, y0 - step + 32.0, 136.0, format!("平均 {}", number(mean))).small());
        }
        page.note(format!("{}、{}{}。", w.period(), w.dates.len(), w.every()));
        out.push(page);
    }
}

fn outliers(e: &Explored, w: &Words, out: &mut Vec<Page>) {
    let n_pages = e.outliers.len().div_ceil(6);
    let many = |n: usize| w.geos > 2 && 2 * n >= w.geos;
    let lead = if w.geos > 1 {
        format!("棒の高さは、その{}に外れ値があった地域の数。", w.every())
    } else {
        format!("棒は、外れ値があった{}。", w.every())
    };
    if e.outliers.iter().all(|o| o.count() == 0) {
        let lead = "四分位範囲の1.5倍より外にある値を、項目ごとに探した。".into();
        let mut page = Page::new("外れ値", "", outliers_title(&e.outliers, w), lead);
        page.add(no_outliers(e, w));
        out.push(page);
        return;
    }
    for (k, part) in balanced(&e.outliers, 6).enumerate() {
        let title = outliers_title(&e.outliers, w);
        let mut page = Page::new("外れ値", numbered("", k, n_pages), title, lead.clone());
        let n = w.dates.len();
        let x = |i: usize| 200.0 + 880.0 * i as f64 / (n.max(2) - 1) as f64;
        let bottom = 138.0 + 78.0 * part.len() as f64;
        for (x, label) in date_ticks(&w.dates, x) {
            page.line(vec![(x, 136.0), (x, bottom)], Color::Pale, 1.0);
            page.add(text(x, bottom + 4.0, 90.0, label).small());
        }
        for (k, o) in part.iter().enumerate() {
            let y = 206.0 + 78.0 * k as f64;
            let name = fit(&w.variable(&o.variable, &o.kind), 16.0, 146.0);
            page.add(text(LEFT, y - 46.0, 146.0, name).size(16.0).bold());
            page.add(text(LEFT, y - 22.0, 146.0, format!("{}件", commas(o.count() as f64))).small());
            page.line(vec![(200.0, y), (1080.0, y)], Color::Mid, 1.0);
            for (day, n) in &o.geos_by_date {
                let Ok(i) = w.dates.binary_search(day) else { continue };
                let h = 66.0 * *n as f64 / w.geos as f64;
                page.rect(x(i) - 2.0, y - h, 4.5, h, if many(*n) { Color::Red } else { Color::Ink });
            }
            if let Some((day, n)) = o.peak().filter(|_| w.geos > 1) {
                let color = if many(n) { Color::Red } else { Color::Ink };
                page.add(text(1096.0, y - 46.0, 136.0, format!("最多 {n}地域")).bold().color(color));
                page.add(text(1096.0, y - 22.0, 136.0, date(day)).small());
            }
        }
        let each = if w.geos > 1 { "地域ごとの" } else { "" };
        let all = if w.geos > 1 { "全地域にあると、棒が最も高くなる。" } else { "" };
        page.note(format!("外れ値は、{each}四分位範囲の1.5倍より外にある値。{all}"));
        out.push(page);
    }
}

fn overlap(e: &Explored, w: &Words) -> Page {
    let n = e.variables.len();
    let alike = most_alike(e);
    let name = |i: usize| w.short(&e.variables[i], 1.0, 10.0);
    let vif = e.vif.iter().enumerate().filter_map(|(i, v)| v.map(|v| (i, v)));
    let vif = vif.reduce(|best, x| if x.1 > best.1 { x } else { best });
    let title = match (alike, vif) {
        (Some((i, j, r)), _) if r.abs() > 0.999 => {
            format!("{}と{}は、ほぼ同じ動きをしている", name(j), name(i))
        }
        (Some((i, j, r)), _) if r.abs() >= 0.8 => {
            format!("{}と{}は動きが似ていて、効果を分けにくい", name(j), name(i))
        }
        (_, Some((i, v))) if v >= 10.0 => format!("{}は、ほかの項目と動きが重なっている", name(i)),
        (Some((i, j, r)), _) if r.abs() >= 0.5 => format!("{}と{}は、一緒に増減しやすい", name(j), name(i)),
        _ => "動きの重なりは小さく、効果を分けやすい".into(),
    };
    let most = alike.map_or(String::new(), |x| format!("相関は最も強い組で{}。", decimals(x.2, 2)));
    let lead = format!("{most}同じ時期に一緒に増減する項目があると、どちらの効果か見分けにくくなる。");
    let mut page = Page::new("相関", "", title, lead);
    let is_most = |i, j| alike.is_some_and(|x| (x.0, x.1) == (i, j));
    if n <= 8 {
        let (cw, ch) = ((620.0 / n as f64).min(110.0), (456.0 / n as f64).min(76.0));
        for i in 0..n {
            let y = 160.0 + ch * i as f64;
            let label = |size, width| w.short(&e.variables[i], size, width);
            page.add(text(LEFT, y + ch / 2.0 - 12.0, 154.0, label(16.0, 154.0)).size(16.0).bold());
            for j in 0..i {
                let x = 210.0 + cw * j as f64;
                let hot = is_most(i, j);
                page.rect(x, y, cw - 4.0, ch - 4.0, if hot { Color::Pink } else { Color::Face });
                let value = e.correlation[i][j].map_or("–".into(), |r| decimals(r, 2));
                let mut value = text(x, y + ch / 2.0 - 16.0, cw - 4.0, value).size(18.0).center();
                if hot {
                    value = value.bold().color(Color::Red);
                }
                page.add(value);
            }
            let x = 210.0 + cw * i as f64;
            page.add(
                text(x + 2.0, y + ch / 2.0 - 12.0, 140.0, label(14.0, 140.0)).size(14.0).color(Color::Sub),
            );
        }
    } else {
        let pairs = (0..n).flat_map(|i| (0..i).map(move |j| (i, j)));
        let mut pairs: Vec<_> = pairs.filter_map(|(i, j)| e.correlation[i][j].map(|r| (i, j, r))).collect();
        pairs.sort_by(|a, b| b.2.abs().total_cmp(&a.2.abs()));
        pairs.truncate(8);
        let long = |i: usize| w.short(&e.variables[i], 15.0, 560.0);
        let rows = pairs.iter().map(|(i, j, r)| vec![long(*j), long(*i), decimals(*r, 2)]).collect();
        let columns = [("相関の強い組", 330.0, false), ("", 330.0, false), ("相関", 90.0, true)];
        page.add(Table::new(LEFT, 136.0, &columns, rows).pages(48.0, 480.0).swap_remove(0));
    }
    page.add(text(860.0, 136.0, 372.0, "ほかの項目で説明できる度合い（VIF）").size(18.0).bold());
    let mut order: Vec<usize> = (0..n).collect();
    if n > 8 {
        order.sort_by(|a, b| e.vif[*b].unwrap_or(0.0).total_cmp(&e.vif[*a].unwrap_or(0.0)));
        order.truncate(8);
    }
    let vif = |i: usize| e.vif[i].map_or("–".into(), |v| if v < 100.0 { decimals(v, 2) } else { scaled(v) });
    let rows: Vec<_> = order.iter().map(|i| vec![w.short(&e.variables[*i], 16.0, 236.0), vif(*i)]).collect();
    let columns = [("項目", 250.0, false), ("VIF", 122.0, true)];
    let table = Table::new(860.0, 172.0, &columns, rows).size(16.0).pages(48.0, 340.0).swap_remove(0);
    let below = table.y + 32.0 + table.row_height * table.rows.len() as f64 + 20.0;
    page.add(table);
    let body = "1なら、ほかの項目とまったく重なっていない。10を超えると注意して読む目安。";
    page.add(text(860.0, below, 372.0, body).body());
    let in_geos = match e.max_correlation_in_a_geo {
        Some(r) if w.geos > 1 => format!("全地域をまとめた値で、地域ごとに見ると最大{}。", decimals(r, 2)),
        _ => String::new(),
    };
    let some = if n > 8 { "値の大きいものだけを載せた。" } else { "" };
    page.note(format!(
        "相関は−1から1で、0に近いほど無関係。{in_geos}学習を止める基準は、相関0.999、VIF 1,000。{some}"
    ));
    page
}

fn geo_and_time(data: &Data, w: &Words, out: &mut Vec<Page>) {
    let stats = &data.models[0].geo_statistics;
    let shares: Vec<f64> =
        stats.iter().map(|g| g.r_squared_time.max(0.0)).filter(|r| r.is_finite()).collect();
    let (low, high) = shares.iter().fold((f64::INFINITY, 0.0f64), |(l, h), r| (l.min(*r), h.max(*r)));
    let most = stats
        .iter()
        .filter(|g| g.r_squared_time >= 0.9)
        .max_by(|a, b| a.r_squared_time.total_cmp(&b.r_squared_time));
    let title = match most {
        Some(g) => format!("{}の動きは、ほとんどが全国共通の波", w.short(&g.variable, 1.0, 10.0)),
        None if shares.is_empty() => "地域と時期による違いは計算できない".into(),
        None => format!("全国に共通する波は、それぞれの動きの{}〜{}", percent(low, 0), percent(high, 0)),
    };
    let every = w.every();
    let tab = if every == "週" { "地域と週" } else { "地域と時期" };
    let n_pages = stats.len().div_ceil(5);
    for (k, part) in balanced(stats, 5).enumerate() {
        let lead = format!("それぞれの項目の動きを、{every}の違いと地域の違いでどれだけ説明できるか。");
        let mut page = Page::new(tab, numbered("", k, n_pages), title.clone(), lead);
        let x = |v: f64| 220.0 + 560.0 * v;
        let marks: Vec<_> = (0..5).map(|i| (x(i as f64 / 4.0), format!("{}%", i * 25))).collect();
        grid(&mut page, &marks, 150.0, 580.0);
        for (k, g) in part.iter().enumerate() {
            let y = 176.0 + 82.0 * k as f64;
            page.add(text(LEFT, y + 10.0, 160.0, w.short(&g.variable, 16.0, 160.0)).size(16.0).bold());
            for (value, what, y, h, color, size) in [
                (g.r_squared_time, every, y, 22.0, Color::Red, 14.0),
                (g.r_squared_geo, "地域", y + 28.0, 14.0, Color::Mid, 13.0),
            ] {
                let shown = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
                page.rect(x(0.0), y, (560.0 * shown).max(2.0), h, color);
                let value = if value.is_finite() { percent(shown, 0) } else { "–".into() };
                let label = text(x(shown) + 8.0, y + h / 2.0 - size * 0.75, 90.0, format!("{what} {value}"))
                    .size(size);
                page.add(if color == Color::Red {
                    label.color(color).bold()
                } else {
                    label.color(Color::Sub)
                });
            }
        }
        page.add(text(876.0, 150.0, 356.0, "設定に関わること").size(18.0).bold());
        let n = w.dates.len();
        let sections = match &data.spec["model"]["knots"] {
            Value::Object(o) if o.contains_key("count") => o["count"].as_u64().unwrap_or_default() as usize,
            Value::Object(o) => o.values().next().and_then(Value::as_array).map_or(n, Vec::len),
            _ => n,
        };
        let advice = if most.is_some() {
            "細かくしすぎると、広告の効果と季節の波を見分けにくい。"
        } else {
            ""
        };
        let time = format!("{advice}今の設定は、{n}{every}に{sections}区切り。");
        let (controls, treatments) = (&w.columns.controls, &w.columns.non_media_treatments);
        let not_media =
            stats.iter().filter(|g| controls.contains(&g.variable) || treatments.contains(&g.variable));
        let populous = not_media.filter(|g| g.population_correlation.abs() > 0.5);
        let people = match populous
            .max_by(|a, b| a.population_correlation.abs().total_cmp(&b.population_correlation.abs()))
        {
            None if treatments.is_empty() => "人口との相関が強い外部要因はない。".into(),
            None => "人口との相関が強い外部要因や施策はない。".into(),
            Some(g) => {
                let is_scaled = ["population_scaled_controls", "population_scaled_treatments"]
                    .iter()
                    .filter_map(|key| data.spec["model"][key].as_array())
                    .any(|all| all.iter().any(|c| *c == g.variable));
                let (name, r) = (w.name(&g.variable), decimals(g.population_correlation, 2));
                if is_scaled {
                    format!("{name}は、人口で割ってから学習する設定。それでも人口との相関が{r}残っている。")
                } else {
                    format!("{name}は、人口との相関が{r}。人口で割ってから学習する設定も考えたい。")
                }
            }
        };
        let notes = [("時間の区切り".to_string(), time), ("人口でそろえる項目".to_string(), people)];
        page.points(876.0, 186.0, 356.0, 150.0, &notes);
        page.note("自由度を調整した決定係数。配信量は人口でそろえた後の値。0%未満は0%と示した。");
        out.push(page);
    }
}

fn cost(e: &Explored, w: &Words, out: &mut Vec<Page>) {
    let sum = |of: fn(&super::Cost) -> usize| e.cost_per_unit.iter().map(of).sum::<usize>();
    let (n_outliers, n_gaps) = (sum(|c| c.n_outliers), sum(|c| c.n_inconsistent));
    let spread = |c: &super::Cost| c.max / c.min - 1.0;
    let title = match (n_gaps, n_outliers) {
        (0, 0) => "配信単価に、外れ値も食い違いもない".into(),
        (0, _) if e.cost_per_unit.iter().all(|c| spread(c) < 0.001) => {
            "配信単価の外れ値は、気にしなくてよい大きさ".into()
        }
        (0, n) => format!("配信単価に、外れ値が{}件ある", commas(n as f64)),
        (n, _) => format!("広告費と配信量の片方だけが0の{}が、{}件ある", w.every(), commas(n as f64)),
    };
    let row = |c: &super::Cost| {
        let spread = match spread(c) {
            s if !s.is_finite() => "–".into(),
            s if s < 1e-4 => "0.01%未満".into(),
            s if s < 1.0 => percent(s, if s < 0.01 { 2 } else { 0 }),
            s => format!("{}倍", scaled(s + 1.0)),
        };
        let count = |n: usize| format!("{}件", commas(n as f64));
        vec![
            w.name(&c.channel),
            w.rate(1000.0 * c.median),
            spread,
            count(c.n_outliers),
            count(c.n_inconsistent),
        ]
    };
    let columns = [
        ("チャネル", 264.0, false),
        ("1,000回あたりの単価", 230.0, true),
        ("最高と最低の差", 230.0, true),
        ("外れ値", 230.0, true),
        ("費用と配信の食い違い", 230.0, true),
    ];
    let table = Table::new(LEFT, 150.0, &columns, e.cost_per_unit.iter().map(row).collect()).size(17.0);
    let tables = table.pages(64.0, 340.0);
    let n = tables.len();
    for (k, table) in tables.into_iter().enumerate() {
        let lead = "広告費を配信量で割った単価が、急に変わっていないか。".to_string();
        let mut page = Page::new("配信単価", numbered("", k, n), title.clone(), lead);
        page.add(table);
        let body = format!(
            "単価が急に変わった{0}は、買い付け方法や配信面が変わった可能性がある。広告費だけ、または配信量だけが入っている{0}は、集計の漏れを疑う。",
            w.every()
        );
        page.add(text(LEFT, 520.0, 560.0, "ここを見る").size(18.0).bold());
        page.line(vec![(LEFT, 554.0), (RIGHT, 554.0)], Color::Ink, 1.0);
        page.add(text(LEFT, 564.0, 1100.0, body).body());
        page.note("単価は中央値。リーチと頻度のあるチャネルは、その積を配信量とした。");
        out.push(page);
    }
}

fn expectations(priors: &super::Priors, spec: &Value, w: &Words, out: &mut Vec<Page>) {
    let mut shares: Vec<(&str, f64)> =
        priors.contributions.iter().map(|(name, v)| (name.as_str(), v.unwrap_or(0.0))).collect();
    shares.sort_by(|a, b| b.1.total_cmp(&a.1));
    let total: f64 = shares.iter().map(|s| s.1).sum();
    let only_ads = w.columns.organic_media.is_empty() && w.columns.non_media_treatments.is_empty();
    let what = if only_ads { "広告" } else { "広告など" };
    let title = format!("学習前の想定では、{what}が{}の{}を占める", w.outcome(), percent(total, 0));
    let max = shares[0].1.max(0.01);
    let ticks = crate::slide::ticks(max * 100.0);
    let n_pages = shares.len().div_ceil(8);
    for (k, part) in balanced(&shares, 8).enumerate() {
        let lead = "データを見る前に置いた想定（事前分布）。実務の感覚と大きく違うなら、学習の前に直したい。";
        let mut page = Page::new("学習前の想定", numbered("", k, n_pages), title.clone(), lead.into());
        let x = |v: f64| 220.0 + 540.0 * v / max;
        let marks: Vec<_> = ticks.iter().map(|t| (x(t / 100.0), format!("{}%", commas(*t)))).collect();
        grid(&mut page, &marks, 150.0, 580.0);
        let step = (420.0 / part.len() as f64).min(98.0);
        for (k, (name, v)) in part.iter().enumerate() {
            let y = 166.0 + step * k as f64;
            let h = (step - 16.0).min(40.0);
            page.add(text(LEFT, y + h / 2.0 - 12.0, 160.0, w.short(name, 16.0, 160.0)).size(16.0).bold());
            page.rect(x(0.0), y, 540.0 * v.max(0.0) / max, h, Color::Ink);
            let value = percent(*v, 1);
            page.add(text(x(v.max(0.0)) + 8.0, y + h / 2.0 - 13.5, 80.0, value).size(18.0).bold());
        }
        page.add(text(876.0, 150.0, 356.0, "想定の良し悪しを見る").size(18.0).bold());
        let negative = priors.negative_baseline_probability;
        let mut notes = vec![(
            format!("ベースラインが負になる確率 {}", percent(negative, 0)),
            format!("広告がないときの{}が負になる想定は、広告を大きく見すぎている。", w.outcome()),
        )];
        match spec["model"]["priors"]["roi_m"].as_array().map(Vec::len) {
            _ if spec["model"]["roi_calibration"].as_array().is_some_and(|p| !p.is_empty()) => notes.push((
                "一部の期間についての想定".into(),
                "ROIの想定を、指定した期間の広告だけに置いたチャネルがある。ほかの期間の効果は、そこから計算した。".into(),
            )),
            _ if spec["model"]["paid_prior_types"].as_array().is_some_and(|t| t.iter().any(|t| t != "roi")) => {
                notes.push((
                    "ROI以外の想定".into(),
                    "ROIではなく、限界ROI、成果に占める割合、係数のどれかに想定を置いたチャネルがある。".into(),
                ))
            }
            None if !w.revenue => {}
            None | Some(1) => notes.push((
                "広告費が多いほど、想定も大きい".into(),
                "どのチャネルにも同じROIの想定を置いたので、割合は広告費にほぼ比例する。過去の調査で分かっている効果があれば、チャネルごとに変えられる。".into(),
            )),
            Some(_) => notes.push(("チャネルごとの想定".into(), "ROIの想定は、チャネルごとに違う値を置いている。".into())),
        }
        page.points(876.0, 186.0, 356.0, 120.0, &notes);
        page.note("想定から500回の乱数を引いて求めた平均。");
        out.push(page);
    }
}

fn contents(data: &Data, w: &Words, out: &mut Vec<Page>) {
    let e = &data.models[0];
    let total = |role: &str| -> f64 {
        data.series.iter().filter(|s| s.role == role).flat_map(|s| s.values.iter().flatten()).sum()
    };
    let size = vec![
        vec!["地域".into(), w.place()],
        vec!["期間".into(), w.period()],
        vec![format!("{}の数", w.every()), commas(w.dates.len() as f64)],
        vec!["データ点".into(), commas(e.n_data_points as f64)],
        vec!["推定する値".into(), commas(e.n_parameters as f64)],
        vec![format!("{}の合計", w.outcome()), w.amount(total("outcome"))],
        vec!["広告費の合計".into(), w.money(total("spend"))],
    ];
    let columns = [("項目", 230.0, false), ("CSVの列", 330.0, false)];
    let tables = Table::new(LEFT, 136.0, &columns, w.columns()).pages(48.0, 500.0);
    let n = tables.len();
    for (k, table) in tables.into_iter().enumerate() {
        let lead = "学習に使う列と、その役割。".to_string();
        let mut page = Page::new("データの内容", numbered("", k, n), "データの内容".into(), lead);
        page.add(table);
        let columns = [("大きさ", 200.0, false), ("値", 380.0, false)];
        let size = Table::new(652.0, 136.0, &columns, size.clone()).pages(48.0, 500.0);
        size.into_iter().for_each(|t| page.add(t));
        out.push(page);
    }
}
