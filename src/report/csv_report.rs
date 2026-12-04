//! Tidy flat CSV serialization for [`BenchmarkReport`] and compiler probe inventories.
//!
//! Emits one row per `(test_name, language, compiler_id, profile)` using base units
//! (`seconds`, `bytes`, `counts`) for seamless ingestion into R, pandas, DuckDB, or Excel.

use serde::Serialize;

use crate::catalog::{CompilerProbeReport, ProbeOutcome};
use crate::error::{Error, Result};
use crate::platform::PlatformInfo;
use crate::report::{BenchmarkReport, CompilerBenchmarkRecord};
use crate::types::{ByteSize, DurationSeconds};

/// Single flat CSV row representing one [`CompilerBenchmarkRecord`].
#[derive(Debug, Serialize)]
struct CsvBenchmarkRow<'a> {
    /// Suite name.
    suite: &'a str,
    /// Canonical benchmark test name.
    test_name: &'a str,
    /// Test lifecycle kind (`"executable"`, `"object_compile_only"`, `"frontend_syntax_only"`).
    test_kind: &'a str,
    /// Programming language identifier.
    language: &'a str,
    /// Compiler identifier.
    compiler_id: &'a str,
    /// Human-readable compiler display name.
    compiler_name: &'a str,
    /// Optional frontend family (`"edg"`, `"clang"`, `"gcc"`, `"custom"`).
    frontend: &'a str,
    /// Optional backend family (`"llvm"`, `"gcc"`, `"transpiled-c-llvm"`, etc.).
    backend_family: &'a str,
    /// Optional downstream optimizer family (`"llvm"`, `"gcc"`, `"frontend-only"`, `"custom"`).
    optimizer_family: &'a str,
    /// Probed compiler version string.
    compiler_version: &'a str,
    /// Resolution tier (`"system-path"`, `"sibling-wip"`, or `"github-release"`).
    compiler_origin: &'a str,
    /// Optimization profile name.
    profile: &'a str,
    /// Measurement backend short name (`"hyperfine"` or `"native"`), if timed.
    backend: &'a str,
    /// Whether output verification succeeded.
    verified: bool,
    /// Compiled artifact size in bytes.
    artifact_size_bytes: Option<u64>,
    /// Intermediate transpiled `.int.c` / `.int.cpp` size in bytes.
    intermediate_size_bytes: Option<u64>,
    /// Mean compilation wall time in seconds.
    compile_mean_s: Option<f64>,
    /// Compilation wall-time standard deviation in seconds.
    compile_stddev_s: Option<f64>,
    /// Compilation median wall time in seconds.
    compile_median_s: Option<f64>,
    /// Compilation peak RSS mean in bytes.
    compile_peak_rss_bytes: Option<f64>,
    /// Stage-1 transpiler mean wall time in seconds (`TranspiledAheadOfTime`).
    stage1_compile_mean_s: Option<f64>,
    /// Stage-2 downstream compiler mean wall time in seconds (`TranspiledAheadOfTime`).
    stage2_compile_mean_s: Option<f64>,
    /// EDG `cpfe --timing` front-end CPU time in seconds.
    edg_fe_cpu_s: Option<f64>,
    /// EDG `cpfe --timing` back-end CPU time in seconds.
    edg_be_cpu_s: Option<f64>,
    /// Relative compile speedup within the same frontend (`1.0` = fastest).
    relative_compile_same_fe: Option<f64>,
    /// Relative compile speedup within the same downstream optimizer (`1.0` = fastest).
    relative_compile_same_opt: Option<f64>,
    /// Mean execution wall time in seconds.
    exec_mean_s: Option<f64>,
    /// Execution wall-time standard deviation in seconds.
    exec_stddev_s: Option<f64>,
    /// Execution median wall time in seconds.
    exec_median_s: Option<f64>,
    /// Execution minimum wall time in seconds.
    exec_min_s: Option<f64>,
    /// Execution maximum wall time in seconds.
    exec_max_s: Option<f64>,
    /// Mean user CPU time in seconds.
    exec_user_s: Option<f64>,
    /// Mean system CPU time in seconds.
    exec_system_s: Option<f64>,
    /// Mean execution peak RSS in bytes.
    exec_peak_rss_bytes: Option<f64>,
    /// Mean execution CPU cycles.
    exec_cpu_cycles: Option<f64>,
    /// Mean execution retired instructions.
    exec_instructions: Option<f64>,
    /// Relative execution speedup within the same language (`1.0` = fastest).
    relative_exec_lang: Option<f64>,
    /// Relative execution speedup across all languages (`1.0` = fastest).
    relative_exec_overall: Option<f64>,
    /// Relative execution speedup within the same frontend (`1.0` = fastest).
    relative_exec_same_fe: Option<f64>,
    /// Relative execution speedup within the same downstream optimizer (`1.0` = fastest).
    relative_exec_same_opt: Option<f64>,
}

/// Single CSV row representing one [`CompilerProbeReport`].
#[derive(Debug, Serialize)]
struct CsvInventoryRow<'a> {
    /// Compiler identifier.
    compiler_id: &'a str,
    /// Human-readable compiler name.
    compiler_name: &'a str,
    /// Programming language.
    language: &'a str,
    /// Host operating system.
    os: &'a str,
    /// Host architecture.
    arch: &'a str,
    /// `"installed"` or `"missing"`.
    status: &'static str,
    /// Resolution tier (`"system-path"`, `"sibling-wip"`, `"github-release"`, or `""`).
    origin: &'static str,
    /// Resolved executable path when installed.
    executable: String,
    /// Version banner when installed, or diagnostic reason when missing.
    detail: &'a str,
}

/// Writes `report` as CSV records into an arbitrary [`std::io::Write`] sink.
///
/// # Arguments
///
/// * `report` - Completed [`BenchmarkReport`].
/// * `sink` - Destination byte stream.
///
/// # Returns
///
/// Returns `Ok(())` when all rows are serialized and flushed.
///
/// # Errors
///
/// Returns [`Error::Csv`] or [`Error::Io`] if writing or flushing fails.
pub fn write_report_csv<W: std::io::Write>(report: &BenchmarkReport, sink: W) -> Result<()> {
    let mut writer = csv::Writer::from_writer(sink);
    for group in &report.tests {
        for rec in &group.records {
            let row = build_row(
                report.suite_name.as_str(),
                group.test_name.as_str(),
                group.test_kind.as_str(),
                rec,
            );
            writer.serialize(row)?;
        }
    }
    writer.flush().map_err(Error::from)
}

/// Renders `report` as a UTF-8 CSV document with header row.
///
/// # Arguments
///
/// * `report` - Completed [`BenchmarkReport`].
///
/// # Returns
///
/// Returns the serialized CSV text.
///
/// # Errors
///
/// Returns [`Error::Csv`] if CSV serialization fails.
pub fn render_report(report: &BenchmarkReport) -> Result<String> {
    let mut buf = Vec::new();
    write_report_csv(report, &mut buf).map(|()| String::from_utf8_lossy(&buf).into_owned())
}

/// Extracts flat scalar CSV fields from a [`CompilerBenchmarkRecord`].
///
/// # Arguments
///
/// * `suite` - Suite name slice.
/// * `test_name` - Test name slice.
/// * `test_kind` - Test lifecycle kind slice.
/// * `rec` - Benchmark record to flatten.
///
/// # Returns
///
/// Returns a [`CsvBenchmarkRow`].
fn build_row<'a>(
    suite: &'a str,
    test_name: &'a str,
    test_kind: &'a str,
    rec: &'a CompilerBenchmarkRecord,
) -> CsvBenchmarkRow<'a> {
    let backend = rec
        .execution_stats
        .as_ref()
        .or(rec.compile_stats.as_ref())
        .map_or("none", |s| s.backend_used.short_name());

    let c_stats = rec.compile_stats.as_ref();
    let e_stats = rec.execution_stats.as_ref();
    let (frontend, backend_family, optimizer_family) = rec.taxonomy.map_or(("", "", ""), |tax| {
        (
            tax.frontend.as_str(),
            tax.backend_family.as_str(),
            tax.optimizer_family.as_str(),
        )
    });

    CsvBenchmarkRow {
        suite,
        test_name,
        test_kind,
        language: rec.language.as_str(),
        compiler_id: rec.compiler_id.as_str(),
        compiler_name: rec.compiler_name.as_str(),
        frontend,
        backend_family,
        optimizer_family,
        compiler_version: rec.compiler_version.as_str(),
        compiler_origin: rec.compiler_origin.as_str(),
        profile: rec.profile.as_str(),
        backend,
        verified: rec.verified,
        artifact_size_bytes: rec.artifact_size_bytes.map(ByteSize::get),
        intermediate_size_bytes: rec.intermediate_size_bytes.map(ByteSize::get),
        compile_mean_s: c_stats.map(|s| s.wall_time_s.mean),
        compile_stddev_s: c_stats.and_then(|s| s.wall_time_s.stddev),
        compile_median_s: c_stats.map(|s| s.wall_time_s.median),
        compile_peak_rss_bytes: c_stats.and_then(|s| s.peak_rss_bytes.map(|m| m.mean)),
        stage1_compile_mean_s: rec
            .stage1_compile_stats
            .as_ref()
            .map(|s| s.wall_time_s.mean),
        stage2_compile_mean_s: rec
            .stage2_compile_stats
            .as_ref()
            .map(|s| s.wall_time_s.mean),
        edg_fe_cpu_s: rec.edg_phase_breakdown.map(|b| b.fe_cpu_s.get()),
        edg_be_cpu_s: rec
            .edg_phase_breakdown
            .and_then(|b| b.be_cpu_s)
            .map(DurationSeconds::get),
        relative_compile_same_fe: rec.relative_compile_within_frontend.map(|r| r.ratio.get()),
        relative_compile_same_opt: rec.relative_compile_within_optimizer.map(|r| r.ratio.get()),
        exec_mean_s: e_stats.map(|s| s.wall_time_s.mean),
        exec_stddev_s: e_stats.and_then(|s| s.wall_time_s.stddev),
        exec_median_s: e_stats.map(|s| s.wall_time_s.median),
        exec_min_s: e_stats.map(|s| s.wall_time_s.min),
        exec_max_s: e_stats.map(|s| s.wall_time_s.max),
        exec_user_s: e_stats.and_then(|s| s.user_time_s.map(|m| m.mean)),
        exec_system_s: e_stats.and_then(|s| s.system_time_s.map(|m| m.mean)),
        exec_peak_rss_bytes: e_stats.and_then(|s| s.peak_rss_bytes.map(|m| m.mean)),
        exec_cpu_cycles: e_stats.and_then(|s| s.cpu_cycles.map(|m| m.mean)),
        exec_instructions: e_stats.and_then(|s| s.instructions.map(|m| m.mean)),
        relative_exec_lang: rec.relative_exec_within_language.map(|r| r.ratio.get()),
        relative_exec_overall: rec.relative_exec_overall.map(|r| r.ratio.get()),
        relative_exec_same_fe: rec.relative_exec_within_frontend.map(|r| r.ratio.get()),
        relative_exec_same_opt: rec.relative_exec_within_optimizer.map(|r| r.ratio.get()),
    }
}

/// Writes compiler discovery `probes` as CSV records into `sink`.
///
/// # Arguments
///
/// * `probes` - Compiler probe outcomes.
/// * `platform` - Host platform descriptor.
/// * `sink` - Destination byte stream.
///
/// # Returns
///
/// Returns `Ok(())` when all rows are serialized and flushed.
///
/// # Errors
///
/// Returns [`Error::Csv`] or [`Error::Io`] if writing or flushing fails.
pub fn write_inventory_csv<W: std::io::Write>(
    probes: &[CompilerProbeReport],
    platform: &PlatformInfo,
    sink: W,
) -> Result<()> {
    let mut writer = csv::Writer::from_writer(sink);
    for probe in probes {
        let (status, origin, executable, detail) = match &probe.outcome {
            ProbeOutcome::Installed {
                executable,
                version,
                origin,
                ..
            } => (
                "installed",
                origin.kind().as_str(),
                executable.display().to_string(),
                version.as_str(),
            ),
            ProbeOutcome::Missing { reason } => ("missing", "", String::new(), reason.as_str()),
        };
        let row = CsvInventoryRow {
            compiler_id: probe.spec.id.as_str(),
            compiler_name: probe.spec.name.as_str(),
            language: probe.spec.language.as_str(),
            os: platform.os.as_str(),
            arch: platform.arch.as_str(),
            status,
            origin,
            executable,
            detail,
        };
        writer.serialize(row)?;
    }
    writer.flush().map_err(Error::from)
}

/// Renders compiler discovery `probes` as a UTF-8 CSV table.
///
/// # Arguments
///
/// * `probes` - Compiler probe outcomes.
/// * `platform` - Host platform descriptor.
///
/// # Returns
///
/// Returns the serialized CSV text.
///
/// # Errors
///
/// Returns [`Error::Csv`] if CSV serialization fails.
pub fn render_inventory(probes: &[CompilerProbeReport], platform: &PlatformInfo) -> Result<String> {
    let mut buf = Vec::new();
    write_inventory_csv(probes, platform, &mut buf)
        .map(|()| String::from_utf8_lossy(&buf).into_owned())
}
