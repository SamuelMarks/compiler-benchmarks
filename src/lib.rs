//! Cross-platform compiler benchmarking library and CLI facade.
//!
//! `compiler_benchmarks` enables benchmarking newly created and installed compilers
//! across shared cross-language test suites (with built-in support for **R**, **OCaml**,
//! and **COBOL** compilers alongside user-defined compilers), exporting full compile-time,
//! artifact-size, correctness, memory, and execution-time metrics in **JSON**, **CSV**,
//! and **Markdown** formats.
//!
//! # Library Quickstart
//!
//! ```no_run
//! use std::path::PathBuf;
//! use compiler_benchmarks::{
//!     BenchmarkHarness, BenchmarkSuite, BenchmarkTest, BinaryName, CompilerCatalog,
//!     CompilerDisplayName, CompilerId, CompilerSpec, LanguageId, OptimizationProfile,
//!     ReportFormat, Result, RunConfig, SuiteName, TestName,
//! };
//!
//! fn example() -> Result<String> {
//!     let custom_r = CompilerSpec::custom_aot(
//!         CompilerId::try_new("nova-r")?,
//!         CompilerDisplayName::try_new("Nova R Compiler")?,
//!         LanguageId::r(),
//!         BinaryName::try_new("./bin/nova-r")?,
//!     );
//!     let mut catalog = CompilerCatalog::with_builtins();
//!     catalog.register(custom_r);
//!
//!     let fib = BenchmarkTest::new(TestName::try_new("fibonacci")?)
//!         .with_source(LanguageId::r(), PathBuf::from("benchmarks/fibonacci/main.R"))
//!         .with_source(LanguageId::ocaml(), PathBuf::from("benchmarks/fibonacci/main.ml"))
//!         .with_source(LanguageId::cobol(), PathBuf::from("benchmarks/fibonacci/main.cob"));
//!     let suite = BenchmarkSuite::new(SuiteName::try_new("my-shootout")?).with_test(fib);
//!
//!     let config = RunConfig::default().with_profile(OptimizationProfile::Release);
//!     let report = BenchmarkHarness::run_on_host(config, catalog, &suite)?;
//!     report.render(ReportFormat::Markdown)
//! }
//! ```

/// Pluggable statistical measurement backends (`hyperfine` and pure-Rust native).
pub mod backend;
/// Built-in compiler catalog (R, OCaml, COBOL), extensions, and installation discovery.
pub mod catalog;
/// Command-line interface module gated behind the `cli` feature.
#[cfg(feature = "cli")]
pub mod cli;
/// Declarative `bench.toml` manifest loader and benchmark directory auto-discovery.
pub mod config;
/// Unified crate-wide error enumeration and `Result` alias.
pub mod error;
/// Abstracted filesystem traits, OS storage, and virtual in-memory storage.
pub mod io;
/// Benchmark suite, compiler, execution-mode, and template domain models.
pub mod model;
/// Data-driven operating system and CPU architecture descriptors.
pub mod platform;
/// Child-process execution, `wait4` telemetry, and executable discovery traits.
pub mod process;
/// Structured benchmark report models and JSON, CSV, and Markdown exporters.
pub mod report;
/// Full-lifecycle compiler benchmark orchestrator (`BenchmarkHarness` and `RunConfig`).
pub mod runner;
/// Starter cross-language benchmark project scaffolding (`init`).
pub mod scaffold;
/// Statistical summary calculations, MAD outlier detection, and speedup ratios.
pub mod stats;
/// Two-tier maintained compiler resolution (`../<repo>` WiP and GitHub Release binary cache).
pub mod toolchain;
/// Strongly typed domain identifiers, measurement units, and policy enums.
pub mod types;

pub use crate::backend::{HyperfineBackend, MeasurementBackend, NativeBackend, TimingConfig};
pub use crate::catalog::{CompilerCatalog, CompilerProbeReport, ExtensionRegistry, ProbeOutcome};
pub use crate::config::{LoadedConfig, discover_benchmarks_dir, load_config};
pub use crate::error::{Error, Result};
pub use crate::model::{
    BenchmarkSuite, BenchmarkTest, CompilePlan, CompilerSpec, DiscoveredCompiler,
    EdgPhaseBreakdown, ExecutionMode, OutputExpectation, PipelineTaxonomy, ProfileConfig,
    StdoutMatcher, VersionProbeStrategy, parse_edg_timing_stderr,
};
pub use crate::platform::{
    ArchKind, OsKind, PlatformInfo, select_all_flavored_release_archive_assets_by,
    select_flavored_release_archive_asset_by, select_release_archive_asset,
};
pub use crate::report::release::{
    InventorySummaryDocument, InventorySummaryEntry, MultiPlatformBenchmarkReport,
    ReleaseAssetMetadata, SHA256SUMS_FILENAME, build_sha256_manifest,
};
pub use crate::report::shields::{
    CoveragePercentage, CoverageShieldKind, parse_llvm_cov_summary_percent, render_shield_markdown,
    sync_readme_shield, upsert_shield_in_markdown,
};
pub use crate::report::{BenchmarkReport, CompilerBenchmarkRecord, TestReportGroup};
pub use crate::runner::{BenchmarkHarness, RunConfig};
pub use crate::scaffold::{ScaffoldReport, scaffold_suite};
pub use crate::stats::{BackendUsed, MetricSummary, PhaseStats, RelativeComparison};
pub use crate::toolchain::{
    CompanionCheckContext, CompanionLayout, CompilerSourceOrigin, DiscoveryConfig,
    MaintainedSourceSpec, ReleaseStability, ResolvedToolchain, ResolverContext,
};
pub use crate::types::{
    ArchiveFormat, BackendFamily, BackendSelection, BinaryName, ByteSize, CacheRefreshPolicy,
    ChecksumPolicy, CommandArg, CompilerDisplayName, CompilerFrontend, CompilerId,
    CompilerOriginKind, DetectedVersion, DownloadUrl, DurationSeconds, EnvVarName, EnvVarValue,
    ExitStatusCode, GitCommitShort, GitWorktreeState, GithubOwner, GithubRepoName, GithubRepoSlug,
    HardwareCounter, LanguageId, NetworkPolicy, OptimizationProfile, OptimizerFamily,
    OverwritePolicy, ReleaseAssetName, ReleaseAssetPrefix, ReleaseTag, ReleaseTagKind,
    ReportFormat, ResolutionPolicy, RunCount, RunScope, SampleCount, Sha256Digest,
    SiblingBuildSystem, SiblingDirName, SpeedupRatio, SuiteName, TargetBuildProfilePreference,
    TestKind, TestName, TranspileStage, VerificationPolicy, WarmupCount,
};
