//! Pluggable statistical measurement backends (`HyperfineBackend` and `NativeBackend`).
//!
//! Provides a unified [`crate::backend::MeasurementBackend`] trait along with automatic backend resolution
//! ([`crate::backend::resolve_backend`]) that prefers `hyperfine` (v1 & v2 JSON) when installed and falls
//! back to the pure-Rust [`crate::backend::NativeBackend`] otherwise.

/// External `hyperfine` CLI backend supporting v1 and v2 JSON schemas.
pub mod hyperfine;
/// Pure-Rust in-process statistical runner using `Instant` and `wait4`.
pub mod native;

use crate::error::{Error, Result};
use crate::io::FileSystem;
use crate::platform::PlatformInfo;
use crate::process::{CommandSpec, ProcessRunner, SystemProbe};
use crate::stats::PhaseStats;
use crate::types::{
    BackendSelection, BinaryName, CommandArg, DetectedVersion, DurationSeconds, RunCount,
    WarmupCount,
};

pub use self::hyperfine::HyperfineBackend;
pub use self::native::NativeBackend;

/// Iteration and time-budget settings controlling statistical measurement of a command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimingConfig {
    /// Unmeasured warmup runs executed prior to timed runs.
    pub warmup_runs: WarmupCount,
    /// Minimum number of timed runs.
    pub min_runs: RunCount,
    /// Optional upper bound on timed runs.
    pub max_runs: Option<RunCount>,
    /// Target minimum cumulative wall-clock time for adaptive run sizing.
    pub min_time: DurationSeconds,
}

impl Default for TimingConfig {
    /// Returns standard `hyperfine`-aligned defaults (`warmup = 3`, `min_runs = 10`, `min_time = 3.0s`).
    ///
    /// # Returns
    ///
    /// Returns the default [`TimingConfig`].
    fn default() -> Self {
        Self {
            warmup_runs: WarmupCount::DEFAULT,
            min_runs: RunCount::DEFAULT_MIN,
            max_runs: None,
            min_time: DurationSeconds::from_std_duration(std::time::Duration::from_secs(3)),
        }
    }
}

/// Pluggable engine capable of repeatedly executing a [`CommandSpec`] and returning [`PhaseStats`].
pub trait MeasurementBackend: core::fmt::Debug + Send + Sync {
    /// Benchmarks `spec` under `timing` constraints and aggregates statistical metrics.
    ///
    /// # Arguments
    ///
    /// * `spec` - Shell-free command specification to benchmark.
    /// * `timing` - Warmup, run-count, and adaptive duration parameters.
    ///
    /// # Returns
    ///
    /// Returns aggregated [`PhaseStats`].
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if warmup/timed execution fails or output parsing fails.
    fn measure(&self, spec: &CommandSpec, timing: &TimingConfig) -> Result<PhaseStats>;
}

/// Resolves the active [`MeasurementBackend`] according to `selection` and host tool availability.
///
/// # Arguments
///
/// * `selection` - Requested backend policy (`Auto`, `HyperfineOnly`, or `NativeOnly`).
/// * `fs` - Filesystem used by `HyperfineBackend` for temporary JSON export files.
/// * `runner` - Child-process runner used by the selected backend.
/// * `probe` - System binary/version probe used to detect `hyperfine`.
/// * `platform` - Host OS and architecture descriptor.
///
/// # Returns
///
/// Returns a boxed [`MeasurementBackend`] tied to the lifetime of `fs` and `runner`.
///
/// # Errors
///
/// Returns [`Error::Hyperfine`] when `selection` is [`BackendSelection::HyperfineOnly`] and
/// `hyperfine` cannot be located or version-probed.
pub fn resolve_backend<'a>(
    selection: BackendSelection,
    fs: &'a dyn FileSystem,
    runner: &'a dyn ProcessRunner,
    probe: &dyn SystemProbe,
    platform: &PlatformInfo,
) -> Result<Box<dyn MeasurementBackend + 'a>> {
    match selection {
        BackendSelection::NativeOnly => Ok(Box::new(NativeBackend::new(runner))),
        BackendSelection::HyperfineOnly => {
            let hf =
                probe_hyperfine(fs, runner, probe, platform).ok_or_else(|| Error::Hyperfine {
                    reason: "hyperfine binary was not found or failed --version probe".to_string(),
                })?;
            Ok(Box::new(hf))
        }
        BackendSelection::Auto => probe_hyperfine(fs, runner, probe, platform).map_or_else(
            || -> Result<Box<dyn MeasurementBackend + 'a>> {
                Ok(Box::new(NativeBackend::new(runner)))
            },
            |hf| Ok(Box::new(hf)),
        ),
    }
}

/// Attempts to locate `hyperfine` and parse its `--version` banner.
///
/// # Arguments
///
/// * `fs` - Filesystem handle passed to [`HyperfineBackend`].
/// * `runner` - Process runner passed to [`HyperfineBackend`].
/// * `probe` - System executable locator.
/// * `platform` - Host platform descriptor.
///
/// # Returns
///
/// Returns `Some(HyperfineBackend)` if `hyperfine` is installed and responsive, or `None` otherwise.
fn probe_hyperfine<'a>(
    fs: &'a dyn FileSystem,
    runner: &'a dyn ProcessRunner,
    probe: &dyn SystemProbe,
    platform: &PlatformInfo,
) -> Option<HyperfineBackend<'a>> {
    let bin_name = BinaryName::from_static("hyperfine");
    let exe = probe.find_executable(&bin_name, &[], platform)?;
    let raw_ver = probe
        .probe_version(&exe, &[CommandArg::version_flag()])
        .ok()?;
    let version = DetectedVersion::try_from_probe_output(raw_ver).ok()?;
    Some(HyperfineBackend::new(exe, version, fs, runner))
}
