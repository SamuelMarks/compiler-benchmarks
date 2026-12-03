//! Shields.io coverage badge formatting and `README.md` shield synchronization.
//!
//! Computes and maintains `% doc coverage` and `% test coverage` Markdown shields in
//! repository documentation without external badge-generation scripts.

use std::path::Path;

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::io::FileSystem;

/// Identifies which coverage shield is being rendered or synchronized in Markdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoverageShieldKind {
    /// Documentation coverage shield (`![doc coverage](...)`).
    DocCoverage,
    /// Automated test coverage shield (`![test coverage](...)`).
    TestCoverage,
}

impl CoverageShieldKind {
    /// Returns the Markdown image alt-text label for this shield kind.
    ///
    /// # Returns
    ///
    /// Returns `"doc coverage"` or `"test coverage"`.
    #[must_use]
    pub const fn alt_text(self) -> &'static str {
        match self {
            Self::DocCoverage => "doc coverage",
            Self::TestCoverage => "test coverage",
        }
    }

    /// Returns the Shields.io badge URL prefix up to the percentage value token.
    ///
    /// # Returns
    ///
    /// Returns the canonical `https://img.shields.io/badge/<label>-` prefix.
    #[must_use]
    pub const fn badge_url_prefix(self) -> &'static str {
        match self {
            Self::DocCoverage => "https://img.shields.io/badge/doc%20coverage-",
            Self::TestCoverage => "https://img.shields.io/badge/test%20coverage-",
        }
    }
}

/// Validated finite coverage percentage bounded within `0.0..=100.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoveragePercentage(
    /// Underlying percentage value in `[0.0, 100.0]`.
    f64,
);

impl CoveragePercentage {
    /// Validates and constructs a [`CoveragePercentage`] from a floating-point value.
    ///
    /// # Arguments
    ///
    /// * `percent` - Candidate percentage in `0.0..=100.0`.
    ///
    /// # Returns
    ///
    /// Returns a validated [`CoveragePercentage`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidMetricValue`] if `percent` is `NaN`, infinite, negative, or `> 100.0`.
    pub fn try_new(percent: f64) -> Result<Self> {
        if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
            return Err(Error::InvalidMetricValue {
                metric: "coverage_percentage",
                value: percent.to_string(),
                reason: "must be finite and within 0.0..=100.0",
            });
        }
        Ok(Self(percent))
    }

    /// Computes a [`CoveragePercentage`] from `covered` and `total` entity counts.
    ///
    /// # Arguments
    ///
    /// * `covered` - Number of documented or test-covered entities.
    /// * `total` - Total number of auditable entities (`0` yields `100.0%`).
    ///
    /// # Returns
    ///
    /// Returns the computed [`CoveragePercentage`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidMetricValue`] if `covered > total`.
    pub fn from_counts(covered: u64, total: u64) -> Result<Self> {
        if total == 0 {
            return Ok(Self(100.0));
        }
        if covered > total {
            return Err(Error::InvalidMetricValue {
                metric: "coverage_counts",
                value: format!("{covered}/{total}"),
                reason: "covered count cannot exceed total count",
            });
        }
        #[allow(clippy::cast_precision_loss)]
        let raw = ((covered as f64) / (total as f64)) * 100.0;
        Ok(Self(raw.clamp(0.0, 100.0)))
    }

    /// Returns the raw floating-point percentage in `0.0..=100.0`.
    ///
    /// # Returns
    ///
    /// Returns the inner `f64` percentage value.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }

    /// Returns the smaller of `self` and `other`.
    ///
    /// # Arguments
    ///
    /// * `other` - Second [`CoveragePercentage`] to compare against `self`.
    ///
    /// # Returns
    ///
    /// Returns whichever [`CoveragePercentage`] has the lower numeric value.
    #[must_use]
    pub const fn min(self, other: Self) -> Self {
        if self.0 <= other.0 { self } else { other }
    }

    /// Selects the Shields.io status color corresponding to this coverage tier.
    ///
    /// # Returns
    ///
    /// Returns `"brightgreen"`, `"green"`, `"yellow"`, `"orange"`, or `"red"`.
    #[must_use]
    pub const fn badge_color(self) -> &'static str {
        if self.0 >= 95.0 {
            "brightgreen"
        } else if self.0 >= 80.0 {
            "green"
        } else if self.0 >= 60.0 {
            "yellow"
        } else if self.0 >= 40.0 {
            "orange"
        } else {
            "red"
        }
    }

    /// Formats the numeric percentage without `%` (`"100"` for whole numbers, `"98.5"` otherwise).
    ///
    /// # Returns
    ///
    /// Returns the concise numeric string rounded to at most one decimal place.
    #[must_use]
    pub fn format_value(self) -> String {
        let rounded_tenths = (self.0 * 10.0).round() / 10.0;
        if (rounded_tenths - rounded_tenths.round()).abs() < 1e-9 {
            format!("{rounded_tenths:.0}")
        } else {
            format!("{rounded_tenths:.1}")
        }
    }
}

/// Renders a complete Shields.io Markdown image tag for `kind` and `percentage`.
///
/// # Arguments
///
/// * `kind` - Coverage shield category (`DocCoverage` or `TestCoverage`).
/// * `percentage` - Validated coverage percentage to display.
///
/// # Returns
///
/// Returns Markdown such as `"![doc coverage](https://img.shields.io/badge/doc%20coverage-100%25-brightgreen)"`.
#[must_use]
pub fn render_shield_markdown(kind: CoverageShieldKind, percentage: CoveragePercentage) -> String {
    format!(
        "![{}]({}{}%25-{})",
        kind.alt_text(),
        kind.badge_url_prefix(),
        percentage.format_value(),
        percentage.badge_color()
    )
}

/// Inserts or updates a coverage shield inside `markdown`, preserving surrounding content.
///
/// When a shield matching `kind` already exists, only that badge token is replaced in-place.
/// Otherwise, the rendered shield is inserted immediately beneath a leading `# ...` heading
/// (grouping cleanly alongside any existing shields) or prepended at the top of `markdown`.
///
/// # Arguments
///
/// * `markdown` - Existing `README.md` Markdown content (may be empty).
/// * `kind` - Coverage shield category to add or update.
/// * `percentage` - Newly measured coverage percentage.
///
/// # Returns
///
/// Returns the updated Markdown document string.
#[must_use]
pub fn upsert_shield_in_markdown(
    markdown: &str,
    kind: CoverageShieldKind,
    percentage: CoveragePercentage,
) -> String {
    let rendered = render_shield_markdown(kind, percentage);
    let full_prefix = format!("![{}]({}", kind.alt_text(), kind.badge_url_prefix());
    if let Some((before, rest)) = markdown.split_once(&full_prefix)
        && let Some((_old_tail, after)) = rest.split_once(')')
    {
        return format!("{before}{rendered}{after}");
    }
    insert_missing_shield(markdown, &rendered)
}

/// Inserts `rendered` into `markdown` when no prior shield of the same kind was present.
///
/// # Arguments
///
/// * `markdown` - Existing Markdown document text.
/// * `rendered` - Pre-rendered Markdown badge image tag.
///
/// # Returns
///
/// Returns `markdown` with `rendered` placed beneath any top `# ` heading or at the start.
fn insert_missing_shield(markdown: &str, rendered: &str) -> String {
    if markdown.trim().is_empty() {
        return format!("{rendered}\n");
    }
    if let Some(rest) = markdown.strip_prefix("# ") {
        return match rest.split_once('\n') {
            Some((heading, body)) => {
                let trimmed = body.trim_start_matches('\n');
                if trimmed.is_empty() {
                    format!("# {heading}\n\n{rendered}\n")
                } else if trimmed.starts_with("![") {
                    match trimmed.split_once('\n') {
                        Some((first_badge, after_badge)) => {
                            format!("# {heading}\n\n{first_badge}\n{rendered}\n{after_badge}")
                        }
                        None => format!("# {heading}\n\n{trimmed}\n{rendered}\n"),
                    }
                } else {
                    format!("# {heading}\n\n{rendered}\n\n{trimmed}")
                }
            }
            None => format!("{markdown}\n\n{rendered}\n"),
        };
    }
    format!("{rendered}\n\n{markdown}")
}

/// Synchronizes a coverage shield in `readme_path` on `fs`, writing only when content changes.
///
/// # Arguments
///
/// * `fs` - Filesystem implementation used to read and write `readme_path`.
/// * `readme_path` - Path to `README.md`.
/// * `kind` - Coverage shield category to add or update.
/// * `percentage` - Measured coverage percentage.
///
/// # Returns
///
/// Returns `Ok(true)` if `readme_path` was created or modified, or `Ok(false)` if already up to date.
///
/// # Errors
///
/// Returns [`Error::Io`] if reading an existing file or writing updated contents fails.
pub fn sync_readme_shield(
    fs: &dyn FileSystem,
    readme_path: &Path,
    kind: CoverageShieldKind,
    percentage: CoveragePercentage,
) -> Result<bool> {
    let existing = if fs.exists(readme_path) {
        fs.read_to_string(readme_path)?
    } else {
        String::new()
    };
    let updated = upsert_shield_in_markdown(&existing, kind, percentage);
    if updated == existing {
        return Ok(false);
    }
    fs.write_bytes(readme_path, updated.as_bytes())?;
    Ok(true)
}

/// Single `covered` / `count` pair inside a `cargo llvm-cov --json --summary-only` export.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
struct LlvmCovCounter {
    /// Total instrumentable entities.
    count: u64,
    /// Covered entities executed during the test run.
    covered: u64,
}

/// Aggregated metric counters inside `totals` of a `cargo llvm-cov` JSON dataset.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
struct LlvmCovSummary {
    /// Line coverage counter.
    lines: LlvmCovCounter,
    /// Function coverage counter.
    functions: LlvmCovCounter,
    /// Region coverage counter.
    regions: LlvmCovCounter,
    /// Branch coverage counter (zero when branch instrumentation is disabled).
    #[serde(default)]
    branches: LlvmCovCounter,
}

/// Dataset entry within the top-level `data` array of `cargo llvm-cov` JSON output.
#[derive(Debug, Deserialize)]
struct LlvmCovDataset {
    /// Crate-wide summary counters.
    totals: LlvmCovSummary,
}

/// Root JSON structure emitted by `cargo llvm-cov --json --summary-only`.
#[derive(Debug, Deserialize)]
struct LlvmCovExport {
    /// Coverage datasets recorded in the export.
    data: Vec<LlvmCovDataset>,
}

/// Parses `cargo llvm-cov --json --summary-only` output into a [`CoveragePercentage`].
///
/// Computes the conservative minimum percentage across lines, functions, regions, and
/// (when branch instrumentation is active) branches.
///
/// # Arguments
///
/// * `json_payload` - Raw JSON text produced by `cargo llvm-cov --json --summary-only`.
///
/// # Returns
///
/// Returns the minimum [`CoveragePercentage`] across all active coverage dimensions.
///
/// # Errors
///
/// Returns [`Error::Json`] if `json_payload` is malformed, [`Error::EmptyMeasurements`] if
/// `data` is empty, or [`Error::InvalidMetricValue`] if any counter reports `covered > count`.
pub fn parse_llvm_cov_summary_percent(json_payload: &str) -> Result<CoveragePercentage> {
    let export: LlvmCovExport = serde_json::from_str(json_payload)?;
    let Some(dataset) = export.data.first() else {
        return Err(Error::EmptyMeasurements {
            context: "llvm-cov summary data".to_string(),
        });
    };
    let totals = dataset.totals;
    let line_pct = CoveragePercentage::from_counts(totals.lines.covered, totals.lines.count)?;
    let fn_pct = CoveragePercentage::from_counts(totals.functions.covered, totals.functions.count)?;
    let region_pct = CoveragePercentage::from_counts(totals.regions.covered, totals.regions.count)?;
    let mut min_pct = line_pct.min(fn_pct).min(region_pct);
    if totals.branches.count > 0 {
        let branch_pct =
            CoveragePercentage::from_counts(totals.branches.covered, totals.branches.count)?;
        min_pct = min_pct.min(branch_pct);
    }
    Ok(min_pct)
}
