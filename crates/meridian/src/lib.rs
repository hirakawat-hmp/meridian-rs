//! Google Meridian (marketing mix modeling), rewritten in Rust.
//!
//! Covers the base model of Meridian 2.3.0: national and geo models with paid
//! media, controls and ROI priors, sampled with NUTS.

pub mod data;
pub mod model;
pub mod prior;
pub mod sample;
pub mod transform;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;
