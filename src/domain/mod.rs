//! Domain types, validation, and pure business rules shared by every layer.
//!
//! Modules here are plain data and pure functions: they MUST NOT contain SQL,
//! HTTP, RSX, or Dioxus signal code.
pub mod address;
pub mod backup;
pub mod calendar;
pub mod catalog;
pub mod civil_time;
pub mod cost_basis;
pub mod csv;
pub mod date_presets;
pub mod date_selection;
pub mod encryption;
pub mod exchange;
pub mod flow;
pub mod health;
pub mod interface_settings;
pub mod price;
pub mod secret;
pub mod security_settings;
pub mod table;
pub mod theme;
pub mod transaction;

use serde::{Deserialize, Serialize};

/// One progress report from a service workflow.
///
/// `total == None` (or `Some(0)`) means the work is not measurable yet.
#[allow(dead_code)] // Consumed by the linked workflow and transport slices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProgressUpdate {
    pub completed: u64,
    pub total: Option<u64>,
}

#[allow(dead_code)] // Consumed by the linked workflow and transport slices.
impl ProgressUpdate {
    pub(crate) const fn indeterminate() -> Self {
        Self {
            completed: 0,
            total: None,
        }
    }

    pub(crate) const fn determinate(completed: u64, total: u64) -> Self {
        if total == 0 {
            return Self::indeterminate();
        }
        Self {
            completed,
            total: Some(total),
        }
    }
}
