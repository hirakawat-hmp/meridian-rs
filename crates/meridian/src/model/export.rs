//! A model as Python's Meridian 2.3.0 saves it: an `MmmKernel` message of `mmm-proto-schema` 1.8.0.

use super::*;

mod netcdf;
mod proto;
use netcdf::Labels;
use proto::Message;

const MODEL_VERSION: &str = "2.3.0";
const SCHEMA_VERSION: &str = "1.8.0";
/// As many as Meridian's guide draws.
const N_PRIOR_DRAWS: usize = 500;

/// By field number in `PriorTfpDistributions`, from 1.
#[rustfmt::skip]
const PRIORS: [&str; 39] = [
    "knot_values", "tau_g_excl_baseline", "beta_m", "beta_rf", "eta_m", "eta_rf", "gamma_c", "xi_c",
    "alpha_m", "alpha_rf", "ec_m", "ec_rf", "slope_m", "slope_rf", "sigma", "roi_m", "roi_rf",
    "beta_om", "beta_orf", "eta_om", "eta_orf", "gamma_n", "xi_n", "alpha_om", "alpha_orf",
    "ec_om", "ec_orf", "slope_om", "slope_orf", "mroi_m", "mroi_rf", "contribution_m",
    "contribution_rf", "contribution_om", "contribution_orf", "contribution_n", "",
    "zeta_m", "zeta_rf",
];

/// A parameter as Python's Meridian names it.
pub struct Variable {
    pub name: String,
    pub dims: Vec<&'static str>,
    pub values: Vec<f64>,
}

/// Channels that Python keeps apart from the others.
struct Group {
    /// Of its parameters.
    suffix: &'static str,
    dim: &'static str,
    /// What `MarketingDataMetadata` calls its media.
    media: &'static [&'static str],
    /// Dimension of its channels with changepoints.
    changing_dim: &'static str,
    channels: Vec<usize>,
    /// Those with changepoints.
    changing: Vec<usize>,
    /// The prior type of the channels without changepoints, then of those with. Without any, that of
    /// the others.
    types: [PriorType; 2],
}

impl Model {
    /// The file that `load_meridian` of Python's Meridian reads. Without `chains`, it is a model that
    /// is not fitted yet. Reach is rounded to whole numbers, as in Python.
    pub fn to_python(&self, chains: &[ChainDraws]) -> Result<Vec<u8>> {
        let groups = self.groups()?;
        let mut draws =
            Message::default().bytes(2, self.inference(&groups, &[self.sample_prior(N_PRIOR_DRAWS, 0)]));
        if !chains.is_empty() {
            draws = draws.bytes(3, self.inference(&groups, chains));
        }
        let model = Message::default()
            .bytes(2, MODEL_VERSION)
            .bytes(24, SCHEMA_VERSION)
            .message(3, self.hyperparameters(&groups)?)
            .message(18, self.prior_distributions(&groups)?)
            .message(14, draws)
            // The settings of the EDA, all by default.
            .message(19, Message::default());
        let any = Message::default()
            .bytes(1, "type.googleapis.com/mmm.v1.model.meridian.MeridianModel")
            .message(2, model);
        Ok(Message::default().message(1, self.marketing_data(&groups)).message(2, any).0)
    }

    /// The parameters that Python's Meridian keeps, `[chain][draw]` and then as in their `dims`.
    pub fn python_draws(&self, chains: &[ChainDraws]) -> Result<Vec<Variable>> {
        Ok(self.variables(&self.groups()?, chains))
    }

    /// Those that have channels.
    fn groups(&self) -> Result<Vec<Group>> {
        let n_paid = self.data.channels.len();
        let mut out = vec![];
        for (suffix, dim, media, changing_dim, paid, frequency) in [
            ("m", "media_channel", ["media"].as_slice(), "changepoint_media_channel", true, false),
            ("rf", "rf_channel", &["reach", "frequency"], "changepoint_rf_channel", true, true),
            ("om", "organic_media_channel", &["organic_media"], "", false, false),
            ("orf", "organic_rf_channel", &["organic_reach", "organic_frequency"], "", false, true),
        ] {
            let is_in = |m: &usize| (*m < n_paid) == paid && self.frequency(*m).is_some() == frequency;
            let channels: Vec<usize> = (0..self.media.len()).filter(is_in).collect();
            let Some(first) = channels.first() else { continue };
            let (changing, steady): (Vec<usize>, Vec<usize>) =
                channels.iter().partition(|m| self.intervals[**m].len() > 1);
            let prior_type = |channels: &[usize]| {
                let one = self.prior_types[*channels.first().unwrap_or(first)];
                match channels.iter().find(|m| self.prior_types[**m] != one) {
                    Some(m) => Err(format!(
                        "Python's Meridian has one prior type for all {}s, so `{}` cannot have another one \
                         than `{}`",
                        dim.replace('_', " "),
                        self.data.channel_names()[*m],
                        self.data.channel_names()[channels[0]],
                    )),
                    None => Ok(one),
                }
            };
            let types = [prior_type(&steady)?, prior_type(&changing)?];
            out.push(Group { suffix, dim, media, changing_dim, channels, changing, types });
        }
        Ok(out)
    }

    fn marketing_data(&self, groups: &[Group]) -> Message {
        let data = &self.data;
        let (n_times, n_media_times) = (self.n_times, self.n_media_times);
        let names = data.channel_names();
        // The data have such a factor for a KPI that is a revenue.
        let is_revenue = data.revenue_per_kpi.as_ref().is_some_and(|r| r.iter().all(|r| *r == 1.0));
        let point = |(g, t): (usize, usize)| {
            let i = (t + n_times).checked_sub(n_media_times).map(|t| g * n_times + t);
            let media_i = g * n_media_times + t;
            let population = data.population[g];
            let geo = Message::default().bytes(1, &data.geos[g]).int(2, population.round() as u64);
            let mut out = Message::default()
                .message(1, geo.double(3, population))
                .message(2, interval(&data.media_times, &(t..t + 1)));
            let of = |s: &Series, i: usize| Message::default().bytes(1, &s.name).double(2, s.values[i]);
            if let Some(i) = i {
                out = out
                    .messages(3, data.controls.iter().map(|s| of(s, i)))
                    .messages(7, data.non_media_treatments.iter().map(|s| of(s, i)));
                let value = Message::default().double(1, data.kpi[i]);
                let kpi = Message::default();
                out = out.message(
                    5,
                    match &data.revenue_per_kpi {
                        _ if is_revenue => kpi.bytes(1, "revenue").message(2, value),
                        None => kpi.bytes(1, "non_revenue").message(3, value),
                        Some(r) => kpi.bytes(1, "non_revenue").message(3, value.double(2, r[i])),
                    },
                );
            }
            for (m, media) in data.media().enumerate() {
                let mut channel = Message::default().bytes(1, names[m]);
                channel = match media.frequency {
                    Some(f) => channel.int(2, media.units[media_i].round() as u64).double(3, f[media_i]),
                    None => channel.message(
                        2,
                        Message::default().bytes(1, "impressions").double(2, media.units[media_i]),
                    ),
                };
                if let (Some(c), Some(i)) = (data.channels.get(m), i) {
                    channel = channel.double(4, c.spend[i]);
                }
                out = out.message(if media.frequency.is_some() { 6 } else { 4 }, channel);
            }
            out
        };
        let dates = |name: &str, dates: &[String]| {
            Message::default().bytes(1, name).messages(2, dates.iter().map(|d| date(d)))
        };
        let channels = groups.iter().flat_map(|g| g.media.iter().map(move |media| (media, &g.channels)));
        let channels = channels.map(|(media, channels)| {
            channels.iter().fold(Message::default().bytes(1, media), |out, m| out.bytes(2, names[*m]))
        });
        let metadata = Message::default()
            .messages(1, [dates("time", &data.times), dates("media_time", &data.media_times)])
            .messages(3, channels)
            .texts(4, data.controls.iter().map(|c| &c.name))
            .bytes(5, if is_revenue { "revenue" } else { "non_revenue" })
            .texts(6, data.non_media_treatments.iter().map(|t| &t.name));
        let points = (0..self.n_geos).flat_map(|g| (0..n_media_times).map(move |t| (g, t)));
        Message::default().messages(1, points.map(point)).message(2, metadata)
    }

    fn hyperparameters(&self, groups: &[Group]) -> Result<Message> {
        let spec = &self.spec;
        let effects = |e: MediaEffects| if e == MediaEffects::Normal { 1 } else { 2 };
        let mut out = Message::default()
            .int(1, effects(spec.media_effects))
            .int(2, spec.hill_before_adstock.into())
            .int(3, spec.max_lag as u64)
            .int(4, spec.unique_sigma_for_each_geo.into())
            .int(37, spec.positive_total_baseline.into())
            .texts(33, &spec.population_scaled_controls)
            .texts(34, &spec.population_scaled_treatments);
        out = match &spec.knots {
            Knots::Default => out,
            Knots::Count(n) => out.int(28, *n as u64),
            // Those that were chosen, if they are automatic.
            knots => {
                let times = knots.times(self.n_times, self.data.is_national())?;
                let at = times.iter().fold(Message::default(), |out, t| out.int(1, *t as u64));
                out.message(29, at)
            }
        };
        if let Some(geo) = &spec.baseline_geo {
            out = out.bytes(8, geo);
        }

        let by_channel = |of: &dyn Fn(usize) -> &'static str| {
            let names = self.data.channel_names().into_iter().enumerate();
            names.fold(Message::default(), |out, (m, name)| {
                out.message(1, Message::default().bytes(1, name).bytes(2, of(m)))
            })
        };
        out = out
            .message(
                24,
                by_channel(&|m| match self.decay[m] {
                    Decay::Geometric => "geometric",
                    Decay::Binomial => "binomial",
                }),
            )
            .message(27, by_channel(&|m| if self.saturates[m] { "hill" } else { "none" }));

        let calibrated = calibrated_dates(&self.data, &spec.roi_calibration)?;
        let paid = |t: PriorType| match t {
            PriorType::Roi => 1,
            PriorType::Mroi => 2,
            PriorType::Coefficient => 3,
            PriorType::Contribution => 4,
        };
        let unpaid = |t: PriorType| if t == PriorType::Coefficient { 1 } else { 2 };
        for group in groups {
            let [steady, changing] = group.types;
            let (field, calibration, changing_field) = match group.suffix {
                "m" => (17, 30, 39),
                "rf" => (18, 31, 40),
                suffix => {
                    out = out.int(if suffix == "om" { 19 } else { 20 }, unpaid(steady));
                    continue;
                }
            };
            out = out.int(field, paid(steady));
            if !group.changing.is_empty() {
                out = out.int(changing_field, paid(changing));
            }
            let periods = group.channels.iter().filter_map(|m| {
                let periods = intervals_of(&self.data.media_times, calibrated[*m].as_ref()?);
                Some(Message::default().bytes(1, &self.data.channels[*m].name).messages(2, periods))
            });
            let periods = Message::default().messages(1, periods);
            if !periods.0.is_empty() {
                out = out.message(calibration, Message::default().message(2, periods));
            }
        }
        if let Some(t) = self.prior_types.get(self.media.len()) {
            out = out.int(21, unpaid(*t));
        }
        if let Some(t) = self.prior_types[self.media.len()..].windows(2).find(|t| t[0] != t[1]) {
            return Err(format!(
                "Python's Meridian has one prior type for all non-media treatments, not both {:?} and {:?}",
                t[0], t[1]
            )
            .into());
        }

        for (name, baseline) in &spec.treatment_baselines {
            let baseline = match baseline {
                TreatmentBaseline::Min => Message::default().int(2, 1),
                TreatmentBaseline::Max => Message::default().int(2, 2),
                TreatmentBaseline::Value(v) => Message::default().float(1, *v as f32),
            };
            out = out.entry(35, name, baseline);
        }
        for (name, dates) in &spec.changepoints {
            out = out.entry(38, name, Message::default().messages(1, dates.iter().map(|d| date(d))));
        }
        if self.has_changepoints() {
            out = out.int(41, effects(spec.changepoint_effects));
        }
        if let Some(held_out) = &self.held_out {
            let by_geo = held_out.chunks(self.n_times).zip(&self.data.geos);
            let by_geo = by_geo.filter(|(held_out, _)| held_out.contains(&true)).map(|(held_out, geo)| {
                Message::default().bytes(1, geo).messages(2, intervals_of(&self.data.times, held_out))
            });
            let periods = Message::default().messages(1, by_geo);
            out = out.message(32, Message::default().message(2, periods));
        }
        Ok(out)
    }

    fn prior_distributions(&self, groups: &[Group]) -> Result<Message> {
        let mut out = Message::default();
        let mut add = |name: &str, priors: &[Prior]| -> Result<()> {
            // A national model has none that vary between geos.
            let by_geo = ["eta", "xi", "tau"].iter().any(|p| name.starts_with(p));
            if priors.is_empty() || by_geo && self.data.is_national() {
                return Ok(());
            }
            let field = PRIORS.iter().position(|p| *p == name).expect("a prior of Python") + 1;
            out = std::mem::take(&mut out).message(field as u64, distribution_of(name, priors)?);
            Ok(())
        };
        for (name, block) in [
            ("knot_values", KNOTS),
            ("tau_g_excl_baseline", TAU),
            ("sigma", SIGMA),
            ("gamma_c", GAMMA),
            ("xi_c", XI),
            ("xi_n", TREATMENT_XI),
        ] {
            add(name, &self.priors[self.block(block)])?;
        }
        if let Some(t) = self.prior_types.get(self.media.len()) {
            add(treatment_effect(*t), &self.priors[self.block(TREATMENT)])?;
        }
        for group in groups {
            let of = |block: usize| -> Vec<Prior> {
                group.channels.iter().map(|m| self.priors[self.offsets[block] + m]).collect()
            };
            for (name, block) in [("alpha", ALPHA), ("ec", EC), ("slope", SLOPE), ("eta", ETA)] {
                add(&format!("{name}_{}", group.suffix), &of(block))?;
            }
            for prior_type in group.used_types() {
                // Without revenue per KPI, Python has the same default, but only if it is not given.
                let no_revenue = self.data.revenue_per_kpi.is_none();
                if prior_type == PriorType::Roi && self.spec.priors.roi_m.is_none() && no_revenue {
                    continue;
                }
                // Channels of the other type do not use theirs.
                let uses = |m: &usize| self.prior_types[*m] == prior_type;
                let mut priors = of(EFFECT);
                let first = priors[group.channels.iter().position(uses).expect("a channel of the type")];
                for (prior, _) in priors.iter_mut().zip(&group.channels).filter(|(_, m)| !uses(m)) {
                    *prior = first;
                }
                add(&group.effect(prior_type), &priors)?;
            }
            let changes = group.changing.iter().filter_map(|m| self.changes(*m));
            let zeta: Vec<Prior> = changes.map(|(_, zeta)| self.priors[zeta]).collect();
            add(&format!("zeta_{}", group.suffix), &zeta)?;
        }
        Ok(out)
    }

    /// Draws in the format of ArviZ.
    fn inference(&self, groups: &[Group], chains: &[ChainDraws]) -> Vec<u8> {
        let data = &self.data;
        let n_intervals = self.intervals.iter().map(Vec::len).max().unwrap_or(0);
        let names = |names: Vec<&str>| Labels::Names(names.into_iter().map(String::from).collect());
        let series = |all: &[Series]| Labels::Names(all.iter().map(|s| s.name.clone()).collect());
        let mut dims = vec![
            ("chain", Labels::Numbers(chains.len())),
            ("draw", Labels::Numbers(chains[0].draws.len())),
            ("geo", Labels::Names(data.geos.clone())),
            ("time", Labels::Names(data.times.clone())),
            ("knots", Labels::Numbers(self.block(KNOTS).len())),
            ("control_variable", series(&data.controls)),
            ("non_media_channel", series(&data.non_media_treatments)),
            ("changepoint_interval", Labels::Numbers(if self.has_changepoints() { n_intervals } else { 0 })),
        ];
        let channel_names = data.channel_names();
        for group in groups {
            let named = |channels: &[usize]| names(channels.iter().map(|m| channel_names[*m]).collect());
            dims.push((group.dim, named(&group.channels)));
            dims.push((group.changing_dim, named(&group.changing)));
        }
        dims.retain(|(_, labels)| labels.len() > 0);

        let mut variables = self.variables(groups, chains);
        variables.iter_mut().for_each(|v| v.dims.splice(..0, ["chain", "draw"]).for_each(drop));
        netcdf::write(&dims, &variables)
    }

    fn variables(&self, groups: &[Group], chains: &[ChainDraws]) -> Vec<Variable> {
        let of_chain = |chain: &ChainDraws| {
            let mut draws = chain.draws.iter().map(|theta| self.python_parameters(groups, theta));
            let first = draws.next().expect("a draw");
            draws.fold(first, |mut all, draw| {
                all.iter_mut().zip(draw).for_each(|(all, draw)| all.values.extend(draw.values));
                all
            })
        };
        let by_chain: Vec<Vec<Variable>> = std::thread::scope(|scope| {
            let threads: Vec<_> = chains.iter().map(|chain| scope.spawn(move || of_chain(chain))).collect();
            threads.into_iter().map(|t| t.join().expect("no panic")).collect()
        });
        let mut by_chain = by_chain.into_iter();
        let mut variables = by_chain.next().expect("a chain");
        for chain in by_chain {
            variables.iter_mut().zip(chain).for_each(|(all, chain)| all.values.extend(chain.values));
        }
        variables
    }

    /// The parameters that Python keeps, from those of one draw here.
    fn python_parameters(&self, groups: &[Group], theta: &[f64]) -> Vec<Variable> {
        let n_geos = self.n_geos;
        let mut out = vec![];
        let mut add = |name: &str, dims: &[&'static str], values: Vec<f64>| {
            out.push(Variable { name: name.into(), dims: dims.to_vec(), values });
        };
        let knot_values = &theta[self.block(KNOTS)];
        add("knot_values", &["knots"], knot_values.to_vec());
        add("mu_t", &["time"], self.intercepts(knot_values));
        let tau = &theta[self.block(TAU)];
        add("tau_g", &["geo"], (0..n_geos).map(|g| self.tau_index(g).map_or(0.0, |i| tau[i])).collect());
        let by_geo = self.spec.unique_sigma_for_each_geo && !self.data.is_national();
        add("sigma", if by_geo { &["geo"] } else { &[] }, theta[self.block(SIGMA)].to_vec());

        // `mean + scale * deviation`, `[geo][element]`, of blocks of `[element][geo]` deviations.
        let around = |means: &[f64], scales: &[f64], deviations: &[f64]| -> Vec<f64> {
            let of = |g: usize, i: usize| means[i] + scales[i] * deviations[i * n_geos + g];
            (0..n_geos).flat_map(|g| (0..means.len()).map(move |i| of(g, i))).collect()
        };
        if !self.controls.is_empty() {
            let (gamma, xi) = (&theta[self.block(GAMMA)], &theta[self.block(XI)]);
            add("gamma_c", &["control_variable"], gamma.to_vec());
            add("xi_c", &["control_variable"], xi.to_vec());
            let by_geo = around(gamma, xi, &theta[self.block(GAMMA_DEV)]);
            add("gamma_gc", &["geo", "control_variable"], by_geo);
        }
        if !self.treatments.is_empty() {
            let (xi, deviations) = (&theta[self.block(TREATMENT_XI)], &theta[self.block(TREATMENT_DEV)]);
            let mean = |n: usize| self.treatment_coefficients(n, theta)[0] - xi[n] * deviations[n * n_geos];
            let gamma: Vec<f64> = (0..self.treatments.len()).map(mean).collect();
            let dim = "non_media_channel";
            if !self.treatment_has_coefficient(0) {
                add("contribution_n", &[dim], theta[self.block(TREATMENT)].to_vec());
            }
            add("xi_n", &[dim], xi.to_vec());
            add("gamma_gn", &["geo", dim], around(&gamma, xi, deviations));
            add("gamma_n", &[dim], gamma);
        }

        let n_intervals = self.intervals.iter().map(Vec::len).max().unwrap_or(0);
        for group in groups {
            let suffix = group.suffix;
            let of = |block: usize| -> Vec<f64> {
                group.channels.iter().map(|m| theta[self.offsets[block] + m]).collect()
            };
            for (name, block) in [("alpha", ALPHA), ("ec", EC), ("slope", SLOPE), ("eta", ETA)] {
                add(&format!("{name}_{suffix}"), &[group.dim], of(block));
            }
            for prior_type in group.used_types().filter(|t| *t != PriorType::Coefficient) {
                let mut effect = of(EFFECT);
                for (x, m) in effect.iter_mut().zip(&group.channels) {
                    if self.prior_types[*m] != prior_type {
                        *x = f64::NAN;
                    }
                }
                add(&group.effect(prior_type), &[group.dim], effect);
            }
            let eta = of(ETA);
            let blocks = group.channels.iter().map(|m| self.offsets[BETA_DEV] + m * n_geos);
            let deviations: Vec<f64> = blocks.flat_map(|at| &theta[at..at + n_geos]).copied().collect();
            let mean = |(i, m): (usize, &usize)| {
                if self.prior_types[*m] == PriorType::Coefficient {
                    return theta[self.offsets[EFFECT] + m];
                }
                let first = self.channel_forward(*m, theta).beta[0];
                let first = if self.normal_effects[*m] { first } else { first.ln() };
                let change = self.changes(*m).map_or(0.0, |(varphi, zeta)| theta[zeta] * theta[varphi]);
                first - eta[i] * deviations[i * n_geos] - change
            };
            let beta: Vec<f64> = group.channels.iter().enumerate().map(mean).collect();
            // Before a change, if there are changepoints.
            let mut by_geo = around(&beta, &eta, &deviations);
            for (x, m) in by_geo.iter_mut().zip(group.channels.iter().cycle()) {
                if !self.normal_effects[*m] {
                    *x = x.exp();
                }
            }
            add(&format!("beta_{suffix}"), &[group.dim], beta);
            add(&format!("beta_g{suffix}"), &["geo", group.dim], by_geo);

            if group.changing.is_empty() {
                continue;
            }
            let (mut zetas, mut varphis) = (vec![], vec![]);
            for m in &group.changing {
                let (varphi, zeta) = self.changes(*m).expect("changepoints");
                zetas.push(theta[zeta]);
                varphis.extend(&theta[varphi..varphi + self.intervals[*m].len()]);
                // Python has as many for each channel, and leaves out the rest.
                varphis.resize(varphis.len().next_multiple_of(n_intervals), 0.0);
            }
            let dim = group.changing_dim;
            add(&format!("zeta_{suffix}"), &[dim], zetas);
            add(&format!("varphi_{suffix}"), &[dim, "changepoint_interval"], varphis);
        }
        out
    }
}

impl Group {
    fn used_types(&self) -> impl Iterator<Item = PriorType> {
        let [steady, changing] = self.types;
        std::iter::once(steady).chain((changing != steady).then_some(changing))
    }

    /// The parameter that a prior type is about.
    fn effect(&self, prior_type: PriorType) -> String {
        let name = match prior_type {
            PriorType::Roi => "roi",
            PriorType::Mroi => "mroi",
            PriorType::Contribution => "contribution",
            PriorType::Coefficient => "beta",
        };
        format!("{name}_{}", self.suffix)
    }
}

fn treatment_effect(prior_type: PriorType) -> &'static str {
    if prior_type == PriorType::Coefficient { "gamma_n" } else { "contribution_n" }
}

fn date(text: &str) -> Message {
    let parts = text.split('-').zip(1..);
    parts.fold(Message::default(), |out, (part, field)| out.int(field, part.parse().expect("a checked date")))
}

/// From the first of these dates to the one after the last, which is left out at the end of the data.
fn interval(dates: &[String], of: &Range<usize>) -> Message {
    let out = Message::default().message(1, date(&dates[of.start]));
    match dates.get(of.end) {
        Some(end) => out.message(2, date(end)),
        None => out,
    }
}

/// The dates that `mask` has.
fn intervals_of(dates: &[String], mask: &[bool]) -> Vec<Message> {
    let mut start = 0;
    let mut out = vec![];
    for run in mask.chunk_by(|a, b| a == b) {
        if run[0] {
            out.push(interval(dates, &(start..start + run.len())));
        }
        start += run.len();
    }
    out
}

/// A `TfpDistribution` of one value if all priors are the same, or else of one value for each.
fn distribution_of(name: &str, priors: &[Prior]) -> Result<Message> {
    use std::mem::discriminant;
    let priors = if priors.iter().all(|p| *p == priors[0]) { &priors[..1] } else { priors };
    let is_scalar = priors.len() == 1;
    if priors.iter().any(|p| discriminant(p) != discriminant(&priors[0])) {
        if priors.iter().any(|p| matches!(p, Prior::Fixed(_))) {
            return Err(
                format!("Python's Meridian cannot have `{name}` fixed for some elements alone").into()
            );
        }
        let each = priors.iter().map(|p| Ok(Message::default().message(6, distribution_of(name, &[*p])?)));
        let list = Message::default().messages(1, each.collect::<Result<Vec<_>>>()?);
        return Ok(tfp("IndependentMultivariateDistribution", name).entry(
            2,
            "distributions",
            Message::default().message(8, list),
        ));
    }
    let numbers = |of: &dyn Fn(&Prior) -> f64| {
        // A `TensorProto` of doubles.
        let shape = Message::default().int(1, priors.len() as u64);
        let shape = if is_scalar { Message::default() } else { Message::default().message(2, shape) };
        let bytes: Vec<u8> = priors.iter().flat_map(|p| of(p).to_le_bytes()).collect();
        Message::default().message(10, Message::default().int(1, 2).message(2, shape).bytes(4, bytes))
    };
    // By prior, its parameters in the order of `fields`.
    let parameters = |p: &Prior| match *p {
        Prior::Fixed(v) => [v, 0.0, 0.0, 0.0],
        Prior::Normal { mean, sd } => [mean, sd, 0.0, 0.0],
        Prior::HalfNormal { sd } => [sd, 0.0, 0.0, 0.0],
        Prior::LogNormal { mu, sigma } => [mu, sigma, 0.0, 0.0],
        Prior::ShiftedLogNormal { mu, sigma, shift } => [mu, sigma, shift, 0.0],
        Prior::Uniform { low, high } => [low, high, 0.0, 0.0],
        Prior::TruncatedNormal { mean, sd, low, high } => [mean, sd, low, high],
        Prior::Beta { a, b } => [a, b, 0.0, 0.0],
        Prior::Gamma { shape, rate } => [shape, rate, 0.0, 0.0],
    };
    let (kind, fields): (&str, &[&str]) = match priors[0] {
        Prior::Fixed(_) => ("Deterministic", &["loc"]),
        Prior::Normal { .. } => ("Normal", &["loc", "scale"]),
        Prior::HalfNormal { .. } => ("HalfNormal", &["scale"]),
        Prior::LogNormal { .. } | Prior::ShiftedLogNormal { .. } => ("LogNormal", &["loc", "scale"]),
        Prior::Uniform { .. } => ("Uniform", &["low", "high"]),
        Prior::TruncatedNormal { .. } => ("TruncatedNormal", &["loc", "scale", "low", "high"]),
        Prior::Beta { .. } => ("Beta", &["concentration1", "concentration0"]),
        Prior::Gamma { .. } => ("Gamma", &["concentration", "rate"]),
    };
    let out = fields
        .iter()
        .enumerate()
        .fold(tfp(kind, name), |out, (i, field)| out.entry(2, field, numbers(&|p| parameters(p)[i])));
    if !matches!(priors[0], Prior::ShiftedLogNormal { .. }) {
        return Ok(out);
    }
    let shift = Message::default().bytes(1, "Shift").entry(2, "shift", numbers(&|p| parameters(p)[2]));
    Ok(tfp("TransformedDistribution", name)
        .entry(2, "distribution", Message::default().message(6, out))
        .entry(2, "bijector", Message::default().message(7, shift)))
}

fn tfp(kind: &str, name: &str) -> Message {
    Message::default().bytes(1, kind).entry(2, "name", Message::default().bytes(4, name))
}
