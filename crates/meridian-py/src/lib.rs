//! The Rust side of the Python package `meridian_rs`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use meridian::data::{Channel, InputData, OrganicChannel, Series};
use meridian::model::{Model, ModelSpec};
use meridian::sample::{SampleSettings, Step, sample_posterior_while};
use numpy::{
    IntoPyArray, PyArray1, PyReadonlyArray2, PyReadonlyArray3, PyReadonlyArray4, PyUntypedArrayMethods,
};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

/// [`InputData`], from a dictionary.
#[derive(FromPyObject)]
#[pyo3(from_item_all)]
struct Data {
    geos: Vec<String>,
    times: Vec<String>,
    media_times: Vec<String>,
    kpi: Vec<f64>,
    revenue_per_kpi: Option<Vec<f64>>,
    population: Vec<f64>,
    controls: Vec<(String, Vec<f64>)>,
    /// Name, media or reach, frequency, and spend.
    #[expect(clippy::type_complexity)]
    channels: Vec<(String, Vec<f64>, Option<Vec<f64>>, Vec<f64>)>,
    organic_media: Vec<(String, Vec<f64>, Option<Vec<f64>>)>,
    non_media_treatments: Vec<(String, Vec<f64>)>,
}

impl From<Data> for InputData {
    fn from(d: Data) -> InputData {
        let series = |all: Vec<(String, Vec<f64>)>| {
            all.into_iter().map(|(name, values)| Series { name, values }).collect()
        };
        let paid = |(name, media, frequency, spend)| Channel { name, media, frequency, spend };
        let organic = |(name, media, frequency)| OrganicChannel { name, media, frequency };
        InputData {
            geos: d.geos,
            times: d.times,
            media_times: d.media_times,
            kpi: d.kpi,
            revenue_per_kpi: d.revenue_per_kpi,
            population: d.population,
            controls: series(d.controls),
            channels: d.channels.into_iter().map(paid).collect(),
            organic_media: d.organic_media.into_iter().map(organic).collect(),
            non_media_treatments: series(d.non_media_treatments),
        }
    }
}

fn error(e: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// Two dictionaries of arrays, `[chain][draw]` and then as in Meridian: the parameters and the
/// statistics of the sampler. `spec` is a [`ModelSpec`] in JSON. Calls `on_draws` from time to time
/// with the draws per chain so far, tuning included.
#[pyfunction]
#[expect(clippy::too_many_arguments)]
fn sample<'py>(
    py: Python<'py>,
    data: Data,
    spec: &str,
    n_chains: usize,
    n_tune: usize,
    n_keep: usize,
    target_accept: f64,
    seed: u64,
    on_draws: Option<Py<PyAny>>,
) -> PyResult<(Bound<'py, PyDict>, Bound<'py, PyDict>)> {
    let spec: ModelSpec = serde_json::from_str(spec).map_err(error)?;
    let model = Model::new(&data.into(), &spec).map_err(error)?;
    let settings = SampleSettings { n_chains, n_tune, n_keep, target_accept, seed };
    let (variables, chains, lp) = py.detach(|| {
        let chains = watch(&on_draws, n_chains, |go_on| sample_posterior_while(&model, &settings, go_on))?;
        let lp = |theta: &Vec<f64>| model.log_posterior(theta, &mut vec![0.0; theta.len()]);
        let lp: Vec<f64> = chains.iter().flat_map(|c| &c.draws).map(lp).collect();
        Ok::<_, PyErr>((model.python_draws(&chains).map_err(error)?, chains, lp))
    })?;

    let draws = PyDict::new(py);
    for v in variables {
        draws.set_item(v.name, v.values.into_pyarray(py))?;
    }
    let steps = || chains.iter().flat_map(|c| &c.steps);
    let of = |value: fn(&Step) -> f64| steps().map(value).collect::<Vec<_>>().into_pyarray(py);
    let stats = PyDict::new(py);
    stats.set_item("target_log_prob", lp.into_pyarray(py))?;
    stats.set_item("step_size", of(|s| s.step_size))?;
    stats.set_item("n_steps", of(|s| s.n_steps as f64))?;
    stats.set_item("diverging", of(|s| s.diverging.into()))?;
    Ok((draws, stats))
}

/// Runs `work` on another thread, so that this one can report its draws and stop it on Ctrl+C.
fn watch<T: Send>(
    on_draws: &Option<Py<PyAny>>,
    n_chains: usize,
    work: impl FnOnce(&(dyn Fn() -> bool + Sync)) -> meridian::Result<T> + Send,
) -> PyResult<T> {
    let (n_draws, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let go_on = || {
        n_draws.fetch_add(1, Ordering::Relaxed);
        !stop.load(Ordering::Relaxed)
    };
    std::thread::scope(|scope| {
        let work = scope.spawn(|| work(&go_on));
        let mut result = Ok(());
        while !work.is_finished() {
            std::thread::sleep(Duration::from_millis(50));
            if result.is_ok() {
                result = Python::attach(|py| {
                    py.check_signals()?;
                    if let Some(on_draws) = on_draws {
                        on_draws.call1(py, (n_draws.load(Ordering::Relaxed) / n_chains,))?;
                    }
                    Ok(())
                });
                stop.store(result.is_err(), Ordering::Relaxed);
            }
        }
        let done = work.join().map_err(|_| error("the sampling panicked"))?;
        result.and(done.map_err(error))
    })
}

/// The part of `media`, `[batch or 1][geo][time][channel]`, that is of a batch.
fn batch_of(media: &[f64], n: usize, batch: usize) -> &[f64] {
    if media.len() == n { media } else { &media[batch * n..][..n] }
}

/// Media with the effects of earlier times, `[batch][geo][time][channel]`. `weights` is
/// `[batch][channel][lag]`, from the longest lag.
#[pyfunction]
fn adstock<'py>(
    py: Python<'py>,
    media: PyReadonlyArray4<'py, f64>,
    weights: PyReadonlyArray3<'py, f64>,
    n_times: usize,
) -> PyResult<Bound<'py, PyArray1<f64>>> {
    let &[_, n_geos, n_media_times, n_channels] = media.shape() else { unreachable!() };
    let &[n_batches, _, n_lags] = weights.shape() else { unreachable!() };
    let (media, weights) = (media.as_slice()?, weights.as_slice()?);
    let mut out = vec![0.0; n_batches * n_geos * n_times * n_channels];
    py.detach(|| {
        for (batch, out) in out.chunks_mut(n_geos * n_times * n_channels).enumerate() {
            let media = batch_of(media, n_geos * n_media_times * n_channels, batch);
            let weights = &weights[batch * n_channels * n_lags..];
            for lag in 0..n_lags {
                let weights: Vec<f64> = (0..n_channels).map(|c| weights[c * n_lags + lag]).collect();
                for geo in 0..n_geos {
                    let media = &media[(geo * n_media_times + lag) * n_channels..][..n_times * n_channels];
                    let out = &mut out[geo * n_times * n_channels..][..n_times * n_channels];
                    for (out, media) in out.chunks_exact_mut(n_channels).zip(media.chunks_exact(n_channels)) {
                        for ((out, x), weight) in out.iter_mut().zip(media).zip(&weights) {
                            *out += x * weight;
                        }
                    }
                }
            }
        }
    });
    Ok(out.into_pyarray(py))
}

/// Saturated `media`, `[batch or 1][geo][time][channel]`. `ec` and `slope` are `[batch][channel]`.
#[pyfunction]
fn hill<'py>(
    py: Python<'py>,
    media: PyReadonlyArray4<'py, f64>,
    ec: PyReadonlyArray2<'py, f64>,
    slope: PyReadonlyArray2<'py, f64>,
) -> PyResult<Bound<'py, PyArray1<f64>>> {
    let n_batches = ec.shape()[0];
    let n_channels = ec.shape()[1];
    let n: usize = media.shape()[1..].iter().product();
    let (media, ec, slope) = (media.as_slice()?, ec.as_slice()?, slope.as_slice()?);
    let mut out = vec![0.0; n_batches * n];
    py.detach(|| {
        for (batch, out) in out.chunks_mut(n).enumerate() {
            let media = batch_of(media, n, batch);
            for c in 0..n_channels {
                let slope = slope[batch * n_channels + c];
                let half = ec[batch * n_channels + c].powf(slope);
                let of_channel = media[c..].iter().step_by(n_channels);
                for (out, &x) in out[c..].iter_mut().step_by(n_channels).zip(of_channel) {
                    let x = if slope == 1.0 { x } else { x.powf(slope) };
                    *out = x / (x + half);
                }
            }
        }
    });
    Ok(out.into_pyarray(py))
}

/// By channel, the sum of `weight` times the media that a multiplier of spend saturates. `media`, its
/// `power` with the slope, and `weight` are `[batch][geo][time][channel]`. `half`, the `ec` with that
/// power, and `multiplier_power` are `[batch][channel]`.
#[pyfunction]
#[expect(clippy::too_many_arguments)]
fn grid_row(
    py: Python,
    media: PyReadonlyArray4<f64>,
    power: PyReadonlyArray4<f64>,
    weight: PyReadonlyArray4<f64>,
    half: PyReadonlyArray2<f64>,
    multiplier_power: PyReadonlyArray2<f64>,
    multiplier: Vec<f64>,
    is_hill: Vec<bool>,
) -> PyResult<Vec<f64>> {
    let n_channels = multiplier.len();
    let n: usize = media.shape()[1..].iter().product();
    let (media, power, weight) = (media.as_slice()?, power.as_slice()?, weight.as_slice()?);
    let (half, multiplier_power) = (half.as_slice()?, multiplier_power.as_slice()?);
    let mut out = vec![0.0; n_channels];
    py.detach(|| {
        for batch in 0..half.len() / n_channels {
            let part = |x| batch_of(x, n, batch).chunks_exact(n_channels);
            let half = &half[batch * n_channels..];
            let multiplier_power = &multiplier_power[batch * n_channels..];
            for ((media, power), weight) in part(media).zip(part(power)).zip(part(weight)) {
                for c in 0..n_channels {
                    let x = multiplier_power[c] * power[c];
                    let x = if is_hill[c] { x / (x + half[c]) } else { multiplier[c] * media[c] };
                    out[c] += x * weight[c];
                }
            }
        }
    });
    Ok(out)
}

#[pymodule]
fn _rust(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(sample, m)?)?;
    m.add_function(wrap_pyfunction!(adstock, m)?)?;
    m.add_function(wrap_pyfunction!(hill, m)?)?;
    m.add_function(wrap_pyfunction!(grid_row, m)?)
}
