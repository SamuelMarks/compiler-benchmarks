//! Exhaustive unit and integration tests for [`compiler_benchmarks::Error`],
//! [`compiler_benchmarks::cli`], and the `cbench` binary target.

use std::error::Error as StdError;
use std::path::PathBuf;
#[cfg(feature = "cli")]
use std::process::Command;

use compiler_benchmarks::types::TranspileStage;
use compiler_benchmarks::{Error, Result};

/// Helper returning an `Err` if `condition` is false, avoiding `assert!` panic branches.
///
/// # Arguments
///
/// * `condition` - Boolean predicate expected to hold.
/// * `message` - Diagnostic description if `condition` is `false`.
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] when `condition` is `false`.
fn ensure(condition: bool, message: &str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(Error::ConfigValidation {
            message: message.to_string(),
        })
    }
}

/// Exercises `From`, `Display`, `Debug`, and `source()` on all wrapped external [`Error`] variants.
#[test]
fn wrapped_error_variants_display_debug_and_source() -> Result<()> {
    let io_err: Error = std::io::Error::other("disk failure").into();
    ensure(io_err.to_string().contains("disk failure"), "io display")?;
    ensure(io_err.source().is_some(), "io source")?;

    let json_raw_err = serde_json::from_str::<serde_json::Value>("not-json")
        .err()
        .ok_or_else(|| Error::ConfigValidation {
            message: "expected invalid json".to_string(),
        })?;
    let json_err: Error = json_raw_err.into();
    ensure(json_err.to_string().contains("JSON error"), "json display")?;
    ensure(json_err.source().is_some(), "json source")?;

    let toml_de_raw = toml::from_str::<toml::Value>("=invalid")
        .err()
        .ok_or_else(|| Error::ConfigValidation {
            message: "expected invalid toml".to_string(),
        })?;
    let toml_de_err: Error = toml_de_raw.into();
    ensure(
        toml_de_err.to_string().contains("TOML parse error"),
        "toml de display",
    )?;
    ensure(toml_de_err.source().is_some(), "toml de source")?;

    let toml_ser_raw = <toml::ser::Error as serde::ser::Error>::custom("expected toml ser error");
    let toml_ser_err: Error = toml_ser_raw.into();
    ensure(
        toml_ser_err.to_string().contains("TOML serialize error"),
        "toml ser display",
    )?;
    ensure(toml_ser_err.source().is_some(), "toml ser source")?;

    let mut rdr = csv::ReaderBuilder::new().from_reader(&b"a,b\n1"[..]);
    let csv_raw = rdr
        .records()
        .next()
        .and_then(core::result::Result::err)
        .ok_or_else(|| Error::ConfigValidation {
            message: "expected csv error".to_string(),
        })?;
    let csv_err: Error = csv_raw.into();
    ensure(csv_err.to_string().contains("CSV error"), "csv display")?;
    ensure(csv_err.source().is_some(), "csv source")?;

    let utf8_raw =
        String::from_utf8(vec![0xFF, 0xFE])
            .err()
            .ok_or_else(|| Error::ConfigValidation {
                message: "expected utf8 error".to_string(),
            })?;
    let utf8_err: Error = utf8_raw.into();
    ensure(
        utf8_err.to_string().contains("UTF-8 decode error"),
        "utf8 display",
    )?;
    ensure(utf8_err.source().is_some(), "utf8 source")?;

    let which_raw = which::which("nonexistent_binary_9f8e7d6c5b4a")
        .err()
        .ok_or_else(|| Error::ConfigValidation {
            message: "expected which error".to_string(),
        })?;
    let which_err: Error = which_raw.into();
    ensure(
        which_err.to_string().contains("executable lookup error"),
        "which display",
    )?;
    ensure(which_err.source().is_some(), "which source")?;

    for wrapped in [
        &io_err,
        &json_err,
        &toml_de_err,
        &toml_ser_err,
        &csv_err,
        &utf8_err,
        &which_err,
    ] {
        ensure(!format!("{wrapped:?}").is_empty(), "wrapped debug")?;
    }

    Ok(())
}

/// Exercises `Display`, `Debug`, and `source()` across all domain-specific [`Error`] variants.
#[test]
fn domain_error_variants_display_debug_and_source() -> Result<()> {
    let domain_variants = vec![
        Error::InvalidIdentifier {
            kind: "compiler_id",
            value: String::new(),
            reason: "must not be empty",
        },
        Error::InvalidMetricValue {
            metric: "duration_seconds",
            value: "-1".to_string(),
            reason: "must be non-negative",
        },
        Error::ConfigValidation {
            message: "bad config".to_string(),
        },
        Error::SuiteDiscovery {
            path: PathBuf::from("benchmarks"),
            reason: "missing dir".to_string(),
        },
        Error::CompilerNotFound {
            compiler_id: "my-rc".to_string(),
            searched_binaries: vec!["my-rc".to_string()],
        },
        Error::NoCompilersMatched {
            filter_description: "language=r".to_string(),
        },
        Error::NoTestsMatched {
            filter_description: "test=fib".to_string(),
        },
        Error::TemplateInterpolation {
            template: "{bad}".to_string(),
            placeholder: "bad".to_string(),
        },
        Error::CompilationFailed {
            compiler_id: "ocamlopt".to_string(),
            test_name: "fib".to_string(),
            exit_code: Some(2),
            stderr: "syntax error".to_string(),
        },
        Error::ExecutionFailed {
            compiler_id: "gnucobol".to_string(),
            test_name: "fib".to_string(),
            exit_code: Some(1),
            stderr: "runtime abort".to_string(),
        },
        Error::OutputMismatch {
            compiler_id: "gnu-r".to_string(),
            test_name: "fib".to_string(),
            expected: "55".to_string(),
            actual: "54".to_string(),
        },
        Error::Hyperfine {
            reason: "schema mismatch".to_string(),
        },
        Error::EmptyMeasurements {
            context: "wall_time".to_string(),
        },
        Error::ScaffoldTargetExists {
            path: PathBuf::from("bench.toml"),
        },
        Error::CliArgument {
            message: "unknown flag".to_string(),
        },
        Error::TranspilationStageFailed {
            compiler_id: "edg-c-clang".to_string(),
            test_name: "fib".to_string(),
            stage: TranspileStage::Stage1FrontendEmit,
            exit_code: Some(4),
            stderr: "EDG syntax error".to_string(),
        },
        Error::TranspilationStageFailed {
            compiler_id: "edgxx-cp-clangxx".to_string(),
            test_name: "coro".to_string(),
            stage: TranspileStage::Stage2DownstreamCompile,
            exit_code: None,
            stderr: "clang++ link error".to_string(),
        },
        Error::DownstreamCompilerNotFound {
            compiler_id: "edg-c-gcc".to_string(),
            searched_binaries: vec!["gcc-16".to_string(), "gcc".to_string()],
        },
    ];

    for variant in &domain_variants {
        ensure(!variant.to_string().is_empty(), "non-empty display")?;
        ensure(!format!("{variant:?}").is_empty(), "non-empty debug")?;
        ensure(variant.source().is_none(), "domain variant has no source")?;
    }

    Ok(())
}

/// Exercises `Display`, `Debug`, and `source()` across all two-tier toolchain resolution [`Error`] variants.
#[test]
fn toolchain_error_variants_display_debug_and_source() -> Result<()> {
    let toolchain_variants = vec![
        Error::SiblingRepoInvalid {
            compiler_id: "rook".to_string(),
            repo_path: PathBuf::from("../rook"),
            reason: "Cargo.toml missing".to_string(),
        },
        Error::GithubApi {
            repo: "SamuelMarks/rook".to_string(),
            url: "https://api.github.com/repos/SamuelMarks/rook/releases/latest".to_string(),
            status_code: Some(404),
            message: "Not Found".to_string(),
        },
        Error::NoTaggedReleaseFound {
            compiler_id: "rook".to_string(),
            repo: "SamuelMarks/rook".to_string(),
        },
        Error::ReleaseAssetNotFound {
            compiler_id: "coblang".to_string(),
            repo: "SamuelMarks/coblang".to_string(),
            tag: "v0.0.1".to_string(),
            target_triple: "aarch64-pc-windows-msvc".to_string(),
            available_assets: vec!["coblang-v0.0.1-x86_64-unknown-linux-gnu.tar.gz".to_string()],
        },
        Error::ReleaseDownloadFailed {
            compiler_id: "olang".to_string(),
            url: "https://github.com/SamuelMarks/olang/releases/download/v0.0.1/olang.tar.gz"
                .to_string(),
            reason: "connection reset".to_string(),
        },
        Error::ChecksumMismatch {
            asset_name: "rook.tar.gz".to_string(),
            expected_sha256: "0".repeat(64),
            actual_sha256: "f".repeat(64),
        },
        Error::ArchiveExtraction {
            archive_path: PathBuf::from("/tmp/rook.tar.gz"),
            reason: "path traversal".to_string(),
        },
        Error::ToolchainCache {
            cache_path: PathBuf::from("/cache/.cbench-toolchain.json"),
            reason: "corrupt receipt".to_string(),
        },
        Error::SourceCompilationForbidden {
            compiler_id: "rook".to_string(),
            reason: "build_from_source = true".to_string(),
        },
        Error::UnsupportedReleaseTag {
            tag: "nightly-snapshot".to_string(),
        },
        Error::EmptyReleaseAggregation,
        Error::DuplicatePlatformReport {
            platform_slug: "linux-x86_64".to_string(),
        },
    ];

    for variant in &toolchain_variants {
        ensure(!variant.to_string().is_empty(), "non-empty display")?;
        ensure(!format!("{variant:?}").is_empty(), "non-empty debug")?;
        ensure(variant.source().is_none(), "domain variant has no source")?;
    }

    Ok(())
}

/// Exercises the CLI entry point and binary target on both success and failure paths.
#[cfg(feature = "cli")]
#[test]
fn cli_entry_and_binary_cover_success_and_failure() -> Result<()> {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let fail_code = compiler_benchmarks::cli::entry(["cbench"], &mut out, &mut err);
    ensure(
        fail_code == std::process::ExitCode::FAILURE,
        "missing arg fails",
    )?;

    out.clear();
    err.clear();
    let ok_code = compiler_benchmarks::cli::entry(["cbench", "--version"], &mut out, &mut err);
    ensure(
        ok_code == std::process::ExitCode::SUCCESS,
        "--version succeeds",
    )?;

    let bin = env!("CARGO_BIN_EXE_cbench");
    let fail_status = Command::new(bin).status()?;
    ensure(!fail_status.success(), "binary no-arg fails")?;

    let ok_status = Command::new(bin).arg("--version").status()?;
    ensure(ok_status.success(), "binary --version succeeds")?;

    Ok(())
}
