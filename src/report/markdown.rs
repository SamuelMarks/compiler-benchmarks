//! GitHub-Flavored Markdown table renderers for [`BenchmarkReport`] and compiler inventories.
//!
//! Produces human-readable Markdown summaries with environment metadata, compiler version
//! tables, and per-test side-by-side comparisons across languages and compilers.

use core::fmt::Write as _;

use crate::catalog::{CompilerProbeReport, ProbeOutcome};
use crate::platform::PlatformInfo;
use crate::report::{
    BenchmarkReport, CompilerBenchmarkRecord, format_bytes, format_duration, format_speedup,
};
use crate::stats::MetricSummary;
use crate::types::{ByteSize, DurationSeconds};

/// Renders a complete [`BenchmarkReport`] as GitHub-Flavored Markdown.
///
/// # Arguments
///
/// * `report` - Completed [`BenchmarkReport`].
///
/// # Returns
///
/// Returns the formatted Markdown document string.
#[must_use]
pub fn render_report(report: &BenchmarkReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Benchmark Suite: `{}`\n", report.suite_name);
    let _ = writeln!(
        out,
        "- **Platform:** `{}` (`{}`)",
        report.environment.os, report.environment.arch
    );
    let _ = writeln!(out, "- **Profile:** `{}`", report.environment.profile);
    let _ = writeln!(
        out,
        "- **Backend Selection:** `{}`\n",
        report.environment.backend_selection
    );

    let _ = writeln!(out, "## Compilers\n");
    let _ = writeln!(out, "| ID | Name | Language | Origin | Version |");
    let _ = writeln!(out, "| :--- | :--- | :--- | :--- | :--- |");
    for comp in &report.compilers {
        let _ = writeln!(
            out,
            "| `{}` | {} | `{}` | `{}` | `{}` |",
            comp.id,
            escape_pipes(comp.name.as_str()),
            comp.language,
            escape_pipes(&comp.origin.summary_label()),
            escape_pipes(comp.version.as_str())
        );
    }
    let _ = writeln!(out);

    for group in &report.tests {
        let _ = writeln!(out, "## Test: `{}`\n", group.test_name);
        let _ = writeln!(
            out,
            "| Compiler | Language | Verified | Compile Time | Artifact Size | Exec Time (mean ± σ) | Peak RSS | Rel (Lang) | Rel (Overall) |"
        );
        let _ = writeln!(
            out,
            "| :--- | :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: |"
        );
        for rec in &group.records {
            append_record_row(&mut out, rec);
        }
        let _ = writeln!(out);

        if group.records.iter().any(|r| {
            r.taxonomy.is_some()
                || r.stage1_compile_stats.is_some()
                || r.edg_phase_breakdown.is_some()
        }) {
            append_pipeline_breakdown_table(&mut out, &group.records);
        }
    }

    out
}

/// Appends one Markdown table row for `rec`.
///
/// # Arguments
///
/// * `out` - Destination Markdown buffer.
/// * `rec` - Compiler benchmark record to format.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn append_record_row(out: &mut String, rec: &CompilerBenchmarkRecord) {
    let verified_cell = if rec.verified { "yes" } else { "skipped" };
    let compile_cell = rec
        .compile_stats
        .as_ref()
        .map_or_else(|| "—".to_string(), |s| format_mean_stddev(&s.wall_time_s));
    let size_cell = rec
        .artifact_size_bytes
        .map_or_else(|| "—".to_string(), format_bytes);
    let exec_cell = rec
        .execution_stats
        .as_ref()
        .map_or_else(|| "—".to_string(), |s| format_mean_stddev(&s.wall_time_s));
    let rss_cell = rec
        .execution_stats
        .as_ref()
        .and_then(|s| s.peak_rss_bytes.as_ref())
        .or_else(|| {
            rec.compile_stats
                .as_ref()
                .and_then(|s| s.peak_rss_bytes.as_ref())
        })
        .map_or_else(
            || "—".to_string(),
            |m| format_bytes(ByteSize::new(m.mean.round() as u64)),
        );
    let rel_lang = rec
        .relative_exec_within_language
        .as_ref()
        .map_or_else(|| "—".to_string(), format_speedup);
    let rel_all = rec
        .relative_exec_overall
        .as_ref()
        .map_or_else(|| "—".to_string(), format_speedup);

    let _ = writeln!(
        out,
        "| `{}` | `{}` | {} | {} | {} | {} | {} | {} | {} |",
        rec.compiler_id,
        rec.language,
        verified_cell,
        compile_cell,
        size_cell,
        exec_cell,
        rss_cell,
        rel_lang,
        rel_all
    );
}

/// Appends a `(Frontend × Backend)` factorial speedup and phase-breakdown sub-table for `records`.
///
/// # Arguments
///
/// * `out` - Destination Markdown buffer.
/// * `records` - Benchmark records for a test group containing pipeline taxonomy or EDG phase telemetry.
fn append_pipeline_breakdown_table(out: &mut String, records: &[CompilerBenchmarkRecord]) {
    let _ = writeln!(out, "### Pipeline Factorial & Phase Breakdown\n");
    let _ = writeln!(
        out,
        "| Pipeline | Frontend | Backend | FE CPU | BE CPU | Stage 1 | `.int.*` Size | Stage 2 | Rel Compile (Same FE) | Rel Compile (Same Opt) | Rel Exec (Same FE) | Rel Exec (Same Opt) |"
    );
    let _ = writeln!(
        out,
        "| :--- | :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
    );

    for rec in records {
        let (fe_col, be_col) = rec.taxonomy.map_or_else(
            || ("—".to_string(), "—".to_string()),
            |tax| {
                (
                    format!("`{}`", tax.frontend),
                    format!("`{}`", tax.backend_family),
                )
            },
        );
        let fe_cpu = rec
            .edg_phase_breakdown
            .map_or_else(|| "—".to_string(), |b| format_duration(b.fe_cpu_s));
        let be_cpu = rec
            .edg_phase_breakdown
            .and_then(|b| b.be_cpu_s)
            .map_or_else(|| "—".to_string(), format_duration);
        let s1_cell = rec
            .stage1_compile_stats
            .as_ref()
            .map_or_else(|| "—".to_string(), |s| format_mean_stddev(&s.wall_time_s));
        let mid_size = rec
            .intermediate_size_bytes
            .map_or_else(|| "—".to_string(), format_bytes);
        let s2_cell = rec
            .stage2_compile_stats
            .as_ref()
            .map_or_else(|| "—".to_string(), |s| format_mean_stddev(&s.wall_time_s));
        let compile_same_fe = rec
            .relative_compile_within_frontend
            .as_ref()
            .map_or_else(|| "—".to_string(), format_speedup);
        let compile_same_opt = rec
            .relative_compile_within_optimizer
            .as_ref()
            .map_or_else(|| "—".to_string(), format_speedup);
        let exec_same_fe = rec
            .relative_exec_within_frontend
            .as_ref()
            .map_or_else(|| "—".to_string(), format_speedup);
        let exec_same_opt = rec
            .relative_exec_within_optimizer
            .as_ref()
            .map_or_else(|| "—".to_string(), format_speedup);

        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            rec.compiler_id,
            fe_col,
            be_col,
            fe_cpu,
            be_cpu,
            s1_cell,
            mid_size,
            s2_cell,
            compile_same_fe,
            compile_same_opt,
            exec_same_fe,
            exec_same_opt
        );
    }
    let _ = writeln!(out);
}

/// Formats `mean ± stddev` (or `mean` when `stddev` is `None`) in human-readable time units.
///
/// # Arguments
///
/// * `summary` - Wall-clock [`MetricSummary`] in seconds.
///
/// # Returns
///
/// Returns formatted duration summary text.
fn format_mean_stddev(summary: &MetricSummary) -> String {
    let mean_str =
        format_duration(DurationSeconds::try_new(summary.mean).unwrap_or(DurationSeconds::ZERO));
    summary.stddev.map_or_else(
        || mean_str.clone(),
        |sd| {
            let sd_str =
                format_duration(DurationSeconds::try_new(sd).unwrap_or(DurationSeconds::ZERO));
            format!("{mean_str} ± {sd_str}")
        },
    )
}

/// Renders compiler discovery `probes` as a GitHub-Flavored Markdown table.
///
/// # Arguments
///
/// * `probes` - Compiler probe outcomes.
/// * `platform` - Host platform descriptor.
///
/// # Returns
///
/// Returns the Markdown table string.
#[must_use]
pub fn render_inventory(probes: &[CompilerProbeReport], platform: &PlatformInfo) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Compiler Inventory (`{}` / `{}`)\n",
        platform.os, platform.arch
    );
    let _ = writeln!(out, "| ID | Name | Language | Status | Detail |");
    let _ = writeln!(out, "| :--- | :--- | :--- | :---: | :--- |");
    for probe in probes {
        let (status, detail) = match &probe.outcome {
            ProbeOutcome::Installed {
                executable,
                version,
                origin,
                ..
            } => (
                "installed",
                format!(
                    "`{}` [{}] ({})",
                    executable.display(),
                    escape_pipes(&origin.summary_label()),
                    escape_pipes(version.as_str())
                ),
            ),
            ProbeOutcome::Missing { reason } => ("missing", escape_pipes(reason)),
        };
        let _ = writeln!(
            out,
            "| `{}` | {} | `{}` | {} | {} |",
            probe.spec.id,
            escape_pipes(probe.spec.name.as_str()),
            probe.spec.language,
            status,
            detail
        );
    }
    out
}

/// Escapes Markdown table pipe delimiters (`|`) inside arbitrary version/diagnostic text.
///
/// # Arguments
///
/// * `text` - Raw cell text.
///
/// # Returns
///
/// Returns `text` with `|` replaced by `\|`.
fn escape_pipes(text: &str) -> String {
    text.replace('|', "\\|")
}
