//! Google Meridian (marketing mix modeling), rewritten in Rust.
//!
//! Covers national and geo models of Meridian 2.3.0 with paid and organic media,
//! controls and ROI priors, sampled with NUTS; checks of the data before the fit and of the
//! fitted model; its analysis and budget optimization; and full-funnel models, which add effects through a brand-equity variable.

pub mod analysis;
pub mod calibration;
pub mod data;
pub mod eda;
pub mod health;
pub mod holdout;
mod knots;
pub mod model;
pub mod optimize;
pub mod plan;
pub mod prior;
pub mod sample;
pub mod transform;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
