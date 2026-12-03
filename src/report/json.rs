//! Versioned JSON serialization for [`BenchmarkReport`] and compiler probe inventories.
//!
//! Produces pretty-printed JSON suitable for CI pipelines, dashboards, and downstream
//! programmatic analysis.

use serde::Serialize;

use crate::catalog::{CompilerProbeReport, ProbeOutcome};
use crate::error::{Error, Result};
use crate::platform::PlatformInfo;
use crate::report::{BenchmarkReport, REPORT_SCHEMA_VERSION};

/// Serializable JSON wrapper for `cbench compilers --format json`.
#[derive(Debug, Serialize)]
struct InventoryJsonDocument<'a> {
    /// Schema version (`1`).
    schema_version: u32,
    /// Host operating system identifier.
    os: &'a str,
    /// Host CPU architecture identifier.
    arch: &'a str,
    /// Per-compiler probe records.
    compilers: Vec<InventoryJsonEntry<'a>>,
}

/// Single compiler entry inside [`InventoryJsonDocument`].
#[derive(Debug, Serialize)]
struct InventoryJsonEntry<'a> {
    /// Compiler identifier.
    id: &'a str,
    /// Human-readable compiler display name.
    name: &'a str,
    /// Language handled by this compiler.
    language: &'a str,
    /// Installation status and details.
    #[serde(flatten)]
    outcome: &'a ProbeOutcome,
}

/// Serializes `report` as pretty-printed JSON.
///
/// # Arguments
///
/// * `report` - Completed [`BenchmarkReport`].
///
/// # Returns
///
/// Returns the pretty-printed JSON string.
///
/// # Errors
///
/// Returns [`Error::Json`] if JSON serialization fails.
pub fn render_report(report: &BenchmarkReport) -> Result<String> {
    serde_json::to_string_pretty(report).map_err(Error::from)
}

/// Serializes `probes` and `platform` as pretty-printed JSON.
///
/// # Arguments
///
/// * `probes` - Discovered/missing compiler probe reports.
/// * `platform` - Host platform descriptor.
///
/// # Returns
///
/// Returns pretty-printed JSON describing all probed compilers.
///
/// # Errors
///
/// Returns [`Error::Json`] if JSON serialization fails.
pub fn render_inventory(probes: &[CompilerProbeReport], platform: &PlatformInfo) -> Result<String> {
    let entries = probes
        .iter()
        .map(|p| InventoryJsonEntry {
            id: p.spec.id.as_str(),
            name: p.spec.name.as_str(),
            language: p.spec.language.as_str(),
            outcome: &p.outcome,
        })
        .collect();

    let doc = InventoryJsonDocument {
        schema_version: REPORT_SCHEMA_VERSION,
        os: platform.os.as_str(),
        arch: platform.arch.as_str(),
        compilers: entries,
    };

    serde_json::to_string_pretty(&doc).map_err(Error::from)
}
