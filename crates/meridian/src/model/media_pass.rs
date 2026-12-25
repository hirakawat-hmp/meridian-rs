//! Adstock and Hill of all channels with their derivatives, for the sampler, which spends most of
//! its time on them. [`Model::transform`](super::Model::transform) does the same for all else.
//!
//! A SIMD vector holds one time period of several geos, a tile. So geometric adstock can be a
//! recursion over time, which takes no longer with more lags. A channel has only three parameters,
//! so the derivatives go forward with the values, and the backward pass only combines sums.
//!
//! Functions given a `Simd` have to be `inline(always)`, and their loops must not be in closures:
//! otherwise each instruction becomes a call, which is some 20 times slower.

use std::ops::{Add, Mul, Range};

use pulp::bytemuck::{cast_slice, cast_slice_mut};
use pulp::{Arch, Simd, WithSimd};

use crate::transform::{Decay, decay_weights};

/// Calls a function with the widest vectors that the CPU has.
macro_rules! dispatch {
    ($f:ident($pass:expr, $($name:ident: $type:ty = $x:expr),*)) => {{
        struct Call<'a>(&'a MediaPass, $($type),*);
        impl WithSimd for Call<'_> {
            type Output = ();
            #[inline(always)]
            fn with_simd<S: Simd>(self, simd: S) {
                let Call(pass, $($name),*) = self;
                $f(simd, pass, $($name),*)
            }
        }
        Arch::new().dispatch(Call($pass, $($x),*))
    }};
}

/// Over the times of a cell, of the value and its derivatives in ec, slope and alpha.
type Sums = [f64; 4];

/// What does not depend on the parameters.
///
/// Rows are `[time][lane]`. They begin with the `early` periods before the first of the KPI that adstock
/// reaches back to, where `scale` is 0, and are filled up to a multiple of 4.
#[derive(Debug, Clone, Default)]
pub struct MediaPass {
    n_geos: usize,
    n_times: usize,
    n_lags: usize,
    row: usize,
    /// Zeros before each row of input, so that adstock can look back from its start.
    lead: usize,
    early: usize,
    channels: Vec<Channel>,
    /// `x` and `reach` of each channel. `x` is a logarithm if a Hill with a free slope is first.
    inputs: Vec<[Aligned; 2]>,
    /// Outcome per unit of the scaled KPI.
    scale: Aligned,
}

#[derive(Debug, Clone)]
pub struct Channel {
    pub decay: Decay,
    pub saturates: bool,
    pub slope_is_free: bool,
    pub hill_first: bool,
    /// Of the intervals with a coefficient each. A cell is an interval of a geo.
    pub ends: Vec<usize>,
    /// Media, or frequency if there is any, `[geo][media_time]`.
    pub x: Vec<f64>,
    /// What the saturated frequency is multiplied by. Empty without frequency.
    pub reach: Vec<f64>,
}

/// The results of one evaluation. Its memory is used again for the next.
#[derive(Debug, Clone, Default)]
pub struct Pass {
    /// By channel and cell, of the outputs times the outcome per unit of the scaled KPI.
    pub unit: Vec<Vec<Sums>>,
    /// The same, but times the derivative given to [`MediaPass::pull`].
    pub pulled: Vec<Vec<Sums>>,
    /// `[alpha, ec, slope]` by channel.
    params: Vec<[f64; 3]>,
    /// `[tile][channel]`, with a row for each of [`Sums`].
    outputs: Aligned,
    d: Aligned,
    hilled: Aligned,
    line: Aligned,
}

impl Channel {
    /// Whether the last step is `y / (y + ec)`. All derivatives then follow from the value and one row,
    /// so those in ec and slope are left out of the outputs.
    fn is_linear_last(&self) -> bool {
        !self.hill_first && !self.slope_is_free
    }

    /// In each geo.
    fn n_cells(&self) -> usize {
        self.ends.len() - 1
    }

    fn cells(&self) -> impl Iterator<Item = (usize, Range<usize>)> {
        self.ends.windows(2).map(|ends| ends[0]..ends[1]).enumerate()
    }
}

impl MediaPass {
    /// `scale` is the outcome per unit of the scaled KPI, `[geo][time]`. Media have `n_media_times`, with
    /// the last ones those of the KPI.
    pub fn new(n_geos: usize, n_times: usize, n_media_times: usize, n_lags: usize, scale: &[f64]) -> Self {
        let early = (n_media_times - n_times).min(n_lags - 1);
        let (row, lead) = ((early + n_times).next_multiple_of(4), n_lags.next_multiple_of(4));
        let mut pass = MediaPass { n_geos, n_times, n_lags, row, lead, early, ..Default::default() };
        pass.scale = pass.grouped(scale, 0);
        pass
    }

    pub fn push(&mut self, mut channel: Channel) {
        // Without Hill, the order does not matter.
        channel.hill_first |= !channel.saturates;
        channel.slope_is_free &= channel.saturates;
        let (mut x, mut reach) = (std::mem::take(&mut channel.x), std::mem::take(&mut channel.reach));
        reach.resize(x.len(), 1.0);
        if channel.hill_first && channel.slope_is_free {
            for (x, reach) in x.iter_mut().zip(&mut reach) {
                // shortcut: a reach of 0 makes the value and all derivatives 0 without media, where a slope
                // below 1 is infinitely steep. Upstream gets NaN there; revisit if a channel with a sampled
                // slope has long runs without media.
                (*x, *reach) = if *x > 0.0 { (x.ln(), *reach) } else { (0.0, 0.0) };
            }
        }
        self.inputs.push([self.grouped(&x, self.lead), self.grouped(&reach, self.lead)]);
        channel.ends.insert(0, 0);
        channel.ends.iter_mut().for_each(|end| *end += self.early);
        self.channels.push(channel);
    }

    /// From `[geo][time]` to tiles.
    fn grouped(&self, x: &[f64], lead: usize) -> Aligned {
        let mut out = Aligned::default();
        dispatch!(group(self, x: &'a [f64] = x, lead: usize = lead, out: &'a mut Aligned = &mut out));
        out
    }

    /// Sets the outputs and [`Pass::unit`], given `[alpha, ec, slope]` by channel.
    pub fn forward(&self, params: &[[f64; 3]], out: &mut Pass) {
        out.params.clear();
        out.params.extend_from_slice(params);
        dispatch!(forward(self, out: &'a mut Pass = out));
    }

    /// Adds the values times `beta`, by channel and cell, to `[geo][time]`.
    pub fn add_values(&self, beta: &[&[f64]], out: &mut Pass, expected: &mut [f64]) {
        dispatch!(add_values(
            self, beta: &'a [&'a [f64]] = beta, out: &'a mut Pass = out, to: &'a mut [f64] = expected
        ));
    }

    /// Sets [`Pass::pulled`], given the derivative in what [`Self::add_values`] adds to.
    pub fn pull(&self, d: &[f64], out: &mut Pass) {
        dispatch!(pull(self, d: &'a [f64] = d, out: &'a mut Pass = out));
    }

    /// If adstock of channel `m` can be a recursion: 1 over the sum of its weights, and the derivative
    /// of its logarithm in alpha. A recursion leaves rounding errors of the size of past media. A free
    /// slope would blow these up where little is left, so then adstock goes lag by lag.
    fn recursion(&self, m: usize, alpha: f64) -> Option<(f64, f64)> {
        let c = &self.channels[m];
        let (mut sum, mut d_sum) = (0.0, 0.0);
        for _ in 0..self.n_lags {
            (sum, d_sum) = (sum * alpha + 1.0, d_sum * alpha + sum);
        }
        (c.decay == Decay::Geometric && (c.hill_first || !c.slope_is_free))
            .then_some((1.0 / sum, -d_sum / sum))
    }

    /// In alpha, ec and slope of channel `m`, if the derivative in its value is `beta` times that given
    /// to [`Self::pull`], plus `d_unit` times the outcome per unit of the scaled KPI.
    pub fn gradient(&self, m: usize, out: &Pass, beta: &[f64], d_unit: &[f64]) -> [f64; 3] {
        let mut sums = [0.0; 4];
        for (((d, unit), beta), d_unit) in out.pulled[m].iter().zip(&out.unit[m]).zip(beta).zip(d_unit) {
            for i in 0..4 {
                sums[i] += d[i] * beta + unit[i] * d_unit;
            }
        }
        let ([value, by_ec, by_slope, by_alpha], [alpha, ec, slope]) = (sums, out.params[m]);
        // The outputs lack what alpha does through the sum of the weights, and slope through ec^slope.
        let by_gain = if self.channels[m].is_linear_last() { by_ec } else { value };
        let by_alpha = by_alpha + self.recursion(m, alpha).unwrap_or_default().1 * by_gain;
        let (slope, by_slope) =
            if self.channels[m].slope_is_free { (slope, by_slope - ec.ln() * by_ec) } else { (1.0, 0.0) };
        [by_alpha, -slope / ec * by_ec, by_slope]
    }
}

/// Numbers that start at a multiple of 64 bytes. Vectors across cache lines take some 17% longer.
#[derive(Debug, Clone, Default)]
struct Aligned {
    data: Vec<f64>,
    start: usize,
}

impl Aligned {
    fn resize(&mut self, n: usize) {
        if self.data.len() != n + 7 {
            self.data = vec![0.0; n + 7];
            self.start = self.data.as_ptr().align_offset(64).min(7);
        }
    }

    /// Part `tile` of those with `n` vectors.
    #[inline(always)]
    fn tile<S: Simd>(&self, tile: usize, n: usize) -> &[S::f64s] {
        &S::as_simd_f64s(&self.data[self.start..]).0[tile * n..][..n]
    }

    #[inline(always)]
    fn tile_mut<S: Simd>(&mut self, tile: usize, n: usize) -> &mut [S::f64s] {
        &mut S::as_mut_simd_f64s(&mut self.data[self.start..]).0[tile * n..][..n]
    }
}

/// See [`MediaPass::grouped`]. Keeps the last times, which end with those of the KPI.
#[inline(always)]
fn group<S: Simd>(_: S, pass: &MediaPass, x: &[f64], lead: usize, out: &mut Aligned) {
    let (lanes, row, n) = (S::F64_LANES, lead + pass.row, x.len() / pass.n_geos);
    let end = pass.early + pass.n_times;
    let used = n.min(end);
    out.resize(pass.n_geos.div_ceil(lanes) * row * lanes);
    for (tile, x) in x.chunks(lanes * n).enumerate() {
        let out: &mut [f64] = cast_slice_mut(out.tile_mut::<S>(tile, row));
        // Another model may have used the memory.
        out.fill(0.0);
        let out = &mut out[(lead + end - used) * lanes..][..used * lanes];
        // Lanes without a geo repeat one. Nothing reads them.
        let geos: [&[f64]; 8] = std::array::from_fn(|lane| &x[lane * n % x.len()..][n - used..n]);
        for (t, out) in out.chunks_exact_mut(lanes).enumerate() {
            for lane in 0..lanes {
                out[lane] = geos[lane][t];
            }
        }
    }
}

#[inline(always)]
fn forward<S: Simd>(simd: S, pass: &MediaPass, out: &mut Pass) {
    let (n, long, n_channels) = (pass.row, pass.lead + pass.row, pass.channels.len());
    let n_tiles = pass.n_geos.div_ceil(S::F64_LANES);
    out.outputs.resize(4 * n_channels * n_tiles * n * S::F64_LANES);
    out.unit.resize(n_channels, vec![]);
    out.hilled.resize(3 * long * S::F64_LANES);
    for line in rows::<_, 3>(out.hilled.tile_mut::<S>(0, 3 * long)) {
        line[..pass.lead].fill(simd.splat_f64s(0.0));
    }
    out.line.resize(n * S::F64_LANES);
    let mut adstocks = vec![];
    for (m, c) in pass.channels.iter().enumerate() {
        adstocks.push(Adstock::new(simd, pass, m, out.params[m][0]));
        out.unit[m].resize(pass.n_geos * c.n_cells(), [0.0; 4]);
    }
    for tile in 0..n_tiles {
        let scale = pass.scale.tile::<S>(tile, n);
        for (m, c) in pass.channels.iter().enumerate() {
            let (adstock, [_, ec, slope]) = (&adstocks[m], out.params[m]);
            let [x, reach] = pass.inputs[m].each_ref().map(|x| x.tile::<S>(tile, long));
            let outputs = out.outputs.tile_mut::<S>(tile * n_channels + m, 4 * n);
            let hilled = out.hilled.tile_mut::<S>(0, 3 * long);
            if c.is_linear_last() {
                // The recursion leaves out the gain, so ec is divided by it.
                adstock.run([x], Some(ec / adstock.gain), outputs);
            } else if c.hill_first {
                let to = rows(hilled).map(|x| &mut x[pass.lead..]);
                hill(simd, c, [ec, slope, adstock.gain], [x, reach].map(|x| &x[pass.lead..]), to);
                adstock.run::<3>(rows(hilled).map(|x| &*x), None, outputs);
            } else {
                adstock.run([x], None, outputs);
                let [value, by_ec, by_slope, by_alpha] = rows(outputs);
                let [log, some, _] = rows(hilled).map(|x| &mut x[pass.lead..]);
                let [y, d, l, s] = [&mut *value, &mut *by_alpha, &mut *log, &mut *some].map(cast_slice_mut);
                for i in 0..y.len() {
                    let known: f64 = y[i];
                    (l[i], s[i]) = if known > 0.0 { (known.ln(), 1.0) } else { (0.0, 0.0) };
                    // In this order, as the inverse of what is left of old media may be infinite.
                    d[i] = if known > 0.0 { d[i] / known * slope } else { 0.0 };
                }
                hill(simd, c, [ec, slope, 1.0], [log, some], [value, by_ec, by_slope]);
                for (d, spread) in by_alpha.iter_mut().zip(by_ec) {
                    *d = simd.mul_f64s(*d, *spread);
                }
            }
            let to = &mut out.unit[m][tile * S::F64_LANES * c.n_cells()..];
            sums(simd, c, scale, outputs, to, &mut out.line);
        }
    }
}

#[inline(always)]
fn add_values<S: Simd>(simd: S, pass: &MediaPass, beta: &[&[f64]], out: &mut Pass, expected: &mut [f64]) {
    let (lanes, n, t) = (S::F64_LANES, pass.row, pass.n_times);
    let total = out.line.tile_mut::<S>(0, n);
    for (tile, expected) in expected.chunks_mut(lanes * t).enumerate() {
        total.fill(simd.splat_f64s(0.0));
        for (m, (c, beta)) in pass.channels.iter().zip(beta).enumerate() {
            let values = out.outputs.tile::<S>(4 * (tile * pass.channels.len() + m), n);
            let beta = &beta[tile * lanes * c.n_cells()..];
            for (i, cell) in c.cells() {
                let mut by_lane = [simd.splat_f64s(0.0)];
                for (to, beta) in cast_slice_mut(&mut by_lane).iter_mut().zip(beta.chunks(c.n_cells())) {
                    *to = beta[i];
                }
                for (to, y) in total[cell.clone()].iter_mut().zip(&values[cell]) {
                    *to = simd.mul_add_e_f64s(by_lane[0], *y, *to);
                }
            }
        }
        let total = cast_slice::<_, f64>(&total[pass.early..]);
        for (lane, expected) in expected.chunks_exact_mut(t).enumerate() {
            for (to, x) in expected.iter_mut().zip(total.chunks_exact(lanes)) {
                *to += x[lane];
            }
        }
    }
}

#[inline(always)]
fn pull<S: Simd>(simd: S, pass: &MediaPass, d: &[f64], out: &mut Pass) {
    group(simd, pass, d, 0, &mut out.d);
    out.pulled.clone_from(&out.unit);
    for tile in 0..pass.n_geos.div_ceil(S::F64_LANES) {
        let d = out.d.tile::<S>(tile, pass.row);
        for (m, c) in pass.channels.iter().enumerate() {
            let outputs = out.outputs.tile::<S>(tile * pass.channels.len() + m, 4 * pass.row);
            let to = &mut out.pulled[m][tile * S::F64_LANES * c.n_cells()..];
            sums(simd, c, d, outputs, to, &mut out.line);
        }
    }
}

#[inline(always)]
fn rows<T, const K: usize>(x: &mut [T]) -> [&mut [T]; K] {
    let mut rows = x.chunks_exact_mut(x.len() / K);
    [(); K].map(|_| rows.next().unwrap())
}

/// Of the outputs `y` times `v` by cell.
#[inline(always)]
fn sums<S: Simd>(simd: S, c: &Channel, v: &[S::f64s], y: &[S::f64s], to: &mut [Sums], line: &mut Aligned) {
    let n = v.len();
    let y: [&[S::f64s]; 4] = std::array::from_fn(|k| &y[k * n..][..n]);
    for (i, cell) in c.cells() {
        let pairs = cell.start / 2..cell.end.div_ceil(2);
        let mut v = v;
        if c.n_cells() > 1 {
            let masked = line.tile_mut::<S>(0, n);
            masked[2 * pairs.start..2 * pairs.end].fill(simd.splat_f64s(0.0));
            masked[cell.clone()].copy_from_slice(&v[cell]);
            v = masked;
        }
        let mut sums = [Pair::all(simd, 0.0); 4];
        if c.is_linear_last() {
            for i in pairs {
                let (v, h) = (Pair::get(simd, v, i), Pair::get(simd, y[0], i));
                // v (1 - h), as the derivative of h in y is (1 - h) / (y + ec).
                let left = v.less(v, h);
                sums[0] = sums[0].plus(v, h);
                sums[1] = sums[1].plus(left, h);
                sums[3] = sums[3].plus(left, Pair::get(simd, y[3], i));
            }
        } else {
            for i in pairs {
                for k in 0..4 {
                    sums[k] = sums[k].plus(Pair::get(simd, v, i), Pair::get(simd, y[k], i));
                }
            }
        }
        for (k, Pair(_, [a, b])) in sums.into_iter().enumerate() {
            for (to, sum) in to.chunks_exact_mut(c.n_cells()).zip(cast_slice(&[simd.add_f64s(a, b)])) {
                to[i][k] = *sum;
            }
        }
    }
}

struct Adstock<'a, S: Simd> {
    simd: S,
    pass: &'a MediaPass,
    /// With their derivatives in alpha. Empty for a recursion.
    weights: (Vec<f64>, Vec<f64>),
    /// Factors of the last result, and of what leaves the window in the value and the derivative.
    recursion: Option<[S::f64s; 3]>,
    /// What the results still have to be multiplied by.
    gain: f64,
}

impl<'a, S: Simd> Adstock<'a, S> {
    #[inline(always)]
    fn new(simd: S, pass: &'a MediaPass, m: usize, alpha: f64) -> Self {
        let before = -alpha.powi(pass.n_lags as i32 - 1);
        let by = [alpha, alpha * before, pass.n_lags as f64 * before].map(|x| simd.splat_f64s(x));
        let (sums, decay) = (pass.recursion(m, alpha), pass.channels[m].decay);
        let weights =
            if sums.is_some() { Default::default() } else { decay_weights(decay, alpha, pass.n_lags) };
        let (recursion, gain) = (sums.map(|_| by), sums.map_or(1.0, |sums| sums.0));
        Adstock { simd, pass, weights, recursion, gain }
    }

    /// Writes adstock of each of `xs` to the rows of `outputs`, and to the last row the derivative of the
    /// first in alpha. With `linear_ec`, the first goes through Hill, and the last row is over `y + ec`.
    #[inline(always)]
    fn run<const K: usize>(&self, xs: [&[S::f64s]; K], linear_ec: Option<f64>, outputs: &mut [S::f64s]) {
        let (simd, lead, n, recursion) = (self.simd, self.pass.lead, self.pass.row, self.recursion);
        let to: [_; 4] = rows(outputs);
        let [new, old] = [lead, lead - self.pass.n_lags].map(|at| xs.map(|x| &x[at..][..n]));
        let zero = ([simd.splat_f64s(0.0); K], simd.splat_f64s(0.0));
        let plus = |x, a, b| simd.mul_add_e_f64s(a, b, x);
        let (mut last_y, mut last_d) = zero;
        for i in 0..n / 2 {
            let (mut y, mut d) = ([Pair::all(simd, 0.0); K], Pair::all(simd, 0.0));
            for j in 0..2 {
                let t = 2 * i + j;
                if let Some([alpha, leaves, d_leaves]) = recursion {
                    last_d = plus(plus(last_y[0], d_leaves, old[0][t]), alpha, last_d);
                    for k in 0..K {
                        last_y[k] = plus(plus(new[k][t], leaves, old[k][t]), alpha, last_y[k]);
                    }
                } else {
                    (last_y, last_d) = zero;
                    for (lag, (w, dw)) in self.weights.0.iter().zip(&self.weights.1).enumerate() {
                        last_d = plus(last_d, simd.splat_f64s(*dw), xs[0][lead + t - lag]);
                        for k in 0..K {
                            last_y[k] = plus(last_y[k], simd.splat_f64s(*w), xs[k][lead + t - lag]);
                        }
                    }
                }
                d.1[j] = last_d;
                for k in 0..K {
                    y[k].1[j] = last_y[k];
                }
            }
            if let Some(ec) = linear_ec {
                let r = (y[0] + Pair::all(simd, ec)).inverse();
                (y[0], d) = (y[0] * r, d * r);
            }
            for k in 0..K {
                y[k].put(to[k], i);
            }
            d.put(to[3], i);
        }
    }
}

/// Hill of `x` times `reach` and its derivatives in `ln(z)` and slope, where `z = (x / ec)^slope`. The
/// latter lacks the part of `ln(ec)`. With a free slope, `x` is a logarithm.
#[inline(always)]
fn hill<S: Simd>(simd: S, c: &Channel, by: [f64; 3], from: [&[S::f64s]; 2], to: [&mut [S::f64s]; 3]) {
    let ([ec, slope, gain], [x, reach], all) = (by, from, |x| Pair::all(simd, x));
    for i in 0..x.len() / 2 {
        let (x, reach) = (Pair::get(simd, x, i), Pair::get(simd, reach, i) * all(gain));
        let (mut h, mut spread, mut d_slope) = (x * reach, all(0.0), all(0.0));
        if c.slope_is_free {
            let z = all(-slope * ec.ln()).plus(x, all(slope)).exp();
            let r = (z + all(1.0)).inverse();
            h = z * r * reach;
            spread = h * r;
            d_slope = spread * x;
        } else if c.saturates {
            let r = (x + all(ec)).inverse();
            h = h * r;
            spread = h * r * all(ec);
        }
        h.put(to[0], i);
        spread.put(to[1], i);
        d_slope.put(to[2], i);
    }
}

/// Two time periods, as two inverses cost one division.
#[derive(Clone, Copy)]
struct Pair<S: Simd>(S, [S::f64s; 2]);

macro_rules! operator {
    ($op:ident, $f:ident, $by:ident) => {
        impl<S: Simd> $op for Pair<S> {
            type Output = Self;
            #[inline(always)]
            fn $f(self, b: Self) -> Self {
                Pair(self.0, [self.0.$by(self.1[0], b.1[0]), self.0.$by(self.1[1], b.1[1])])
            }
        }
    };
}
operator!(Add, add, add_f64s);
operator!(Mul, mul, mul_f64s);

impl<S: Simd> Pair<S> {
    #[inline(always)]
    fn all(simd: S, x: f64) -> Self {
        Pair(simd, [simd.splat_f64s(x); 2])
    }

    #[inline(always)]
    fn get(simd: S, from: &[S::f64s], i: usize) -> Self {
        Pair(simd, from.as_chunks().0[i])
    }

    #[inline(always)]
    fn put(self, to: &mut [S::f64s], i: usize) {
        to.as_chunks_mut().0[i] = self.1;
    }

    /// `self + a * b`
    #[inline(always)]
    fn plus(self, a: Self, b: Self) -> Self {
        let plus = |i: usize| self.0.mul_add_e_f64s(a.1[i], b.1[i], self.1[i]);
        Pair(self.0, [plus(0), plus(1)])
    }

    /// `self - a * b`
    #[inline(always)]
    fn less(self, a: Self, b: Self) -> Self {
        let less = |i: usize| self.0.negate_mul_add_e_f64s(a.1[i], b.1[i], self.1[i]);
        Pair(self.0, [less(0), less(1)])
    }

    #[inline(always)]
    fn inverse(self) -> Self {
        let Pair(simd, [a, b]) = self;
        let r = simd.div_f64s(simd.splat_f64s(1.0), simd.mul_f64s(a, b));
        Pair(simd, [simd.mul_f64s(r, b), simd.mul_f64s(r, a)])
    }

    /// To a relative error of 1e-11. Limited so that 2^k and the products of [`Self::inverse`] are finite;
    /// Hill is 0 or 1 long before.
    #[inline(always)]
    fn exp(self) -> Self {
        let Pair(simd, x) = self;
        let (low, high) = (simd.splat_f64s(-170.0), simd.splat_f64s(170.0));
        let x = Pair(simd, x.map(|x| simd.min_f64s(simd.max_f64s(x, low), high)));
        let all = |x| Self::all(simd, x);
        // Adding 1.5 * 2^52 rounds to a whole number k, which is then in the lowest bits.
        let shift = all(6755399441055744.0);
        let mut power = shift.plus(x, all(std::f64::consts::LOG2_E));
        let r = x.plus(power + all(-6755399441055744.0), all(-std::f64::consts::LN_2));
        // The Taylor series of exp(r), up to r^9 / 9!, times 2^k.
        let mut coefficient = 1.0 / 362880.0;
        let mut y = all(coefficient);
        for k in (1..=9).rev() {
            coefficient *= k as f64;
            y = all(coefficient).plus(y, r);
        }
        for k in cast_slice_mut::<_, f64>(&mut power.1) {
            *k = f64::from_bits(k.to_bits().wrapping_add(1023) << 52);
        }
        y * power
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transform::{adstock, hill_all};

    /// With numbers of geos and times around those that fill a vector, and all kinds of channels.
    #[test]
    fn matches_adstock_and_hill() {
        let mut out = Pass::default();
        for n_geos in 1..=9 {
            for (n_times, n_media_times, n_lags) in [(1, 1, 1), (7, 7, 3), (10, 12, 9), (8, 13, 4)] {
                let series = |n: usize, seed: f64| -> Vec<f64> {
                    let wave = (0..n_geos * n).map(|i| (i as f64 * seed).sin());
                    wave.map(|x| if x < -0.5 { 0.0 } else { x + 0.6 }).collect()
                };
                let scale = series(n_times, 0.9);
                let mut pass = MediaPass::new(n_geos, n_times, n_media_times, n_lags, &scale);
                for kind in 0..16 {
                    let is = |bit: usize| kind >> bit & 1 == 1;
                    pass.push(Channel {
                        decay: if is(0) { Decay::Geometric } else { Decay::Binomial },
                        saturates: kind != 0,
                        slope_is_free: is(1),
                        hill_first: is(2) || is(3),
                        ends: if n_times > 1 && kind % 3 == 0 {
                            vec![n_times / 2, n_times]
                        } else {
                            vec![n_times]
                        },
                        x: series(n_media_times, 1.7 + kind as f64),
                        reach: if is(3) { series(n_media_times, 2.3) } else { vec![] },
                    });
                }
                let at = |params: [f64; 3], m: usize| -> Vec<f64> {
                    let (kind, [alpha, ec, slope]) = (&pass.channels[m], params);
                    let hill = |x: &[f64]| if kind.saturates { hill_all(x, ec, slope) } else { x.to_vec() };
                    let mut x = series(n_media_times, 1.7 + m as f64);
                    if kind.hill_first {
                        x = hill(&x);
                    }
                    if m >= 8 {
                        x.iter_mut().zip(series(n_media_times, 2.3)).for_each(|(x, reach)| *x *= reach);
                    }
                    let mut y = vec![0.0; scale.len()];
                    let (weights, _) = decay_weights(kind.decay, alpha, n_lags);
                    for (x, y) in x.chunks(n_media_times).zip(y.chunks_mut(n_times)) {
                        adstock(x, &weights, y);
                    }
                    if kind.hill_first { y } else { hill(&y) }
                };
                let slope = |m: usize| if pass.channels[m].slope_is_free { 1.4 } else { 1.0 };
                let params: Vec<[f64; 3]> = (0..16).map(|m| [0.6, 0.8, slope(m)]).collect();
                pass.forward(&params, &mut out);
                let d = series(n_times, 0.3);
                pass.pull(&d, &mut out);
                for (m, params) in params.iter().enumerate() {
                    let ones = |i: usize| vec![(i == m) as u8 as f64; out.unit[i].len()];
                    let beta: Vec<Vec<f64>> = (0..16).map(ones).collect();
                    let mut y = vec![0.0; scale.len()];
                    pass.add_values(&beta.iter().map(|b| &b[..]).collect::<Vec<_>>(), &mut out, &mut y);
                    let expected = at(*params, m);
                    assert!(y.iter().zip(&expected).all(|(a, b)| (a - b).abs() < 1e-10), "{n_geos} {m}");
                    let total = |i: usize| {
                        let mut ends = [*params; 2];
                        ends[0][i] -= 1e-5;
                        ends[1][i] += 1e-5;
                        let [low, high] = ends.map(|params| {
                            let y = at(params, m);
                            y.iter()
                                .zip(d.iter().zip(&scale))
                                .map(|(y, (d, s))| y * (d + 2.0 * s))
                                .sum::<f64>()
                        });
                        (high - low) / 2e-5
                    };
                    let gradient = pass.gradient(m, &out, &beta[m], &vec![2.0; beta[m].len()]);
                    for (i, gradient) in
                        gradient.into_iter().take(if params[2] == 1.0 { 2 } else { 3 }).enumerate()
                    {
                        let expected = total(i);
                        assert!(
                            (gradient - expected).abs() < 1e-6 * (1.0 + expected.abs()),
                            "{n_geos} {m} {i}"
                        );
                    }
                }
            }
        }
    }

    /// The weights at the longest lags are too small for their inverses to be finite.
    #[test]
    fn next_to_nothing_left_after_adstock() {
        let mut pass = MediaPass::new(1, 9, 9, 8, &[1.0; 9]);
        pass.push(Channel {
            decay: Decay::Binomial,
            saturates: true,
            slope_is_free: true,
            hill_first: false,
            ends: vec![9],
            x: vec![1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            reach: vec![],
        });
        let mut out = Pass::default();
        pass.forward(&[[1.0 / 343.5, 1.0, 1.5]], &mut out);
        pass.pull(&[1.0; 9], &mut out);
        let gradient = pass.gradient(0, &out, &[1.0], &[0.0]);
        assert!(gradient.iter().all(|g| g.is_finite()), "{gradient:?}");
    }
}
