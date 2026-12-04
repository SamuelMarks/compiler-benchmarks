//! Benchmark report data structures, human-readable unit formatters, and multi-format exporters.
//!
//! Renders [`BenchmarkReport`] and compiler probe inventories into structured **JSON**,
//! tidy **CSV**, and GitHub-Flavored **Markdown** tables.

/// Tidy flat CSV report and compiler-inventory exporter.
pub mod csv_report;
/// Versioned JSON report and compiler-inventory exporter.
pub mod json;
/// GitHub-Flavored Markdown report and compiler-inventory exporter.
pub mod markdown;
/// Multi-platform release aggregation and Markdown renderer.
pub mod release;
/// Shields.io coverage badge formatting, `llvm-cov` parsing, and `README.md` synchronization.
pub mod shields;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::catalog::CompilerProbeReport;
use crate::error::Result;
use crate::model::{EdgPhaseBreakdown, PipelineTaxonomy};
use crate::platform::PlatformInfo;
use crate::stats::{PhaseStats, RelativeComparison};
use crate::toolchain::CompilerSourceOrigin;
use crate::types::{
    BackendSelection, ByteSize, CompilerDisplayName, CompilerId, CompilerOriginKind,
    DetectedVersion, DurationSeconds, LanguageId, OptimizationProfile, ReportFormat, RunScope,
    SuiteName, TestKind, TestName,
};

/// Current JSON report schema version (`1`).
pub const REPORT_SCHEMA_VERSION: u32 = 1;

/// Host platform and execution configuration metadata recorded in a [`BenchmarkReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentMetadata {
    /// Canonical operating system label (`"linux"`, `"windows"`, `"macos"`, etc.).
    pub os: String,
    /// Canonical CPU architecture label (`"x86_64"`, `"aarch64"`, etc.).
    pub arch: String,
    /// Active compiler optimization profile.
    pub profile: OptimizationProfile,
    /// Requested measurement backend selection.
    pub backend_selection: BackendSelection,
    /// Executed lifecycle scope (`FullBenchmark` or `VerifyOnly`).
    pub scope: RunScope,
}

/// Summary of an active compiler included in a [`BenchmarkReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledCompilerSummary {
    /// Canonical compiler ID.
    pub id: CompilerId,
    /// Human-readable compiler display name.
    pub name: CompilerDisplayName,
    /// Programming language handled by this compiler.
    pub language: LanguageId,
    /// Resolved executable path on disk.
    pub executable: PathBuf,
    /// Single-line version banner reported by `--version` or provenance metadata.
    pub version: DetectedVersion,
    /// Resolution tier provenance (`SystemPath`, `SiblingWip`, or `GithubRelease`).
    #[serde(default)]
    pub origin: CompilerSourceOrigin,
    /// Optional `(Frontend, BackendFamily, OptimizerFamily)` pipeline taxonomy.
    #[serde(default)]
    pub taxonomy: Option<PipelineTaxonomy>,
}

/// Full lifecycle measurement record for one `(test_name, compiler_id)` pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompilerBenchmarkRecord {
    /// Compiler identifier.
    pub compiler_id: CompilerId,
    /// Human-readable compiler name.
    pub compiler_name: CompilerDisplayName,
    /// Probed compiler version banner.
    pub compiler_version: DetectedVersion,
    /// Resolution tier (`system-path`, `sibling-wip`, `github-release`).
    #[serde(default)]
    pub compiler_origin: CompilerOriginKind,
    /// Source language compiled/executed.
    pub language: LanguageId,
    /// Optional `(Frontend, BackendFamily, OptimizerFamily)` pipeline taxonomy.
    #[serde(default)]
    pub taxonomy: Option<PipelineTaxonomy>,
    /// Optimization profile applied.
    pub profile: OptimizationProfile,
    /// `true` when output correctness was verified and matched expectations.
    pub verified: bool,
    /// Size of the compiled output artifact in bytes (`None` for direct interpreters and syntax-only frontends).
    pub artifact_size_bytes: Option<ByteSize>,
    /// Size of any generated `.int.c` / `.int.cpp` intermediate source in bytes (`TranspiledAheadOfTime`).
    #[serde(default)]
    pub intermediate_size_bytes: Option<ByteSize>,
    /// End-to-end compilation phase statistics (`None` in `VerifyOnly` mode or for direct interpreters).
    pub compile_stats: Option<PhaseStats>,
    /// Stage-1 transpilation statistics (`cpfe --c-be` / `cpfe-cp`), when `TranspiledAheadOfTime`.
    #[serde(default)]
    pub stage1_compile_stats: Option<PhaseStats>,
    /// Stage-2 downstream C/C++ compiler statistics (`clang` / `gcc`), when `TranspiledAheadOfTime`.
    #[serde(default)]
    pub stage2_compile_stats: Option<PhaseStats>,
    /// Internal EDG `cpfe --timing` front-end vs. back-end CPU/wall split, when available.
    #[serde(default)]
    pub edg_phase_breakdown: Option<EdgPhaseBreakdown>,
    /// Program execution phase statistics (`None` in `VerifyOnly` or compile/frontend-only modes).
    pub execution_stats: Option<PhaseStats>,
    /// Relative compile-time ratio compared to the fastest compiler in the same language.
    pub relative_compile_within_language: Option<RelativeComparison>,
    /// Relative compile-time ratio compared to the fastest compiler across all languages in the test.
    pub relative_compile_overall: Option<RelativeComparison>,
    /// Relative compile-time ratio compared to the fastest pipeline sharing the same [`crate::types::CompilerFrontend`].
    #[serde(default)]
    pub relative_compile_within_frontend: Option<RelativeComparison>,
    /// Relative compile-time ratio compared to the fastest pipeline sharing the same [`crate::types::OptimizerFamily`].
    #[serde(default)]
    pub relative_compile_within_optimizer: Option<RelativeComparison>,
    /// Relative execution-time ratio compared to the fastest compiler in the same language.
    pub relative_exec_within_language: Option<RelativeComparison>,
    /// Relative execution-time ratio compared to the fastest compiler across all languages in the test.
    pub relative_exec_overall: Option<RelativeComparison>,
    /// Relative execution-time ratio compared to the fastest pipeline sharing the same [`crate::types::CompilerFrontend`].
    #[serde(default)]
    pub relative_exec_within_frontend: Option<RelativeComparison>,
    /// Relative execution-time ratio compared to the fastest pipeline sharing the same [`crate::types::OptimizerFamily`].
    #[serde(default)]
    pub relative_exec_within_optimizer: Option<RelativeComparison>,
}

/// All compiler benchmark records grouped under a single logical [`TestName`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TestReportGroup {
    /// Canonical cross-language test name (e.g., `"fibonacci"`).
    pub test_name: TestName,
    /// Lifecycle kind executed for this test (`executable`, `object_compile_only`, `frontend_syntax_only`).
    #[serde(default)]
    pub test_kind: TestKind,
    /// Ordered benchmark records for each tested compiler.
    pub records: Vec<CompilerBenchmarkRecord>,
}

/// Complete top-level benchmark report ready for JSON, CSV, or Markdown rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkReport {
    /// Schema version (`1`).
    pub schema_version: u32,
    /// Benchmark suite name.
    pub suite_name: SuiteName,
    /// Host OS, architecture, profile, and backend metadata.
    pub environment: EnvironmentMetadata,
    /// Inventory of compilers participating in this run.
    pub compilers: Vec<InstalledCompilerSummary>,
    /// Per-test benchmark results and relative speedups.
    pub tests: Vec<TestReportGroup>,
}

impl BenchmarkReport {
    /// Renders `self` in the requested [`ReportFormat`] (`Json`, `Csv`, or `Markdown`).
    ///
    /// # Arguments
    ///
    /// * `format` - Target serialization format.
    ///
    /// # Returns
    ///
    /// Returns the formatted report text.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::Json`] or [`crate::Error::Csv`] if underlying serialization fails.
    pub fn render(&self, format: ReportFormat) -> Result<String> {
        match format {
            ReportFormat::Json => json::render_report(self),
            ReportFormat::Csv => csv_report::render_report(self),
            ReportFormat::Markdown => Ok(markdown::render_report(self)),
        }
    }
}

/// Renders compiler discovery probe results in `Json`, `Csv`, or `Markdown`.
///
/// # Arguments
///
/// * `probes` - Probe outcomes produced by [`crate::catalog::CompilerCatalog::probe_all`].
/// * `platform` - Host OS and architecture descriptor.
/// * `format` - Desired output format.
///
/// # Returns
///
/// Returns the formatted compiler inventory string.
///
/// # Errors
///
/// Returns [`crate::Error::Json`] or [`crate::Error::Csv`] if serialization fails.
pub fn render_compiler_inventory(
    probes: &[CompilerProbeReport],
    platform: &PlatformInfo,
    format: ReportFormat,
) -> Result<String> {
    match format {
        ReportFormat::Json => json::render_inventory(probes, platform),
        ReportFormat::Csv => csv_report::render_inventory(probes, platform),
        ReportFormat::Markdown => Ok(markdown::render_inventory(probes, platform)),
    }
}

/// Formats a [`DurationSeconds`] value with human-readable units (`ns`, `µs`, `ms`, `s`).
///
/// # Arguments
///
/// * `duration` - Duration in seconds.
///
/// # Returns
///
/// Returns a concise formatted string such as `"12.40 ms"` or `"850.0 ns"`.
#[must_use]
pub fn format_duration(duration: DurationSeconds) -> String {
    let secs = duration.get();
    if secs < 1e-6 {
        format!("{:.1} ns", secs * 1e9)
    } else if secs < 1e-3 {
        format!("{:.2} µs", secs * 1e6)
    } else if secs < 1.0 {
        format!("{:.2} ms", secs * 1e3)
    } else {
        format!("{secs:.3} s")
    }
}

/// Formats a [`ByteSize`] value using binary IEC prefixes (`B`, `KiB`, `MiB`, `GiB`).
///
/// # Arguments
///
/// * `size` - Quantity in bytes.
///
/// # Returns
///
/// Returns a formatted string such as `"512 B"` or `"4.25 MiB"`.
#[allow(clippy::cast_precision_loss)]
#[must_use]
pub fn format_bytes(size: ByteSize) -> String {
    /// Bytes per kibibyte (`2^10`).
    const KIB: u64 = 1024;
    /// Bytes per mebibyte (`2^20`).
    const MIB: u64 = 1024 * 1024;
    /// Bytes per gibibyte (`2^30`).
    const GIB: u64 = 1024 * 1024 * 1024;

    let b = size.get();
    if b < KIB {
        format!("{b} B")
    } else if b < MIB {
        format!("{:.2} KiB", (b as f64) / (KIB as f64))
    } else if b < GIB {
        format!("{:.2} MiB", (b as f64) / (MIB as f64))
    } else {
        format!("{:.2} GiB", (b as f64) / (GIB as f64))
    }
}

/// Formats a [`RelativeComparison`] speedup ratio (`"1.00x"` or `"2.35x ± 0.10"`).
///
/// # Arguments
///
/// * `comparison` - Speedup ratio and optional propagated uncertainty.
///
/// # Returns
///
/// Returns the formatted speedup string.
#[must_use]
pub fn format_speedup(comparison: &RelativeComparison) -> String {
    comparison.uncertainty.map_or_else(
        || format!("{:.2}x", comparison.ratio.get()),
        |unc| format!("{:.2}x ± {:.2}", comparison.ratio.get(), unc),
    )
}
