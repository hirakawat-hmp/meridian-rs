//! Google Meridian (marketing mix modeling), rewritten in Rust.
//!
//! Covers national and geo models of Meridian 2.3.0 with paid and organic media,
//! controls and ROI priors, sampled with NUTS; their analysis and budget optimization;
//! and full-funnel models, which add effects through a brand-equity variable.

pub mod analysis;
pub mod data;
pub mod model;
pub mod optimize;
pub mod prior;
pub mod sample;
pub mod transform;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
