//! Declarative `bench.toml` manifest parsing and dual-convention directory auto-discovery.
//!
//! Supports both test-centric (`benchmarks/<test_name>/<file>.<ext>`) and language-centric
//! (`benchmarks/<lang>/<test_name>.<ext>`) benchmark directory layouts, merging explicit
//! overrides and custom compilers from `bench.toml`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::catalog::ExtensionRegistry;
use crate::error::{Error, Result};
use crate::io::{DirEntryInfo, FileSystem};
use crate::model::{BenchmarkSuite, BenchmarkTest, CompilerSpec, OutputExpectation, StdoutMatcher};
use crate::toolchain::DiscoveryConfig;
use crate::types::{
    BackendSelection, CacheRefreshPolicy, ChecksumPolicy, CommandArg, CompilerId, DurationSeconds,
    ExitStatusCode, LanguageId, NetworkPolicy, OptimizationProfile, ResolutionPolicy, RunCount,
    SuiteName, TargetBuildProfilePreference, TestKind, TestName, VerificationPolicy, WarmupCount,
};

/// Default minimum benchmark duration (`3.0` seconds, matching `hyperfine`).
const DEFAULT_MIN_TIME_SECS: f64 = 3.0;

/// Raw TOML root document deserialized from `bench.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ManifestDocument {
    /// Suite-wide benchmark execution and discovery settings.
    #[serde(default)]
    pub suite: SuiteManifestSection,
    /// Custom user-defined compilers (e.g., newly invented R, OCaml, COBOL, or C compilers).
    #[serde(default)]
    pub compilers: Vec<CompilerSpec>,
    /// Explicit test definitions or overrides keyed by [`TestName`].
    #[serde(default)]
    pub tests: BTreeMap<TestName, TestManifestEntry>,
}

/// `[suite]` table inside `bench.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuiteManifestSection {
    /// Human-readable suite name.
    #[serde(default = "default_suite_name")]
    pub name: SuiteName,
    /// Relative or absolute path to the directory scanned for benchmark source programs.
    #[serde(default = "default_benchmarks_dir")]
    pub benchmarks_dir: PathBuf,
    /// Default optimization profile applied when not overridden on the CLI.
    #[serde(default = "default_profile")]
    pub profile: OptimizationProfile,
    /// Default measurement backend selection (`"auto"`, `"hyperfine"`, or `"native"`).
    #[serde(default = "default_backend")]
    pub backend: BackendSelection,
    /// Number of warmup runs before measurement.
    #[serde(default = "default_warmup")]
    pub warmup_runs: WarmupCount,
    /// Minimum number of timed runs per command.
    #[serde(default = "default_min_runs")]
    pub min_runs: RunCount,
    /// Optional upper bound on timed runs per command.
    #[serde(default)]
    pub max_runs: Option<RunCount>,
    /// Minimum adaptive wall-clock time budget in seconds for the native runner.
    #[serde(default = "default_min_time")]
    pub min_time_seconds: DurationSeconds,
    /// Output correctness verification policy (`"verify-output"` or `"skip-verification"`).
    #[serde(default = "default_verification")]
    pub verification: VerificationPolicy,
    /// Optional parent directory searched for local sibling `WiP` repositories (`../rook`, `../coblang`, `../olang`).
    #[serde(default)]
    pub sibling_root: Option<PathBuf>,
    /// Optional local directory caching downloaded GitHub Release binary toolchains.
    #[serde(default)]
    pub cache_dir: Option<PathBuf>,
    /// Optional compiler resolution tier strategy (`"sibling-first"`, `"sibling-only"`, `"github-release-only"`, `"system-path-only"`).
    #[serde(default)]
    pub resolution_policy: Option<ResolutionPolicy>,
    /// Optional network policy (`"allow-network"` or `"offline"`).
    #[serde(default)]
    pub network_policy: Option<NetworkPolicy>,
    /// Optional cache refresh policy (`"check-latest"`, `"use-cached"`, `"force-refresh"`).
    #[serde(default)]
    pub cache_refresh_policy: Option<CacheRefreshPolicy>,
    /// Optional SHA-256 verification policy (`"verify-when-published"`, `"require-sha256"`, `"skip-checksum"`).
    #[serde(default)]
    pub checksum_policy: Option<ChecksumPolicy>,
    /// Guard flag rejecting forbidden `build_from_source = true` suite configurations.
    #[serde(default)]
    pub build_from_source: bool,
    /// Additional file-extension-to-language mappings (e.g., `{ "c" = "c" }`).
    #[serde(default)]
    pub language_extensions: BTreeMap<String, LanguageId>,
}

/// Default suite name (`"compiler-benchmarks"`).
///
/// # Returns
///
/// Returns `SuiteName("compiler-benchmarks")`.
fn default_suite_name() -> SuiteName {
    SuiteName::from_static("compiler-benchmarks")
}

/// Default relative directory scanned for benchmark sources (`"benchmarks"`).
///
/// # Returns
///
/// Returns `PathBuf::from("benchmarks")`.
fn default_benchmarks_dir() -> PathBuf {
    PathBuf::from("benchmarks")
}

/// Default optimization profile ([`OptimizationProfile::Release`]).
///
/// # Returns
///
/// Returns [`OptimizationProfile::Release`].
const fn default_profile() -> OptimizationProfile {
    OptimizationProfile::Release
}

/// Default backend selection ([`BackendSelection::Auto`]).
///
/// # Returns
///
/// Returns [`BackendSelection::Auto`].
const fn default_backend() -> BackendSelection {
    BackendSelection::Auto
}

/// Default warmup count ([`WarmupCount::DEFAULT`], `3`).
///
/// # Returns
///
/// Returns `WarmupCount(3)`.
const fn default_warmup() -> WarmupCount {
    WarmupCount::DEFAULT
}

/// Default minimum run count ([`RunCount::DEFAULT_MIN`], `10`).
///
/// # Returns
///
/// Returns `RunCount(10)`.
const fn default_min_runs() -> RunCount {
    RunCount::DEFAULT_MIN
}

/// Default adaptive timing budget (`3.0` seconds).
///
/// # Returns
///
/// Returns `DurationSeconds(3.0)`.
fn default_min_time() -> DurationSeconds {
    DurationSeconds::from_std_duration(std::time::Duration::from_secs_f64(DEFAULT_MIN_TIME_SECS))
}

/// Default verification policy ([`VerificationPolicy::VerifyOutput`]).
///
/// # Returns
///
/// Returns [`VerificationPolicy::VerifyOutput`].
const fn default_verification() -> VerificationPolicy {
    VerificationPolicy::VerifyOutput
}

impl Default for SuiteManifestSection {
    /// Constructs default `[suite]` settings matching `bench.toml` defaults.
    ///
    /// # Returns
    ///
    /// Returns the default [`SuiteManifestSection`].
    fn default() -> Self {
        Self {
            name: default_suite_name(),
            benchmarks_dir: default_benchmarks_dir(),
            profile: default_profile(),
            backend: default_backend(),
            warmup_runs: default_warmup(),
            min_runs: default_min_runs(),
            max_runs: None,
            min_time_seconds: default_min_time(),
            verification: default_verification(),
            sibling_root: None,
            cache_dir: None,
            resolution_policy: None,
            network_policy: None,
            cache_refresh_policy: None,
            checksum_policy: None,
            build_from_source: false,
            language_extensions: BTreeMap::new(),
        }
    }
}

/// `[tests.<name>]` table entry inside `bench.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TestManifestEntry {
    /// Optional test lifecycle kind (`"executable"`, `"object_compile_only"`, `"frontend_syntax_only"`).
    #[serde(default)]
    pub kind: TestKind,
    /// Optional runtime arguments passed to every implementation of this test.
    #[serde(default)]
    pub args: Vec<CommandArg>,
    /// Optional stdin file path (resolved relative to the manifest directory if relative).
    #[serde(default)]
    pub stdin_file: Option<PathBuf>,
    /// Optional expected exit status code (defaults to `0` when omitted).
    #[serde(default)]
    pub expected_exit_code: Option<ExitStatusCode>,
    /// Optional expected trimmed stdout text (shorthand for `NormalizedTrimmed`).
    #[serde(default)]
    pub expected_stdout: Option<String>,
    /// Optional explicit [`OutputExpectation`] overriding `expected_exit_code` / `expected_stdout`.
    #[serde(default)]
    pub expectation: Option<OutputExpectation>,
    /// Explicit per-language source paths (resolved relative to the manifest directory).
    #[serde(default)]
    pub sources: BTreeMap<LanguageId, PathBuf>,
    /// Optional per-language output expectation overrides.
    #[serde(default)]
    pub language_expectations: BTreeMap<LanguageId, OutputExpectation>,
    /// Optional compiler IDs excluded from running this test.
    #[serde(default)]
    pub skip_compilers: BTreeSet<CompilerId>,
}

/// Fully resolved benchmark suite and default run parameters loaded from `bench.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedConfig {
    /// Resolved benchmark suite (combining directory discovery + explicit manifest entries).
    pub suite: BenchmarkSuite,
    /// Default optimization profile from `[suite]`.
    pub profile: OptimizationProfile,
    /// Default backend selection from `[suite]`.
    pub backend: BackendSelection,
    /// Configured warmup run count.
    pub warmup_runs: WarmupCount,
    /// Configured minimum timed run count.
    pub min_runs: RunCount,
    /// Optional maximum timed run count.
    pub max_runs: Option<RunCount>,
    /// Minimum adaptive timing budget in seconds.
    pub min_time: DurationSeconds,
    /// Configured output verification policy.
    pub verification: VerificationPolicy,
    /// Configured two-tier toolchain discovery and caching settings.
    pub discovery: DiscoveryConfig,
    /// Active extension-to-language registry.
    pub extensions: ExtensionRegistry,
}

/// Loads `bench.toml` from `manifest_path` and auto-discovers tests beneath `suite.benchmarks_dir`.
///
/// # Arguments
///
/// * `fs` - Abstracted filesystem used to read `manifest_path` and scan benchmark directories.
/// * `manifest_path` - Path to `bench.toml`.
///
/// # Returns
///
/// Returns the validated [`LoadedConfig`].
///
/// # Errors
///
/// Returns [`Error::Io`], [`Error::TomlDeserialize`], [`Error::ConfigValidation`], or [`Error::SuiteDiscovery`] on invalid input.
pub fn load_config(fs: &dyn FileSystem, manifest_path: &Path) -> Result<LoadedConfig> {
    let raw_toml = fs.read_to_string(manifest_path)?;
    let doc: ManifestDocument = toml::from_str(&raw_toml)?;

    if doc.suite.build_from_source {
        return Err(Error::SourceCompilationForbidden {
            compiler_id: doc.suite.name.to_string(),
            reason: "suite.build_from_source = true is forbidden; fallback compilers must download pre-built release binaries".to_string(),
        });
    }
    for comp in &doc.compilers {
        if let Some(src) = &comp.source {
            src.validate_binary_only(&comp.id)?;
        }
    }

    if let Some(max_r) = doc.suite.max_runs
        && max_r < doc.suite.min_runs
    {
        return Err(Error::ConfigValidation {
            message: format!(
                "suite.max_runs ({max_r}) must be >= suite.min_runs ({})",
                doc.suite.min_runs
            ),
        });
    }

    let base_dir = manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let resolved_sibling_root = doc
        .suite
        .sibling_root
        .as_deref()
        .map(|p| resolve_relative(base_dir, p));
    let resolved_cache_dir = doc
        .suite
        .cache_dir
        .as_deref()
        .map(|p| resolve_relative(base_dir, p));
    let cwd = std::env::current_dir().ok();
    let discovery = DiscoveryConfig {
        sibling_roots: DiscoveryConfig::build_sibling_roots(
            resolved_sibling_root.as_deref(),
            Some(manifest_path),
            cwd.as_deref(),
        ),
        cache_dir: resolved_cache_dir,
        resolution_policy: doc.suite.resolution_policy.unwrap_or_default(),
        network_policy: doc.suite.network_policy.unwrap_or_default(),
        cache_refresh: doc.suite.cache_refresh_policy.unwrap_or_default(),
        checksum_policy: doc.suite.checksum_policy.unwrap_or_default(),
        profile_preference: TargetBuildProfilePreference::for_optimization_profile(
            doc.suite.profile,
        ),
    };

    let mut extensions = ExtensionRegistry::with_builtins();
    for (ext, lang) in &doc.suite.language_extensions {
        extensions.register_extension(ext, lang.clone());
    }

    let bench_dir = resolve_relative(base_dir, &doc.suite.benchmarks_dir);
    let mut tests = if fs.is_dir(&bench_dir) {
        discover_benchmarks_dir(fs, &bench_dir, &extensions)?
    } else {
        BTreeMap::new()
    };

    merge_manifest_tests(base_dir, doc.tests, &mut tests);

    let suite = BenchmarkSuite {
        name: doc.suite.name,
        tests,
        custom_compilers: doc.compilers,
    };

    Ok(LoadedConfig {
        suite,
        profile: doc.suite.profile,
        backend: doc.suite.backend,
        warmup_runs: doc.suite.warmup_runs,
        min_runs: doc.suite.min_runs,
        max_runs: doc.suite.max_runs,
        min_time: doc.suite.min_time_seconds,
        verification: doc.suite.verification,
        discovery,
        extensions,
    })
}

/// Joins `rel_or_abs` onto `base_dir` when `rel_or_abs` is relative.
///
/// # Arguments
///
/// * `base_dir` - Base directory (typically parent directory of `bench.toml`).
/// * `rel_or_abs` - Relative or absolute path from configuration.
///
/// # Returns
///
/// Returns the resolved [`PathBuf`].
fn resolve_relative(base_dir: &Path, rel_or_abs: &Path) -> PathBuf {
    if rel_or_abs.is_absolute() {
        rel_or_abs.to_path_buf()
    } else {
        base_dir.join(rel_or_abs)
    }
}

/// Scans `bench_dir` supporting both test-centric (`benchmarks/<test>/<file>.<ext>`) and
/// language-centric (`benchmarks/<lang>/<test>.<ext>`) directory conventions.
///
/// # Arguments
///
/// * `fs` - Filesystem implementation.
/// * `bench_dir` - Root benchmarks directory to scan.
/// * `extensions` - Active extension-to-language registry.
///
/// # Returns
///
/// Returns discovered [`BenchmarkTest`] entries keyed by [`TestName`].
///
/// # Errors
///
/// Returns [`Error::Io`], [`Error::InvalidIdentifier`], or [`Error::SuiteDiscovery`] on layout conflicts.
pub fn discover_benchmarks_dir(
    fs: &dyn FileSystem,
    bench_dir: &Path,
    extensions: &ExtensionRegistry,
) -> Result<BTreeMap<TestName, BenchmarkTest>> {
    let mut tests: BTreeMap<TestName, BenchmarkTest> = BTreeMap::new();
    let top_entries = fs.read_dir_entries(bench_dir)?;

    for entry in top_entries {
        if entry.file_name.starts_with('.') {
            continue;
        }
        if entry.is_dir {
            if let Some(dir_lang) = extensions.known_language_by_name(&entry.file_name) {
                scan_language_centric_dir(fs, &entry, &dir_lang, extensions, &mut tests)?;
            } else {
                scan_test_centric_dir(fs, &entry, extensions, &mut tests)?;
            }
        }
    }

    Ok(tests)
}

/// Scans a language-centric subdirectory (`benchmarks/<lang>/<test_name>.<ext>`).
///
/// # Arguments
///
/// * `fs` - Filesystem implementation.
/// * `dir_entry` - Directory metadata for `benchmarks/<lang>`.
/// * `dir_lang` - Language identifier inferred from the directory name.
/// * `extensions` - Extension-to-language registry.
/// * `tests` - Mutable map accumulating discovered [`BenchmarkTest`]s.
///
/// # Errors
///
/// Returns [`Error::Io`], [`Error::InvalidIdentifier`], or [`Error::SuiteDiscovery`] on duplicate sources.
fn scan_language_centric_dir(
    fs: &dyn FileSystem,
    dir_entry: &DirEntryInfo,
    dir_lang: &LanguageId,
    extensions: &ExtensionRegistry,
    tests: &mut BTreeMap<TestName, BenchmarkTest>,
) -> Result<()> {
    for child in fs.read_dir_entries(&dir_entry.path)? {
        if child.is_dir || child.file_name.starts_with('.') {
            continue;
        }
        let Some(file_lang) = extensions.language_for_path(&child.path) else {
            continue;
        };
        if &file_lang != dir_lang {
            continue;
        }
        let stem = Path::new(&child.file_name)
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let test_name = TestName::try_new(stem)?;
        let test_entry = tests
            .entry(test_name.clone())
            .or_insert_with(|| BenchmarkTest::new(test_name));
        insert_unique_source(test_entry, dir_lang.clone(), child.path)?;
    }
    Ok(())
}

/// Scans a test-centric subdirectory (`benchmarks/<test_name>/{main.R, main.ml, expected.txt, input.txt}`).
///
/// # Arguments
///
/// * `fs` - Filesystem implementation.
/// * `dir_entry` - Directory metadata for `benchmarks/<test_name>`.
/// * `extensions` - Extension-to-language registry.
/// * `tests` - Mutable map accumulating discovered [`BenchmarkTest`]s.
///
/// # Errors
///
/// Returns [`Error::Io`], [`Error::InvalidIdentifier`], or [`Error::SuiteDiscovery`] on duplicate language files.
fn scan_test_centric_dir(
    fs: &dyn FileSystem,
    dir_entry: &DirEntryInfo,
    extensions: &ExtensionRegistry,
    tests: &mut BTreeMap<TestName, BenchmarkTest>,
) -> Result<()> {
    let test_name = TestName::try_new(&dir_entry.file_name)?;
    let children = fs.read_dir_entries(&dir_entry.path)?;

    let mut test = tests
        .remove(&test_name)
        .unwrap_or_else(|| BenchmarkTest::new(test_name.clone()));

    for child in children {
        if child.is_dir || child.file_name.starts_with('.') {
            continue;
        }
        if child.file_name == "expected.txt" {
            let expected_text = fs.read_to_string(&child.path)?;
            test.expectation = OutputExpectation {
                exit_code: ExitStatusCode::SUCCESS,
                stdout: StdoutMatcher::NormalizedTrimmed(expected_text),
            };
        } else if child.file_name == "input.txt" {
            test.stdin_file = Some(child.path);
        } else if let Some(lang) = extensions.language_for_path(&child.path) {
            insert_unique_source(&mut test, lang, child.path)?;
        }
    }

    if !test.sources.is_empty() {
        tests.insert(test_name, test);
    }
    Ok(())
}

/// Inserts `(language, source_path)` into `test`, erroring if `language` already has a source file.
///
/// # Arguments
///
/// * `test` - Target [`BenchmarkTest`].
/// * `language` - Language of `source_path`.
/// * `source_path` - Discovered source program path.
///
/// # Errors
///
/// Returns [`Error::SuiteDiscovery`] if a source file was already registered for `language`.
fn insert_unique_source(
    test: &mut BenchmarkTest,
    language: LanguageId,
    source_path: PathBuf,
) -> Result<()> {
    if let Some(existing) = test.sources.get(&language) {
        return Err(Error::SuiteDiscovery {
            path: source_path.clone(),
            reason: format!(
                "duplicate '{}' source for test '{}': '{}' vs '{}'",
                language,
                test.name,
                existing.display(),
                source_path.display()
            ),
        });
    }
    test.sources.insert(language, source_path);
    Ok(())
}

/// Merges `[tests.<name>]` overrides from `bench.toml` on top of directory-discovered [`BenchmarkTest`]s.
///
/// # Arguments
///
/// * `base_dir` - Parent directory of `bench.toml` for resolving relative source/stdin paths.
/// * `manifest_tests` - Explicit test table parsed from `bench.toml`.
/// * `tests` - Mutable map of discovered [`BenchmarkTest`]s.
fn merge_manifest_tests(
    base_dir: &Path,
    manifest_tests: BTreeMap<TestName, TestManifestEntry>,
    tests: &mut BTreeMap<TestName, BenchmarkTest>,
) {
    for (test_name, entry) in manifest_tests {
        let test = tests
            .entry(test_name.clone())
            .or_insert_with(|| BenchmarkTest::new(test_name));

        if entry.kind != TestKind::Executable {
            test.kind = entry.kind;
        }
        if !entry.args.is_empty() {
            test.program_args = entry.args;
        }
        if let Some(stdin_rel) = entry.stdin_file {
            test.stdin_file = Some(resolve_relative(base_dir, &stdin_rel));
        }
        if let Some(explicit_exp) = entry.expectation {
            test.expectation = explicit_exp;
        } else {
            if let Some(code) = entry.expected_exit_code {
                test.expectation.exit_code = code;
            }
            if let Some(stdout_str) = entry.expected_stdout {
                test.expectation.stdout = StdoutMatcher::NormalizedTrimmed(stdout_str);
            }
        }
        for (lang, src_rel) in entry.sources {
            test.sources
                .insert(lang, resolve_relative(base_dir, &src_rel));
        }
        for (lang, lang_exp) in entry.language_expectations {
            test.language_expectations.insert(lang, lang_exp);
        }
        test.skip_compilers.extend(entry.skip_compilers);
    }
}
