//! Comprehensive unit and integration tests for [`compiler_benchmarks::runner`] and
//! [`compiler_benchmarks::report`] maintaining 100% doc, region, function, line, and branch coverage.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use compiler_benchmarks::catalog::{CompilerCatalog, CompilerProbeReport, ProbeOutcome};
use compiler_benchmarks::io::{FileSystem, InMemoryFileSystem};
use compiler_benchmarks::model::{
    BenchmarkSuite, BenchmarkTest, CompilerSpec, ExecutionMode, OutputExpectation, StdoutMatcher,
};
use compiler_benchmarks::platform::PlatformInfo;
use compiler_benchmarks::process::{
    CommandOutput, MockProcessRunner, MockSystemProbe, TimedRunSample,
};
use compiler_benchmarks::report::csv_report::{write_inventory_csv, write_report_csv};
use compiler_benchmarks::report::{
    format_bytes, format_duration, format_speedup, render_compiler_inventory,
};
use compiler_benchmarks::runner::{BenchmarkHarness, RunConfig};
use compiler_benchmarks::stats::{MetricSummary, RelativeComparison};
use compiler_benchmarks::types::{
    BackendSelection, BinaryName, ByteSize, CompilerDisplayName, CompilerId, DetectedVersion,
    DurationSeconds, ExitStatusCode, LanguageId, OptimizationProfile, ReportFormat, RunCount,
    RunScope, SuiteName, TestName, VerificationPolicy, WarmupCount,
};
use compiler_benchmarks::{Error, Result};

/// Asserts `cond` without macro panic branches.
///
/// # Arguments
///
/// * `cond` - Expected boolean predicate.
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

/// Sink writer that fails after `allowed_writes` writes, exercising CSV I/O error branches.
struct FailingWriter {
    /// Remaining successful `write` calls before returning `BrokenPipe`.
    allowed_writes: usize,
}

impl Write for FailingWriter {
    /// Writes bytes until `allowed_writes` reaches zero, then errors.
    ///
    /// # Arguments
    ///
    /// * `buf` - Input byte slice.
    ///
    /// # Returns
    ///
    /// Returns `Ok(buf.len())` or `Err(BrokenPipe)`.
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.allowed_writes == 0 {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "sink closed",
            ))
        } else {
            self.allowed_writes -= 1;
            Ok(buf.len())
        }
    }

    /// Fails on flush when `allowed_writes == 0`.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` or `Err(BrokenPipe)`.
    fn flush(&mut self) -> std::io::Result<()> {
        if self.allowed_writes == 0 {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "flush failed",
            ))
        } else {
            Ok(())
        }
    }
}

/// Tests unit formatters (`ns`/`µs`/`ms`/`s`, `B`/`KiB`/`MiB`/`GiB`, speedups) and inventory exporters.
#[test]
fn unit_formatters_and_inventory_exporters() -> Result<()> {
    check(
        format_duration(DurationSeconds::try_new(5e-7)?).contains("ns"),
        "ns format",
    )?;
    check(
        format_duration(DurationSeconds::try_new(5e-5)?).contains("µs"),
        "us format",
    )?;
    check(
        format_duration(DurationSeconds::try_new(0.05)?).contains("ms"),
        "ms format",
    )?;
    check(
        format_duration(DurationSeconds::try_new(2.5)?).contains(" s"),
        "s format",
    )?;

    check(format_bytes(ByteSize::new(500)) == "500 B", "B format")?;
    check(
        format_bytes(ByteSize::new(2048)).contains("KiB"),
        "KiB format",
    )?;
    check(
        format_bytes(ByteSize::new(5 * 1024 * 1024)).contains("MiB"),
        "MiB format",
    )?;
    check(
        format_bytes(ByteSize::new(3 * 1024 * 1024 * 1024)).contains("GiB"),
        "GiB format",
    )?;

    let s1 = MetricSummary::from_samples("s1", &[2.0])?;
    let s2 = MetricSummary::from_samples("s2", &[1.0, 1.2])?;
    let s3 = MetricSummary::from_samples("s3", &[2.0, 2.2])?;
    check(
        !format_speedup(&RelativeComparison::compute(&s1, &s2)).contains('±'),
        "speedup without uncertainty",
    )?;
    check(
        format_speedup(&RelativeComparison::compute(&s3, &s2)).contains('±'),
        "speedup with uncertainty",
    )?;

    let spec = CompilerSpec::custom_aot(
        CompilerId::try_new("cob-a")?,
        CompilerDisplayName::try_new("COB | A")?,
        LanguageId::cobol(),
        BinaryName::try_new("cob-a")?,
    );
    let probes = vec![
        CompilerProbeReport {
            spec: spec.clone(),
            outcome: ProbeOutcome::Installed {
                executable: PathBuf::from("/bin/cob-a"),
                runtime_executable: None,
                version: DetectedVersion::try_from_probe_output("1.0 | patch")?,
                origin: Box::new(compiler_benchmarks::CompilerSourceOrigin::SystemPath),
                extra_compile_args: Vec::new(),
                extra_env: Box::new(BTreeMap::new()),
            },
        },
        CompilerProbeReport {
            spec: spec.clone(),
            outcome: ProbeOutcome::Missing {
                reason: "not | found".to_string(),
            },
        },
    ];
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");
    for fmt in [
        ReportFormat::Json,
        ReportFormat::Csv,
        ReportFormat::Markdown,
    ] {
        let rendered = render_compiler_inventory(&probes, &linux, fmt)?;
        check(!rendered.is_empty(), "inventory rendered")?;
    }

    let big_probes = vec![CompilerProbeReport {
        spec,
        outcome: ProbeOutcome::Missing {
            reason: "x".repeat(16 * 1024),
        },
    }];
    check(
        write_inventory_csv(&big_probes, &linux, FailingWriter { allowed_writes: 0 }).is_err(),
        "inventory csv write err (>8KiB triggers serialize Err)",
    )?;
    check(
        write_inventory_csv(&probes, &linux, FailingWriter { allowed_writes: 0 }).is_err(),
        "inventory csv flush err (<8KiB triggers flush Err)",
    )?;

    Ok(())
}

/// Builds the multi-language (`cobol` + `r`) benchmark suite used for ranking tests.
///
/// # Returns
///
/// Returns the populated [`BenchmarkSuite`].
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if identifier construction fails.
fn build_ranking_suite() -> Result<BenchmarkSuite> {
    let cob_slow = CompilerSpec::custom_aot(
        CompilerId::try_new("cob-a-slow")?,
        CompilerDisplayName::try_new("Slow COBOL")?,
        LanguageId::cobol(),
        BinaryName::try_new("cob-slow")?,
    );
    let cob_fast = CompilerSpec::custom_aot(
        CompilerId::try_new("cob-b-fast")?,
        CompilerDisplayName::try_new("Fast COBOL")?,
        LanguageId::cobol(),
        BinaryName::try_new("cob-fast")?,
    );
    let cob_slower = CompilerSpec::custom_aot(
        CompilerId::try_new("cob-c-slower")?,
        CompilerDisplayName::try_new("Slower COBOL")?,
        LanguageId::cobol(),
        BinaryName::try_new("cob-slower")?,
    );
    let r_interp = CompilerSpec::custom_interpreter(
        CompilerId::try_new("r-interp")?,
        CompilerDisplayName::try_new("R Interp")?,
        LanguageId::r(),
        BinaryName::try_new("r-interp")?,
    );
    let test = BenchmarkTest::new(TestName::try_new("fib")?)
        .with_source(LanguageId::cobol(), PathBuf::from("/src/fib.cob"))
        .with_source(LanguageId::r(), PathBuf::from("/src/fib.R"))
        .with_expectation(OutputExpectation {
            exit_code: ExitStatusCode::SUCCESS,
            stdout: StdoutMatcher::NormalizedTrimmed("55".to_string()),
        });
    let r_only_test = BenchmarkTest::new(TestName::try_new("z_r_only")?)
        .with_source(LanguageId::r(), PathBuf::from("/src/only.R"));
    Ok(BenchmarkSuite::new(SuiteName::try_new("Shootout")?)
        .with_test(test)
        .with_test(r_only_test)
        .with_compiler(cob_slow)
        .with_compiler(cob_fast)
        .with_compiler(cob_slower)
        .with_compiler(r_interp))
}

/// Tests full-benchmark multi-language execution, ranking ordering, `VerifyOnly`, and all 3 report formats.
#[test]
fn harness_full_benchmark_rankings_verify_only_and_reports() -> Result<()> {
    let fs = InMemoryFileSystem::new();
    fs.write_bytes(Path::new("/virtual-tmp/work-1/fib"), &[0_u8; 2048])?;
    fs.write_bytes(Path::new("/virtual-tmp/work-2/fib"), &[0_u8; 1024])?;
    fs.write_bytes(Path::new("/virtual-tmp/work-3/fib"), &[0_u8; 3072])?;

    let mut probe = MockSystemProbe::new();
    probe.register_binary("cob-slow", PathBuf::from("/bin/cob-slow"), "1.0");
    probe.register_binary("cob-fast", PathBuf::from("/bin/cob-fast"), "2.0");
    probe.register_binary("cob-slower", PathBuf::from("/bin/cob-slower"), "3.0");
    probe.register_binary("r-interp", PathBuf::from("/bin/r-interp"), "4.5");

    let runner = MockProcessRunner::new();
    enqueue_aot_mock(&runner, 0.08, 0.05, "55\n", Some(ByteSize::new(4096)))?;
    enqueue_aot_mock(&runner, 0.02, 0.01, "55\n", None)?;
    enqueue_aot_mock(&runner, 0.12, 0.09, "55\n", None)?;
    for _ in 0..2 {
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: "55\n".to_string(),
            stderr: String::new(),
        }));
        for _ in 0..2 {
            runner.push_timed(Ok(TimedRunSample {
                exit_code: Some(ExitStatusCode::SUCCESS),
                wall_time: DurationSeconds::try_new(0.15)?,
                user_time: DurationSeconds::ZERO,
                system_time: DurationSeconds::ZERO,
                peak_rss: None,
            }));
        }
    }

    let suite = build_ranking_suite()?;

    let mut cfg = RunConfig::default()
        .with_profile(OptimizationProfile::Release)
        .with_backend(BackendSelection::NativeOnly)
        .with_verification(VerificationPolicy::VerifyOutput)
        .with_scope(RunScope::FullBenchmark);
    cfg.warmup_runs = WarmupCount::ZERO;
    cfg.min_runs = RunCount::try_new(2)?;
    cfg.max_runs = Some(RunCount::try_new(2)?);
    cfg.min_time = DurationSeconds::ZERO;

    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");
    let harness = BenchmarkHarness::with_dependencies(
        cfg,
        CompilerCatalog::empty(),
        &fs,
        &runner,
        &probe,
        linux.clone(),
    );
    let report = harness.run(&suite)?;
    check(
        report.tests.first().is_some_and(|g| g.records.len() == 4),
        "4 compiler records on fib",
    )?;

    for fmt in [
        ReportFormat::Json,
        ReportFormat::Csv,
        ReportFormat::Markdown,
    ] {
        let rendered_doc = report.render(fmt)?;
        check(!rendered_doc.is_empty(), "rendered report non-empty")?;
    }
    let mut big_report = report.clone();
    if let Some(rec) = big_report
        .tests
        .first_mut()
        .and_then(|g| g.records.first_mut())
    {
        rec.compiler_version = DetectedVersion::try_from_probe_output("v".repeat(16 * 1024))?;
    }
    check(
        write_report_csv(&big_report, FailingWriter { allowed_writes: 0 }).is_err(),
        "report csv serialize write err (>8KiB)",
    )?;
    check(
        write_report_csv(&report, FailingWriter { allowed_writes: 0 }).is_err(),
        "report csv flush err (<8KiB)",
    )?;

    // Also test VerifyOnly + SkipVerification + single-sample Markdown (`stddev == None`) + reverse ranking order
    verify_only_and_single_sample_markdown(&fs, &probe, &linux, &suite)?;

    Ok(())
}

/// Enqueues preflight compile, 2 compile timing runs, verify run, and 2 exec timing runs on `runner`.
///
/// # Arguments
///
/// * `runner` - Scripted [`MockProcessRunner`].
/// * `compile_s` - Wall-clock seconds per compile run.
/// * `exec_s` - Wall-clock seconds per execution run.
/// * `stdout` - Verification `stdout`.
/// * `rss` - Optional peak RSS reported during execution.
///
/// # Errors
///
/// Returns [`Error::InvalidMetricValue`] if `compile_s` or `exec_s` is invalid.
fn enqueue_aot_mock(
    runner: &MockProcessRunner,
    compile_s: f64,
    exec_s: f64,
    stdout: &str,
    rss: Option<ByteSize>,
) -> Result<()> {
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: String::new(),
        stderr: String::new(),
    }));
    for _ in 0..2 {
        runner.push_timed(Ok(TimedRunSample {
            exit_code: Some(ExitStatusCode::SUCCESS),
            wall_time: DurationSeconds::try_new(compile_s)?,
            user_time: DurationSeconds::ZERO,
            system_time: DurationSeconds::ZERO,
            peak_rss: rss,
        }));
    }
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: stdout.to_string(),
        stderr: String::new(),
    }));
    for _ in 0..2 {
        runner.push_timed(Ok(TimedRunSample {
            exit_code: Some(ExitStatusCode::SUCCESS),
            wall_time: DurationSeconds::try_new(exec_s)?,
            user_time: DurationSeconds::ZERO,
            system_time: DurationSeconds::ZERO,
            peak_rss: rss,
        }));
    }
    Ok(())
}

/// Exercises `VerifyOnly` + `SkipVerification` and single-sample (`stddev == None`) report rendering.
///
/// # Arguments
///
/// * `fs` - Virtual filesystem.
/// * `probe` - Mock system probe.
/// * `linux` - Platform descriptor.
/// * `suite` - Benchmark suite.
///
/// # Errors
///
/// Returns an [`Error`] if verification or rendering fails.
fn verify_only_and_single_sample_markdown(
    fs: &InMemoryFileSystem,
    probe: &MockSystemProbe,
    linux: &PlatformInfo,
    suite: &BenchmarkSuite,
) -> Result<()> {
    fs.write_bytes(Path::new("/virtual-tmp/work-6/fib"), &[0_u8; 512])?;
    fs.write_bytes(Path::new("/virtual-tmp/work-7/fib"), &[0_u8; 512])?;
    fs.write_bytes(Path::new("/virtual-tmp/work-8/fib"), &[0_u8; 512])?;

    let runner = MockProcessRunner::new();
    // VerifyOnly + SkipVerification: 3 preflight compiles for the 3 COBOL compilers, 0 verify runs!
    for _ in 0..3 {
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: String::new(),
            stderr: String::new(),
        }));
    }

    let mut cfg = RunConfig::default()
        .with_backend(BackendSelection::NativeOnly)
        .with_verification(VerificationPolicy::SkipVerification)
        .with_scope(RunScope::VerifyOnly);
    cfg.test_filter.insert(TestName::try_new("fib")?);
    cfg.language_filter.insert(LanguageId::cobol());

    let harness = BenchmarkHarness::with_dependencies(
        cfg,
        CompilerCatalog::empty(),
        fs,
        &runner,
        probe,
        linux.clone(),
    );
    let mut rep = harness.run(suite)?;
    // Inject a 1-sample PhaseStats on one record to cover `stddev == None` in Markdown + CSV empty flush
    if let Some(first_rec) = rep.tests.first_mut().and_then(|g| g.records.first_mut()) {
        first_rec.execution_stats = Some(compiler_benchmarks::stats::PhaseStats {
            wall_time_s: MetricSummary::from_samples("one", &[0.01])?,
            cpu_time_s: None,
            user_time_s: None,
            system_time_s: None,
            peak_rss_bytes: None,
            cpu_cycles: Some(MetricSummary::from_samples("cyc", &[100.0])?),
            instructions: Some(MetricSummary::from_samples("ins", &[200.0])?),
            backend_used: compiler_benchmarks::stats::BackendUsed::Native,
        });
    }
    check(
        !rep.render(ReportFormat::Markdown)?.is_empty(),
        "md verify-only",
    )?;
    check(
        !rep.render(ReportFormat::Csv)?.is_empty(),
        "csv verify-only",
    )?;
    rep.tests.clear();
    check(
        write_report_csv(&rep, FailingWriter { allowed_writes: 0 }).is_err(),
        "empty report csv flush err",
    )?;
    Ok(())
}

/// Tests `BenchmarkHarness::run_on_host` using the real `cbench` executable and tests filter/error branches.
#[test]
fn harness_host_execution_and_error_branches() -> Result<()> {
    let cbench_path = which::which("cargo")?;
    let host_compiler = CompilerSpec {
        id: CompilerId::try_new("cbench-mock")?,
        name: CompilerDisplayName::try_new("CBench Mock")?,
        language: LanguageId::r(),
        binaries: vec![BinaryName::try_new(cbench_path.to_string_lossy())?],
        version_args: vec![compiler_benchmarks::types::CommandArg::try_new(
            "--version",
        )?],
        version_match: None,
        version_strategy: compiler_benchmarks::VersionProbeStrategy::CliBanner,
        source: None,
        mode: ExecutionMode::DirectInterpret {
            run_template: vec!["--version".to_string()],
        },
        profiles: BTreeMap::new(),
    };
    let mut cat = CompilerCatalog::empty();
    cat.register(host_compiler);

    let suite = BenchmarkSuite::new(SuiteName::try_new("HostSuite")?).with_test(
        BenchmarkTest::new(TestName::try_new("smoke")?)
            .with_source(LanguageId::r(), PathBuf::from("smoke.R")),
    );
    let mut host_cfg = RunConfig::default()
        .with_backend(BackendSelection::NativeOnly)
        .with_scope(RunScope::FullBenchmark);
    host_cfg.warmup_runs = WarmupCount::ZERO;
    host_cfg.min_runs = RunCount::try_new(1)?;
    host_cfg.max_runs = Some(RunCount::try_new(1)?);
    host_cfg.min_time = DurationSeconds::ZERO;
    host_cfg
        .compiler_filter
        .insert(CompilerId::try_new("cbench-mock")?);

    let host_rep = BenchmarkHarness::run_on_host(host_cfg, cat.clone(), &suite)?;
    check(host_rep.tests.len() == 1, "host run succeeded")?;

    verify_harness_error_paths(&suite)?;

    Ok(())
}

/// Exercises every failure branch inside [`BenchmarkHarness::run`].
///
/// # Arguments
///
/// * `base_suite` - Minimal valid suite used for filter mismatch tests.
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] if any expected failure unexpectedly succeeds.
fn verify_harness_error_paths(base_suite: &BenchmarkSuite) -> Result<()> {
    let fs = InMemoryFileSystem::new();
    let runner = MockProcessRunner::new();
    let mut probe = MockSystemProbe::new();
    probe.register_binary("cc", PathBuf::from("/bin/cc"), "1.0");
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");

    // 1. NoTestsMatched (language filter mismatch)
    let mut no_test_cfg = RunConfig::default();
    no_test_cfg.language_filter.insert(LanguageId::ocaml());
    let h1 = BenchmarkHarness::with_dependencies(
        no_test_cfg,
        CompilerCatalog::empty(),
        &fs,
        &runner,
        &probe,
        linux.clone(),
    );
    check(h1.run(base_suite).is_err(), "NoTestsMatched")?;

    // 2. NoCompilersMatched
    let h2 = BenchmarkHarness::with_dependencies(
        RunConfig::default(),
        CompilerCatalog::empty(),
        &fs,
        &runner,
        &probe,
        linux.clone(),
    );
    check(h2.run(base_suite).is_err(), "NoCompilersMatched")?;

    // Build an AOT suite for testing compile/verify/exec error branches
    let aot = CompilerSpec::custom_aot(
        CompilerId::try_new("cc")?,
        CompilerDisplayName::try_new("CC")?,
        LanguageId::r(),
        BinaryName::try_new("cc")?,
    );
    let aot_suite = base_suite.clone().with_compiler(aot);

    // 3. HyperfineOnly backend missing error
    let hf_cfg = RunConfig::default().with_backend(BackendSelection::HyperfineOnly);
    let h3 = BenchmarkHarness::with_dependencies(
        hf_cfg,
        CompilerCatalog::empty(),
        &fs,
        &runner,
        &probe,
        linux.clone(),
    );
    check(h3.run(&aot_suite).is_err(), "HyperfineOnly missing")?;

    let mut native_cfg = RunConfig::default().with_backend(BackendSelection::NativeOnly);
    native_cfg.warmup_runs = WarmupCount::ZERO;
    native_cfg.min_runs = RunCount::try_new(1)?;
    native_cfg.max_runs = Some(RunCount::try_new(1)?);
    native_cfg.min_time = DurationSeconds::ZERO;
    let h = BenchmarkHarness::with_dependencies(
        native_cfg.clone(),
        CompilerCatalog::empty(),
        &fs,
        &runner,
        &probe,
        linux.clone(),
    );

    // 4. TempDir error
    fs.fail_next_operation("tempdir fail");
    check(h.run(&aot_suite).is_err(), "tempdir fail")?;

    // 5. Preflight compile spawn error (empty queue)
    check(h.run(&aot_suite).is_err(), "compile spawn err")?;

    // 6. Preflight compile non-zero exit (`Error::CompilationFailed`)
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::new(1)),
        stdout: String::new(),
        stderr: "syntax err".to_string(),
    }));
    check(h.run(&aot_suite).is_err(), "CompilationFailed")?;

    // 7. Preflight compile succeeds, but output file missing (`file_size` Err)
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: String::new(),
        stderr: String::new(),
    }));
    check(h.run(&aot_suite).is_err(), "missing compiled output file")?;

    // 8. Compile timing measure fails, verify spawn fails, verify mismatch, exec timing fails, bad templates
    verify_remaining_compile_and_exec_errors(
        &fs,
        &runner,
        &probe,
        &linux,
        &native_cfg,
        base_suite,
    )?;

    Ok(())
}

/// Covers remaining compile timing, verify, execution timing, and bad-template error branches.
///
/// # Arguments
///
/// * `fs` - Virtual filesystem.
/// * `runner` - Scripted mock runner.
/// * `probe` - Mock system probe.
/// * `linux` - Platform descriptor.
/// * `native_cfg` - Base `RunConfig`.
/// * `base_suite` - Base suite with `smoke` test.
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] if an error branch fails to trigger.
fn verify_remaining_compile_and_exec_errors(
    fs: &InMemoryFileSystem,
    runner: &MockProcessRunner,
    probe: &MockSystemProbe,
    linux: &PlatformInfo,
    native_cfg: &RunConfig,
    base_suite: &BenchmarkSuite,
) -> Result<()> {
    for idx in 4..=10 {
        fs.write_bytes(
            &PathBuf::from(format!("/virtual-tmp/work-{idx}/smoke")),
            b"bin",
        )?;
    }
    let aot = CompilerSpec::custom_aot(
        CompilerId::try_new("cc")?,
        CompilerDisplayName::try_new("CC")?,
        LanguageId::r(),
        BinaryName::try_new("cc")?,
    );
    let mut strict_suite = base_suite.clone().with_compiler(aot);
    if let Some(t) = strict_suite.tests.values_mut().next() {
        t.expectation.stdout = StdoutMatcher::Exact("ok\n".to_string());
    }
    let h = BenchmarkHarness::with_dependencies(
        native_cfg.clone(),
        CompilerCatalog::empty(),
        fs,
        runner,
        probe,
        linux.clone(),
    );

    // 8a. Compile `backend.measure` fails (timed queue empty)
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: String::new(),
        stderr: String::new(),
    }));
    check(h.run(&strict_suite).is_err(), "compile measure err")?;

    // 8b. Verify `run_captured` fails (captured queue empty on verify step)
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: String::new(),
        stderr: String::new(),
    }));
    runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::SUCCESS),
        wall_time: DurationSeconds::try_new(0.01)?,
        user_time: DurationSeconds::ZERO,
        system_time: DurationSeconds::ZERO,
        peak_rss: None,
    }));
    check(h.run(&strict_suite).is_err(), "verify spawn err")?;

    // 8c. Verify `OutputMismatch`
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: String::new(),
        stderr: String::new(),
    }));
    runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::SUCCESS),
        wall_time: DurationSeconds::try_new(0.01)?,
        user_time: DurationSeconds::ZERO,
        system_time: DurationSeconds::ZERO,
        peak_rss: None,
    }));
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "wrong\n".to_string(),
        stderr: String::new(),
    }));
    check(h.run(&strict_suite).is_err(), "verify output mismatch")?;

    // 8d. Execution `backend.measure` fails (timed queue empty on exec step)
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: String::new(),
        stderr: String::new(),
    }));
    runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::SUCCESS),
        wall_time: DurationSeconds::try_new(0.01)?,
        user_time: DurationSeconds::ZERO,
        system_time: DurationSeconds::ZERO,
        peak_rss: None,
    }));
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "ok\n".to_string(),
        stderr: String::new(),
    }));
    check(h.run(&strict_suite).is_err(), "exec measure err")?;
    verify_bad_template_harness_errors(&h, base_suite)?;
    Ok(())
}

/// Tests `BenchmarkHarness::run` propagation of malformed compile and run templates.
///
/// # Arguments
///
/// * `harness` - Configured [`BenchmarkHarness`].
/// * `base_suite` - Suite containing a valid `r` test.
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] if bad templates are not rejected.
fn verify_bad_template_harness_errors(
    harness: &BenchmarkHarness<'_>,
    base_suite: &BenchmarkSuite,
) -> Result<()> {
    let mut bad_compile_spec = CompilerSpec::custom_aot(
        CompilerId::try_new("cc")?,
        CompilerDisplayName::try_new("CC")?,
        LanguageId::r(),
        BinaryName::try_new("cc")?,
    );
    bad_compile_spec.mode = ExecutionMode::AheadOfTime {
        compile_template: vec!["{bad}".to_string()],
        run_template: Vec::new(),
    };
    check(
        harness
            .run(&base_suite.clone().with_compiler(bad_compile_spec))
            .is_err(),
        "bad compile template err",
    )?;

    let mut bad_run_spec = CompilerSpec::custom_interpreter(
        CompilerId::try_new("cc")?,
        CompilerDisplayName::try_new("CC")?,
        LanguageId::r(),
        BinaryName::try_new("cc")?,
    );
    bad_run_spec.mode = ExecutionMode::DirectInterpret {
        run_template: vec!["{bad}".to_string()],
    };
    check(
        harness
            .run(&base_suite.clone().with_compiler(bad_run_spec))
            .is_err(),
        "bad run template err",
    )?;

    Ok(())
}
