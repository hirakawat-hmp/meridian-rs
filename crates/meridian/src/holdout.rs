//! KPI data to leave out of the fit, to see how well the model predicts it.

use nuts_rs::rand::{RngExt, SeedableRng, rngs::StdRng, seq::SliceRandom};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::data::InputData;

/// The KPI to leave out of the fit. Media, controls and treatments on these dates still count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Holdout {
    Periods(Vec<HeldOutPeriod>),
    /// The same number of dates in every geo.
    Random {
        /// Share of the dates, between 0 and 1.
        ratio: f64,
        #[serde(default)]
        seed: u64,
        /// Also hold out the same number of geos on every date, or one more on some.
        #[serde(default)]
        balanced: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct HeldOutPeriod {
    /// `None` is all geos.
    pub geos: Option<Vec<String>>,
    /// First and last date, inclusive. `None` is that of the KPI data.
    pub start: Option<String>,
    pub end: Option<String>,
}

/// Swaps per geo that make a balanced draw random. As in Meridian.
const TRADES_PER_GEO: usize = 10;

impl Holdout {
    /// Whether each KPI value is held out, `[geo][time]`.
    pub(crate) fn mask(&self, data: &InputData) -> Result<Vec<bool>> {
        let mask = match self {
            Holdout::Periods(periods) => {
                let named = periods.iter().map(|p| (&p.geos, &p.start, &p.end));
                by_period("the holdout", named, &data.geos, &data.times)?
            }
            Holdout::Random { ratio, seed, balanced } => {
                let (n_geos, n_times) = (data.geos.len(), data.times.len());
                let n = (ratio * n_times as f64).round_ties_even();
                if !(*ratio > 0.0 && *ratio < 1.0 && n >= 1.0) {
                    return Err(format!(
                        "a holdout of {ratio} of {n_times} dates holds out nothing, or is not between 0 and 1"
                    )
                    .into());
                }
                // A saved model draws this again, so the order of the draws must not change.
                let mut rng = StdRng::seed_from_u64(*seed);
                let draw = if *balanced { draw_balanced } else { draw };
                draw(&mut rng, n_geos, n_times, n as usize)
            }
        };
        match (mask.contains(&true), mask.contains(&false)) {
            (true, true) => Ok(mask),
            (false, _) => Err("the holdout has no periods".into()),
            (_, false) => Err("the holdout leaves nothing to fit".into()),
        }
    }
}

/// Whether each date is in a period, `[row][date]`. A period has the rows it is for, or `None` for
/// all, and its first and last date, or `None` for that of the data.
pub(crate) fn by_period<'a>(
    what: &str,
    periods: impl Iterator<Item = (&'a Option<Vec<String>>, &'a Option<String>, &'a Option<String>)>,
    rows: &[String],
    dates: &[String],
) -> Result<Vec<bool>> {
    let n = dates.len();
    let mut mask = vec![false; rows.len() * n];
    let find = |all: &[String], name: &str| {
        let unknown = || format!("{what} names `{name}`, but can only name {}", all.join(", "));
        all.iter().position(|x| x == name).ok_or_else(unknown)
    };
    for (names, start, end) in periods {
        let start = start.as_ref().map_or(Ok(0), |d| find(dates, d))?;
        let end = end.as_ref().map_or(Ok(n - 1), |d| find(dates, d))?;
        if start > end {
            return Err(format!("a period of {what} ends before it starts").into());
        }
        let selected = match names {
            Some(names) if names.is_empty() => {
                return Err(format!("a period of {what} is for an empty list").into());
            }
            Some(names) => names.iter().map(|x| find(rows, x)).collect::<std::result::Result<_, _>>()?,
            None => (0..rows.len()).collect::<Vec<_>>(),
        };
        for row in selected {
            mask[row * n + start..=row * n + end].fill(true);
        }
    }
    Ok(mask)
}

fn shuffled(rng: &mut StdRng, n: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..n).collect();
    order.shuffle(rng);
    order
}

fn draw(rng: &mut StdRng, n_geos: usize, n_times: usize, n: usize) -> Vec<bool> {
    let mut mask = vec![false; n_geos * n_times];
    for geo in mask.chunks_mut(n_times) {
        shuffled(rng, n_times)[..n].iter().for_each(|t| geo[*t] = true);
    }
    mask
}

/// Fills one geo after the other with the dates held out least so far. Then pairs of geos
/// trade dates, as geos filled in a row would otherwise never share any.
fn draw_balanced(rng: &mut StdRng, n_geos: usize, n_times: usize, n: usize) -> Vec<bool> {
    let mut mask = vec![false; n_geos * n_times];
    let mut n_held_out = vec![0; n_times];
    for g in shuffled(rng, n_geos) {
        let mut dates = shuffled(rng, n_times);
        dates.sort_by_key(|t| n_held_out[*t]);
        for t in &dates[..n] {
            mask[g * n_times + t] = true;
            n_held_out[*t] += 1;
        }
    }
    if n_geos < 2 {
        return mask;
    }
    for _ in 0..TRADES_PER_GEO * n_geos {
        let a = rng.random_range(0..n_geos);
        let b = (a + rng.random_range(1..n_geos)) % n_geos;
        let mut differ: Vec<usize> =
            (0..n_times).filter(|t| mask[a * n_times + t] != mask[b * n_times + t]).collect();
        differ.shuffle(rng);
        for (i, t) in differ.iter().enumerate() {
            let to_a = i < differ.len() / 2;
            mask[a * n_times + t] = to_a;
            mask[b * n_times + t] = !to_a;
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_draws_are_even() {
        let (n_geos, n_times, n) = (7, 30, 4);
        for (balanced, draw) in [(false, draw as fn(&mut StdRng, _, _, _) -> _), (true, draw_balanced)] {
            let mask: Vec<bool> = draw(&mut StdRng::seed_from_u64(1), n_geos, n_times, n);
            assert!(mask.chunks(n_times).all(|geo| geo.iter().filter(|h| **h).count() == n));
            let by_date = |t: usize| mask.iter().skip(t).step_by(n_times).filter(|h| **h).count();
            let (low, high) = ((0..n_times).map(by_date).min(), (0..n_times).map(by_date).max());
            assert_eq!(high.unwrap() - low.unwrap() <= 1, balanced);
        }
    }

    /// Saved models depend on it: if an update of the generator breaks this, keep the old one.
    #[test]
    fn the_draw_of_a_seed_never_changes() {
        let held_out = |mask: Vec<bool>| (0..mask.len()).filter(|i| mask[*i]).collect::<Vec<_>>();
        let plain = held_out(draw(&mut StdRng::seed_from_u64(1), 2, 10, 2));
        let balanced = held_out(draw_balanced(&mut StdRng::seed_from_u64(1), 3, 6, 2));
        assert_eq!((plain, balanced), (vec![0, 3, 16, 18], vec![2, 5, 7, 9, 12, 16]));
    }
}
