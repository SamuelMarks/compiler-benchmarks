//! Statistical summary calculations, outlier detection, and relative speedup propagation.
//!
//! Computes exact sample mean, sample standard deviation ($N - 1$), median, min, max,
//! interquartile range (`IQR`), Median Absolute Deviation (`MAD`) outlier counts, and
//! uncertainty-propagated speedup ratios without floating-point panics or slice-indexing traps.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::types::{DetectedVersion, SampleCount, SpeedupRatio};

/// Modified Z-score threshold ($> 3.5$, Iglewicz & Hoaglin) used to flag statistical outliers.
const MAD_Z_SCORE_THRESHOLD: f64 = 3.5;

/// Normal-distribution consistency constant ($0.6745$) scaling MAD in Modified Z-scores.
const MAD_NORMAL_SCALE: f64 = 0.6745;

/// Complete descriptive statistical summary of a non-empty sample distribution.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MetricSummary {
    /// Number of samples ($\ge 1$).
    pub count: SampleCount,
    /// Arithmetic sample mean.
    pub mean: f64,
    /// Unbiased sample standard deviation ($N - 1$ denominator; `None` when `count == 1`).
    pub stddev: Option<f64>,
    /// 50th percentile (median).
    pub median: f64,
    /// Minimum observed value.
    pub min: f64,
    /// Maximum observed value.
    pub max: f64,
    /// Interquartile range (`Q3 - Q1`).
    pub iqr: f64,
    /// Count of samples exceeding the Modified Z-score ($> 3.5$) MAD outlier threshold.
    pub outlier_count: usize,
}

impl MetricSummary {
    /// Computes a [`MetricSummary`] from a non-empty slice of finite non-negative samples.
    ///
    /// # Arguments
    ///
    /// * `context` - Diagnostic metric name reported if `samples` is empty or invalid.
    /// * `samples` - Raw sample values in base units (seconds, bytes, or counts).
    ///
    /// # Returns
    ///
    /// Returns the computed [`MetricSummary`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::EmptyMeasurements`] if `samples` is empty, or [`Error::InvalidMetricValue`]
    /// if any element is negative, `NaN`, or infinite.
    #[allow(clippy::cast_precision_loss)]
    pub fn from_samples(context: &str, samples: &[f64]) -> Result<Self> {
        let count = SampleCount::try_new(samples.len()).map_err(|_| Error::EmptyMeasurements {
            context: context.to_string(),
        })?;

        for &val in samples {
            if !val.is_finite() || val < 0.0 {
                return Err(Error::InvalidMetricValue {
                    metric: "sample",
                    value: val.to_string(),
                    reason: "all benchmark samples must be finite and non-negative",
                });
            }
        }

        Ok(Self::from_validated_slice(count, samples))
    }

    /// Computes a [`MetricSummary`] from pre-validated finite non-negative samples with known [`SampleCount`].
    ///
    /// # Arguments
    ///
    /// * `count` - Non-zero count matching `samples.len()`.
    /// * `samples` - Slice of finite non-negative values.
    ///
    /// # Returns
    ///
    /// Returns the computed [`MetricSummary`].
    #[allow(clippy::cast_precision_loss)]
    #[must_use]
    pub(crate) fn from_validated_slice(count: SampleCount, samples: &[f64]) -> Self {
        let mut sorted = samples.to_vec();
        sorted.sort_by(f64::total_cmp);

        let n_f64 = count.get() as f64;
        let mean = sorted.iter().sum::<f64>() / n_f64;

        let stddev = if count.get() >= 2 {
            let variance = sorted
                .iter()
                .map(|&x| {
                    let diff = x - mean;
                    diff * diff
                })
                .sum::<f64>()
                / (n_f64 - 1.0);
            Some(variance.sqrt())
        } else {
            None
        };

        let min = sorted.first().copied().unwrap_or(0.0);
        let max = sorted.last().copied().unwrap_or(0.0);
        let median = linear_quantile(&sorted, 0.5);
        let q1 = linear_quantile(&sorted, 0.25);
        let q3 = linear_quantile(&sorted, 0.75);
        let iqr = (q3 - q1).max(0.0);
        let outlier_count = count_mad_outliers(&sorted, median);

        Self {
            count,
            mean,
            stddev,
            median,
            min,
            max,
            iqr,
            outlier_count,
        }
    }

    /// Combines two sequential phase summaries (`Stage 1 + Stage 2`) via additive means and quadrature uncertainty.
    ///
    /// # Arguments
    ///
    /// * `first` - Statistical summary of Stage 1.
    /// * `second` - Statistical summary of Stage 2.
    ///
    /// # Returns
    ///
    /// Returns the combined additive [`MetricSummary`].
    #[must_use]
    pub fn combine_sum(first: &Self, second: &Self) -> Self {
        let count = first.count.min(second.count);
        let stddev = match (first.stddev, second.stddev) {
            (Some(sd_a), Some(sd_b)) => Some(sd_a.hypot(sd_b)),
            (Some(sd), None) | (None, Some(sd)) => Some(sd),
            (None, None) => None,
        };
        Self {
            count,
            mean: first.mean + second.mean,
            stddev,
            median: first.median + second.median,
            min: first.min + second.min,
            max: first.max + second.max,
            iqr: first.iqr.hypot(second.iqr),
            outlier_count: first.outlier_count + second.outlier_count,
        }
    }

    /// Combines two sequential memory-footprint summaries (`max(Stage 1, Stage 2)` peak RSS).
    ///
    /// # Arguments
    ///
    /// * `first` - Peak RSS summary of Stage 1.
    /// * `second` - Peak RSS summary of Stage 2.
    ///
    /// # Returns
    ///
    /// Returns the dominant peak [`MetricSummary`].
    #[must_use]
    pub fn combine_max(first: &Self, second: &Self) -> Self {
        let base = if first.mean >= second.mean {
            *first
        } else {
            *second
        };
        Self {
            count: first.count.min(second.count),
            mean: first.mean.max(second.mean),
            stddev: base.stddev,
            median: first.median.max(second.median),
            min: first.min.max(second.min),
            max: first.max.max(second.max),
            iqr: base.iqr,
            outlier_count: base.outlier_count,
        }
    }
}

/// Evaluates linear-interpolated quantile `q` ($0.0 \le q \le 1.0$) over a non-empty sorted slice.
///
/// # Arguments
///
/// * `sorted` - Non-empty ascending slice of finite `f64` values.
/// * `q` - Quantile position in `[0.0, 1.0]`.
///
/// # Returns
///
/// Returns the interpolated quantile value.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn linear_quantile(sorted: &[f64], q: f64) -> f64 {
    let last_idx = sorted.len().saturating_sub(1);
    let pos = q.clamp(0.0, 1.0) * (last_idx as f64);
    let lower_idx = pos.floor() as usize;
    let upper_idx = pos.ceil() as usize;
    let frac = pos - (lower_idx as f64);

    let lower = sorted.get(lower_idx).copied().unwrap_or(0.0);
    let upper = sorted.get(upper_idx).copied().unwrap_or(lower);
    frac.mul_add(upper - lower, lower)
}

/// Counts outliers in `sorted` using the Median Absolute Deviation (`MAD`) Modified Z-score.
///
/// # Arguments
///
/// * `sorted` - Ascending sample values.
/// * `median` - Precomputed sample median.
///
/// # Returns
///
/// Returns the number of elements with Modified Z-score $> 3.5$ (or `0` when $N < 3$ or $\text{MAD} == 0$).
fn count_mad_outliers(sorted: &[f64], median: f64) -> usize {
    if sorted.len() < 3 {
        return 0;
    }
    let mut abs_devs: Vec<f64> = sorted.iter().map(|&x| (x - median).abs()).collect();
    abs_devs.sort_by(f64::total_cmp);
    let mad = linear_quantile(&abs_devs, 0.5);
    if mad <= f64::EPSILON {
        return 0;
    }
    sorted
        .iter()
        .filter(|&&x| (MAD_NORMAL_SCALE * (x - median).abs() / mad) > MAD_Z_SCORE_THRESHOLD)
        .count()
}

/// Relative performance ratio (`candidate_mean / baseline_mean`) with propagated standard error.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RelativeComparison {
    /// Speedup factor (`1.0` for the fastest baseline; `> 1.0` for slower candidates).
    pub ratio: SpeedupRatio,
    /// Propagated uncertainty (`r * hypot(sd_c / mean_c, sd_b / mean_b)`) when both stddevs exist.
    pub uncertainty: Option<f64>,
}

impl RelativeComparison {
    /// Computes the relative ratio of `candidate` against `baseline` (`fastest`).
    ///
    /// # Arguments
    ///
    /// * `candidate` - Summary statistics of the compiler under comparison.
    /// * `baseline` - Summary statistics of the fastest reference compiler (`<= candidate.mean`).
    ///
    /// # Returns
    ///
    /// Returns [`RelativeComparison`] (clamping degenerate zero-duration ratios safely to `1.0x`).
    #[must_use]
    pub fn compute(candidate: &MetricSummary, baseline: &MetricSummary) -> Self {
        if baseline.mean <= f64::EPSILON || candidate.mean <= f64::EPSILON {
            return Self {
                ratio: SpeedupRatio::UNIT,
                uncertainty: None,
            };
        }
        let raw_ratio = (candidate.mean / baseline.mean).max(1.0);
        let ratio = SpeedupRatio::try_new(raw_ratio).unwrap_or(SpeedupRatio::UNIT);

        let uncertainty = match (candidate.stddev, baseline.stddev) {
            (Some(sd_c), Some(sd_b)) => {
                let rel_c = sd_c / candidate.mean;
                let rel_b = sd_b / baseline.mean;
                Some(ratio.get() * rel_c.hypot(rel_b))
            }
            _ => None,
        };

        Self { ratio, uncertainty }
    }
}

/// Identifies which measurement backend collected a [`PhaseStats`] record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "backend", rename_all = "snake_case")]
pub enum BackendUsed {
    /// External `hyperfine` CLI tool with its detected version banner.
    Hyperfine {
        /// Probed `hyperfine --version` string.
        version: DetectedVersion,
    },
    /// Built-in pure-Rust statistical runner (`std::time::Instant` + `wait4`).
    Native,
}

impl BackendUsed {
    /// Short identifier label (`"hyperfine"` or `"native"`).
    ///
    /// # Returns
    ///
    /// Returns `"hyperfine"` or `"native"`.
    #[must_use]
    pub const fn short_name(&self) -> &'static str {
        match self {
            Self::Hyperfine { .. } => "hyperfine",
            Self::Native => "native",
        }
    }
}

/// Aggregated statistical metrics captured for one lifecycle phase (Compilation or Execution).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhaseStats {
    /// Wall-clock elapsed time in seconds.
    pub wall_time_s: MetricSummary,
    /// Total CPU time (`user + system`) in seconds, when available.
    pub cpu_time_s: Option<MetricSummary>,
    /// User-space CPU time in seconds, when available.
    pub user_time_s: Option<MetricSummary>,
    /// Kernel-space CPU time in seconds, when available.
    pub system_time_s: Option<MetricSummary>,
    /// Peak resident memory (`RSS`) in bytes, when available.
    pub peak_rss_bytes: Option<MetricSummary>,
    /// Hardware CPU cycles, when collected (e.g., via `hyperfine` v2 PMU counters).
    pub cpu_cycles: Option<MetricSummary>,
    /// Retired CPU instructions, when collected (e.g., via `hyperfine` v2 PMU counters).
    pub instructions: Option<MetricSummary>,
    /// Measurement backend that produced these statistics.
    pub backend_used: BackendUsed,
}

/// Combines two optional [`MetricSummary`] values using `combiner` when both are present.
///
/// # Arguments
///
/// * `first` - Optional metric summary from Stage 1.
/// * `second` - Optional metric summary from Stage 2.
/// * `combiner` - Pure binary combiner (`combine_sum` or `combine_max`).
///
/// # Returns
///
/// Returns `Some(combined)` when at least one stage recorded the metric, or `None` when both are absent.
fn combine_optional_metric(
    first: Option<&MetricSummary>,
    second: Option<&MetricSummary>,
    combiner: fn(&MetricSummary, &MetricSummary) -> MetricSummary,
) -> Option<MetricSummary> {
    match (first, second) {
        (Some(a), Some(b)) => Some(combiner(a, b)),
        (Some(only), None) | (None, Some(only)) => Some(*only),
        (None, None) => None,
    }
}

impl PhaseStats {
    /// Synthesizes end-to-end compilation statistics across two sequential pipeline stages (`Stage 1 + Stage 2`).
    ///
    /// Elapsed wall/CPU durations and hardware cycle/instruction counts sum in quadrature, whereas
    /// `peak_rss_bytes` takes `max(Stage 1, Stage 2)` since the two stages run as sequential processes.
    ///
    /// # Arguments
    ///
    /// * `stage1` - Measured statistics of Stage 1 (e.g., EDG `.int.c`/`.int.cpp` emission).
    /// * `stage2` - Measured statistics of Stage 2 (e.g., downstream Clang/GCC native compilation).
    ///
    /// # Returns
    ///
    /// Returns the combined end-to-end [`PhaseStats`].
    #[must_use]
    pub fn combine_sequential(stage1: &Self, stage2: &Self) -> Self {
        Self {
            wall_time_s: MetricSummary::combine_sum(&stage1.wall_time_s, &stage2.wall_time_s),
            cpu_time_s: combine_optional_metric(
                stage1.cpu_time_s.as_ref(),
                stage2.cpu_time_s.as_ref(),
                MetricSummary::combine_sum,
            ),
            user_time_s: combine_optional_metric(
                stage1.user_time_s.as_ref(),
                stage2.user_time_s.as_ref(),
                MetricSummary::combine_sum,
            ),
            system_time_s: combine_optional_metric(
                stage1.system_time_s.as_ref(),
                stage2.system_time_s.as_ref(),
                MetricSummary::combine_sum,
            ),
            peak_rss_bytes: combine_optional_metric(
                stage1.peak_rss_bytes.as_ref(),
                stage2.peak_rss_bytes.as_ref(),
                MetricSummary::combine_max,
            ),
            cpu_cycles: combine_optional_metric(
                stage1.cpu_cycles.as_ref(),
                stage2.cpu_cycles.as_ref(),
                MetricSummary::combine_sum,
            ),
            instructions: combine_optional_metric(
                stage1.instructions.as_ref(),
                stage2.instructions.as_ref(),
                MetricSummary::combine_sum,
            ),
            backend_used: stage1.backend_used.clone(),
        }
    }
}
