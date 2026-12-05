//! End-to-end integration and unit tests for [`compiler_benchmarks::scaffold`],
//! [`compiler_benchmarks::cli`], and the `cbench` executable across Hyperfine and Native backends.

use std::path::Path;
#[cfg(feature = "cli")]
use std::path::PathBuf;
#[cfg(feature = "cli")]
use std::process::{Command, ExitCode};

use compiler_benchmarks::config::load_config;
#[cfg(feature = "cli")]
use compiler_benchmarks::io::StdFileSystem;
use compiler_benchmarks::io::{FileSystem, InMemoryFileSystem};
#[cfg(feature = "cli")]
use compiler_benchmarks::platform::PlatformInfo;
#[cfg(feature = "cli")]
use compiler_benchmarks::process::{
    CommandOutput, MockProcessRunner, MockSystemProbe, TimedRunSample,
};
use compiler_benchmarks::scaffold::scaffold_suite;
use compiler_benchmarks::types::OverwritePolicy;
#[cfg(feature = "cli")]
use compiler_benchmarks::types::{DurationSeconds, ExitStatusCode};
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

/// Runs `entry_with_deps` concisely with fresh scratch `stdout`/`stderr` buffers.
///
/// # Arguments
///
/// * `args` - Slice of CLI argument tokens.
/// * `fs` - Filesystem implementation.
/// * `runner` - Process runner implementation.
/// * `probe` - System probe implementation.
///
/// # Returns
///
/// Returns the [`ExitCode`] emitted by `entry_with_deps`.
#[cfg(feature = "cli")]
fn invoke_cli(
    args: &[&str],
    fs: &InMemoryFileSystem,
    runner: &MockProcessRunner,
    probe: &MockSystemProbe,
) -> ExitCode {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");
    compiler_benchmarks::cli::entry_with_deps(args, &mut out, &mut err, fs, runner, probe, linux)
}

/// Tests [`scaffold_suite`] creation, conflict detection, `--force` overwrite, I/O errors, and `load_config` compatibility.
#[test]
fn scaffold_suite_happy_conflict_overwrite_and_io_errors() -> Result<()> {
    let fs = InMemoryFileSystem::new();
    let dir = Path::new("/demo");

    let summary = scaffold_suite(&fs, dir, OverwritePolicy::ForbidOverwrite)?;
    check(summary.created_files.len() == 9, "9 scaffolded files")?;

    let loaded = load_config(&fs, &dir.join("bench.toml"))?;
    check(
        loaded.suite.tests.len() == 2,
        "fibonacci and collatz loaded",
    )?;
    for test in loaded.suite.tests.values() {
        check(test.sources.len() == 3, "each test has R, OCaml, COBOL")?;
    }

    check(
        scaffold_suite(&fs, dir, OverwritePolicy::ForbidOverwrite).is_err(),
        "bench.toml conflict err",
    )?;

    let fs_bench_only = InMemoryFileSystem::new();
    fs_bench_only.create_dir_all(Path::new("/only/benchmarks"))?;
    check(
        scaffold_suite(
            &fs_bench_only,
            Path::new("/only"),
            OverwritePolicy::ForbidOverwrite,
        )
        .is_err(),
        "benchmarks/ conflict err",
    )?;

    check(
        scaffold_suite(&fs, dir, OverwritePolicy::AllowOverwrite).is_ok(),
        "AllowOverwrite succeeds",
    )?;

    for ok_ops in [0_usize, 1, 2] {
        let err_fs = InMemoryFileSystem::new();
        err_fs.fail_after_operations(ok_ops, "disk full");
        check(
            scaffold_suite(&err_fs, Path::new("/err"), OverwritePolicy::AllowOverwrite).is_err(),
            "scaffold propagates fs errors",
        )?;
    }

    Ok(())
}

/// Tests `cbench` `--help`, `--unknown-flag`, `init`, and `compilers` subcommands.
#[cfg(feature = "cli")]
#[test]
fn cli_help_init_and_compilers_subcommands() -> Result<()> {
    let fs = InMemoryFileSystem::new();
    let runner = MockProcessRunner::new();
    let mut probe = MockSystemProbe::new();
    probe.register_binary("cobc", PathBuf::from("/usr/bin/cobc"), "cobc 3.2");

    check(
        invoke_cli(&["cbench", "--help"], &fs, &runner, &probe) == ExitCode::SUCCESS,
        "--help ok",
    )?;
    check(
        invoke_cli(&["cbench", "--unknown-flag"], &fs, &runner, &probe) == ExitCode::FAILURE,
        "unknown flag fails",
    )?;
    check(
        invoke_cli(&["cbench", "init", "/proj"], &fs, &runner, &probe) == ExitCode::SUCCESS,
        "init ok",
    )?;
    check(
        invoke_cli(&["cbench", "init", "/proj"], &fs, &runner, &probe) == ExitCode::FAILURE,
        "duplicate init fails",
    )?;
    check(
        invoke_cli(
            &["cbench", "init", "/proj", "--force"],
            &fs,
            &runner,
            &probe,
        ) == ExitCode::SUCCESS,
        "init --force ok",
    )?;

    fs.write_bytes(
        Path::new("/proj/custom.toml"),
        br#"[[compilers]]
id = "my-cob"
name = "My COB"
language = "cobol"
binaries = ["cobc"]
version_args = ["--version"]
mode = { kind = "direct_interpret", run_template = ["{input}"] }
"#,
    )?;
    check(
        invoke_cli(&["cbench", "compilers"], &fs, &runner, &probe) == ExitCode::SUCCESS,
        "bare compilers ok",
    )?;
    for fmt in ["markdown", "json", "csv"] {
        let args = [
            "cbench",
            "compilers",
            "--config",
            "/proj/custom.toml",
            "--language",
            "cobol,",
            "--format",
            fmt,
        ];
        check(
            invoke_cli(&args, &fs, &runner, &probe) == ExitCode::SUCCESS,
            "compilers format ok",
        )?;
    }
    for bad in [
        &["cbench", "compilers", "--format", "bad"][..],
        &["cbench", "compilers", "--language", "bad slug"][..],
        &["cbench", "compilers", "--config", "/missing.toml"][..],
        &["cbench", "compilers", "--resolution", "bad-policy"][..],
        &["cbench", "compilers", "--cache-refresh", "bad-policy"][..],
    ] {
        check(
            invoke_cli(bad, &fs, &runner, &probe) == ExitCode::FAILURE,
            "compilers error branch",
        )?;
    }

    check(
        invoke_cli(
            &[
                "cbench",
                "compilers",
                "--sibling-root",
                "/siblings",
                "--cache-dir",
                "/cache",
                "--resolution",
                "sibling-only",
                "--offline",
                "--refresh-releases",
            ],
            &fs,
            &runner,
            &probe,
        ) == ExitCode::SUCCESS,
        "compilers with all resolution flags ok",
    )?;

    Ok(())
}

/// Tests `--cache-refresh` CLI flag overrides with and without `--refresh-releases`.
#[cfg(feature = "cli")]
#[test]
fn cli_compilers_cache_refresh_flags() -> Result<()> {
    let fs = InMemoryFileSystem::new();
    let runner = MockProcessRunner::new();
    let probe = MockSystemProbe::new();

    check(
        invoke_cli(
            &[
                "cbench",
                "compilers",
                "--resolution",
                "sibling-only",
                "--cache-refresh",
                "use-cached",
            ],
            &fs,
            &runner,
            &probe,
        ) == ExitCode::SUCCESS
            && invoke_cli(
                &[
                    "cbench",
                    "compilers",
                    "--resolution",
                    "sibling-only",
                    "--cache-refresh",
                    "use-cached",
                    "--refresh-releases",
                ],
                &fs,
                &runner,
                &probe,
            ) == ExitCode::SUCCESS,
        "compilers --cache-refresh flags ok",
    )?;
    Ok(())
}

/// Tests `cbench verify` happy paths and all validation/runtime failure branches.
#[cfg(feature = "cli")]
#[test]
fn cli_verify_subcommand_happy_and_error_paths() -> Result<()> {
    let fs = InMemoryFileSystem::new();
    let _ = scaffold_suite(&fs, Path::new("/proj"), OverwritePolicy::AllowOverwrite)?;
    let runner = MockProcessRunner::new();
    let mut probe = MockSystemProbe::new();
    probe.register_binary(
        "Rscript",
        PathBuf::from("/usr/bin/Rscript"),
        "R scripting front-end version 4.5.1",
    );

    for args in [
        &[
            "cbench",
            "verify",
            "--config",
            "/proj/bench.toml",
            "--language",
            "r",
            "--compiler",
            "gnu-r",
            "--test",
            "fibonacci",
        ][..],
        &[
            "cbench",
            "verify",
            "--config",
            "/proj/bench.toml",
            "--profile",
            "release",
            "--compiler",
            "gnu-r",
            "--test",
            "fibonacci",
        ][..],
    ] {
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: "6765\n".to_string(),
            stderr: String::new(),
        }));
        check(
            invoke_cli(args, &fs, &runner, &probe) == ExitCode::SUCCESS,
            "verify ok",
        )?;
    }

    for bad in [
        &["cbench", "verify", "--config", "/missing.toml"][..],
        &["cbench", "verify", "-c", "/proj/bench.toml", "-p", "bad"][..],
        &[
            "cbench",
            "verify",
            "-c",
            "/proj/bench.toml",
            "-l",
            "bad slug",
        ][..],
        &[
            "cbench",
            "verify",
            "-c",
            "/proj/bench.toml",
            "--compiler",
            "bad slug",
        ][..],
        &[
            "cbench",
            "verify",
            "-c",
            "/proj/bench.toml",
            "-t",
            "bad slug",
        ][..],
        &[
            "cbench",
            "verify",
            "-c",
            "/proj/bench.toml",
            "--compiler",
            "nonexistent",
        ][..],
        &[
            "cbench",
            "verify",
            "-c",
            "/proj/bench.toml",
            "--resolution",
            "bad-policy",
        ][..],
    ] {
        check(
            invoke_cli(bad, &fs, &runner, &probe) == ExitCode::FAILURE,
            "verify error branch",
        )?;
    }

    Ok(())
}

/// Tests `cbench run` stdout, `--output`, and simultaneous `--export-{json,csv,markdown}` modes.
#[cfg(feature = "cli")]
#[test]
fn cli_run_subcommand_stdout_and_multi_exports() -> Result<()> {
    let fs = InMemoryFileSystem::new();
    let _ = scaffold_suite(&fs, Path::new("/proj"), OverwritePolicy::AllowOverwrite)?;
    let runner = MockProcessRunner::new();
    let mut probe = MockSystemProbe::new();
    probe.register_binary(
        "Rscript",
        PathBuf::from("/usr/bin/Rscript"),
        "R scripting front-end version 4.5.1",
    );

    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "6765\n".to_string(),
        stderr: String::new(),
    }));
    runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::SUCCESS),
        wall_time: DurationSeconds::try_new(0.01)?,
        user_time: DurationSeconds::ZERO,
        system_time: DurationSeconds::ZERO,
        peak_rss: None,
    }));
    check(
        invoke_cli(
            &[
                "cbench",
                "run",
                "--config",
                "/proj/bench.toml",
                "--compiler",
                "gnu-r",
                "--test",
                "fibonacci",
                "--backend",
                "native",
                "--warmup",
                "0",
                "--min-runs",
                "1",
                "--max-runs",
                "1",
                "--min-time",
                "0.0",
                "--format",
                "json",
            ],
            &fs,
            &runner,
            &probe,
        ) == ExitCode::SUCCESS,
        "run stdout ok",
    )?;

    for _ in 0..4 {
        runner.push_timed(Ok(TimedRunSample {
            exit_code: Some(ExitStatusCode::SUCCESS),
            wall_time: DurationSeconds::try_new(0.01)?,
            user_time: DurationSeconds::ZERO,
            system_time: DurationSeconds::ZERO,
            peak_rss: None,
        }));
    }
    check(
        invoke_cli(
            &[
                "cbench",
                "run",
                "--config",
                "/proj/bench.toml",
                "--profile",
                "debug",
                "--skip-verify",
                "--compiler",
                "gnu-r",
                "--test",
                "fibonacci",
                "--backend",
                "native",
                "--min-runs",
                "1",
                "--max-runs",
                "1",
                "--output",
                "top_report.md",
                "--export-json",
                "/exports/out.json",
                "--export-csv",
                "/exports/out.csv",
                "--export-markdown",
                "/exports/out.md",
            ],
            &fs,
            &runner,
            &probe,
        ) == ExitCode::SUCCESS,
        "run multi-export ok",
    )?;
    check(
        fs.exists(Path::new("top_report.md")) && fs.exists(Path::new("/exports/out.csv")),
        "exports written",
    )?;

    Ok(())
}

/// Tests `cbench run` argument validation failure branches.
#[cfg(feature = "cli")]
#[test]
fn cli_run_subcommand_validation_errors() -> Result<()> {
    let fs = InMemoryFileSystem::new();
    let _ = scaffold_suite(&fs, Path::new("/proj"), OverwritePolicy::AllowOverwrite)?;
    let runner = MockProcessRunner::new();
    let mut probe = MockSystemProbe::new();
    probe.register_binary(
        "Rscript",
        PathBuf::from("/usr/bin/Rscript"),
        "R scripting front-end version 4.5.1",
    );

    let bad_lines = [
        "cbench run --format bad",
        "cbench run --config /missing.toml",
        "cbench run --config /proj/bench.toml --profile bad",
        "cbench run --config /proj/bench.toml --backend bad",
        "cbench run --config /proj/bench.toml --min-runs 0",
        "cbench run --config /proj/bench.toml --max-runs 0",
        "cbench run --config /proj/bench.toml --min-runs 5 --max-runs 2",
        "cbench run --config /proj/bench.toml --min-time=-1.0",
        "cbench run --config /proj/bench.toml --language invalid/slug",
        "cbench run --config /proj/bench.toml --compiler invalid/slug",
        "cbench run --config /proj/bench.toml --test invalid/slug",
        "cbench run --config /proj/bench.toml --compiler missing-id",
        "cbench run --config /proj/bench.toml --resolution bad-policy",
    ];
    for line in bad_lines {
        let parts: Vec<&str> = line.split_whitespace().collect();
        check(
            invoke_cli(&parts, &fs, &runner, &probe) == ExitCode::FAILURE,
            "run validation error",
        )?;
    }

    Ok(())
}

/// Tests `cbench run` export file I/O failure propagation.
#[cfg(feature = "cli")]
#[test]
fn cli_run_subcommand_export_io_errors() -> Result<()> {
    let runner = MockProcessRunner::new();
    let mut probe = MockSystemProbe::new();
    probe.register_binary(
        "Rscript",
        PathBuf::from("/usr/bin/Rscript"),
        "R scripting front-end version 4.5.1",
    );

    for fail_step in [2_usize, 3, 4] {
        runner.push_timed(Ok(TimedRunSample {
            exit_code: Some(ExitStatusCode::SUCCESS),
            wall_time: DurationSeconds::try_new(0.01)?,
            user_time: DurationSeconds::ZERO,
            system_time: DurationSeconds::ZERO,
            peak_rss: None,
        }));
        let tiny_fs = InMemoryFileSystem::new();
        tiny_fs.write_bytes(
            Path::new("/m.toml"),
            br#"[suite]
benchmarks_dir = "/none"
[tests.t1]
sources = { r = "/f.R" }
"#,
        )?;
        tiny_fs.fail_after_operations(fail_step, "export write error");
        let args: Vec<&str> =
            "cbench run --config /m.toml --skip-verify --compiler gnu-r --backend native --warmup 0 --min-runs 1 --max-runs 1 --output /sub/out.md --export-json /e.json"
                .split_whitespace()
                .collect();
        check(
            invoke_cli(&args, &tiny_fs, &runner, &probe) == ExitCode::FAILURE,
            "export file write error propagated",
        )?;
    }

    Ok(())
}

/// Runs the compiled `cbench` binary end-to-end on disk through `hyperfine` (`auto`) and exports JSON/CSV/Markdown.
#[cfg(feature = "cli")]
#[test]
fn end_to_end_cbench_binary_with_hyperfine_and_native() -> Result<()> {
    let std_fs = StdFileSystem::new();
    let workspace = std_fs.create_temp_dir()?;
    let proj_dir = workspace.path();
    let bin = env!("CARGO_BIN_EXE_cbench");

    let init_status = Command::new(bin).arg("init").arg(proj_dir).status()?;
    check(init_status.success(), "cbench init on disk")?;

    let escaped_bin = bin.replace('\\', "/");
    let custom_toml = format!(
        r#"
[[compilers]]
id = "portable-mock-rc"
name = "Portable Mock R Compiler"
language = "r"
binaries = ["{escaped_bin}"]
version_args = ["--version"]
mode = {{ kind = "direct_interpret", run_template = ["--version"] }}

[tests.fibonacci.language_expectations.r]
exit_code = 0
stdout = {{ mode = "contains", value = "cbench" }}
"#
    );
    let manifest_path = proj_dir.join("bench.toml");
    let mut existing = std_fs.read_to_string(&manifest_path)?;
    existing.push_str(&custom_toml);
    std_fs.write_bytes(&manifest_path, existing.as_bytes())?;

    let json_out = proj_dir.join("res.json");
    let csv_out = proj_dir.join("res.csv");
    let md_out = proj_dir.join("res.md");
    let run_status = Command::new(bin)
        .args([
            "run",
            "--config",
            &manifest_path.to_string_lossy(),
            "--compiler",
            "portable-mock-rc",
            "--test",
            "fibonacci",
            "--warmup",
            "0",
            "--min-runs",
            "1",
            "--max-runs",
            "1",
            "--export-json",
            &json_out.to_string_lossy(),
            "--export-csv",
            &csv_out.to_string_lossy(),
            "--export-markdown",
            &md_out.to_string_lossy(),
        ])
        .status()?;
    check(run_status.success(), "cbench run end-to-end succeeded")?;
    check(
        std_fs.exists(&json_out) && std_fs.exists(&csv_out) && std_fs.exists(&md_out),
        "JSON, CSV, and Markdown reports exported on disk",
    )?;

    Ok(())
}

/// Tests `cbench check-tag` across all output formats and error branches.
#[cfg(feature = "cli")]
#[test]
fn cli_check_tag_subcommand() -> Result<()> {
    let runner = MockProcessRunner::new();
    let probe = MockSystemProbe::new();
    let fs = InMemoryFileSystem::new();

    for ok_cmd in [
        "cbench check-tag v0.1.0 --format markdown",
        "cbench check-tag refs/tags/2026-10-10_0 --format json",
        "cbench check-tag 2026-10-10 --format csv",
    ] {
        let parts: Vec<&str> = ok_cmd.split_whitespace().collect();
        check(
            invoke_cli(&parts, &fs, &runner, &probe) == ExitCode::SUCCESS,
            "valid check-tag succeeded",
        )?;
    }

    for bad_cmd in [
        "cbench check-tag v0.1.0 --format unknown",
        "cbench check-tag bad/tag",
        "cbench check-tag nightly-tag",
    ] {
        let parts: Vec<&str> = bad_cmd.split_whitespace().collect();
        check(
            invoke_cli(&parts, &fs, &runner, &probe) == ExitCode::FAILURE,
            "invalid check-tag failed",
        )?;
    }

    Ok(())
}

/// Tests `cbench aggregate` across directory discovery, sidecar exports, SHA-256 generation, and errors.
#[cfg(feature = "cli")]
#[test]
fn cli_aggregate_subcommand() -> Result<()> {
    let runner = MockProcessRunner::new();
    let probe = MockSystemProbe::new();
    let fs = InMemoryFileSystem::new();

    let linux_json = r#"{
      "schema_version": 1,
      "suite_name": "shootout",
      "environment": { "os": "linux", "arch": "x86_64", "profile": "release", "backend_selection": "auto", "scope": "verify-only" },
      "compilers": [],
      "tests": []
    }"#;
    let mac_json = r#"{
      "schema_version": 1,
      "suite_name": "shootout",
      "environment": { "os": "macos", "arch": "aarch64", "profile": "release", "backend_selection": "auto", "scope": "verify-only" },
      "compilers": [],
      "tests": []
    }"#;
    let inv_json = r#"{ "schema_version": 1, "os": "linux", "arch": "x86_64", "compilers": [] }"#;

    fs.write_bytes(
        Path::new("/in/benchmarks-linux-x86_64.json"),
        linux_json.as_bytes(),
    )?;
    fs.write_bytes(
        Path::new("/in/benchmarks-macos-aarch64.json"),
        mac_json.as_bytes(),
    )?;
    fs.write_bytes(
        Path::new("/in/benchmarks-all-platforms.json"),
        b"ignored-previous",
    )?;
    fs.write_bytes(
        Path::new("/in/compilers-linux-x86_64.json"),
        inv_json.as_bytes(),
    )?;
    fs.write_bytes(Path::new("/in/unrelated.json"), b"{}")?;
    fs.write_bytes(Path::new("/in/readme.txt"), b"note")?;
    fs.create_dir_all(Path::new("/in/nested"))?;

    let full_args: Vec<&str> = "cbench aggregate --input-dir /in --assets-dir /in --tag refs/tags/2026-10-10_1 --export-json /out/all.json --export-csv /out/all.csv --export-markdown /out/all.md --export-sha256 /out/SHA256SUMS.txt --output /out/RELEASE_NOTES.md"
        .split_whitespace()
        .collect();
    check(
        invoke_cli(&full_args, &fs, &runner, &probe) == ExitCode::SUCCESS,
        "aggregate with input-dir, assets-dir, sidecars, and output file succeeded",
    )?;
    check(
        fs.exists(Path::new("/out/RELEASE_NOTES.md"))
            && fs.exists(Path::new("/out/SHA256SUMS.txt"))
            && fs.exists(Path::new("/out/all.json"))
            && fs.exists(Path::new("/out/all.csv"))
            && fs.exists(Path::new("/out/all.md")),
        "all aggregate artifacts written",
    )?;

    for ok_line in [
        "cbench aggregate --report /in/benchmarks-linux-x86_64.json --inventory /in/compilers-linux-x86_64.json --assets-dir /out --format json",
        "cbench aggregate --report /in/benchmarks-linux-x86_64.json --format csv",
    ] {
        let parts: Vec<&str> = ok_line.split_whitespace().collect();
        check(
            invoke_cli(&parts, &fs, &runner, &probe) == ExitCode::SUCCESS,
            "aggregate stdout invocation succeeded",
        )?;
    }

    fs.write_bytes(Path::new("/bad/corrupt.json"), b"{not-json")?;
    for cmd in [
        "cbench aggregate --format invalid",
        "cbench aggregate --export-sha256 /s.txt",
        "cbench aggregate --tag bad/tag --report /in/benchmarks-linux-x86_64.json",
        "cbench aggregate --tag not-release --report /in/benchmarks-linux-x86_64.json",
        "cbench aggregate --input-dir /missing-dir",
        "cbench aggregate --report /missing.json",
        "cbench aggregate --report /bad/corrupt.json",
        "cbench aggregate --report /in/benchmarks-linux-x86_64.json --inventory /missing-inv.json",
        "cbench aggregate --report /in/benchmarks-linux-x86_64.json --inventory /bad/corrupt.json",
        "cbench aggregate",
        "cbench aggregate --report /in/benchmarks-linux-x86_64.json --assets-dir /missing-assets",
    ] {
        let parts: Vec<&str> = cmd.split_whitespace().collect();
        check(
            invoke_cli(&parts, &fs, &runner, &probe) == ExitCode::FAILURE,
            "aggregate error branch returned FAILURE",
        )?;
    }

    for fail_step in [1_usize, 3, 5] {
        let fault_fs = InMemoryFileSystem::new();
        fault_fs.write_bytes(Path::new("/r.json"), linux_json.as_bytes())?;
        fault_fs.write_bytes(Path::new("/assets/a.txt"), b"payload")?;
        fault_fs.fail_after_operations(fail_step, "aggregate write fault");
        let fault_args: Vec<&str> = "cbench aggregate --report /r.json --assets-dir /assets --export-json /o/e.json --export-sha256 /o/SUMS.txt --output /o/out.md"
            .split_whitespace()
            .collect();
        check(
            invoke_cli(&fault_args, &fault_fs, &runner, &probe) == ExitCode::FAILURE,
            "aggregate write fault propagated",
        )?;
    }

    Ok(())
}
