//! External `hyperfine` subprocess backend supporting both v1 (`1.x`) and v2 (`2.x+`) JSON exports.
//!
//! Invokes `hyperfine` with `-N` (`--shell=none`) and `--style=none`, passing environment
//! variables directly through child-process inheritance so cross-platform execution behaves
//! identically on Windows, Linux, and macOS without shell quoting vulnerabilities.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::backend::{MeasurementBackend, TimingConfig};
use crate::error::{Error, Result};
use crate::io::FileSystem;
use crate::process::{CommandSpec, ProcessRunner};
use crate::stats::{BackendUsed, MetricSummary, PhaseStats};
use crate::types::{CommandArg, DetectedVersion, ExitStatusCode};

/// Measurement backend delegating statistical command execution to an installed `hyperfine` binary.
#[derive(Debug)]
pub struct HyperfineBackend<'a> {
    /// Resolved path to the `hyperfine` executable.
    executable: PathBuf,
    /// Detected `hyperfine --version` banner.
    version: DetectedVersion,
    /// `true` when `version` indicates `hyperfine` major version $\ge 2$ (`--metrics all` supported).
    supports_v2_metrics: bool,
    /// Filesystem abstraction used to create temporary JSON export workspaces.
    fs: &'a dyn FileSystem,
    /// Process runner used to execute `hyperfine`.
    runner: &'a dyn ProcessRunner,
}

impl<'a> HyperfineBackend<'a> {
    /// Constructs a new [`HyperfineBackend`].
    ///
    /// # Arguments
    ///
    /// * `executable` - Path to the `hyperfine` binary.
    /// * `version` - Detected version string (e.g., `"hyperfine 2.0.0"` or `"hyperfine 1.19.0"`).
    /// * `fs` - Filesystem handle for temporary JSON files.
    /// * `runner` - Process runner for invoking `hyperfine`.
    ///
    /// # Returns
    ///
    /// Returns a configured [`HyperfineBackend`].
    #[must_use]
    pub fn new(
        executable: PathBuf,
        version: DetectedVersion,
        fs: &'a dyn FileSystem,
        runner: &'a dyn ProcessRunner,
    ) -> Self {
        let supports_v2_metrics = detect_major_v2_or_newer(version.as_str());
        Self {
            executable,
            version,
            supports_v2_metrics,
            fs,
            runner,
        }
    }
}

/// Checks whether a version banner such as `"hyperfine 2.0.0"` has major version $\ge 2$.
///
/// # Arguments
///
/// * `version_banner` - Single-line version banner text.
///
/// # Returns
///
/// Returns `true` if the first numeric token's major component parses to an integer $\ge 2$.
#[must_use]
pub fn detect_major_v2_or_newer(version_banner: &str) -> bool {
    version_banner
        .split_whitespace()
        .find_map(|tok| {
            let trimmed = tok.trim_start_matches('v');
            let major_str = trimmed.split('.').next().unwrap_or_default();
            major_str.parse::<u32>().ok()
        })
        .is_some_and(|major| major >= 2)
}

/// Formats `program` and `args` into a single command string compatible with `hyperfine -N` (`--shell=none`).
///
/// # Arguments
///
/// * `program` - Executable path.
/// * `args` - Discrete command-line arguments.
///
/// # Returns
///
/// Returns a `shell-words`-quoted command line string.
#[must_use]
pub fn format_shell_none_command(program: &Path, args: &[CommandArg]) -> String {
    let mut parts = Vec::with_capacity(1 + args.len());
    parts.push(quote_token(&program.to_string_lossy()));
    for arg in args {
        parts.push(quote_token(arg.as_str()));
    }
    parts.join(" ")
}

/// Quotes a single token for `hyperfine -N`'s `shell-words` tokenizer when necessary.
///
/// # Arguments
///
/// * `token` - Raw argument string.
///
/// # Returns
///
/// Returns `token` unquoted if composed solely of safe ASCII characters, otherwise double-quoted with `\` and `"` escaped.
fn quote_token(token: &str) -> String {
    if !token.is_empty()
        && token
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/' | ':'))
    {
        return token.to_string();
    }
    let mut escaped = String::with_capacity(token.len() + 2);
    escaped.push('"');
    for ch in token.chars() {
        if ch == '\\' || ch == '"' {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped.push('"');
    escaped
}

impl MeasurementBackend for HyperfineBackend<'_> {
    /// Executes `hyperfine` and parses its exported v1 or v2 JSON report into [`PhaseStats`].
    ///
    /// # Arguments
    ///
    /// * `spec` - Command specification to benchmark.
    /// * `timing` - Warmup and run-count parameters forwarded to `hyperfine`.
    ///
    /// # Returns
    ///
    /// Returns [`PhaseStats`] populated from `hyperfine`'s JSON export.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`], [`Error::Json`], or [`Error::Hyperfine`] on subprocess or schema failure.
    fn measure(&self, spec: &CommandSpec, timing: &TimingConfig) -> Result<PhaseStats> {
        let temp_dir = self.fs.create_temp_dir()?;
        let json_path = temp_dir.path().join("hyperfine_results.json");
        let command_str = format_shell_none_command(&spec.program, &spec.args);

        let mut hf_args = vec![
            CommandArg::from_static("--style=none"),
            CommandArg::from_static("-N"),
            CommandArg::from_static("--warmup"),
            CommandArg::from_sanitized(timing.warmup_runs.to_string()),
            CommandArg::from_static("--min-runs"),
            CommandArg::from_sanitized(timing.min_runs.to_string()),
        ];

        if let Some(max_r) = timing.max_runs {
            hf_args.push(CommandArg::from_static("--max-runs"));
            hf_args.push(CommandArg::from_sanitized(max_r.to_string()));
        }
        if self.supports_v2_metrics {
            hf_args.push(CommandArg::from_static("--metrics"));
            hf_args.push(CommandArg::from_static("all"));
        }
        if let Some(stdin_path) = &spec.stdin_file {
            hf_args.push(CommandArg::from_static("--input"));
            hf_args.push(CommandArg::from_sanitized(stdin_path.to_string_lossy()));
        }
        hf_args.push(CommandArg::from_static("--export-json"));
        hf_args.push(CommandArg::from_sanitized(json_path.to_string_lossy()));
        hf_args.push(CommandArg::from_sanitized(command_str));

        let mut hf_spec = CommandSpec::new(self.executable.clone())
            .with_args(hf_args)
            .with_env(spec.env.clone());
        if let Some(cwd) = &spec.cwd {
            hf_spec = hf_spec.with_cwd(cwd.clone());
        }

        let output = self.runner.run_captured(&hf_spec)?;
        if output.exit_code != Some(ExitStatusCode::SUCCESS) {
            return Err(Error::Hyperfine {
                reason: format!(
                    "hyperfine exited with {:?}: {}",
                    output.exit_code,
                    output.stderr.trim()
                ),
            });
        }

        let raw_json = self.fs.read_to_string(&json_path)?;
        parse_hyperfine_json(&raw_json, &self.version)
    }
}

/// Minimal envelope inspecting `schema_version` before dispatching to v1 or v2 parsing.
#[derive(Debug, Deserialize)]
struct SchemaProbe {
    /// Optional schema version (`None` in `hyperfine 1.x`, `Some(2)` in `hyperfine 2.x`).
    #[serde(default)]
    schema_version: Option<u32>,
}

/// `hyperfine 2.x` (`schema_version: 2`) top-level JSON structure.
#[derive(Debug, Deserialize)]
struct HyperfineV2Root {
    /// Benchmarked command results array.
    results: Vec<HyperfineV2Result>,
}

/// Per-command entry in `hyperfine 2.x` JSON output.
#[derive(Debug, Deserialize)]
struct HyperfineV2Result {
    /// Per-iteration measurement records.
    measurements: Vec<HyperfineV2Measurement>,
}

/// Scalar quantity wrapper (`{ "value": 0.005 }`) inside `hyperfine 2.x` measurements.
#[derive(Debug, Clone, Copy, Deserialize)]
struct QuantityValue {
    /// Measured value in base units (seconds, bytes, or count).
    value: f64,
}

/// Single iteration measurement map in `hyperfine 2.x`.
#[derive(Debug, Deserialize)]
struct HyperfineV2Measurement {
    /// Wall-clock duration in seconds.
    time_wall_clock: QuantityValue,
    /// Optional total CPU duration in seconds.
    #[serde(default)]
    time_cpu: Option<QuantityValue>,
    /// Optional user CPU duration in seconds.
    #[serde(default)]
    time_user: Option<QuantityValue>,
    /// Optional system CPU duration in seconds.
    #[serde(default)]
    time_system: Option<QuantityValue>,
    /// Optional peak resident memory in bytes.
    #[serde(default)]
    memory_peak_resident: Option<QuantityValue>,
    /// Optional CPU cycle counter.
    #[serde(default)]
    cpu_cycles: Option<QuantityValue>,
    /// Optional retired instructions counter.
    #[serde(default)]
    instructions: Option<QuantityValue>,
}

/// Legacy `hyperfine 1.x` top-level JSON structure.
#[derive(Debug, Deserialize)]
struct HyperfineV1Root {
    /// Benchmarked command results array.
    results: Vec<HyperfineV1Result>,
}

/// Legacy `hyperfine 1.x` per-command entry.
#[derive(Debug, Deserialize)]
struct HyperfineV1Result {
    /// Per-iteration wall-clock durations in seconds.
    times: Vec<f64>,
    /// Optional mean user CPU time in seconds.
    #[serde(default)]
    user: Option<f64>,
    /// Optional mean system CPU time in seconds.
    #[serde(default)]
    system: Option<f64>,
}

/// Parses a `hyperfine` v1 or v2 JSON export document into [`PhaseStats`].
///
/// # Arguments
///
/// * `raw_json` - JSON text read from `--export-json`.
/// * `detected_version` - Probed `hyperfine` version recorded in [`BackendUsed::Hyperfine`].
///
/// # Returns
///
/// Returns [`PhaseStats`] containing all available statistical summaries.
///
/// # Errors
///
/// Returns [`Error::Json`], [`Error::Hyperfine`], [`Error::EmptyMeasurements`], or [`Error::InvalidMetricValue`].
pub fn parse_hyperfine_json(
    raw_json: &str,
    detected_version: &DetectedVersion,
) -> Result<PhaseStats> {
    let header: SchemaProbe = serde_json::from_str(raw_json)?;
    match header.schema_version {
        None | Some(1) => parse_v1(raw_json, detected_version),
        Some(2) => parse_v2(raw_json, detected_version),
        Some(unsupported) => Err(Error::Hyperfine {
            reason: format!("unsupported hyperfine JSON schema_version {unsupported}"),
        }),
    }
}

/// Parses `hyperfine 1.x` JSON into [`PhaseStats`].
///
/// # Arguments
///
/// * `raw_json` - Raw JSON payload.
/// * `detected_version` - Probed `hyperfine` version string.
///
/// # Returns
///
/// Returns [`PhaseStats`] populated from v1 fields.
///
/// # Errors
///
/// Returns [`Error::Json`], [`Error::Hyperfine`], or statistical validation errors.
fn parse_v1(raw_json: &str, detected_version: &DetectedVersion) -> Result<PhaseStats> {
    let doc: HyperfineV1Root = serde_json::from_str(raw_json)?;
    let first = doc.results.first().ok_or_else(|| Error::Hyperfine {
        reason: "hyperfine v1 JSON contained an empty results array".to_string(),
    })?;

    let wall_time_s = MetricSummary::from_samples("hyperfine.v1.times", &first.times)?;
    let user_time_s = match first.user {
        Some(u) => Some(MetricSummary::from_samples("hyperfine.v1.user", &[u])?),
        None => None,
    };
    let system_time_s = match first.system {
        Some(s) => Some(MetricSummary::from_samples("hyperfine.v1.system", &[s])?),
        None => None,
    };
    let cpu_time_s = match (first.user, first.system) {
        (Some(u), Some(s)) => Some(MetricSummary::from_samples("hyperfine.v1.cpu", &[u + s])?),
        _ => None,
    };

    Ok(PhaseStats {
        wall_time_s,
        cpu_time_s,
        user_time_s,
        system_time_s,
        peak_rss_bytes: None,
        cpu_cycles: None,
        instructions: None,
        backend_used: BackendUsed::Hyperfine {
            version: detected_version.clone(),
        },
    })
}

/// Parses `hyperfine 2.x` (`schema_version: 2`) JSON into [`PhaseStats`].
///
/// # Arguments
///
/// * `raw_json` - Raw JSON payload.
/// * `detected_version` - Probed `hyperfine` version string.
///
/// # Returns
///
/// Returns [`PhaseStats`] populated from v2 per-run measurements.
///
/// # Errors
///
/// Returns [`Error::Json`], [`Error::Hyperfine`], or statistical validation errors.
fn parse_v2(raw_json: &str, detected_version: &DetectedVersion) -> Result<PhaseStats> {
    let doc: HyperfineV2Root = serde_json::from_str(raw_json)?;
    let first = doc.results.first().ok_or_else(|| Error::Hyperfine {
        reason: "hyperfine v2 JSON contained an empty results array".to_string(),
    })?;

    let walls: Vec<f64> = first
        .measurements
        .iter()
        .map(|m| m.time_wall_clock.value)
        .collect();
    let wall_time_s = MetricSummary::from_samples("hyperfine.v2.time_wall_clock", &walls)?;

    let cpu_time_s = summarize_optional_series(
        "hyperfine.v2.time_cpu",
        first.measurements.iter().filter_map(|m| m.time_cpu),
    )?;
    let user_time_s = summarize_optional_series(
        "hyperfine.v2.time_user",
        first.measurements.iter().filter_map(|m| m.time_user),
    )?;
    let system_time_s = summarize_optional_series(
        "hyperfine.v2.time_system",
        first.measurements.iter().filter_map(|m| m.time_system),
    )?;
    let peak_rss_bytes = summarize_optional_series(
        "hyperfine.v2.memory_peak_resident",
        first
            .measurements
            .iter()
            .filter_map(|m| m.memory_peak_resident),
    )?;
    let cpu_cycles = summarize_optional_series(
        "hyperfine.v2.cpu_cycles",
        first.measurements.iter().filter_map(|m| m.cpu_cycles),
    )?;
    let instructions = summarize_optional_series(
        "hyperfine.v2.instructions",
        first.measurements.iter().filter_map(|m| m.instructions),
    )?;

    Ok(PhaseStats {
        wall_time_s,
        cpu_time_s,
        user_time_s,
        system_time_s,
        peak_rss_bytes,
        cpu_cycles,
        instructions,
        backend_used: BackendUsed::Hyperfine {
            version: detected_version.clone(),
        },
    })
}

/// Summarizes an optional `hyperfine` v2 measurement series when at least one sample is present.
///
/// # Arguments
///
/// * `context` - Metric diagnostic context.
/// * `iter` - Iterator of extracted [`QuantityValue`]s.
///
/// # Returns
///
/// Returns `Ok(Some(MetricSummary))` if non-empty, or `Ok(None)` if empty.
///
/// # Errors
///
/// Returns [`Error::InvalidMetricValue`] if any sample is negative or non-finite.
fn summarize_optional_series(
    context: &str,
    iter: impl Iterator<Item = QuantityValue>,
) -> Result<Option<MetricSummary>> {
    let values: Vec<f64> = iter.map(|q| q.value).collect();
    if values.is_empty() {
        Ok(None)
    } else {
        MetricSummary::from_samples(context, &values).map(Some)
    }
}
