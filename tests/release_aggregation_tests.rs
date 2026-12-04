//! Integration and unit tests for multi-platform release aggregation, `SHA256SUMS.txt` manifests,
//! cross-platform Markdown pivot tables, and repository starter-suite parity.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use compiler_benchmarks::io::{FileSystem, InMemoryFileSystem, StdFileSystem};
use compiler_benchmarks::report::{
    EnvironmentMetadata, InstalledCompilerSummary, REPORT_SCHEMA_VERSION,
};
use compiler_benchmarks::{
    BackendSelection, BackendUsed, BenchmarkReport, ByteSize, CompilerBenchmarkRecord,
    CompilerDisplayName, CompilerId, CompilerOriginKind, CompilerSourceOrigin, DetectedVersion,
    Error, InventorySummaryDocument, InventorySummaryEntry, LanguageId, MetricSummary,
    MultiPlatformBenchmarkReport, OptimizationProfile, OverwritePolicy, PhaseStats, ProbeOutcome,
    RelativeComparison, ReleaseTag, ReportFormat, Result, RunScope, SampleCount, SpeedupRatio,
    SuiteName, TestKind, TestName, TestReportGroup, build_sha256_manifest, scaffold_suite,
};

/// Fallible assertion helper returning [`Error::ConfigValidation`] on failure.
///
/// # Arguments
///
/// * `cond` - Boolean condition expected to hold.
/// * `msg` - Diagnostic message included when `cond` is `false`.
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] if `!cond`.
fn check(cond: bool, msg: &str) -> Result<()> {
    if cond {
        Ok(())
    } else {
        Err(Error::ConfigValidation {
            message: msg.to_string(),
        })
    }
}

/// Mock [`Write`] sink that fails immediately on every write or flush call.
struct FailingCsvSink;

impl Write for FailingCsvSink {
    /// Returns a synthetic I/O error on every write attempt.
    ///
    /// # Arguments
    ///
    /// * `buf` - Input slice (unused because write fails immediately).
    ///
    /// # Returns
    ///
    /// Returns `Err(io::Error)`.
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = buf;
        Err(io::Error::other("simulated csv write failure"))
    }

    /// Returns a synthetic flush error.
    ///
    /// # Returns
    ///
    /// Returns `Err(io::Error)`.
    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("simulated csv flush failure"))
    }
}

/// Builds a synthetic [`MetricSummary`] for test fixtures.
///
/// # Arguments
///
/// * `mean` - Sample mean value.
/// * `stddev` - Optional sample standard deviation.
/// * `outlier_count` - Recorded MAD outlier count.
///
/// # Returns
///
/// Returns a populated [`MetricSummary`].
///
/// # Errors
///
/// Returns [`Error`] if `SampleCount` construction fails.
fn sample_summary(mean: f64, stddev: Option<f64>, outlier_count: usize) -> Result<MetricSummary> {
    let count = if stddev.is_some() { 5 } else { 1 };
    Ok(MetricSummary {
        count: SampleCount::try_new(count)?,
        mean,
        stddev,
        median: mean,
        min: mean * 0.5,
        max: mean * 1.5,
        iqr: mean * 0.25,
        outlier_count,
    })
}

/// Builds the primary `ocamlopt` compiler summary and benchmark record for test fixtures.
///
/// # Returns
///
/// Returns `(InstalledCompilerSummary, CompilerBenchmarkRecord)`.
///
/// # Errors
///
/// Returns [`Error`] if strong-type construction fails.
fn build_ocaml_fixture() -> Result<(InstalledCompilerSummary, CompilerBenchmarkRecord)> {
    let ocaml_id = CompilerId::try_new("ocamlopt")?;
    let ocaml_name = CompilerDisplayName::try_new("OCaml Native | Opt")?;
    let ocaml_ver = DetectedVersion::try_from_probe_output("5.2.0 | native")?;
    let summary = InstalledCompilerSummary {
        id: ocaml_id.clone(),
        name: ocaml_name.clone(),
        language: LanguageId::ocaml(),
        executable: PathBuf::from("/usr/bin/ocamlopt"),
        version: ocaml_ver.clone(),
        origin: CompilerSourceOrigin::SystemPath,
        taxonomy: None,
    };
    let record = CompilerBenchmarkRecord {
        compiler_id: ocaml_id,
        compiler_name: ocaml_name,
        compiler_version: ocaml_ver,
        compiler_origin: CompilerOriginKind::SystemPath,
        language: LanguageId::ocaml(),
        taxonomy: None,
        profile: OptimizationProfile::Release,
        verified: true,
        artifact_size_bytes: Some(ByteSize::new(32_768)),
        intermediate_size_bytes: None,
        compile_stats: Some(PhaseStats {
            wall_time_s: sample_summary(0.05, Some(0.002), 0)?,
            cpu_time_s: None,
            user_time_s: Some(sample_summary(0.04, None, 0)?),
            system_time_s: Some(sample_summary(0.01, None, 0)?),
            peak_rss_bytes: Some(sample_summary(16_777_216.0, None, 0)?),
            cpu_cycles: Some(sample_summary(100_000.0, None, 0)?),
            instructions: Some(sample_summary(200_000.0, None, 0)?),
            backend_used: BackendUsed::Native,
        }),
        stage1_compile_stats: None,
        stage2_compile_stats: None,
        edg_phase_breakdown: None,
        execution_stats: Some(PhaseStats {
            wall_time_s: sample_summary(0.0015, Some(0.0001), 0)?,
            cpu_time_s: None,
            user_time_s: Some(sample_summary(0.0012, None, 0)?),
            system_time_s: Some(sample_summary(0.0003, None, 0)?),
            peak_rss_bytes: Some(sample_summary(4_194_304.0, None, 0)?),
            cpu_cycles: Some(sample_summary(50_000.0, None, 0)?),
            instructions: Some(sample_summary(90_000.0, None, 0)?),
            backend_used: BackendUsed::Native,
        }),
        relative_compile_within_language: Some(RelativeComparison {
            ratio: SpeedupRatio::UNIT,
            uncertainty: Some(0.05),
        }),
        relative_compile_overall: Some(RelativeComparison {
            ratio: SpeedupRatio::UNIT,
            uncertainty: Some(0.05),
        }),
        relative_exec_within_language: Some(RelativeComparison {
            ratio: SpeedupRatio::UNIT,
            uncertainty: Some(0.08),
        }),
        relative_exec_overall: Some(RelativeComparison {
            ratio: SpeedupRatio::UNIT,
            uncertainty: Some(0.08),
        }),
        relative_compile_within_frontend: None,
        relative_compile_within_optimizer: None,
        relative_exec_within_frontend: None,
        relative_exec_within_optimizer: None,
    };
    Ok((summary, record))
}

/// Builds a multi-compiler [`BenchmarkReport`] fixture for `(os, arch)`.
///
/// # Arguments
///
/// * `os` - Operating system label.
/// * `arch` - Architecture label.
/// * `include_extras` - Whether to include `gnucobol` and `gnu-r` records alongside `ocamlopt`.
///
/// # Returns
///
/// Returns a populated [`BenchmarkReport`].
///
/// # Errors
///
/// Returns [`Error`] if strong-type construction fails.
fn build_platform_fixture(os: &str, arch: &str, include_extras: bool) -> Result<BenchmarkReport> {
    let (ocaml_summary, ocaml_rec) = build_ocaml_fixture()?;
    let mut compilers = vec![ocaml_summary];
    let mut records = vec![ocaml_rec];

    if include_extras {
        append_extra_platform_records(&mut compilers, &mut records)?;
    }

    Ok(BenchmarkReport {
        schema_version: REPORT_SCHEMA_VERSION,
        suite_name: SuiteName::try_new("compiler-shootout")?,
        environment: EnvironmentMetadata {
            os: os.to_string(),
            arch: arch.to_string(),
            profile: OptimizationProfile::Release,
            backend_selection: BackendSelection::Auto,
            scope: RunScope::FullBenchmark,
        },
        compilers,
        tests: vec![TestReportGroup {
            test_name: TestName::try_new("fibonacci")?,
            test_kind: TestKind::Executable,
            records,
        }],
    })
}

/// Appends `gnucobol` and `gnu-r` fixture records onto `compilers` and `records`.
///
/// # Arguments
///
/// * `compilers` - Installed compiler summary vector.
/// * `records` - Benchmark record vector.
///
/// # Errors
///
/// Returns [`Error`] if strong-type construction fails.
fn append_extra_platform_records(
    compilers: &mut Vec<InstalledCompilerSummary>,
    records: &mut Vec<CompilerBenchmarkRecord>,
) -> Result<()> {
    let cob_id = CompilerId::try_new("gnucobol")?;
    let cob_name = CompilerDisplayName::try_new("GnuCOBOL")?;
    let cob_ver = DetectedVersion::try_from_probe_output("cobc 3.2.0")?;
    compilers.push(InstalledCompilerSummary {
        id: cob_id.clone(),
        name: cob_name.clone(),
        language: LanguageId::cobol(),
        executable: PathBuf::from("/usr/bin/cobc"),
        version: cob_ver.clone(),
        origin: CompilerSourceOrigin::SystemPath,
        taxonomy: None,
    });
    records.push(CompilerBenchmarkRecord {
        compiler_id: cob_id,
        compiler_name: cob_name,
        compiler_version: cob_ver,
        compiler_origin: CompilerOriginKind::SystemPath,
        language: LanguageId::cobol(),
        taxonomy: None,
        profile: OptimizationProfile::Release,
        verified: true,
        artifact_size_bytes: None,
        intermediate_size_bytes: None,
        compile_stats: Some(PhaseStats {
            wall_time_s: sample_summary(0.08, None, 0)?,
            cpu_time_s: None,
            user_time_s: None,
            system_time_s: None,
            peak_rss_bytes: None,
            cpu_cycles: None,
            instructions: None,
            backend_used: BackendUsed::Native,
        }),
        stage1_compile_stats: None,
        stage2_compile_stats: None,
        edg_phase_breakdown: None,
        execution_stats: Some(PhaseStats {
            wall_time_s: sample_summary(0.0030, None, 1)?,
            cpu_time_s: None,
            user_time_s: None,
            system_time_s: None,
            peak_rss_bytes: None,
            cpu_cycles: None,
            instructions: None,
            backend_used: BackendUsed::Native,
        }),
        relative_compile_within_language: None,
        relative_compile_overall: None,
        relative_exec_within_language: Some(RelativeComparison {
            ratio: SpeedupRatio::UNIT,
            uncertainty: None,
        }),
        relative_exec_overall: Some(RelativeComparison {
            ratio: SpeedupRatio::try_new(2.0)?,
            uncertainty: None,
        }),
        relative_compile_within_frontend: None,
        relative_compile_within_optimizer: None,
        relative_exec_within_frontend: None,
        relative_exec_within_optimizer: None,
    });
    records.push(CompilerBenchmarkRecord {
        compiler_id: CompilerId::try_new("gnu-r")?,
        compiler_name: CompilerDisplayName::try_new("GNU R")?,
        compiler_version: DetectedVersion::try_from_probe_output("R 4.4.1")?,
        compiler_origin: CompilerOriginKind::SystemPath,
        language: LanguageId::r(),
        taxonomy: None,
        profile: OptimizationProfile::Release,
        verified: false,
        artifact_size_bytes: None,
        intermediate_size_bytes: None,
        compile_stats: None,
        stage1_compile_stats: None,
        stage2_compile_stats: None,
        edg_phase_breakdown: None,
        execution_stats: Some(PhaseStats {
            wall_time_s: sample_summary(0.020, None, 0)?,
            cpu_time_s: None,
            user_time_s: None,
            system_time_s: None,
            peak_rss_bytes: None,
            cpu_cycles: None,
            instructions: None,
            backend_used: BackendUsed::Native,
        }),
        relative_compile_within_language: None,
        relative_compile_overall: None,
        relative_exec_within_language: None,
        relative_exec_overall: None,
        relative_compile_within_frontend: None,
        relative_compile_within_optimizer: None,
        relative_exec_within_frontend: None,
        relative_exec_within_optimizer: None,
    });
    Ok(())
}

/// Builds sample inventory documents for Windows (`rook` installed, `coblang` missing) and Linux.
///
/// # Returns
///
/// Returns `Vec<InventorySummaryDocument>`.
///
/// # Errors
///
/// Returns [`Error`] if identifier parsing fails.
fn build_inventory_fixtures() -> Result<Vec<InventorySummaryDocument>> {
    Ok(vec![
        InventorySummaryDocument {
            schema_version: REPORT_SCHEMA_VERSION,
            os: "windows".to_string(),
            arch: "x86_64".to_string(),
            compilers: vec![
                InventorySummaryEntry {
                    id: CompilerId::try_new("rook")?,
                    name: "Rook R Compiler".to_string(),
                    language: LanguageId::r(),
                    outcome: ProbeOutcome::Installed {
                        executable: PathBuf::from(r"C:\rook\rook.exe"),
                        runtime_executable: None,
                        downstream_executable: None,
                        version: DetectedVersion::try_from_probe_output("rook 0.1.0")?,
                        origin: Box::new(CompilerSourceOrigin::SystemPath),
                        extra_compile_args: Vec::new(),
                        extra_env: Box::new(BTreeMap::new()),
                    },
                },
                InventorySummaryEntry {
                    id: CompilerId::try_new("coblang")?,
                    name: "Coblang COBOL".to_string(),
                    language: LanguageId::cobol(),
                    outcome: ProbeOutcome::Missing {
                        reason: "not found".to_string(),
                    },
                },
            ],
        },
        InventorySummaryDocument {
            schema_version: REPORT_SCHEMA_VERSION,
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
            compilers: vec![],
        },
    ])
}

/// Tests [`MultiPlatformBenchmarkReport`] validation errors, sorting, Markdown tables, JSON/CSV, and SHA-256 manifests.
#[test]
fn multi_platform_aggregation_and_rendering_full_matrix() -> Result<()> {
    check(
        matches!(
            MultiPlatformBenchmarkReport::try_new(Vec::new(), None),
            Err(Error::EmptyReleaseAggregation)
        ),
        "empty reports rejected",
    )?;

    let win_rep = build_platform_fixture("windows", "x86_64", false)?;
    let linux_rep = build_platform_fixture("linux", "x86_64", true)?;
    let custom_rep = build_platform_fixture("freebsd", "riscv64", false)?;

    let bad_tag = ReleaseTag::try_new("not-a-release")?;
    check(
        matches!(
            MultiPlatformBenchmarkReport::try_new(vec![linux_rep.clone()], Some(bad_tag)),
            Err(Error::UnsupportedReleaseTag { .. })
        ),
        "unpublishable tag rejected",
    )?;
    check(
        matches!(
            MultiPlatformBenchmarkReport::try_new(vec![linux_rep.clone(), linux_rep.clone()], None),
            Err(Error::DuplicatePlatformReport { .. })
        ),
        "duplicate platform rejected",
    )?;

    let inventories = build_inventory_fixtures()?;

    let mem_fs = InMemoryFileSystem::new();
    mem_fs.write_bytes(Path::new("/assets/benchmarks-linux-x86_64.json"), b"{}")?;
    mem_fs.write_bytes(Path::new("/assets/SHA256SUMS.txt"), b"ignored")?;
    mem_fs.write_bytes(Path::new("/assets/.DS_Store"), b"hidden")?;
    mem_fs.create_dir_all(Path::new("/assets/subdir"))?;
    let (assets, sha_text) = build_sha256_manifest(&mem_fs, Path::new("/assets"))?;
    check(
        assets.len() == 1 && sha_text.contains("benchmarks-linux-x86_64.json"),
        "SHA256SUMS hashes regular non-hidden assets only",
    )?;

    let agg = MultiPlatformBenchmarkReport::try_new(
        vec![custom_rep, win_rep, linux_rep],
        Some(ReleaseTag::try_new("2026-10-10_0")?),
    )?
    .with_inventories(inventories)
    .with_assets(assets);

    let md = agg.render(ReportFormat::Markdown)?;
    check(
        agg.platforms.first().map(|r| r.environment.os.as_str()) == Some("linux")
            && md.contains("# Compiler Benchmarks — `2026-10-10_0`")
            && md.contains("**1.50 ms ± 100.00 µs** (`1.00x`)")
            && md.contains("3.00 ms (`2.00x`)")
            && md.contains("`rook 0.1.0` [system-path]")
            && md.contains("## Release Artifacts & SHA-256 Checksums"),
        "markdown contains all release tables and formatted cells",
    )?;

    let json = agg.render(ReportFormat::Json)?;
    let decoded: MultiPlatformBenchmarkReport = serde_json::from_str(&json)?;
    check(
        decoded.suite_name == agg.suite_name && decoded.platforms.len() == 3,
        "JSON round-trip",
    )?;

    let csv = agg.render(ReportFormat::Csv)?;
    check(
        csv.starts_with("suite,release_tag,os,arch,os_arch,test_name,"),
        "CSV header columns",
    )?;

    let mut big_agg = agg.clone();
    if let Some(rec) = big_agg
        .platforms
        .first_mut()
        .and_then(|p| p.tests.first_mut())
        .and_then(|g| g.records.first_mut())
    {
        rec.compiler_version = DetectedVersion::try_from_probe_output("v".repeat(16 * 1024))?;
    }
    check(
        big_agg.write_csv(FailingCsvSink).is_err() && agg.write_csv(FailingCsvSink).is_err(),
        "CSV serialize >8KiB and flush <8KiB failure branches",
    )?;
    Ok(())
}

/// Covers untagged, verify-only, interpreter-only, empty-test, and invalid-asset edge branches.
#[test]
fn multi_platform_edge_cases_verify_only_and_empty_tables() -> Result<()> {
    let mut empty_rep = BenchmarkReport {
        schema_version: REPORT_SCHEMA_VERSION,
        suite_name: SuiteName::try_new("minimal-suite")?,
        environment: EnvironmentMetadata {
            os: "macos".to_string(),
            arch: "aarch64".to_string(),
            profile: OptimizationProfile::Default,
            backend_selection: BackendSelection::NativeOnly,
            scope: RunScope::VerifyOnly,
        },
        compilers: Vec::new(),
        tests: Vec::new(),
    };

    let untagged_empty = MultiPlatformBenchmarkReport::try_new(vec![empty_rep.clone()], None)?;
    let empty_md = untagged_empty.render_markdown();
    check(
        empty_md.contains("# Compiler Benchmarks — `minimal-suite`")
            && empty_md.contains("- **Tests Executed (0):** —")
            && empty_md.contains("_No ahead-of-time or bytecode compilation artifacts recorded"),
        "empty untagged report renders clean placeholders",
    )?;

    let mut manual_kind_none = untagged_empty;
    manual_kind_none.release_tag = Some(ReleaseTag::try_new("v0.0.1")?);
    manual_kind_none.release_tag_kind = None;
    check(
        manual_kind_none.render_markdown().contains("(`custom`)"),
        "fallback custom tag kind label",
    )?;

    let verify_rec_ok = CompilerBenchmarkRecord {
        compiler_id: CompilerId::try_new("rook-jit")?,
        compiler_name: CompilerDisplayName::try_new("Rook JIT")?,
        compiler_version: DetectedVersion::try_from_probe_output("rook 0.1.0")?,
        compiler_origin: CompilerOriginKind::GithubRelease,
        language: LanguageId::r(),
        taxonomy: None,
        profile: OptimizationProfile::Default,
        verified: true,
        artifact_size_bytes: Some(ByteSize::new(512)),
        intermediate_size_bytes: None,
        compile_stats: None,
        stage1_compile_stats: None,
        stage2_compile_stats: None,
        edg_phase_breakdown: None,
        execution_stats: None,
        relative_compile_within_language: None,
        relative_compile_overall: None,
        relative_exec_within_language: None,
        relative_exec_overall: None,
        relative_compile_within_frontend: None,
        relative_compile_within_optimizer: None,
        relative_exec_within_frontend: None,
        relative_exec_within_optimizer: None,
    };
    let mut skipped_rec = verify_rec_ok.clone();
    skipped_rec.compiler_id = CompilerId::try_new("gnu-r")?;
    skipped_rec.verified = false;
    skipped_rec.artifact_size_bytes = None;

    empty_rep.tests.push(TestReportGroup {
        test_name: TestName::try_new("collatz")?,
        test_kind: TestKind::Executable,
        records: vec![verify_rec_ok.clone(), skipped_rec],
    });
    let mut second_plat = BenchmarkReport {
        schema_version: REPORT_SCHEMA_VERSION,
        suite_name: SuiteName::try_new("minimal-suite")?,
        environment: EnvironmentMetadata {
            os: "linux".to_string(),
            arch: "aarch64".to_string(),
            profile: OptimizationProfile::Default,
            backend_selection: BackendSelection::NativeOnly,
            scope: RunScope::VerifyOnly,
        },
        compilers: Vec::new(),
        tests: vec![TestReportGroup {
            test_name: TestName::try_new("fibonacci")?,
            test_kind: TestKind::Executable,
            records: vec![CompilerBenchmarkRecord {
                artifact_size_bytes: None,
                ..verify_rec_ok.clone()
            }],
        }],
    };
    empty_rep.tests.push(TestReportGroup {
        test_name: TestName::try_new("fibonacci")?,
        test_kind: TestKind::Executable,
        records: vec![verify_rec_ok],
    });
    second_plat.compilers = Vec::new();

    let verify_agg = MultiPlatformBenchmarkReport::try_new(vec![empty_rep, second_plat], None)?;
    let verify_md = verify_agg.render_markdown();
    let verify_csv = verify_agg.render_csv()?;
    check(
        verify_md.contains("| verified |")
            && verify_md.contains("| skipped |")
            && verify_md.contains("— / 512 B")
            && verify_csv.contains(",none,"),
        "verify-only cells, missing-test platform, and mixed compile/interpreter cell formatted cleanly",
    )?;
    Ok(())
}

/// Covers missing-directory, invalid-filename, and file-read error paths in [`build_sha256_manifest`].
#[test]
fn build_sha256_manifest_error_branches() -> Result<()> {
    let bad_fs = InMemoryFileSystem::new();
    check(
        build_sha256_manifest(&bad_fs, Path::new("/nonexistent")).is_err(),
        "missing assets_dir errors",
    )?;
    bad_fs.write_bytes(Path::new("/bad/bad file name.txt"), b"x")?;
    check(
        build_sha256_manifest(&bad_fs, Path::new("/bad")).is_err(),
        "spaces in release asset filename rejected",
    )?;
    let read_fail_fs = InMemoryFileSystem::new();
    read_fail_fs.write_bytes(Path::new("/ok/asset.json"), b"{}")?;
    read_fail_fs.fail_after_operations(1, "simulated read_bytes failure");
    check(
        build_sha256_manifest(&read_fail_fs, Path::new("/ok")).is_err(),
        "read_bytes error inside build_sha256_manifest propagated",
    )?;

    Ok(())
}

/// Verifies that the committed repository root `bench.toml` and `benchmarks/` match [`scaffold_suite`].
#[test]
fn committed_root_suite_matches_starter_scaffold() -> Result<()> {
    let mem_fs = InMemoryFileSystem::new();
    let report = scaffold_suite(
        &mem_fs,
        Path::new("/expected"),
        OverwritePolicy::ForbidOverwrite,
    )?;
    let std_fs = StdFileSystem::new();
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

    for virtual_path in &report.created_files {
        let rel = virtual_path
            .strip_prefix(Path::new("/expected"))
            .map_err(|err| Error::ConfigValidation {
                message: format!("unexpected scaffold prefix: {err}"),
            })?;
        let real_path = repo_root.join(rel);
        let expected_text = mem_fs.read_to_string(virtual_path)?;
        let actual_text = std_fs.read_to_string(&real_path)?;
        check(
            expected_text == actual_text,
            &format!("root suite file {} matches scaffold", rel.display()),
        )?;
    }

    Ok(())
}

/// Verifies that relative source and `stdin` paths are absolutized when executing inside scratch workspaces.
#[test]
fn runner_absolutizes_relative_source_and_stdin_paths() -> Result<()> {
    use compiler_benchmarks::process::{CommandOutput, MockProcessRunner, MockSystemProbe};
    use compiler_benchmarks::{
        BenchmarkHarness, BenchmarkSuite, BenchmarkTest, CompilerCatalog, ExitStatusCode,
        PlatformInfo, RunConfig, VerificationPolicy,
    };

    let fs = InMemoryFileSystem::new();
    let mut probe = MockSystemProbe::new();
    probe.register_binary(
        "Rscript",
        PathBuf::from("/usr/bin/Rscript"),
        "R scripting front-end version 4.4.1",
    );
    let runner = MockProcessRunner::new();
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "6765\n".to_string(),
        stderr: String::new(),
    }));

    let mut test = BenchmarkTest::new(TestName::try_new("rel-fib")?).with_source(
        LanguageId::r(),
        PathBuf::from("benchmarks/fibonacci/main.R"),
    );
    test.stdin_file = Some(PathBuf::from("benchmarks/fibonacci/input.txt"));
    let suite = BenchmarkSuite::new(SuiteName::try_new("rel-suite")?).with_test(test);

    let mut cfg = RunConfig::default()
        .with_scope(RunScope::VerifyOnly)
        .with_verification(VerificationPolicy::VerifyOutput);
    cfg.compiler_filter.insert(CompilerId::try_new("gnu-r")?);

    let harness = BenchmarkHarness::with_dependencies(
        cfg,
        CompilerCatalog::with_builtins(),
        &fs,
        &runner,
        &probe,
        PlatformInfo::from_os_and_arch("linux", "x86_64"),
    );
    let report = harness.run(&suite)?;
    check(
        report.tests.len() == 1,
        "relative source path executed cleanly",
    )?;
    Ok(())
}
