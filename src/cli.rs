//! Command-line interface (`cbench`) gated behind the default `cli` Cargo feature.
//!
//! Implements the `init`, `compilers`, `verify`, `run`, `check-tag`, and `aggregate`
//! subcommands using `clap` over injected [`crate::io::FileSystem`],
//! [`crate::process::ProcessRunner`], [`crate::process::SystemProbe`], and [`std::io::Write`]
//! streams so every CLI flag, report export, and error path is deterministically testable in-memory.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use serde::Serialize;

use crate::catalog::{CompilerCatalog, CompilerProbeReport};
use crate::config::load_config;
use crate::error::{Error, Result};
use crate::io::{FileSystem, StdFileSystem};
use crate::platform::PlatformInfo;
use crate::process::{OsProcessRunner, OsSystemProbe, ProcessRunner, SystemProbe};
use crate::report::release::{
    InventorySummaryDocument, MultiPlatformBenchmarkReport, build_sha256_manifest,
};
use crate::report::{BenchmarkReport, render_compiler_inventory};
use crate::runner::{BenchmarkHarness, RunConfig};
use crate::scaffold::scaffold_suite;
use crate::toolchain::{DiscoveryConfig, with_process_backed_resolver};
use crate::types::{
    BackendSelection, CacheRefreshPolicy, CompilerId, DurationSeconds, LanguageId, NetworkPolicy,
    OptimizationProfile, OverwritePolicy, ReleaseTag, ReleaseTagKind, ReportFormat,
    ResolutionPolicy, RunCount, RunScope, TargetBuildProfilePreference, TestName,
    VerificationPolicy, WarmupCount,
};

/// Top-level `cbench` CLI definition.
#[derive(Debug, Parser)]
#[command(
    name = "cbench",
    version,
    about = "Cross-platform compiler benchmarking tool supporting R, OCaml, COBOL, and custom compilers."
)]
struct Cli {
    /// Selected `cbench` subcommand.
    #[command(subcommand)]
    command: Commands,
}

/// Subcommands supported by `cbench`.
#[derive(Debug, Subcommand)]
enum Commands {
    /// Scaffold a starter `bench.toml` and R/OCaml/COBOL example benchmarks.
    Init(
        /// Parsed `init` options.
        InitArgs,
    ),
    /// Probe and display installed/missing R, OCaml, COBOL, and custom compilers.
    Compilers(
        /// Parsed `compilers` options.
        CompilersArgs,
    ),
    /// Compile each benchmark once and verify output correctness without timing loops.
    Verify(
        /// Parsed `verify` options.
        VerifyArgs,
    ),
    /// Execute full compile, size, verification, and runtime statistical benchmarks.
    Run(
        /// Parsed `run` options.
        RunArgs,
    ),
    /// Validate whether a Git tag (`v*` or `YYYY-MM-DD[_<number>]`) is eligible to publish a release.
    CheckTag(
        /// Parsed `check-tag` options.
        CheckTagArgs,
    ),
    /// Aggregate per-platform benchmark reports into cross-platform release tables and checksums.
    Aggregate(
        /// Parsed `aggregate` options.
        AggregateArgs,
    ),
}

/// Arguments for `cbench init`.
#[derive(Debug, Args)]
struct InitArgs {
    /// Target directory where `bench.toml` and `benchmarks/` will be created.
    #[arg(default_value = ".")]
    dir: PathBuf,
    /// Overwrite existing `bench.toml` or `benchmarks/` files if present.
    #[arg(long)]
    force: bool,
}

/// Shared CLI flags governing sibling `WiP` discovery and GitHub Release binary caching.
#[derive(Debug, Default, Clone, Args)]
struct ResolutionCliArgs {
    /// Parent directory searched for local `WiP` repositories (`../rook`, `../coblang`, `../olang`).
    #[arg(long)]
    sibling_root: Option<PathBuf>,
    /// Compiler resolution tier strategy (`sibling-first`, `sibling-only`, `github-release-only`, `system-path-only`).
    #[arg(long)]
    resolution: Option<String>,
    /// Disable network access; use only local `WiP`, `PATH`, or already-cached GitHub Releases.
    #[arg(long)]
    offline: bool,
    /// Cache refresh policy (`check-latest`, `use-cached`, `force-refresh`).
    #[arg(long)]
    cache_refresh: Option<String>,
    /// Shorthand for `--cache-refresh force-refresh` (strictly re-query GitHub `/releases/latest`).
    #[arg(long)]
    refresh_releases: bool,
    /// Override directory storing cached GitHub Release binary toolchains.
    #[arg(long)]
    cache_dir: Option<PathBuf>,
}

/// Arguments for `cbench compilers`.
#[derive(Debug, Args)]
struct CompilersArgs {
    /// Optional `bench.toml` manifest providing custom `[[compilers]]` definitions.
    #[arg(short, long)]
    config: Option<PathBuf>,
    /// Comma-separated language filter (e.g., `r,ocaml,cobol`).
    #[arg(short, long)]
    language: Option<String>,
    /// Output format (`markdown`, `json`, or `csv`).
    #[arg(short, long, default_value = "markdown")]
    format: String,
    /// Two-tier resolution and release caching options.
    #[command(flatten)]
    resolution_args: ResolutionCliArgs,
}

/// Arguments for `cbench verify`.
#[derive(Debug, Args)]
struct VerifyArgs {
    /// Path to `bench.toml`.
    #[arg(short, long, default_value = "bench.toml")]
    config: PathBuf,
    /// Optional optimization profile override (`default`, `debug`, `release`, `max-opt`).
    #[arg(short, long)]
    profile: Option<String>,
    /// Comma-separated language filter.
    #[arg(short, long)]
    language: Option<String>,
    /// Comma-separated compiler ID filter.
    #[arg(long)]
    compiler: Option<String>,
    /// Comma-separated benchmark test name filter.
    #[arg(short, long)]
    test: Option<String>,
    /// Two-tier resolution and release caching options.
    #[command(flatten)]
    resolution_args: ResolutionCliArgs,
}

/// Arguments for `cbench run`.
#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
struct RunArgs {
    /// Path to `bench.toml`.
    #[arg(short, long, default_value = "bench.toml")]
    config: PathBuf,
    /// Optional optimization profile override (`default`, `debug`, `release`, `max-opt`).
    #[arg(short, long)]
    profile: Option<String>,
    /// Optional backend override (`auto`, `hyperfine`, `native`).
    #[arg(short, long)]
    backend: Option<String>,
    /// Optional warmup iteration count override.
    #[arg(short, long)]
    warmup: Option<u32>,
    /// Optional minimum timed runs override.
    #[arg(short, long)]
    min_runs: Option<u32>,
    /// Optional maximum timed runs override.
    #[arg(short = 'M', long)]
    max_runs: Option<u32>,
    /// Optional adaptive minimum wall-time budget in seconds.
    #[arg(long)]
    min_time: Option<f64>,
    /// Skip the pre-benchmark output correctness check.
    #[arg(long)]
    skip_verify: bool,
    /// Comma-separated language filter.
    #[arg(short, long)]
    language: Option<String>,
    /// Comma-separated compiler ID filter.
    #[arg(long)]
    compiler: Option<String>,
    /// Comma-separated benchmark test name filter.
    #[arg(short, long)]
    test: Option<String>,
    /// Primary stdout/output report format (`markdown`, `json`, `csv`).
    #[arg(short, long, default_value = "markdown")]
    format: String,
    /// Optional file path receiving the primary formatted report (instead of only stdout).
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Export JSON report simultaneously to the specified file path.
    #[arg(long)]
    export_json: Option<PathBuf>,
    /// Export CSV report simultaneously to the specified file path.
    #[arg(long)]
    export_csv: Option<PathBuf>,
    /// Export Markdown report simultaneously to the specified file path.
    #[arg(long)]
    export_markdown: Option<PathBuf>,
    /// Two-tier resolution and release caching options.
    #[command(flatten)]
    resolution_args: ResolutionCliArgs,
}

/// Arguments for `cbench check-tag`.
#[derive(Debug, Args)]
struct CheckTagArgs {
    /// Candidate Git tag name or `refs/tags/<tag>` reference (e.g., `v0.1.0` or `2026-10-10_0`).
    tag: String,
    /// Output format (`markdown`, `json`, or `csv`).
    #[arg(short, long, default_value = "markdown")]
    format: String,
}

/// Arguments for `cbench aggregate`.
#[derive(Debug, Args)]
struct AggregateArgs {
    /// Directory scanned for `benchmarks-*.json` and `compilers-*.json` inputs.
    #[arg(long)]
    input_dir: Option<PathBuf>,
    /// Explicit per-platform `BenchmarkReport` JSON file path(s).
    #[arg(long = "report")]
    reports: Vec<PathBuf>,
    /// Explicit per-platform `cbench compilers --format json` file path(s).
    #[arg(long = "inventory")]
    inventories: Vec<PathBuf>,
    /// Optional Git release tag or `refs/tags/<tag>` validated against release policy.
    #[arg(long)]
    tag: Option<String>,
    /// Optional directory of release files hashed for `SHA256SUMS.txt` and the Markdown asset table.
    #[arg(long)]
    assets_dir: Option<PathBuf>,
    /// Primary stdout/output report format (`markdown`, `json`, `csv`).
    #[arg(short, long, default_value = "markdown")]
    format: String,
    /// Optional file path receiving the primary formatted report instead of stdout.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Export aggregated multi-platform JSON report simultaneously to `<FILE>`.
    #[arg(long)]
    export_json: Option<PathBuf>,
    /// Export aggregated multi-platform CSV report simultaneously to `<FILE>`.
    #[arg(long)]
    export_csv: Option<PathBuf>,
    /// Export aggregated Markdown report simultaneously to `<FILE>` (prior to `--assets-dir` hashing).
    #[arg(long)]
    export_markdown: Option<PathBuf>,
    /// Write GNU `sha256sum`-compatible checksum manifest to `<FILE>` (requires `--assets-dir`).
    #[arg(long)]
    export_sha256: Option<PathBuf>,
}

/// Executes `cbench` against the real host OS filesystem, process runner, and `PATH` probe.
///
/// # Arguments
///
/// * `args` - Iterator of OS CLI arguments starting with the binary name.
/// * `stdout` - Output stream receiving normal CLI output and reports.
/// * `stderr` - Output stream receiving error and diagnostic messages.
///
/// # Returns
///
/// Returns [`ExitCode::SUCCESS`] on success (including `--help`/`--version`) or [`ExitCode::FAILURE`] on error.
pub fn entry<I, T>(args: I, stdout: &mut dyn Write, stderr: &mut dyn Write) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let fs = StdFileSystem::new();
    let runner = OsProcessRunner::new();
    let probe = OsSystemProbe::new();
    let platform = PlatformInfo::current();
    entry_with_deps(args, stdout, stderr, &fs, &runner, &probe, platform)
}

/// Executes `cbench` over explicitly injected OS/mock boundary implementations.
///
/// # Arguments
///
/// * `args` - Iterator of OS CLI arguments starting with the binary name.
/// * `stdout` - Output stream receiving normal CLI output and reports.
/// * `stderr` - Output stream receiving error and diagnostic messages.
/// * `fs` - Filesystem implementation.
/// * `runner` - Process runner implementation.
/// * `probe` - System executable/version probe implementation.
/// * `platform` - Host platform descriptor.
///
/// # Returns
///
/// Returns [`ExitCode::SUCCESS`] or [`ExitCode::FAILURE`].
pub fn entry_with_deps<I, T>(
    args: I,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    fs: &dyn FileSystem,
    runner: &dyn ProcessRunner,
    probe: &dyn SystemProbe,
    platform: PlatformInfo,
) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let os_args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    entry_os_slice(&os_args, stdout, stderr, fs, runner, probe, platform)
}

/// Non-generic core CLI entry point operating on a collected slice of [`OsString`] arguments.
///
/// # Arguments
///
/// * `os_args` - Collected OS command-line arguments starting with the binary name.
/// * `stdout` - Output stream receiving normal CLI output and reports.
/// * `stderr` - Output stream receiving error and diagnostic messages.
/// * `fs` - Filesystem implementation.
/// * `runner` - Process runner implementation.
/// * `probe` - System executable/version probe implementation.
/// * `platform` - Host platform descriptor.
///
/// # Returns
///
/// Returns [`ExitCode::SUCCESS`] or [`ExitCode::FAILURE`].
fn entry_os_slice(
    os_args: &[OsString],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    fs: &dyn FileSystem,
    runner: &dyn ProcessRunner,
    probe: &dyn SystemProbe,
    platform: PlatformInfo,
) -> ExitCode {
    let cli = match Cli::try_parse_from(os_args) {
        Ok(parsed) => parsed,
        Err(clap_err) => {
            if clap_err.use_stderr() {
                let _ = write!(stderr, "{clap_err}");
                return ExitCode::FAILURE;
            }
            let _ = write!(stdout, "{clap_err}");
            return ExitCode::SUCCESS;
        }
    };

    match dispatch(cli.command, stdout, fs, runner, probe, platform) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(stderr, "error: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Dispatches a parsed [`Commands`] variant.
///
/// # Arguments
///
/// * `command` - Parsed subcommand.
/// * `stdout` - Standard output stream.
/// * `fs` - Filesystem implementation.
/// * `runner` - Process runner implementation.
/// * `probe` - System probe implementation.
/// * `platform` - Host platform descriptor.
///
/// # Errors
///
/// Returns an [`Error`] if command execution or report serialization fails.
fn dispatch(
    command: Commands,
    stdout: &mut dyn Write,
    fs: &dyn FileSystem,
    runner: &dyn ProcessRunner,
    probe: &dyn SystemProbe,
    platform: PlatformInfo,
) -> Result<()> {
    match command {
        Commands::Init(args) => handle_init(&args, stdout, fs),
        Commands::Compilers(args) => handle_compilers(&args, stdout, fs, runner, probe, &platform),
        Commands::Verify(args) => handle_verify(&args, stdout, fs, runner, probe, platform),
        Commands::Run(args) => handle_run(&args, stdout, fs, runner, probe, platform),
        Commands::CheckTag(args) => handle_check_tag(&args, stdout),
        Commands::Aggregate(args) => handle_aggregate(&args, stdout, fs),
    }
}

/// Handles `cbench init`.
///
/// # Arguments
///
/// * `args` - Parsed `init` arguments.
/// * `stdout` - Standard output stream.
/// * `fs` - Filesystem implementation.
///
/// # Errors
///
/// Returns [`Error::ScaffoldTargetExists`] or [`Error::Io`] on failure.
fn handle_init(args: &InitArgs, stdout: &mut dyn Write, fs: &dyn FileSystem) -> Result<()> {
    let policy = if args.force {
        OverwritePolicy::AllowOverwrite
    } else {
        OverwritePolicy::ForbidOverwrite
    };
    let summary = scaffold_suite(fs, &args.dir, policy)?;
    let _ = writeln!(
        stdout,
        "Initialized benchmark suite in '{}' ({} files created).",
        summary.target_dir.display(),
        summary.created_files.len()
    );
    Ok(())
}

/// Applies CLI [`ResolutionCliArgs`] overrides on top of `base` [`DiscoveryConfig`].
///
/// # Arguments
///
/// * `base` - Base discovery configuration (from `bench.toml` or defaults).
/// * `cli_res` - CLI resolution and cache flags.
/// * `manifest_path` - Optional `bench.toml` path for sibling root derivation.
/// * `profile` - Active optimization profile governing `release` vs `debug` sibling preference.
///
/// # Returns
///
/// Returns the merged [`DiscoveryConfig`].
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `--resolution` or `--cache-refresh` specifies an unknown policy.
fn merge_discovery_cli_args(
    mut base: DiscoveryConfig,
    cli_res: &ResolutionCliArgs,
    manifest_path: Option<&Path>,
    profile: OptimizationProfile,
) -> Result<DiscoveryConfig> {
    if let Some(sib) = &cli_res.sibling_root {
        let cwd = std::env::current_dir().ok();
        base.sibling_roots =
            DiscoveryConfig::build_sibling_roots(Some(sib), manifest_path, cwd.as_deref());
    }
    if let Some(cache) = &cli_res.cache_dir {
        base.cache_dir = Some(cache.clone());
    }
    if let Some(raw_pol) = &cli_res.resolution {
        base.resolution_policy = raw_pol.parse::<ResolutionPolicy>()?;
    }
    if cli_res.offline {
        base.network_policy = NetworkPolicy::OfflineCacheOnly;
    }
    if let Some(raw_refresh) = &cli_res.cache_refresh {
        base.cache_refresh = raw_refresh.parse::<CacheRefreshPolicy>()?;
    }
    if cli_res.refresh_releases {
        base.cache_refresh = CacheRefreshPolicy::ForceRefresh;
    }
    base.profile_preference = TargetBuildProfilePreference::for_optimization_profile(profile);
    Ok(base)
}

/// Handles `cbench compilers`.
///
/// # Arguments
///
/// * `args` - Parsed `compilers` arguments.
/// * `stdout` - Standard output stream.
/// * `fs` - Filesystem implementation.
/// * `runner` - Subprocess runner implementation (`curl` / `tar` when Tier-2 fallback runs).
/// * `probe` - System executable/version probe.
/// * `platform` - Host platform descriptor.
///
/// # Errors
///
/// Returns an [`Error`] if `config`, `resolution`, or `format` parsing fails.
fn handle_compilers(
    args: &CompilersArgs,
    stdout: &mut dyn Write,
    fs: &dyn FileSystem,
    runner: &dyn ProcessRunner,
    probe: &dyn SystemProbe,
    platform: &PlatformInfo,
) -> Result<()> {
    let format: ReportFormat = args.format.parse()?;
    let lang_filter = parse_csv_set(args.language.as_deref(), |s| LanguageId::try_new(s))?;

    let mut catalog = CompilerCatalog::with_builtins();
    let (base_disc, active_profile) = if let Some(cfg_path) = &args.config {
        let loaded = load_config(fs, cfg_path)?;
        for custom in loaded.suite.custom_compilers {
            catalog.register(custom);
        }
        (loaded.discovery, loaded.profile)
    } else {
        let cwd = std::env::current_dir().ok();
        let def = DiscoveryConfig {
            sibling_roots: DiscoveryConfig::build_sibling_roots(None, None, cwd.as_deref()),
            ..DiscoveryConfig::default()
        };
        (def, OptimizationProfile::Release)
    };
    let discovery = merge_discovery_cli_args(
        base_disc,
        &args.resolution_args,
        args.config.as_deref(),
        active_profile,
    )?;

    let probes: Vec<CompilerProbeReport> =
        with_process_backed_resolver(&discovery, fs, runner, probe, platform, |ctx| {
            catalog.probe_filtered_with_resolver(ctx, |spec| {
                lang_filter.is_empty() || lang_filter.contains(&spec.language)
            })
        });

    render_compiler_inventory(&probes, platform, format).map(|rendered| {
        let _ = write!(stdout, "{rendered}");
    })
}

/// Handles `cbench verify`.
///
/// # Arguments
///
/// * `args` - Parsed `verify` arguments.
/// * `stdout` - Standard output stream.
/// * `fs` - Filesystem implementation.
/// * `runner` - Process runner implementation.
/// * `probe` - System probe implementation.
/// * `platform` - Host platform descriptor.
///
/// # Errors
///
/// Returns an [`Error`] if verification or configuration fails.
fn handle_verify(
    args: &VerifyArgs,
    stdout: &mut dyn Write,
    fs: &dyn FileSystem,
    runner: &dyn ProcessRunner,
    probe: &dyn SystemProbe,
    platform: PlatformInfo,
) -> Result<()> {
    let loaded = load_config(fs, &args.config)?;
    let profile = match &args.profile {
        Some(raw) => raw.parse::<OptimizationProfile>()?,
        None => loaded.profile,
    };

    let discovery = merge_discovery_cli_args(
        loaded.discovery,
        &args.resolution_args,
        Some(&args.config),
        profile,
    )?;
    let mut run_cfg = RunConfig::default()
        .with_profile(profile)
        .with_backend(loaded.backend)
        .with_verification(VerificationPolicy::VerifyOutput)
        .with_scope(RunScope::VerifyOnly)
        .with_discovery(discovery);
    run_cfg.language_filter = parse_csv_set(args.language.as_deref(), |s| LanguageId::try_new(s))?;
    run_cfg.compiler_filter = parse_csv_set(args.compiler.as_deref(), |s| CompilerId::try_new(s))?;
    run_cfg.test_filter = parse_csv_set(args.test.as_deref(), |s| TestName::try_new(s))?;

    let harness = BenchmarkHarness::with_dependencies(
        run_cfg,
        CompilerCatalog::with_builtins(),
        fs,
        runner,
        probe,
        platform,
    );
    let report = harness.run(&loaded.suite)?;
    let total_pairs: usize = report.tests.iter().map(|g| g.records.len()).sum();
    let _ = writeln!(
        stdout,
        "Verified {total_pairs} compiler/test pair(s) across {} test(s).",
        report.tests.len()
    );
    Ok(())
}

/// Handles `cbench run`.
///
/// # Arguments
///
/// * `args` - Parsed `run` arguments.
/// * `stdout` - Standard output stream.
/// * `fs` - Filesystem implementation.
/// * `runner` - Process runner implementation.
/// * `probe` - System probe implementation.
/// * `platform` - Host platform descriptor.
///
/// # Errors
///
/// Returns an [`Error`] if configuration, benchmarking, or file export fails.
fn handle_run(
    args: &RunArgs,
    stdout: &mut dyn Write,
    fs: &dyn FileSystem,
    runner: &dyn ProcessRunner,
    probe: &dyn SystemProbe,
    platform: PlatformInfo,
) -> Result<()> {
    let format: ReportFormat = args.format.parse()?;
    let loaded = load_config(fs, &args.config)?;
    let run_cfg = build_run_config(args, &loaded)?;

    let harness = BenchmarkHarness::with_dependencies(
        run_cfg,
        CompilerCatalog::with_builtins(),
        fs,
        runner,
        probe,
        platform,
    );
    let report = harness.run(&loaded.suite)?;

    report
        .render(format)
        .and_then(|primary| {
            args.output.as_ref().map_or_else(
                || {
                    let _ = write!(stdout, "{primary}");
                    Ok(())
                },
                |out_path| write_export_file(fs, out_path, &primary),
            )
        })
        .and_then(|()| export_sidecar_reports(args, fs, &report))
}

/// Merges CLI `RunArgs` overrides on top of [`crate::config::LoadedConfig`].
///
/// # Arguments
///
/// * `args` - CLI `run` flags.
/// * `loaded` - Base manifest configuration.
///
/// # Returns
///
/// Returns the validated [`RunConfig`].
///
/// # Errors
///
/// Returns validation errors on invalid profile, backend, run counts, or filters.
fn build_run_config(args: &RunArgs, loaded: &crate::config::LoadedConfig) -> Result<RunConfig> {
    let profile = match &args.profile {
        Some(raw) => raw.parse::<OptimizationProfile>()?,
        None => loaded.profile,
    };
    let backend = match &args.backend {
        Some(raw) => raw.parse::<BackendSelection>()?,
        None => loaded.backend,
    };
    let warmup_runs = args.warmup.map_or(loaded.warmup_runs, WarmupCount::new);
    let min_runs = match args.min_runs {
        Some(n) => RunCount::try_new(n)?,
        None => loaded.min_runs,
    };
    let max_runs = match args.max_runs {
        Some(n) => Some(RunCount::try_new(n)?),
        None => loaded.max_runs,
    };
    if let Some(max_r) = max_runs
        && max_r < min_runs
    {
        return Err(Error::CliArgument {
            message: format!("--max-runs ({max_r}) must be >= --min-runs ({min_runs})"),
        });
    }
    let min_time = match args.min_time {
        Some(secs) => DurationSeconds::try_new(secs)?,
        None => loaded.min_time,
    };
    let verification = if args.skip_verify {
        VerificationPolicy::SkipVerification
    } else {
        loaded.verification
    };

    let discovery = merge_discovery_cli_args(
        loaded.discovery.clone(),
        &args.resolution_args,
        Some(&args.config),
        profile,
    )?;
    let mut cfg = RunConfig::default()
        .with_profile(profile)
        .with_backend(backend)
        .with_verification(verification)
        .with_scope(RunScope::FullBenchmark)
        .with_discovery(discovery);
    cfg.warmup_runs = warmup_runs;
    cfg.min_runs = min_runs;
    cfg.max_runs = max_runs;
    cfg.min_time = min_time;
    cfg.language_filter = parse_csv_set(args.language.as_deref(), |s| LanguageId::try_new(s))?;
    cfg.compiler_filter = parse_csv_set(args.compiler.as_deref(), |s| CompilerId::try_new(s))?;
    cfg.test_filter = parse_csv_set(args.test.as_deref(), |s| TestName::try_new(s))?;
    Ok(cfg)
}

/// Writes any requested `--export-json`, `--export-csv`, and `--export-markdown` files.
///
/// # Arguments
///
/// * `args` - CLI `run` arguments containing optional export paths.
/// * `fs` - Filesystem implementation.
/// * `report` - Completed [`BenchmarkReport`].
///
/// # Errors
///
/// Returns an [`Error`] if rendering or writing any export file fails.
fn export_sidecar_reports(
    args: &RunArgs,
    fs: &dyn FileSystem,
    report: &BenchmarkReport,
) -> Result<()> {
    for (maybe_path, fmt) in [
        (&args.export_json, ReportFormat::Json),
        (&args.export_csv, ReportFormat::Csv),
        (&args.export_markdown, ReportFormat::Markdown),
    ] {
        if let Some(path) = maybe_path {
            report
                .render(fmt)
                .and_then(|text| write_export_file(fs, path, &text))?;
        }
    }
    Ok(())
}

/// Ensures parent directory exists (when non-empty) and writes UTF-8 `text` to `path`.
///
/// # Arguments
///
/// * `fs` - Filesystem implementation.
/// * `path` - Destination file path.
/// * `text` - Serialized report body.
///
/// # Errors
///
/// Returns [`Error::Io`] if creating parent directories or writing bytes fails.
fn write_export_file(fs: &dyn FileSystem, path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs.create_dir_all(parent)?;
    }
    fs.write_bytes(path, text.as_bytes())
}

/// Parses an optional comma-separated CLI filter string into a validated `BTreeSet<T>`.
///
/// # Arguments
///
/// * `raw` - Optional comma-delimited string (e.g., `Some("r,ocaml")`).
/// * `parser` - Constructor validating each non-empty comma-separated item.
///
/// # Returns
///
/// Returns a sorted deduplicated `BTreeSet<T>`.
///
/// # Errors
///
/// Returns [`Error`] if any non-empty item is rejected by `parser`.
fn parse_csv_set<T, F>(raw: Option<&str>, parser: F) -> Result<BTreeSet<T>>
where
    T: Ord,
    F: Fn(&str) -> Result<T>,
{
    let mut set = BTreeSet::new();
    if let Some(csv_str) = raw {
        for part in csv_str.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            set.insert(parser(part)?);
        }
    }
    Ok(set)
}

/// Serializable JSON payload emitted by `cbench check-tag --format json`.
#[derive(Debug, Serialize)]
struct CheckTagJsonDocument<'a> {
    /// Normalized release tag name without `refs/tags/`.
    tag: &'a str,
    /// Whether `tag` satisfies the automated GitHub Release policy.
    publishable: bool,
    /// Structured tag classification details.
    release_tag: &'a ReleaseTagKind,
}

/// Handles `cbench check-tag`.
///
/// # Arguments
///
/// * `args` - Parsed `check-tag` arguments.
/// * `stdout` - Standard output stream.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] for malformed tag characters/formats or
/// [`Error::UnsupportedReleaseTag`] if the tag does not match `v*` or `YYYY-MM-DD[_<number>]`.
fn handle_check_tag(args: &CheckTagArgs, stdout: &mut dyn Write) -> Result<()> {
    let format: ReportFormat = args.format.parse()?;
    let tag = ReleaseTag::try_from_git_ref(&args.tag)?;
    let kind = tag.require_publishable()?;

    let rendered_res = match format {
        ReportFormat::Markdown => Ok(format!("Release tag `{tag}` is publishable (`{kind}`).\n")),
        ReportFormat::Csv => Ok(format!("tag,kind,publishable\n{tag},{kind},true\n")),
        ReportFormat::Json => {
            let doc = CheckTagJsonDocument {
                tag: tag.as_str(),
                publishable: true,
                release_tag: &kind,
            };
            serde_json::to_string_pretty(&doc)
                .map(|json| format!("{json}\n"))
                .map_err(Error::from)
        }
    };

    rendered_res.map(|rendered| {
        let _ = write!(stdout, "{rendered}");
    })
}

/// Handles `cbench aggregate`.
///
/// # Arguments
///
/// * `args` - Parsed `aggregate` arguments.
/// * `stdout` - Standard output stream.
/// * `fs` - Filesystem implementation.
///
/// # Errors
///
/// Returns an [`Error`] if input discovery, JSON deserialization, tag validation, hashing, or export fails.
fn handle_aggregate(
    args: &AggregateArgs,
    stdout: &mut dyn Write,
    fs: &dyn FileSystem,
) -> Result<()> {
    let format: ReportFormat = args.format.parse()?;
    if args.export_sha256.is_some() && args.assets_dir.is_none() {
        return Err(Error::CliArgument {
            message: "--export-sha256 requires --assets-dir".to_string(),
        });
    }
    let release_tag = match &args.tag {
        Some(raw) => Some(ReleaseTag::try_from_git_ref(raw)?),
        None => None,
    };

    let (report_paths, inventory_paths) = collect_aggregate_input_paths(args, fs)?;
    let mut reports = Vec::with_capacity(report_paths.len());
    for path in &report_paths {
        let raw = fs.read_to_string(path)?;
        let parsed: BenchmarkReport = serde_json::from_str(&raw)?;
        reports.push(parsed);
    }

    let mut inventories = Vec::with_capacity(inventory_paths.len());
    for path in &inventory_paths {
        let raw = fs.read_to_string(path)?;
        let parsed: InventorySummaryDocument = serde_json::from_str(&raw)?;
        inventories.push(parsed);
    }

    let base_report =
        MultiPlatformBenchmarkReport::try_new(reports, release_tag)?.with_inventories(inventories);
    export_aggregate_sidecars(args, fs, &base_report)?;

    let final_report = match &args.assets_dir {
        Some(dir) => {
            let (assets, manifest) = build_sha256_manifest(fs, dir)?;
            if let Some(sha_path) = &args.export_sha256 {
                write_export_file(fs, sha_path, &manifest)?;
            }
            base_report.with_assets(assets)
        }
        None => base_report,
    };

    final_report.render(format).and_then(|primary| {
        args.output.as_ref().map_or_else(
            || {
                let _ = write!(stdout, "{primary}");
                Ok(())
            },
            |out_path| write_export_file(fs, out_path, &primary),
        )
    })
}

/// Discovers per-platform report and inventory JSON file paths from `--input-dir`, `--report`, and `--inventory`.
///
/// # Arguments
///
/// * `args` - Parsed `aggregate` CLI flags.
/// * `fs` - Filesystem implementation.
///
/// # Returns
///
/// Returns `(report_paths, inventory_paths)`.
///
/// # Errors
///
/// Returns [`Error::Io`] if enumerating `--input-dir` fails.
fn collect_aggregate_input_paths(
    args: &AggregateArgs,
    fs: &dyn FileSystem,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut report_paths = args.reports.clone();
    let mut inventory_paths = args.inventories.clone();

    if let Some(dir) = &args.input_dir {
        for entry in fs.read_dir_entries(dir)? {
            let is_json = Path::new(&entry.file_name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
            if entry.is_dir || !is_json {
                continue;
            }
            if entry.file_name.starts_with("benchmarks-")
                && entry.file_name != "benchmarks-all-platforms.json"
            {
                report_paths.push(entry.path);
            } else if entry.file_name.starts_with("compilers-") {
                inventory_paths.push(entry.path);
            }
        }
    }

    Ok((report_paths, inventory_paths))
}

/// Writes optional `--export-json`, `--export-csv`, and `--export-markdown` files for `report`.
///
/// # Arguments
///
/// * `args` - Parsed `aggregate` CLI flags.
/// * `fs` - Filesystem implementation.
/// * `report` - Aggregated multi-platform benchmark report.
///
/// # Errors
///
/// Returns an [`Error`] if serialization or writing fails.
fn export_aggregate_sidecars(
    args: &AggregateArgs,
    fs: &dyn FileSystem,
    report: &MultiPlatformBenchmarkReport,
) -> Result<()> {
    for (maybe_path, fmt) in [
        (&args.export_json, ReportFormat::Json),
        (&args.export_csv, ReportFormat::Csv),
        (&args.export_markdown, ReportFormat::Markdown),
    ] {
        if let Some(path) = maybe_path {
            report
                .render(fmt)
                .and_then(|text| write_export_file(fs, path, &text))?;
        }
    }
    Ok(())
}
