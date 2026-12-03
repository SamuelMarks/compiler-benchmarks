//! Full-lifecycle compiler benchmark orchestrator (`BenchmarkHarness` & `RunConfig`).
//!
//! Coordinates isolated workspace creation, compilation timing, artifact byte-size
//! inspection, output correctness verification, execution timing, and within-language /
//! cross-language relative speedup ranking.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::backend::{MeasurementBackend, TimingConfig, resolve_backend};
use crate::catalog::CompilerCatalog;
use crate::error::{Error, Result};
use crate::io::{FileSystem, StdFileSystem};
use crate::model::{BenchmarkSuite, BenchmarkTest, DiscoveredCompiler};
use crate::platform::PlatformInfo;
use crate::process::{OsProcessRunner, OsSystemProbe, ProcessRunner, SystemProbe};
use crate::report::{
    BenchmarkReport, CompilerBenchmarkRecord, EnvironmentMetadata, InstalledCompilerSummary,
    REPORT_SCHEMA_VERSION, TestReportGroup,
};
use crate::stats::{PhaseStats, RelativeComparison};
use crate::toolchain::http::{ArchiveExtractor, EnvLookup, ReleaseHttpClient};
use crate::toolchain::{DiscoveryConfig, ResolverContext, with_process_backed_resolver};
use crate::types::{
    BackendSelection, ByteSize, CommandArg, CompilerId, DurationSeconds, ExitStatusCode,
    LanguageId, OptimizationProfile, RunCount, RunScope, TargetBuildProfilePreference, TestName,
    VerificationPolicy, WarmupCount,
};

/// Execution, filtering, profile, and statistical parameters for a benchmark run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunConfig {
    /// Active compiler optimization profile.
    pub profile: OptimizationProfile,
    /// Additional flags appended to every compile command.
    pub extra_compile_flags: Vec<CommandArg>,
    /// Measurement backend selection policy.
    pub backend: BackendSelection,
    /// Number of warmup runs per measured command.
    pub warmup_runs: WarmupCount,
    /// Minimum number of timed runs per measured command.
    pub min_runs: RunCount,
    /// Optional upper bound on timed runs per measured command.
    pub max_runs: Option<RunCount>,
    /// Minimum adaptive wall-clock time budget in seconds.
    pub min_time: DurationSeconds,
    /// Output correctness verification policy.
    pub verification: VerificationPolicy,
    /// Lifecycle execution scope (`FullBenchmark` vs `VerifyOnly`).
    pub scope: RunScope,
    /// Two-tier toolchain discovery and release caching configuration.
    pub discovery: DiscoveryConfig,
    /// Optional allow-list of languages to benchmark (empty = all languages in suite).
    pub language_filter: BTreeSet<LanguageId>,
    /// Optional allow-list of compiler IDs to benchmark (empty = all installed compilers).
    pub compiler_filter: BTreeSet<CompilerId>,
    /// Optional allow-list of test names to benchmark (empty = all tests in suite).
    pub test_filter: BTreeSet<TestName>,
}

impl Default for RunConfig {
    /// Returns production defaults (`Release`, `Auto` backend, 3 warmups, 10 min runs, `VerifyOutput`, `FullBenchmark`).
    ///
    /// # Returns
    ///
    /// Returns the default [`RunConfig`].
    fn default() -> Self {
        let timing = TimingConfig::default();
        Self {
            profile: OptimizationProfile::Release,
            extra_compile_flags: Vec::new(),
            backend: BackendSelection::Auto,
            warmup_runs: timing.warmup_runs,
            min_runs: timing.min_runs,
            max_runs: timing.max_runs,
            min_time: timing.min_time,
            verification: VerificationPolicy::VerifyOutput,
            scope: RunScope::FullBenchmark,
            discovery: DiscoveryConfig::default(),
            language_filter: BTreeSet::new(),
            compiler_filter: BTreeSet::new(),
            test_filter: BTreeSet::new(),
        }
    }
}

impl RunConfig {
    /// Sets the [`OptimizationProfile`] on `self`.
    ///
    /// # Arguments
    ///
    /// * `profile` - Desired optimization profile.
    ///
    /// # Returns
    ///
    /// Returns the updated [`RunConfig`].
    #[must_use]
    pub const fn with_profile(mut self, profile: OptimizationProfile) -> Self {
        self.profile = profile;
        self.discovery.profile_preference =
            TargetBuildProfilePreference::for_optimization_profile(profile);
        self
    }

    /// Replaces the two-tier [`DiscoveryConfig`] on `self`.
    ///
    /// # Arguments
    ///
    /// * `discovery` - Toolchain discovery and release cache settings.
    ///
    /// # Returns
    ///
    /// Returns the updated [`RunConfig`].
    #[must_use]
    pub fn with_discovery(mut self, discovery: DiscoveryConfig) -> Self {
        self.discovery = discovery;
        self
    }

    /// Sets the [`BackendSelection`] on `self`.
    ///
    /// # Arguments
    ///
    /// * `backend` - Desired backend selection policy.
    ///
    /// # Returns
    ///
    /// Returns the updated [`RunConfig`].
    #[must_use]
    pub const fn with_backend(mut self, backend: BackendSelection) -> Self {
        self.backend = backend;
        self
    }

    /// Sets the [`VerificationPolicy`] on `self`.
    ///
    /// # Arguments
    ///
    /// * `verification` - Output verification policy.
    ///
    /// # Returns
    ///
    /// Returns the updated [`RunConfig`].
    #[must_use]
    pub const fn with_verification(mut self, verification: VerificationPolicy) -> Self {
        self.verification = verification;
        self
    }

    /// Sets the [`RunScope`] (`FullBenchmark` or `VerifyOnly`) on `self`.
    ///
    /// # Arguments
    ///
    /// * `scope` - Execution scope.
    ///
    /// # Returns
    ///
    /// Returns the updated [`RunConfig`].
    #[must_use]
    pub const fn with_scope(mut self, scope: RunScope) -> Self {
        self.scope = scope;
        self
    }

    /// Converts iteration parameters on `self` into a backend [`TimingConfig`].
    ///
    /// # Returns
    ///
    /// Returns the corresponding [`TimingConfig`].
    #[must_use]
    pub const fn timing_config(&self) -> TimingConfig {
        TimingConfig {
            warmup_runs: self.warmup_runs,
            min_runs: self.min_runs,
            max_runs: self.max_runs,
            min_time: self.min_time,
        }
    }
}

/// Orchestrates compiler discovery, verification, timing, and report generation over injected OS boundaries.
#[derive(Debug)]
pub struct BenchmarkHarness<'a> {
    /// Run configuration and active filters.
    config: RunConfig,
    /// Base compiler catalog (built-in R, OCaml, COBOL + programmatically registered specs).
    catalog: CompilerCatalog,
    /// Filesystem interface.
    fs: &'a dyn FileSystem,
    /// Child-process execution interface.
    runner: &'a dyn ProcessRunner,
    /// Binary discovery and `--version` probe interface.
    probe: &'a dyn SystemProbe,
    /// Optional explicit HTTP, archive, and environment traits overriding process-backed defaults.
    resolver_overrides: Option<(
        &'a dyn ReleaseHttpClient,
        &'a dyn ArchiveExtractor,
        &'a dyn EnvLookup,
    )>,
    /// Host OS and architecture descriptor.
    platform: PlatformInfo,
}

impl BenchmarkHarness<'static> {
    /// Executes `suite` against the real host OS filesystem, process runner, and `PATH` probe.
    ///
    /// # Arguments
    ///
    /// * `config` - Benchmark execution settings and filters.
    /// * `catalog` - Base compiler catalog (e.g., [`CompilerCatalog::with_builtins`]).
    /// * `suite` - Cross-language benchmark suite to run.
    ///
    /// # Returns
    ///
    /// Returns the completed [`BenchmarkReport`].
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if no tests/compilers match or if compilation, verification, or timing fails.
    pub fn run_on_host(
        config: RunConfig,
        catalog: CompilerCatalog,
        suite: &BenchmarkSuite,
    ) -> Result<BenchmarkReport> {
        let fs = StdFileSystem::new();
        let runner = OsProcessRunner::new();
        let probe = OsSystemProbe::new();
        let platform = PlatformInfo::current();
        let harness =
            BenchmarkHarness::with_dependencies(config, catalog, &fs, &runner, &probe, platform);
        harness.run(suite)
    }
}

impl<'a> BenchmarkHarness<'a> {
    /// Constructs a [`BenchmarkHarness`] over explicit OS/mock boundary traits.
    ///
    /// # Arguments
    ///
    /// * `config` - Benchmark execution settings and filters.
    /// * `catalog` - Base compiler catalog.
    /// * `fs` - Filesystem implementation.
    /// * `runner` - Process runner implementation.
    /// * `probe` - System executable/version probe implementation.
    /// * `platform` - Host platform descriptor.
    ///
    /// # Returns
    ///
    /// Returns a configured [`BenchmarkHarness`].
    #[must_use]
    pub const fn with_dependencies(
        config: RunConfig,
        catalog: CompilerCatalog,
        fs: &'a dyn FileSystem,
        runner: &'a dyn ProcessRunner,
        probe: &'a dyn SystemProbe,
        platform: PlatformInfo,
    ) -> Self {
        Self {
            config,
            catalog,
            fs,
            runner,
            probe,
            resolver_overrides: None,
            platform,
        }
    }

    /// Attaches explicit HTTP, archive, and environment traits overriding process-backed defaults for two-tier resolution.
    ///
    /// # Arguments
    ///
    /// * `http` - GitHub Releases HTTP client implementation.
    /// * `extractor` - Archive extractor implementation.
    /// * `env` - Environment variable lookup implementation.
    ///
    /// # Returns
    ///
    /// Returns the updated [`BenchmarkHarness`].
    #[must_use]
    pub const fn with_resolver_overrides(
        mut self,
        http: &'a dyn ReleaseHttpClient,
        extractor: &'a dyn ArchiveExtractor,
        env: &'a dyn EnvLookup,
    ) -> Self {
        self.resolver_overrides = Some((http, extractor, env));
        self
    }

    /// Runs `suite` and returns a fully ranked [`BenchmarkReport`].
    ///
    /// # Arguments
    ///
    /// * `suite` - Benchmark suite containing tests and optional custom compilers.
    ///
    /// # Returns
    ///
    /// Returns the populated [`BenchmarkReport`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoTestsMatched`], [`Error::NoCompilersMatched`], [`Error::CompilationFailed`],
    /// [`Error::OutputMismatch`], [`Error::ExecutionFailed`], or backend/I/O errors.
    pub fn run(&self, suite: &BenchmarkSuite) -> Result<BenchmarkReport> {
        let selected_tests = self.select_tests(suite)?;
        let active_compilers = self.select_compilers(suite, &selected_tests)?;

        let maybe_backend = match self.config.scope {
            RunScope::FullBenchmark => Some(resolve_backend(
                self.config.backend,
                self.fs,
                self.runner,
                self.probe,
                &self.platform,
            )?),
            RunScope::VerifyOnly => None,
        };

        let mut test_groups = Vec::with_capacity(selected_tests.len());
        for test in &selected_tests {
            let mut records = Vec::new();
            for compiler in &active_compilers {
                if let Some(source_path) = test.sources.get(&compiler.spec.language) {
                    let record =
                        self.execute_single(test, source_path, compiler, maybe_backend.as_deref())?;
                    records.push(record);
                }
            }
            populate_relative_rankings(&mut records);
            test_groups.push(TestReportGroup {
                test_name: test.name.clone(),
                records,
            });
        }

        let compiler_summaries = active_compilers
            .iter()
            .map(|c| InstalledCompilerSummary {
                id: c.spec.id.clone(),
                name: c.spec.name.clone(),
                language: c.spec.language.clone(),
                executable: c.executable.clone(),
                version: c.version.clone(),
                origin: c.origin.clone(),
            })
            .collect();

        Ok(BenchmarkReport {
            schema_version: REPORT_SCHEMA_VERSION,
            suite_name: suite.name.clone(),
            environment: EnvironmentMetadata {
                os: self.platform.os.as_str().to_string(),
                arch: self.platform.arch.as_str().to_string(),
                profile: self.config.profile,
                backend_selection: self.config.backend,
                scope: self.config.scope,
            },
            compilers: compiler_summaries,
            tests: test_groups,
        })
    }

    /// Filters `suite.tests` according to `test_filter` and `language_filter`.
    ///
    /// # Arguments
    ///
    /// * `suite` - Source benchmark suite.
    ///
    /// # Returns
    ///
    /// Returns the non-empty ordered vector of matching [`BenchmarkTest`]s.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoTestsMatched`] if zero tests match.
    fn select_tests<'s>(&self, suite: &'s BenchmarkSuite) -> Result<Vec<&'s BenchmarkTest>> {
        let selected: Vec<&BenchmarkTest> = suite
            .tests
            .values()
            .filter(|t| {
                self.config.test_filter.is_empty() || self.config.test_filter.contains(&t.name)
            })
            .filter(|t| {
                self.config.language_filter.is_empty()
                    || t.sources
                        .keys()
                        .any(|lang| self.config.language_filter.contains(lang))
            })
            .collect();

        if selected.is_empty() {
            return Err(Error::NoTestsMatched {
                filter_description: format!(
                    "tests={:?}, languages={:?}",
                    self.config.test_filter, self.config.language_filter
                ),
            });
        }
        Ok(selected)
    }

    /// Discovers installed compilers matching the languages present in `selected_tests` and user filters.
    ///
    /// # Arguments
    ///
    /// * `suite` - Benchmark suite (providing any suite-local custom compilers).
    /// * `selected_tests` - Filtered benchmark tests.
    ///
    /// # Returns
    ///
    /// Returns the non-empty vector of matching [`DiscoveredCompiler`]s.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoCompilersMatched`] if no installed compilers match.
    fn select_compilers(
        &self,
        suite: &BenchmarkSuite,
        selected_tests: &[&BenchmarkTest],
    ) -> Result<Vec<DiscoveredCompiler>> {
        let mut merged_catalog = self.catalog.clone();
        for custom in &suite.custom_compilers {
            merged_catalog.register(custom.clone());
        }

        let needed_languages: BTreeSet<&LanguageId> = selected_tests
            .iter()
            .flat_map(|t| t.sources.keys())
            .filter(|lang| {
                self.config.language_filter.is_empty()
                    || self.config.language_filter.contains(*lang)
            })
            .collect();

        let filter_fn = |spec: &crate::model::CompilerSpec| {
            needed_languages.contains(&spec.language)
                && (self.config.compiler_filter.is_empty()
                    || self.config.compiler_filter.contains(&spec.id))
        };

        let compilers: Vec<DiscoveredCompiler> = match self.resolver_overrides {
            Some((http, extractor, env)) => {
                let ctx = ResolverContext::new(
                    &self.config.discovery,
                    self.fs,
                    self.probe,
                    http,
                    extractor,
                    env,
                    &self.platform,
                );
                merged_catalog.discover_filtered_with_resolver(&ctx, filter_fn)
            }
            None => with_process_backed_resolver(
                &self.config.discovery,
                self.fs,
                self.runner,
                self.probe,
                &self.platform,
                |ctx| merged_catalog.discover_filtered_with_resolver(ctx, filter_fn),
            ),
        };

        if compilers.is_empty() {
            return Err(Error::NoCompilersMatched {
                filter_description: format!(
                    "compilers={:?}, languages={needed_languages:?}",
                    self.config.compiler_filter
                ),
            });
        }
        Ok(compilers)
    }

    /// Runs the full lifecycle (compile, size, verify, execute) for one `(test, compiler)` pair.
    ///
    /// # Arguments
    ///
    /// * `test` - Benchmark test metadata and output expectations.
    /// * `source_path` - Language-specific source file path.
    /// * `compiler` - Discovered compiler under test.
    /// * `backend` - Active measurement backend (`Some` for `FullBenchmark`, `None` for `VerifyOnly`).
    ///
    /// # Returns
    ///
    /// Returns the unranked [`CompilerBenchmarkRecord`].
    ///
    /// # Errors
    ///
    /// Returns compilation, artifact inspection, output verification, or execution errors.
    fn execute_single(
        &self,
        test: &BenchmarkTest,
        source_path: &Path,
        compiler: &DiscoveredCompiler,
        backend: Option<&dyn MeasurementBackend>,
    ) -> Result<CompilerBenchmarkRecord> {
        let workspace = self.fs.create_temp_dir()?;
        let timing = self.config.timing_config();
        let resolved_source = resolve_for_scratch_workspace(source_path);
        let resolved_stdin = test
            .stdin_file
            .as_deref()
            .map(resolve_for_scratch_workspace);
        let artifact_path = compiler
            .artifact_filename(&test.name, &self.platform)
            .map(|fname| workspace.path().join(fname));

        let (compile_stats, artifact_size_bytes) = self.run_compile_phase(
            test,
            &resolved_source,
            compiler,
            artifact_path.as_deref(),
            workspace.path(),
            backend,
            &timing,
        )?;

        let run_cmd = compiler.build_run_command(
            self.config.profile,
            &resolved_source,
            artifact_path.as_deref(),
            &test.program_args,
            resolved_stdin.as_deref(),
            workspace.path(),
        )?;

        let verified = match self.config.verification {
            VerificationPolicy::VerifyOutput => {
                let out = self.runner.run_captured(&run_cmd)?;
                let expectation = test.expectation_for(&compiler.spec.language);
                expectation.verify(&compiler.spec.id, &test.name, &out)?;
                true
            }
            VerificationPolicy::SkipVerification => false,
        };

        let execution_stats = match backend {
            Some(b) => Some(b.measure(&run_cmd, &timing)?),
            None => None,
        };

        Ok(CompilerBenchmarkRecord {
            compiler_id: compiler.spec.id.clone(),
            compiler_name: compiler.spec.name.clone(),
            compiler_version: compiler.version.clone(),
            compiler_origin: compiler.origin.kind(),
            language: compiler.spec.language.clone(),
            profile: self.config.profile,
            verified,
            artifact_size_bytes,
            compile_stats,
            execution_stats,
            relative_compile_within_language: None,
            relative_compile_overall: None,
            relative_exec_within_language: None,
            relative_exec_overall: None,
        })
    }

    /// Executes the optional compilation and artifact byte-size inspection phases.
    ///
    /// # Arguments
    ///
    /// * `test` - Benchmark test being compiled.
    /// * `source_path` - Path to source file.
    /// * `compiler` - Compiler under test.
    /// * `artifact_path` - Optional target path for compiled artifact (`None` for interpreters).
    /// * `working_dir` - Isolated scratch directory.
    /// * `backend` - Optional timing backend (`Some` in `FullBenchmark`).
    /// * `timing` - Timing loop configuration.
    ///
    /// # Returns
    ///
    /// Returns `(compile_stats, artifact_size_bytes)`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::CompilationFailed`] on non-zero compiler exit or I/O/backend errors.
    #[allow(clippy::too_many_arguments)]
    fn run_compile_phase(
        &self,
        test: &BenchmarkTest,
        source_path: &Path,
        compiler: &DiscoveredCompiler,
        artifact_path: Option<&Path>,
        working_dir: &Path,
        backend: Option<&dyn MeasurementBackend>,
        timing: &TimingConfig,
    ) -> Result<(Option<PhaseStats>, Option<ByteSize>)> {
        let unused_out = working_dir.join("unused.out");
        let out_path = artifact_path.unwrap_or(&unused_out);
        let Some(compile_cmd) = compiler.build_compile_command(
            self.config.profile,
            &self.config.extra_compile_flags,
            source_path,
            out_path,
            working_dir,
        )?
        else {
            return Ok((None, None));
        };

        let preflight = self.runner.run_captured(&compile_cmd)?;
        if preflight.exit_code != Some(ExitStatusCode::SUCCESS) {
            return Err(Error::CompilationFailed {
                compiler_id: compiler.spec.id.to_string(),
                test_name: test.name.to_string(),
                exit_code: preflight.exit_code.map(ExitStatusCode::get),
                stderr: preflight.stderr.trim().to_string(),
            });
        }

        let size = self.fs.file_size(out_path)?;
        let stats = match backend {
            Some(b) => Some(b.measure(&compile_cmd, timing)?),
            None => None,
        };
        Ok((stats, Some(size)))
    }
}

/// Computes within-language and overall cross-language speedup ratios across `records`.
///
/// # Arguments
///
/// * `records` - Mutable slice of benchmark records belonging to a single logical test.
fn populate_relative_rankings(records: &mut [CompilerBenchmarkRecord]) {
    let fastest_compile_all = records
        .iter()
        .filter_map(|r| r.compile_stats.as_ref().map(|s| s.wall_time_s))
        .min_by(|a, b| a.mean.total_cmp(&b.mean));

    let fastest_exec_all = records
        .iter()
        .filter_map(|r| r.execution_stats.as_ref().map(|s| s.wall_time_s))
        .min_by(|a, b| a.mean.total_cmp(&b.mean));

    let mut fastest_compile_by_lang: BTreeMap<LanguageId, crate::stats::MetricSummary> =
        BTreeMap::new();
    let mut fastest_exec_by_lang: BTreeMap<LanguageId, crate::stats::MetricSummary> =
        BTreeMap::new();

    for rec in records.iter() {
        if let Some(cs) = &rec.compile_stats {
            fastest_compile_by_lang
                .entry(rec.language.clone())
                .and_modify(|cur| {
                    if cs.wall_time_s.mean < cur.mean {
                        *cur = cs.wall_time_s;
                    }
                })
                .or_insert(cs.wall_time_s);
        }
        if let Some(es) = &rec.execution_stats {
            fastest_exec_by_lang
                .entry(rec.language.clone())
                .and_modify(|cur| {
                    if es.wall_time_s.mean < cur.mean {
                        *cur = es.wall_time_s;
                    }
                })
                .or_insert(es.wall_time_s);
        }
    }

    for rec in records.iter_mut() {
        if let Some(cs) = &rec.compile_stats {
            rec.relative_compile_overall =
                fastest_compile_all.map(|base| RelativeComparison::compute(&cs.wall_time_s, &base));
            rec.relative_compile_within_language = fastest_compile_by_lang
                .get(&rec.language)
                .map(|base| RelativeComparison::compute(&cs.wall_time_s, base));
        }
        if let Some(es) = &rec.execution_stats {
            rec.relative_exec_overall =
                fastest_exec_all.map(|base| RelativeComparison::compute(&es.wall_time_s, &base));
            rec.relative_exec_within_language = fastest_exec_by_lang
                .get(&rec.language)
                .map(|base| RelativeComparison::compute(&es.wall_time_s, base));
        }
    }
}

/// Resolves a potentially relative input path against `current_dir` so child commands spawned inside
/// an isolated temporary `working_dir` locate relative suite sources and `stdin` files reliably.
///
/// # Arguments
///
/// * `path` - Relative or absolute source/stdin path.
///
/// # Returns
///
/// Returns `path` unchanged when already absolute, or joined onto `current_dir` otherwise.
fn resolve_for_scratch_workspace(path: &Path) -> PathBuf {
    std::env::current_dir().unwrap_or_default().join(path)
}
