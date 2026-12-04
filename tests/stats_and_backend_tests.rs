//! Exhaustive unit and integration tests for [`compiler_benchmarks::stats`] and
//! [`compiler_benchmarks::backend`] achieving 100% doc, region, function, line, and branch coverage.

use std::path::{Path, PathBuf};

use compiler_benchmarks::backend::hyperfine::{
    HyperfineBackend, detect_major_v2_or_newer, format_shell_none_command, parse_hyperfine_json,
};
use compiler_benchmarks::backend::native::NativeBackend;
use compiler_benchmarks::backend::{MeasurementBackend, TimingConfig, resolve_backend};
use compiler_benchmarks::io::{FileSystem, InMemoryFileSystem, StdFileSystem};
use compiler_benchmarks::platform::PlatformInfo;
use compiler_benchmarks::process::{
    CommandOutput, CommandSpec, MockProcessRunner, MockSystemProbe, OsProcessRunner, OsSystemProbe,
    TimedRunSample,
};
use compiler_benchmarks::stats::{BackendUsed, MetricSummary, PhaseStats, RelativeComparison};
use compiler_benchmarks::types::{
    BackendSelection, ByteSize, CommandArg, DetectedVersion, DurationSeconds, ExitStatusCode,
    RunCount, SampleCount, WarmupCount,
};
use compiler_benchmarks::{Error, Result};

/// Asserts `cond` without macro panic branches.
///
/// # Arguments
///
/// * `cond` - Expected boolean condition.
/// * `msg` - Failure diagnostic when `cond` is `false`.
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] when `cond` is `false`.
fn check(cond: bool, msg: &str) -> Result<()> {
    if cond {
        Ok(())
    } else {
        Err(Error::ConfigValidation {
            message: msg.to_string(),
        })
    }
}

/// Tests [`MetricSummary`], MAD outlier detection, [`RelativeComparison`], and [`BackendUsed`].
#[test]
fn metric_summary_outliers_and_relative_speedup() -> Result<()> {
    check(
        MetricSummary::from_samples("empty", &[]).is_err(),
        "empty samples err",
    )?;
    check(
        MetricSummary::from_samples("neg", &[1.0, -0.5]).is_err(),
        "negative sample err",
    )?;
    check(
        MetricSummary::from_samples("nan", &[f64::NAN]).is_err(),
        "nan sample err",
    )?;

    let single = MetricSummary::from_samples("single", &[2.0])?;
    check(
        single.count.get() == 1 && single.stddev.is_none() && single.outlier_count == 0,
        "single sample",
    )?;

    let pair = MetricSummary::from_samples("pair", &[4.0, 2.0])?;
    check(
        pair.stddev.is_some() && (pair.median - 3.0).abs() < 1e-9 && pair.outlier_count == 0,
        "pair summary",
    )?;

    let constant = MetricSummary::from_samples("const", &[5.0, 5.0, 5.0, 5.0])?;
    check(constant.outlier_count == 0, "zero-MAD constant samples")?;

    let with_outlier =
        MetricSummary::from_samples("outliers", &[10.0, 10.1, 9.9, 10.0, 10.05, 250.0])?;
    check(
        with_outlier.outlier_count == 1,
        "MAD detects extreme outlier",
    )?;

    // RelativeComparison cases: normal with uncertainty, no uncertainty, zero baseline
    let slower = MetricSummary::from_samples("slow", &[6.0, 6.2, 5.8])?;
    let faster = MetricSummary::from_samples("fast", &[2.0, 2.1, 1.9])?;
    let rel = RelativeComparison::compute(&slower, &faster);
    check(
        rel.ratio.get() > 2.9 && rel.uncertainty.is_some(),
        "relative comparison with uncertainty",
    )?;

    let rel_no_sd = RelativeComparison::compute(&single, &faster);
    check(
        rel_no_sd.uncertainty.is_none(),
        "no uncertainty when count == 1",
    )?;

    let zero_sum = MetricSummary::from_samples("zero", &[0.0, 0.0])?;
    let rel_zero = RelativeComparison::compute(&slower, &zero_sum);
    let rel_cand_zero = RelativeComparison::compute(&zero_sum, &faster);
    check(
        (rel_zero.ratio.get() - 1.0).abs() < f64::EPSILON
            && rel_zero.uncertainty.is_none()
            && (rel_cand_zero.ratio.get() - 1.0).abs() < f64::EPSILON,
        "zero baseline or candidate clamps to 1.0x",
    )?;

    let hf_used = BackendUsed::Hyperfine {
        version: DetectedVersion::try_from_probe_output("hyperfine 2.0.0")?,
    };
    check(
        hf_used.short_name() == "hyperfine" && BackendUsed::Native.short_name() == "native",
        "BackendUsed::short_name",
    )?;

    Ok(())
}

/// Tests `hyperfine` command quoting, version detection, and v1/v2 JSON schema parsing.
#[test]
fn hyperfine_quoting_and_v1_v2_json_parsing() -> Result<()> {
    check(detect_major_v2_or_newer("hyperfine 2.0.0"), "v2 banner")?;
    check(detect_major_v2_or_newer("v3.1.0"), "v3 banner")?;
    check(!detect_major_v2_or_newer("hyperfine 1.19.0"), "v1 banner")?;
    check(!detect_major_v2_or_newer("unknown banner"), "no version")?;

    let cmd_str = format_shell_none_command(
        Path::new(r"C:\Program Files\R\Rscript.exe"),
        &[
            CommandArg::try_new("--vanilla")?,
            CommandArg::try_new("")?,
            CommandArg::try_new("say \"hi\"")?,
        ],
    );
    check(
        cmd_str.contains(r#""C:\\Program Files\\R\\Rscript.exe""#)
            && cmd_str.contains(" --vanilla \"\" \"say \\\"hi\\\"\""),
        "shell-none quoting escapes backslashes, spaces, empty args, and quotes",
    )?;

    let v1_ver = DetectedVersion::try_from_probe_output("hyperfine 1.19.0")?;
    let v1_full = r#"{"results":[{"times":[0.10,0.12,0.11],"user":0.04,"system":0.02}]}"#;
    let stats_v1 = parse_hyperfine_json(v1_full, &v1_ver)?;
    check(
        stats_v1.cpu_time_s.is_some()
            && stats_v1.user_time_s.is_some()
            && stats_v1.system_time_s.is_some(),
        "v1 full stats",
    )?;

    let v1_min = r#"{"schema_version":1,"results":[{"times":[0.05]}]}"#;
    let stats_v1_min = parse_hyperfine_json(v1_min, &v1_ver)?;
    check(stats_v1_min.cpu_time_s.is_none(), "v1 minimal stats")?;

    for bad_v1 in [
        r#"{"results":[]}"#,
        r#"{"results":[{"times":[]}]}"#,
        r#"{"results":[{"times":[0.1],"user":-1.0}]}"#,
        r#"{"results":[{"times":[0.1],"user":0.1,"system":-1.0}]}"#,
        r#"{"results":[{"times":[0.1],"user":1.7976931348623157e308,"system":1.7976931348623157e308}]}"#,
        r#"{"schema_version":99,"results":[]}"#,
        "not valid json",
    ] {
        check(
            parse_hyperfine_json(bad_v1, &v1_ver).is_err(),
            "rejected invalid v1/schema JSON",
        )?;
    }

    let v2_ver = DetectedVersion::try_from_probe_output("hyperfine 2.0.0")?;
    let v2_full = r#"{
        "schema_version": 2,
        "results": [{
            "measurements": [
                {
                    "time_wall_clock": {"value": 0.01},
                    "time_cpu": {"value": 0.008},
                    "time_user": {"value": 0.005},
                    "time_system": {"value": 0.003},
                    "memory_peak_resident": {"value": 1048576.0},
                    "cpu_cycles": {"value": 4000000.0},
                    "instructions": {"value": 9000000.0}
                }
            ]
        }]
    }"#;
    let stats_v2 = parse_hyperfine_json(v2_full, &v2_ver)?;
    check(
        stats_v2.peak_rss_bytes.is_some()
            && stats_v2.cpu_cycles.is_some()
            && stats_v2.instructions.is_some(),
        "v2 full metrics parsed",
    )?;

    let v2_min =
        r#"{"schema_version":2,"results":[{"measurements":[{"time_wall_clock":{"value":0.02}}]}]}"#;
    let stats_v2_min = parse_hyperfine_json(v2_min, &v2_ver)?;
    check(stats_v2_min.peak_rss_bytes.is_none(), "v2 minimal metrics")?;

    verify_v2_error_cases(&v2_ver)?;

    Ok(())
}

/// Tests all error branches inside `parse_v2` (empty results, malformed v2, negative metric values).
///
/// # Arguments
///
/// * `v2_ver` - Detected version label passed to [`parse_hyperfine_json`].
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] if an invalid JSON input unexpectedly succeeds.
fn verify_v2_error_cases(v2_ver: &DetectedVersion) -> Result<()> {
    for bad_v2 in [
        r#"{"schema_version":2,"results":[]}"#,
        r#"{"schema_version":2,"results":"wrong_type"}"#,
        r#"{"schema_version":1,"results":"wrong_type"}"#,
        r#"{"schema_version":2,"results":[{"measurements":[]}]}"#,
        r#"{"schema_version":2,"results":[{"measurements":[{"time_wall_clock":{"value":0.01},"time_cpu":{"value":-1.0}}]}]}"#,
        r#"{"schema_version":2,"results":[{"measurements":[{"time_wall_clock":{"value":0.01},"time_user":{"value":-1.0}}]}]}"#,
        r#"{"schema_version":2,"results":[{"measurements":[{"time_wall_clock":{"value":0.01},"time_system":{"value":-1.0}}]}]}"#,
        r#"{"schema_version":2,"results":[{"measurements":[{"time_wall_clock":{"value":0.01},"memory_peak_resident":{"value":-1.0}}]}]}"#,
        r#"{"schema_version":2,"results":[{"measurements":[{"time_wall_clock":{"value":0.01},"cpu_cycles":{"value":-1.0}}]}]}"#,
        r#"{"schema_version":2,"results":[{"measurements":[{"time_wall_clock":{"value":0.01},"instructions":{"value":-1.0}}]}]}"#,
    ] {
        check(
            parse_hyperfine_json(bad_v2, v2_ver).is_err(),
            "rejected invalid v2 JSON",
        )?;
    }
    Ok(())
}

/// Tests [`HyperfineBackend::measure`] across mocked error branches and a live `hyperfine` run.
#[test]
fn hyperfine_backend_mocked_and_live_execution() -> Result<()> {
    let timing = TimingConfig {
        warmup_runs: WarmupCount::new(1),
        min_runs: RunCount::try_new(2)?,
        max_runs: Some(RunCount::try_new(2)?),
        min_time: DurationSeconds::ZERO,
    };
    let spec = CommandSpec::new(which::which("cargo")?)
        .with_args(vec![CommandArg::try_new("--version")?])
        .with_cwd(std::env::temp_dir());

    // 1. Live execution via resolve_backend(Auto) when hyperfine is installed (or Native fallback!)
    let std_fs = StdFileSystem::new();
    let os_runner = OsProcessRunner::new();
    let os_probe = OsSystemProbe::new();
    let host = PlatformInfo::current();
    let auto_backend = resolve_backend(
        BackendSelection::Auto,
        &std_fs,
        &os_runner,
        &os_probe,
        &host,
    )?;
    let live_stats = auto_backend.measure(&spec, &timing)?;
    check(
        live_stats.wall_time_s.count.get() >= 2,
        "live measure >= 2 runs",
    )?;

    // 2. Deterministic mocked HyperfineBackend v2 happy path (covers `--metrics all` + JSON export read + parse)
    let ok_fs = InMemoryFileSystem::new();
    ok_fs.write_bytes(
        Path::new("/virtual-tmp/work-1/hyperfine_results.json"),
        br#"{"schema_version":2,"results":[{"measurements":[{"time_wall_clock":{"value":0.015}}]}]}"#,
    )?;
    let mock_runner = MockProcessRunner::new();
    mock_runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: String::new(),
        stderr: String::new(),
    }));
    let v2_ver = DetectedVersion::try_from_probe_output("hyperfine 2.0.0")?;
    let hf_v2 = HyperfineBackend::new(
        PathBuf::from("/usr/bin/hyperfine"),
        v2_ver,
        &ok_fs,
        &mock_runner,
    );
    let mocked_v2_stats = hf_v2.measure(&spec, &timing)?;
    check(
        mocked_v2_stats.wall_time_s.count.get() == 1
            && mocked_v2_stats.backend_used.short_name() == "hyperfine",
        "mocked v2 measure parsed exported JSON",
    )?;

    // 3. Mocked HyperfineBackend v1 + stdin_file + non-zero exit + missing json + tempdir err + spawn err
    let mem_fs = InMemoryFileSystem::new();
    let v1_ver = DetectedVersion::try_from_probe_output("hyperfine 1.19.0")?;
    let hf_v1 = HyperfineBackend::new(
        PathBuf::from("/usr/bin/hyperfine"),
        v1_ver,
        &mem_fs,
        &mock_runner,
    );

    // Tempdir failure
    mem_fs.fail_next_operation("no temp space");
    check(
        hf_v1.measure(&spec, &TimingConfig::default()).is_err(),
        "tempdir err",
    )?;

    // Spawn failure (`run_captured` queue empty -> Err)
    let spec_with_stdin = spec.with_stdin_file(Some(PathBuf::from("/in.txt")));
    check(
        hf_v1.measure(&spec_with_stdin, &timing).is_err(),
        "spawn err",
    )?;

    // Non-zero exit code from hyperfine
    mock_runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::new(1)),
        stdout: String::new(),
        stderr: "command failed".to_string(),
    }));
    check(
        hf_v1.measure(&spec_with_stdin, &timing).is_err(),
        "nonzero hf exit",
    )?;

    // Zero exit code, but exported JSON file was never written -> read_to_string Err
    mock_runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: String::new(),
        stderr: String::new(),
    }));
    check(
        hf_v1
            .measure(
                &CommandSpec::new(PathBuf::from("/bin/true")),
                &TimingConfig::default(),
            )
            .is_err(),
        "missing exported json err",
    )?;

    Ok(())
}

/// Tests [`NativeBackend`] warmup, adaptive budgets, `max_runs` cap, RSS optionality, and failure modes.
#[test]
fn native_backend_warmup_adaptive_and_errors() -> Result<()> {
    let mock_runner = MockProcessRunner::new();
    let native = NativeBackend::new(&mock_runner);
    let spec = CommandSpec::new(PathBuf::from("/bin/prog"));

    let timing_budget = TimingConfig {
        warmup_runs: WarmupCount::new(1),
        min_runs: RunCount::try_new(2)?,
        max_runs: None,
        min_time: DurationSeconds::try_new(0.05)?,
    };
    for rss in [
        None,
        Some(ByteSize::new(2048)),
        None,
        Some(ByteSize::new(4096)),
    ] {
        mock_runner.push_timed(Ok(TimedRunSample {
            exit_code: Some(ExitStatusCode::SUCCESS),
            wall_time: DurationSeconds::try_new(0.02)?,
            user_time: DurationSeconds::try_new(0.01)?,
            system_time: DurationSeconds::try_new(0.005)?,
            peak_rss: rss,
        }));
    }
    let stats = native.measure(&spec, &timing_budget)?;
    check(
        stats.wall_time_s.count.get() == 3 && stats.peak_rss_bytes.is_some(),
        "3 adaptive runs + rss",
    )?;

    let timing_capped = TimingConfig {
        warmup_runs: WarmupCount::ZERO,
        min_runs: RunCount::try_new(1)?,
        max_runs: Some(RunCount::try_new(1)?),
        min_time: DurationSeconds::try_new(10.0)?,
    };
    mock_runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::SUCCESS),
        wall_time: DurationSeconds::try_new(0.01)?,
        user_time: DurationSeconds::ZERO,
        system_time: DurationSeconds::ZERO,
        peak_rss: None,
    }));
    let capped_stats = native.measure(&spec, &timing_capped)?;
    check(
        capped_stats.wall_time_s.count.get() == 1 && capped_stats.peak_rss_bytes.is_none(),
        "max_runs cap + no rss",
    )?;

    check(
        native.measure(&spec, &timing_budget).is_err(),
        "warmup spawn err",
    )?;
    mock_runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::new(2)),
        wall_time: DurationSeconds::ZERO,
        user_time: DurationSeconds::ZERO,
        system_time: DurationSeconds::ZERO,
        peak_rss: None,
    }));
    check(
        native.measure(&spec, &timing_budget).is_err(),
        "warmup nonzero err",
    )?;
    check(
        native.measure(&spec, &timing_capped).is_err(),
        "timed spawn err",
    )?;
    mock_runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::new(3)),
        wall_time: DurationSeconds::ZERO,
        user_time: DurationSeconds::ZERO,
        system_time: DurationSeconds::ZERO,
        peak_rss: None,
    }));
    check(
        native.measure(&spec, &timing_capped).is_err(),
        "timed nonzero err",
    )?;

    Ok(())
}

/// Tests [`resolve_backend`] across `NativeOnly`, `HyperfineOnly`, and `Auto` fallback policies.
#[test]
fn backend_resolution_policies() -> Result<()> {
    let mock_runner = MockProcessRunner::new();
    let mem_fs = InMemoryFileSystem::new();
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");
    let empty_probe = MockSystemProbe::new();

    check(
        resolve_backend(
            BackendSelection::NativeOnly,
            &mem_fs,
            &mock_runner,
            &empty_probe,
            &linux,
        )
        .is_ok(),
        "NativeOnly ok",
    )?;
    check(
        resolve_backend(
            BackendSelection::HyperfineOnly,
            &mem_fs,
            &mock_runner,
            &empty_probe,
            &linux,
        )
        .is_err(),
        "HyperfineOnly missing err",
    )?;
    check(
        resolve_backend(
            BackendSelection::Auto,
            &mem_fs,
            &mock_runner,
            &empty_probe,
            &linux,
        )
        .is_ok(),
        "Auto falls back to Native",
    )?;

    let mut broken_probe = MockSystemProbe::new();
    broken_probe.register_broken_binary("hyperfine", PathBuf::from("/bin/hyperfine"), "err");
    check(
        resolve_backend(
            BackendSelection::HyperfineOnly,
            &mem_fs,
            &mock_runner,
            &broken_probe,
            &linux,
        )
        .is_err(),
        "HyperfineOnly broken probe err",
    )?;

    let mut blank_probe = MockSystemProbe::new();
    blank_probe.register_binary("hyperfine", PathBuf::from("/bin/hyperfine"), "   ");
    check(
        resolve_backend(
            BackendSelection::HyperfineOnly,
            &mem_fs,
            &mock_runner,
            &blank_probe,
            &linux,
        )
        .is_err(),
        "HyperfineOnly blank version err",
    )?;

    let mut ok_probe = MockSystemProbe::new();
    ok_probe.register_binary(
        "hyperfine",
        PathBuf::from("/bin/hyperfine"),
        "hyperfine 2.0.0",
    );
    check(
        resolve_backend(
            BackendSelection::HyperfineOnly,
            &mem_fs,
            &mock_runner,
            &ok_probe,
            &linux,
        )
        .is_ok(),
        "HyperfineOnly ok",
    )?;
    check(
        resolve_backend(
            BackendSelection::Auto,
            &mem_fs,
            &mock_runner,
            &ok_probe,
            &linux,
        )
        .is_ok(),
        "Auto selects HyperfineBackend when hyperfine probe succeeds",
    )?;

    Ok(())
}

/// Tests [`MetricSummary::combine_sum`], [`MetricSummary::combine_max`], and [`PhaseStats::combine_sequential`].
#[test]
fn metric_summary_and_phase_stats_sequential_combination() -> Result<()> {
    let s_multi_a = MetricSummary::from_samples("stage1", &[0.10, 0.12, 0.14])?;
    let s_multi_b = MetricSummary::from_samples("stage2", &[0.20, 0.22])?;
    let s_single_a = MetricSummary::from_samples("s1_one", &[0.05])?;
    let s_single_b = MetricSummary::from_samples("s2_one", &[0.15])?;

    let sum_both_sd = MetricSummary::combine_sum(&s_multi_a, &s_multi_b);
    let sum_left_sd = MetricSummary::combine_sum(&s_multi_a, &s_single_b);
    let sum_right_sd = MetricSummary::combine_sum(&s_single_a, &s_multi_b);
    let sum_no_sd = MetricSummary::combine_sum(&s_single_a, &s_single_b);
    check(
        (sum_both_sd.mean - 0.33).abs() < 1e-9
            && sum_both_sd.stddev.is_some()
            && sum_both_sd.count == SampleCount::try_new(2)?
            && sum_left_sd.stddev == s_multi_a.stddev
            && sum_right_sd.stddev == s_multi_b.stddev
            && sum_no_sd.stddev.is_none(),
        "MetricSummary::combine_sum covers all 4 stddev combinations",
    )?;

    let rss_hi = MetricSummary::from_samples("rss_hi", &[32_000_000.0, 34_000_000.0])?;
    let rss_lo = MetricSummary::from_samples("rss_lo", &[8_000_000.0, 9_000_000.0])?;
    let max_hi_first = MetricSummary::combine_max(&rss_hi, &rss_lo);
    let max_lo_first = MetricSummary::combine_max(&rss_lo, &rss_hi);
    check(
        (max_hi_first.mean - rss_hi.mean).abs() < 1e-6
            && (max_lo_first.mean - rss_hi.mean).abs() < 1e-6
            && (max_lo_first.min - rss_hi.min).abs() < 1e-6
            && (max_lo_first.max - rss_hi.max).abs() < 1e-6,
        "MetricSummary::combine_max covers first >= second and first < second",
    )?;

    let stage1 = PhaseStats {
        wall_time_s: s_multi_a,
        cpu_time_s: Some(s_multi_a),
        user_time_s: Some(s_multi_a),
        system_time_s: None,
        peak_rss_bytes: Some(rss_lo),
        cpu_cycles: None,
        instructions: Some(s_single_a),
        backend_used: BackendUsed::Native,
    };
    let stage2 = PhaseStats {
        wall_time_s: s_multi_b,
        cpu_time_s: Some(s_multi_b),
        user_time_s: None,
        system_time_s: Some(s_multi_b),
        peak_rss_bytes: Some(rss_hi),
        cpu_cycles: None,
        instructions: None,
        backend_used: BackendUsed::Native,
    };
    let combined = PhaseStats::combine_sequential(&stage1, &stage2);
    let rss_left_only = PhaseStats::combine_sequential(
        &PhaseStats {
            peak_rss_bytes: Some(rss_hi),
            ..stage1.clone()
        },
        &PhaseStats {
            peak_rss_bytes: None,
            ..stage2.clone()
        },
    );
    let rss_right_only = PhaseStats::combine_sequential(
        &PhaseStats {
            peak_rss_bytes: None,
            ..stage1
        },
        &PhaseStats {
            peak_rss_bytes: Some(rss_hi),
            ..stage2.clone()
        },
    );
    let rss_neither = PhaseStats::combine_sequential(
        &PhaseStats {
            peak_rss_bytes: None,
            ..stage2.clone()
        },
        &PhaseStats {
            peak_rss_bytes: None,
            ..stage2
        },
    );
    check(
        combined.cpu_time_s.is_some()
            && combined.user_time_s.is_some()
            && combined.system_time_s.is_some()
            && combined.cpu_cycles.is_none()
            && combined.instructions.is_some()
            && combined
                .peak_rss_bytes
                .as_ref()
                .is_some_and(|r| (r.mean - rss_hi.mean).abs() < 1e-6)
            && rss_left_only.peak_rss_bytes.is_some()
            && rss_right_only.peak_rss_bytes.is_some()
            && rss_neither.peak_rss_bytes.is_none(),
        "PhaseStats::combine_sequential covers all optional metric arms",
    )?;

    Ok(())
}
