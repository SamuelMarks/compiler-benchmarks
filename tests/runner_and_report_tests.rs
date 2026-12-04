//! Comprehensive unit and integration tests for [`compiler_benchmarks::runner`] and
//! [`compiler_benchmarks::report`] maintaining 100% doc, region, function, line, and branch coverage.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use compiler_benchmarks::catalog::{CompilerCatalog, CompilerProbeReport, ProbeOutcome};
use compiler_benchmarks::io::{FileSystem, InMemoryFileSystem};
use compiler_benchmarks::model::{
    BenchmarkSuite, BenchmarkTest, CompilerSpec, ExecutionMode, OutputExpectation,
    PipelineTaxonomy, StdoutMatcher,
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
    BackendFamily, BackendSelection, BinaryName, ByteSize, CommandArg, CompilerDisplayName,
    CompilerFrontend, CompilerId, DetectedVersion, DurationSeconds, ExitStatusCode, LanguageId,
    OptimizationProfile, ReportFormat, RunCount, RunScope, SuiteName, TestKind, TestName,
    TranspileStage, VerificationPolicy, WarmupCount,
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
                downstream_executable: None,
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
        version_args: vec![CommandArg::try_new("--version")?],
        version_match: None,
        version_exclude: None,
        version_strategy: compiler_benchmarks::VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: None,
        phase_timing_flag: None,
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
        object_compile_template: None,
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

/// Builds a custom `TranspiledAheadOfTime` [`CompilerSpec`] for C factorial harness tests.
///
/// # Arguments
///
/// * `id` - Compiler identifier.
/// * `taxonomy` - Optional `(Frontend × Backend)` taxonomy.
/// * `with_timing` - Whether to attach `--timing` preflight flag.
///
/// # Returns
///
/// Returns the configured [`CompilerSpec`].
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if any identifier fails validation.
fn build_transpiled_c_spec(
    id: &str,
    taxonomy: Option<PipelineTaxonomy>,
    with_timing: bool,
) -> Result<CompilerSpec> {
    let mut spec = CompilerSpec {
        id: CompilerId::try_new(id)?,
        name: CompilerDisplayName::try_new(id)?,
        language: LanguageId::c(),
        binaries: vec![BinaryName::try_new("cpfe")?],
        version_args: vec![CommandArg::try_new("--version")?],
        version_match: None,
        version_exclude: None,
        version_strategy: compiler_benchmarks::VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy,
        phase_timing_flag: None,
        mode: ExecutionMode::TranspiledAheadOfTime {
            stage1_template: vec![
                "--backend=c".to_string(),
                "{input}".to_string(),
                "-o".to_string(),
                "{intermediate}".to_string(),
            ],
            intermediate_extension: "int.c".to_string(),
            downstream_binaries: vec![BinaryName::try_new("clang")?],
            downstream_version_exclude: None,
            stage2_compile_template: vec![
                "{intermediate}".to_string(),
                "-o".to_string(),
                "{output}".to_string(),
            ],
            stage2_object_template: None,
            run_template: vec!["{program_args}".to_string()],
        },
        profiles: BTreeMap::new(),
    };
    if with_timing {
        spec = spec.with_phase_timing_flag(CommandArg::try_new("--timing")?);
    }
    Ok(spec)
}

/// Enqueues one two-stage transpiled execution sequence onto `runner`.
///
/// # Arguments
///
/// * `runner` - Scripted [`MockProcessRunner`].
/// * `stage1_stderr` - Stderr emitted by Stage-1 preflight.
/// * `stdout` - Verification `stdout`.
///
/// # Errors
///
/// Returns [`Error::InvalidMetricValue`] if duration creation fails.
fn enqueue_transpiled_run(
    runner: &MockProcessRunner,
    stage1_stderr: &str,
    stdout: &str,
) -> Result<()> {
    for stderr in [stage1_stderr, ""] {
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: String::new(),
            stderr: stderr.to_string(),
        }));
    }
    for wall in [0.03, 0.06] {
        runner.push_timed(Ok(TimedRunSample {
            exit_code: Some(ExitStatusCode::SUCCESS),
            wall_time: DurationSeconds::try_new(wall)?,
            user_time: DurationSeconds::try_new(0.01)?,
            system_time: DurationSeconds::try_new(0.005)?,
            peak_rss: Some(ByteSize::new(8192)),
        }));
    }
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: stdout.to_string(),
        stderr: String::new(),
    }));
    runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::SUCCESS),
        wall_time: DurationSeconds::try_new(0.004)?,
        user_time: DurationSeconds::ZERO,
        system_time: DurationSeconds::ZERO,
        peak_rss: Some(ByteSize::new(2048)),
    }));
    Ok(())
}

/// Tests `ExecutionMode::TranspiledAheadOfTime` under `FullBenchmark`, `VerifyOnly`, and all Stage-1/Stage-2 failure modes.
#[test]
fn transpiled_two_stage_full_benchmark_verify_only_and_error_branches() -> Result<()> {
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");
    let fs = InMemoryFileSystem::new();
    let mut probe = MockSystemProbe::new();
    probe.register_binary("cpfe", PathBuf::from("/bin/cpfe"), "edg 6.7");
    probe.register_binary("clang", PathBuf::from("/bin/clang"), "clang 19.1");

    let edg_c_clang = build_transpiled_c_spec(
        "edg-c-clang",
        Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::TranspiledCLlvm,
        )),
        true,
    )?;
    let untaxed_trans = build_transpiled_c_spec("a-untaxed-trans", None, false)?;
    let test = BenchmarkTest::new(TestName::try_new("alias")?)
        .with_source(LanguageId::c(), PathBuf::from("/src/alias.c"))
        .with_expectation(OutputExpectation {
            exit_code: ExitStatusCode::SUCCESS,
            stdout: StdoutMatcher::NormalizedTrimmed("42".to_string()),
        });
    let suite = BenchmarkSuite::new(SuiteName::try_new("TransSuite")?)
        .with_test(test.clone())
        .with_compiler(edg_c_clang.clone())
        .with_compiler(untaxed_trans);

    for idx in 1..=3 {
        let dir = format!("/virtual-tmp/work-{idx}");
        fs.write_bytes(&PathBuf::from(format!("{dir}/alias.int.c")), &[0_u8; 768])?;
        fs.write_bytes(&PathBuf::from(format!("{dir}/alias")), &[0_u8; 4096])?;
    }

    let runner = MockProcessRunner::new();
    let timing_stderr = concat!(
        "Front end time                      0.11 (CPU)       0.12 (elapsed)\n",
        "Back end time                       0.04 (CPU)       0.05 (elapsed)\n",
        "Total compilation time              0.15 (CPU)       0.17 (elapsed)\n",
    );
    enqueue_transpiled_run(&runner, "", "42\n")?;
    enqueue_transpiled_run(&runner, timing_stderr, "42\n")?;

    let mut cfg = RunConfig::default()
        .with_backend(BackendSelection::NativeOnly)
        .with_verification(VerificationPolicy::VerifyOutput)
        .with_scope(RunScope::FullBenchmark);
    cfg.warmup_runs = WarmupCount::ZERO;
    cfg.min_runs = RunCount::try_new(1)?;
    cfg.max_runs = Some(RunCount::try_new(1)?);
    cfg.min_time = DurationSeconds::ZERO;

    let full_rep = BenchmarkHarness::with_dependencies(
        cfg.clone(),
        CompilerCatalog::empty(),
        &fs,
        &runner,
        &probe,
        linux.clone(),
    )
    .run(&suite)?;

    let taxed_rec = full_rep
        .tests
        .first()
        .and_then(|g| g.records.get(1))
        .ok_or_else(|| Error::ConfigValidation {
            message: "missing transpiled record".to_string(),
        })?;
    check(
        taxed_rec.intermediate_size_bytes == Some(ByteSize::new(768))
            && taxed_rec.artifact_size_bytes == Some(ByteSize::new(4096))
            && taxed_rec.stage1_compile_stats.is_some()
            && taxed_rec.stage2_compile_stats.is_some()
            && taxed_rec
                .edg_phase_breakdown
                .and_then(|b| b.be_cpu_s)
                .is_some()
            && full_rep
                .render(ReportFormat::Markdown)?
                .contains("### Pipeline Factorial & Phase Breakdown")
            && full_rep
                .render(ReportFormat::Csv)?
                .contains("transpiled-c-llvm"),
        "TwoStage records intermediate size, stage1+stage2 stats, EDG timing, and breakdown tables",
    )?;

    for stderr in [timing_stderr, ""] {
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: String::new(),
            stderr: stderr.to_string(),
        }));
    }
    let single_suite = BenchmarkSuite::new(SuiteName::try_new("VerifyTrans")?)
        .with_test(test)
        .with_compiler(edg_c_clang);
    verify_two_stage_verify_only_and_errors(&fs, &runner, &probe, &linux, &cfg, &single_suite)
}

/// Verifies `VerifyOnly` execution and error branches for a single-compiler `TwoStage` suite.
///
/// # Arguments
///
/// * `fs` - Virtual filesystem.
/// * `runner` - Scripted mock runner.
/// * `probe` - Mock system probe.
/// * `linux` - Platform descriptor.
/// * `cfg` - Base `RunConfig`.
/// * `single_suite` - Single-compiler `TranspiledAheadOfTime` suite.
///
/// # Errors
///
/// Returns [`Error`] if verification or error checks fail.
fn verify_two_stage_verify_only_and_errors(
    fs: &InMemoryFileSystem,
    runner: &MockProcessRunner,
    probe: &MockSystemProbe,
    linux: &PlatformInfo,
    cfg: &RunConfig,
    single_suite: &BenchmarkSuite,
) -> Result<()> {
    let verify_rep = BenchmarkHarness::with_dependencies(
        cfg.clone()
            .with_scope(RunScope::VerifyOnly)
            .with_verification(VerificationPolicy::SkipVerification),
        CompilerCatalog::empty(),
        fs,
        runner,
        probe,
        linux.clone(),
    )
    .run(single_suite)?;
    check(
        verify_rep
            .tests
            .first()
            .and_then(|g| g.records.first())
            .is_some_and(|r| r.compile_stats.is_none() && r.stage1_compile_stats.is_none()),
        "VerifyOnly TwoStage skips timing loops",
    )?;

    verify_two_stage_error_paths(single_suite, probe, linux, cfg)
}

/// Exercises every Stage-1 and Stage-2 error branch in `CompilePlan::TwoStage`.
///
/// # Arguments
///
/// * `suite` - Single-compiler `TranspiledAheadOfTime` suite.
/// * `probe` - Mock system probe with `cpfe` and `clang`.
/// * `linux` - Target platform descriptor.
/// * `cfg` - Base `FullBenchmark` [`RunConfig`].
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] if any expected error branch does not trigger.
fn verify_two_stage_error_paths(
    suite: &BenchmarkSuite,
    probe: &MockSystemProbe,
    linux: &PlatformInfo,
    cfg: &RunConfig,
) -> Result<()> {
    let fs = InMemoryFileSystem::new();
    let runner = MockProcessRunner::new();
    let h = BenchmarkHarness::with_dependencies(
        cfg.clone(),
        CompilerCatalog::empty(),
        &fs,
        &runner,
        probe,
        linux.clone(),
    );
    let ok_out = || {
        Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: String::new(),
            stderr: String::new(),
        })
    };

    check(h.run(suite).is_err(), "stage1 spawn error")?;
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::new(2)),
        stdout: String::new(),
        stderr: "edg error".to_string(),
    }));
    check(
        matches!(
            h.run(suite),
            Err(Error::TranspilationStageFailed {
                stage: TranspileStage::Stage1FrontendEmit,
                ..
            })
        ),
        "Stage1FrontendEmit error variant",
    )?;

    runner.push_captured(ok_out());
    check(h.run(suite).is_err(), "missing intermediate .int.c error")?;

    for idx in 4..=8 {
        fs.write_bytes(
            &PathBuf::from(format!("/virtual-tmp/work-{idx}/alias.int.c")),
            b"int main(){}",
        )?;
    }
    for idx in 7..=8 {
        fs.write_bytes(
            &PathBuf::from(format!("/virtual-tmp/work-{idx}/alias")),
            b"elf",
        )?;
    }

    runner.push_captured(ok_out());
    check(h.run(suite).is_err(), "stage2 spawn error")?;

    runner.push_captured(ok_out());
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::new(1)),
        stdout: String::new(),
        stderr: "clang error".to_string(),
    }));
    check(
        matches!(
            h.run(suite),
            Err(Error::TranspilationStageFailed {
                stage: TranspileStage::Stage2DownstreamCompile,
                ..
            })
        ),
        "Stage2DownstreamCompile error variant",
    )?;

    for label in ["missing stage2 output artifact", "stage1 measure error"] {
        runner.push_captured(ok_out());
        runner.push_captured(ok_out());
        check(h.run(suite).is_err(), label)?;
    }

    runner.push_captured(ok_out());
    runner.push_captured(ok_out());
    runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::SUCCESS),
        wall_time: DurationSeconds::try_new(0.02)?,
        user_time: DurationSeconds::ZERO,
        system_time: DurationSeconds::ZERO,
        peak_rss: None,
    }));
    check(h.run(suite).is_err(), "stage2 measure error")?;
    Ok(())
}

/// Builds the 6-compiler, 4-test factorial `(Frontend × Backend)` suite for ranking tests.
///
/// # Arguments
///
/// * `probe` - Mutable mock system probe receiving the 6 compiler binaries.
///
/// # Returns
///
/// Returns the configured [`BenchmarkSuite`].
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if identifier creation fails.
fn build_factorial_ranking_suite(probe: &mut MockSystemProbe) -> Result<BenchmarkSuite> {
    for name in [
        "edg-llvm",
        "edg-gcc",
        "clang",
        "edg-fe",
        "clang-fe",
        "untaxed-fe",
    ] {
        probe.register_binary(name, PathBuf::from(format!("/bin/{name}")), "1.0");
    }
    let edg_llvm = CompilerSpec::custom_aot(
        CompilerId::try_new("a-edg-llvm")?,
        CompilerDisplayName::try_new("EDG LLVM")?,
        LanguageId::cpp(),
        BinaryName::try_new("edg-llvm")?,
    )
    .with_taxonomy(PipelineTaxonomy::new(
        CompilerFrontend::Edg,
        BackendFamily::Llvm,
    ))
    .with_phase_timing_flag(CommandArg::try_new("--timing")?);
    let edg_gcc = CompilerSpec::custom_aot(
        CompilerId::try_new("b-edg-gcc")?,
        CompilerDisplayName::try_new("EDG GCC")?,
        LanguageId::cpp(),
        BinaryName::try_new("edg-gcc")?,
    )
    .with_taxonomy(PipelineTaxonomy::new(
        CompilerFrontend::Edg,
        BackendFamily::Gcc,
    ));
    let clangxx = CompilerSpec::custom_aot(
        CompilerId::try_new("c-clangxx")?,
        CompilerDisplayName::try_new("Clang++")?,
        LanguageId::cpp(),
        BinaryName::try_new("clang")?,
    )
    .with_taxonomy(PipelineTaxonomy::new(
        CompilerFrontend::Clang,
        BackendFamily::Llvm,
    ));
    let edg_fe = build_fe_cpp_spec(
        "d-edg-fe",
        "edg-fe",
        Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::FrontendOnly,
        )),
        true,
    )?;
    let clang_fe = build_fe_cpp_spec(
        "e-clang-fe",
        "clang-fe",
        Some(PipelineTaxonomy::new(
            CompilerFrontend::Clang,
            BackendFamily::FrontendOnly,
        )),
        false,
    )?;
    let untaxed_fe = build_fe_cpp_spec("f-untaxed-fe", "untaxed-fe", None, true)?;

    let t_exec = BenchmarkTest::new(TestName::try_new("t1_exec")?)
        .with_source(LanguageId::cpp(), PathBuf::from("/src/exec.cpp"))
        .with_skipped_compiler(CompilerId::try_new("b-edg-gcc")?)
        .with_expectation(OutputExpectation {
            exit_code: ExitStatusCode::SUCCESS,
            stdout: StdoutMatcher::NormalizedTrimmed("ok".to_string()),
        });
    let t_obj = BenchmarkTest::new(TestName::try_new("t2_obj")?)
        .with_kind(TestKind::ObjectCompileOnly)
        .with_source(LanguageId::cpp(), PathBuf::from("/src/tu.cpp"));
    let t_fe = BenchmarkTest::new(TestName::try_new("t3_fe")?)
        .with_kind(TestKind::FrontendSyntaxOnly)
        .with_source(LanguageId::cpp(), PathBuf::from("/src/fe.cpp"));
    let t_untaxed = BenchmarkTest::new(TestName::try_new("t4_untaxed_fe")?)
        .with_kind(TestKind::FrontendSyntaxOnly)
        .with_source(LanguageId::cpp(), PathBuf::from("/src/fe.cpp"))
        .with_skipped_compiler(CompilerId::try_new("d-edg-fe")?)
        .with_skipped_compiler(CompilerId::try_new("e-clang-fe")?);

    Ok(BenchmarkSuite::new(SuiteName::try_new("FactorialSuite")?)
        .with_test(t_exec)
        .with_test(t_obj)
        .with_test(t_fe)
        .with_test(t_untaxed)
        .with_compiler(edg_llvm)
        .with_compiler(edg_gcc)
        .with_compiler(clangxx)
        .with_compiler(edg_fe)
        .with_compiler(clang_fe)
        .with_compiler(untaxed_fe))
}

/// Constructs a C++ [`ExecutionMode::FrontendOnly`] [`CompilerSpec`] for factorial tests.
///
/// # Arguments
///
/// * `id` - Compiler identifier.
/// * `bin` - Binary lookup name.
/// * `tax` - Optional [`PipelineTaxonomy`].
/// * `timing` - Whether to attach `--timing`.
///
/// # Returns
///
/// Returns the configured [`CompilerSpec`].
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if identifier construction fails.
fn build_fe_cpp_spec(
    id: &str,
    bin: &str,
    tax: Option<PipelineTaxonomy>,
    timing: bool,
) -> Result<CompilerSpec> {
    let mut spec = CompilerSpec {
        id: CompilerId::try_new(id)?,
        name: CompilerDisplayName::try_new(id)?,
        language: LanguageId::cpp(),
        binaries: vec![BinaryName::try_new(bin)?],
        version_args: vec![CommandArg::try_new("--version")?],
        version_match: None,
        version_exclude: None,
        version_strategy: compiler_benchmarks::VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: tax,
        phase_timing_flag: None,
        mode: ExecutionMode::FrontendOnly {
            check_template: vec!["-fsyntax-only".to_string(), "{input}".to_string()],
        },
        profiles: BTreeMap::new(),
    };
    if timing {
        spec = spec.with_phase_timing_flag(CommandArg::try_new("--timing")?);
    }
    Ok(spec)
}

/// Tests factorial `(Frontend × Backend)` rankings across `Executable`, `ObjectCompileOnly`
/// (isolating codegen baselines from `FrontendOnly`), `FrontendSyntaxOnly`, `skip_compilers`, and Markdown/CSV tables.
#[test]
fn factorial_rankings_object_compile_only_frontend_syntax_only_and_skip_compilers() -> Result<()> {
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");
    let fs = InMemoryFileSystem::new();
    let mut probe = MockSystemProbe::new();
    let suite = build_factorial_ranking_suite(&mut probe)?;

    for idx in 1..=2 {
        fs.write_bytes(
            &PathBuf::from(format!("/virtual-tmp/work-{idx}/t1_exec")),
            &[0_u8; 2048],
        )?;
    }
    for idx in 3..=5 {
        fs.write_bytes(
            &PathBuf::from(format!("/virtual-tmp/work-{idx}/t2_obj.o")),
            &[0_u8; 1024],
        )?;
    }

    let runner = MockProcessRunner::new();
    let fe_be_stderr = concat!(
        "Front end time                      0.05 (CPU)       0.06 (elapsed)\n",
        "Back end time                       0.08 (CPU)       0.09 (elapsed)\n",
    );
    let fe_only_stderr = "Front end time                      0.03 (CPU)       0.04 (elapsed)\n";

    for (stderr, c_s, e_s) in [(fe_be_stderr, 0.08, 0.01), ("", 0.04, 0.02)] {
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: String::new(),
            stderr: stderr.to_string(),
        }));
        runner.push_timed(Ok(TimedRunSample {
            exit_code: Some(ExitStatusCode::SUCCESS),
            wall_time: DurationSeconds::try_new(c_s)?,
            user_time: DurationSeconds::ZERO,
            system_time: DurationSeconds::ZERO,
            peak_rss: Some(ByteSize::new(4096)),
        }));
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: "ok\n".to_string(),
            stderr: String::new(),
        }));
        runner.push_timed(Ok(TimedRunSample {
            exit_code: Some(ExitStatusCode::SUCCESS),
            wall_time: DurationSeconds::try_new(e_s)?,
            user_time: DurationSeconds::ZERO,
            system_time: DurationSeconds::ZERO,
            peak_rss: Some(ByteSize::new(2048)),
        }));
    }

    for (stderr, c_s) in [
        (fe_be_stderr, 0.09),
        ("", 0.07),
        ("", 0.05),
        (fe_only_stderr, 0.01),
        ("", 0.02),
        (fe_only_stderr, 0.12),
        (fe_only_stderr, 0.012),
        ("", 0.018),
        (fe_only_stderr, 0.014),
        (fe_only_stderr, 0.011),
    ] {
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: String::new(),
            stderr: stderr.to_string(),
        }));
        runner.push_timed(Ok(TimedRunSample {
            exit_code: Some(ExitStatusCode::SUCCESS),
            wall_time: DurationSeconds::try_new(c_s)?,
            user_time: DurationSeconds::ZERO,
            system_time: DurationSeconds::ZERO,
            peak_rss: Some(ByteSize::new(6144)),
        }));
    }

    let mut cfg = RunConfig::default()
        .with_backend(BackendSelection::NativeOnly)
        .with_verification(VerificationPolicy::VerifyOutput)
        .with_scope(RunScope::FullBenchmark);
    cfg.warmup_runs = WarmupCount::ZERO;
    cfg.min_runs = RunCount::try_new(1)?;
    cfg.max_runs = Some(RunCount::try_new(1)?);
    cfg.min_time = DurationSeconds::ZERO;

    let report = BenchmarkHarness::with_dependencies(
        cfg,
        CompilerCatalog::empty(),
        &fs,
        &runner,
        &probe,
        linux,
    )
    .run(&suite)?;
    assert_factorial_report_invariants(&report)
}

/// Verifies group counts, codegen-vs-frontend baseline isolation, and rendered outputs on `report`.
///
/// # Arguments
///
/// * `report` - Executed factorial [`compiler_benchmarks::report::BenchmarkReport`].
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] or serialization errors if any invariant fails.
fn assert_factorial_report_invariants(
    report: &compiler_benchmarks::report::BenchmarkReport,
) -> Result<()> {
    check(report.tests.len() == 4, "4 test groups executed")?;
    let g_exec = report
        .tests
        .first()
        .ok_or_else(|| Error::ConfigValidation {
            message: "missing t1_exec".to_string(),
        })?;
    let g_obj = report.tests.get(1).ok_or_else(|| Error::ConfigValidation {
        message: "missing t2_obj".to_string(),
    })?;
    let g_fe = report.tests.get(2).ok_or_else(|| Error::ConfigValidation {
        message: "missing t3_fe".to_string(),
    })?;
    check(
        g_exec.records.len() == 2 && g_obj.records.len() == 6 && g_fe.records.len() == 3,
        "skip_compilers and supports_test_kind filter records accurately",
    )?;

    let obj_fe_rec = g_obj
        .records
        .iter()
        .find(|r| r.compiler_id.as_str() == "d-edg-fe")
        .ok_or_else(|| Error::ConfigValidation {
            message: "missing d-edg-fe in t2_obj".to_string(),
        })?;
    let obj_aot_rec = g_obj
        .records
        .iter()
        .find(|r| r.compiler_id.as_str() == "c-clangxx")
        .ok_or_else(|| Error::ConfigValidation {
            message: "missing c-clangxx in t2_obj".to_string(),
        })?;
    check(
        obj_fe_rec.relative_compile_overall.is_none()
            && obj_fe_rec.relative_compile_within_frontend.is_none()
            && obj_fe_rec.relative_compile_within_optimizer.is_some()
            && obj_aot_rec
                .relative_compile_overall
                .is_some_and(|r| (r.ratio.get() - 1.0).abs() < 1e-9),
        "ObjectCompileOnly isolates codegen baselines from FrontendOnly syntax checks",
    )?;

    let md = report.render(ReportFormat::Markdown)?;
    let csv = report.render(ReportFormat::Csv)?;
    let json = report.render(ReportFormat::Json)?;
    check(
        md.contains("6.00 KiB")
            && md.contains("Rel Compile (Same FE)")
            && csv.contains("object_compile_only")
            && csv.contains("frontend_syntax_only")
            && json.contains("\"edg_phase_breakdown\""),
        "Markdown compile-RSS fallback, CSV test_kind, and JSON phase breakdown rendered",
    )
}
