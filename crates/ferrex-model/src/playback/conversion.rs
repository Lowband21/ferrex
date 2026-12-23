//! What a server converts films with, and how much of it its owner allows.

use super::plan::Quality;
use serde::{Deserialize, Serialize};

/// Films that play as they are know no limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConversionLimits {
    /// Without this every app plays only what it can play as it is.
    pub convert: bool,
    /// Films whose picture is converted at the same time. `None` leaves it to
    /// what the machine manages.
    pub at_once: Option<u32>,
    /// The largest picture to make: one of [`Quality::REDUCED`].
    pub largest: Quality,
}

impl Default for ConversionLimits {
    fn default() -> Self {
        Self {
            convert: true,
            at_once: None,
            largest: Quality::P2160,
        }
    }
}

impl ConversionLimits {
    pub fn is_valid(&self) -> bool {
        self.at_once != Some(0) && Quality::REDUCED.contains(&self.largest)
    }
}

/// A graphics device or the processor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConverterStatus {
    pub name: String,
    /// What it can do and how fast, or what keeps it from being used and what
    /// to do about that.
    pub about: String,
    pub works: bool,
    /// What it does now: `in use`, `off`.
    pub state: String,
    /// Films it converts now.
    pub films: u32,
}
