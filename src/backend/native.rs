//! Pure-Rust statistical measurement backend (`Instant` + `wait4` process telemetry).
//!
//! Executes unmeasured warmup iterations followed by an adaptive measurement loop
//! respecting `min_runs`, optional `max_runs`, and `min_time` without requiring any
//! external benchmarking binary.

use crate::backend::{MeasurementBackend, TimingConfig};
use crate::error::{Error, Result};
use crate::process::{CommandSpec, ProcessRunner, TimedRunSample};
use crate::stats::{BackendUsed, MetricSummary, PhaseStats};
use crate::types::{ExitStatusCode, SampleCount};

/// Built-in pure-Rust [`MeasurementBackend`] backed by a [`ProcessRunner`].
#[derive(Debug)]
pub struct NativeBackend<'a> {
    /// Underlying child-process runner capturing wall time, CPU time, and peak RSS.
    runner: &'a dyn ProcessRunner,
}

impl<'a> NativeBackend<'a> {
    /// Constructs a new [`NativeBackend`] wrapping `runner`.
    ///
    /// # Arguments
    ///
    /// * `runner` - Process runner executing individual iterations.
    ///
    /// # Returns
    ///
    /// Returns a configured [`NativeBackend`].
    #[must_use]
    pub const fn new(runner: &'a dyn ProcessRunner) -> Self {
        Self { runner }
    }
}

impl MeasurementBackend for NativeBackend<'_> {
    /// Performs warmup iterations and adaptive timed runs, aggregating OS telemetry into [`PhaseStats`].
    ///
    /// # Arguments
    ///
    /// * `spec` - Command specification to measure.
    /// * `timing` - Warmup, run-count, and time-budget parameters.
    ///
    /// # Returns
    ///
    /// Returns [`PhaseStats`] with `BackendUsed::Native`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] on process spawn failure or [`Error::ExecutionFailed`] if any iteration exits non-zero.
    #[allow(clippy::cast_precision_loss)]
    fn measure(&self, spec: &CommandSpec, timing: &TimingConfig) -> Result<PhaseStats> {
        for _ in 0..timing.warmup_runs.get() {
            let warm = self.runner.run_timed_once(spec)?;
            ensure_zero_exit(spec, &warm)?;
        }

        let min_count = timing.min_runs.get() as usize;
        let max_count = timing.max_runs.map(|m| m.get() as usize);
        let min_budget_s = timing.min_time.get();

        let mut walls = Vec::with_capacity(min_count);
        let mut users = Vec::with_capacity(min_count);
        let mut systems = Vec::with_capacity(min_count);
        let mut cpus = Vec::with_capacity(min_count);
        let mut rss_samples = Vec::with_capacity(min_count);
        let mut elapsed_total_s = 0.0_f64;

        loop {
            let sample = self.runner.run_timed_once(spec)?;
            ensure_zero_exit(spec, &sample)?;

            let w = sample.wall_time.get();
            let u = sample.user_time.get();
            let s = sample.system_time.get();
            elapsed_total_s += w;
            walls.push(w);
            users.push(u);
            systems.push(s);
            cpus.push(u + s);
            if let Some(rss) = sample.peak_rss {
                rss_samples.push(rss.get() as f64);
            }

            let have_min = walls.len() >= min_count;
            let hit_max = max_count.is_some_and(|limit| walls.len() >= limit);
            let met_budget = elapsed_total_s >= min_budget_s;
            if hit_max || (have_min && met_budget) {
                break;
            }
        }

        // `walls` has >= `timing.min_runs` (>= 1) finite non-negative `DurationSeconds` values.
        let sample_count = SampleCount::from_run_len(walls.len());
        let wall_time_s = MetricSummary::from_validated_slice(sample_count, &walls);
        let user_time_s = Some(MetricSummary::from_validated_slice(sample_count, &users));
        let system_time_s = Some(MetricSummary::from_validated_slice(sample_count, &systems));
        let cpu_time_s = Some(MetricSummary::from_validated_slice(sample_count, &cpus));
        let peak_rss_bytes = if rss_samples.is_empty() {
            None
        } else {
            let rss_count = SampleCount::from_run_len(rss_samples.len());
            Some(MetricSummary::from_validated_slice(rss_count, &rss_samples))
        };

        Ok(PhaseStats {
            wall_time_s,
            cpu_time_s,
            user_time_s,
            system_time_s,
            peak_rss_bytes,
            cpu_cycles: None,
            instructions: None,
            backend_used: BackendUsed::Native,
        })
    }
}

/// Validates that a single warmup or timed run returned exit code `0`.
///
/// # Arguments
///
/// * `spec` - Executed command specification (used for diagnostic context).
/// * `sample` - Observed [`TimedRunSample`].
///
/// # Errors
///
/// Returns [`Error::ExecutionFailed`] if `sample.exit_code != Some(ExitStatusCode::SUCCESS)`.
fn ensure_zero_exit(spec: &CommandSpec, sample: &TimedRunSample) -> Result<()> {
    if sample.exit_code == Some(ExitStatusCode::SUCCESS) {
        Ok(())
    } else {
        Err(Error::ExecutionFailed {
            compiler_id: spec.program.display().to_string(),
            test_name: "benchmark_command".to_string(),
            exit_code: sample.exit_code.map(ExitStatusCode::get),
            stderr: "benchmarked command exited with non-zero status".to_string(),
        })
    }
}
