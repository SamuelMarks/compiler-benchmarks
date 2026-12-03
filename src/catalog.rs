//! Built-in compiler catalog (R, OCaml, and COBOL), extension mapping, and two-tier auto-discovery.
//!
//! Ships out-of-the-box discovery definitions for **15 compilers** across R (`rook`,
//! `rook-jit`, `gnu-r`, `gnu-r-bytecode`, `fastr`, `pqr`, `renjin`), OCaml (`olang`,
//! `ocamlopt`, `ocamlc`), and COBOL (`coblang`, `gnucobol`, `gcobol`, `ibm-cobol`,
//! `microfocus-cobol`), resolving maintained compilers (`rook`, `coblang`, `olang`)
//! from `../<repo>` `WiP` builds first and falling back to GitHub latest tagged binary
//! releases without ever compiling from source.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::{
    CompilerSpec, DiscoveredCompiler, ExecutionMode, ProfileConfig, VersionProbeStrategy,
};
use crate::platform::PlatformInfo;
use crate::process::SystemProbe;
use crate::toolchain::{
    CompanionLayout, CompilerSourceOrigin, MaintainedSourceSpec, ResolvedToolchain,
    ResolverContext, resolve_maintained_toolchain,
};
use crate::types::{
    BinaryName, CommandArg, CompilerDisplayName, CompilerId, DetectedVersion, EnvVarName,
    EnvVarValue, GithubRepoSlug, LanguageId, OptimizationProfile, SiblingDirName,
};

/// Maps source file extensions (case-insensitive, without leading dot) to [`LanguageId`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionRegistry {
    /// Map from lowercase extension (e.g., `"r"`, `"ml"`, `"cob"`) to [`LanguageId`].
    mappings: BTreeMap<String, LanguageId>,
}

impl Default for ExtensionRegistry {
    /// Constructs an [`ExtensionRegistry`] pre-populated with R, OCaml, and COBOL extensions.
    ///
    /// # Returns
    ///
    /// Returns [`Self::with_builtins`].
    fn default() -> Self {
        Self::with_builtins()
    }
}

impl ExtensionRegistry {
    /// Creates an [`ExtensionRegistry`] containing standard R (`.R`/`.r`), OCaml (`.ml`),
    /// and COBOL (`.cob`/`.cbl`/`.cobol`) extensions.
    ///
    /// # Returns
    ///
    /// Returns the built-in [`ExtensionRegistry`].
    #[must_use]
    pub fn with_builtins() -> Self {
        let mut mappings = BTreeMap::new();
        mappings.insert("r".to_string(), LanguageId::r());
        mappings.insert("ml".to_string(), LanguageId::ocaml());
        mappings.insert("cob".to_string(), LanguageId::cobol());
        mappings.insert("cbl".to_string(), LanguageId::cobol());
        mappings.insert("cobol".to_string(), LanguageId::cobol());
        Self { mappings }
    }

    /// Registers or overrides a file extension mapping (normalizing `ext` to lowercase without leading `.`).
    ///
    /// # Arguments
    ///
    /// * `ext` - File extension such as `"c"`, `".c"`, or `"R"`.
    /// * `language` - Target [`LanguageId`] associated with `ext`.
    pub fn register_extension(&mut self, ext: &str, language: LanguageId) {
        let cleaned = ext.trim().trim_start_matches('.').to_ascii_lowercase();
        if !cleaned.is_empty() {
            self.mappings.insert(cleaned, language);
        }
    }

    /// Resolves the [`LanguageId`] for `path` based on its file extension.
    ///
    /// # Arguments
    ///
    /// * `path` - Source file path to inspect.
    ///
    /// # Returns
    ///
    /// Returns `Some(LanguageId)` if `path` has a registered extension, or `None` otherwise.
    #[must_use]
    pub fn language_for_path(&self, path: &Path) -> Option<LanguageId> {
        let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
        self.mappings.get(&ext).cloned()
    }

    /// Checks whether `candidate_dir_name` matches any known language registered in this table.
    ///
    /// # Arguments
    ///
    /// * `candidate_dir_name` - Directory name such as `"r"`, `"ocaml"`, or `"cobol"`.
    ///
    /// # Returns
    ///
    /// Returns `Some(LanguageId)` when `candidate_dir_name` equals a registered language ID.
    #[must_use]
    pub fn known_language_by_name(&self, candidate_dir_name: &str) -> Option<LanguageId> {
        let lower = candidate_dir_name.trim().to_ascii_lowercase();
        self.mappings
            .values()
            .find(|lang| lang.as_str() == lower)
            .cloned()
    }
}

/// Outcome of probing a single [`CompilerSpec`] on the current host machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ProbeOutcome {
    /// Compiler (and any required VM runtime) was located and version-verified.
    Installed {
        /// Resolved executable path.
        executable: std::path::PathBuf,
        /// Optional resolved VM runtime executable path.
        runtime_executable: Option<std::path::PathBuf>,
        /// Detected single-line compiler version.
        version: DetectedVersion,
        /// Tier from which this compiler was resolved (`system_path`, `sibling_wip`, `github_release`).
        #[serde(default)]
        origin: Box<CompilerSourceOrigin>,
        /// Extra compile-time arguments injected by companion runtime layout resolution.
        #[serde(default)]
        extra_compile_args: Vec<CommandArg>,
        /// Extra environment variables injected during compile and run commands.
        #[serde(default)]
        extra_env: Box<BTreeMap<EnvVarName, EnvVarValue>>,
    },
    /// Compiler binary, VM runtime, or expected version banner was not available.
    Missing {
        /// Diagnostic explanation of why probing did not match.
        reason: String,
    },
}

/// Inventory record summarizing discovery results for a single [`CompilerSpec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerProbeReport {
    /// Specification that was probed.
    pub spec: CompilerSpec,
    /// Probe result (`Installed` or `Missing`).
    pub outcome: ProbeOutcome,
}

impl CompilerProbeReport {
    /// Converts an `Installed` probe report into a [`DiscoveredCompiler`].
    ///
    /// # Returns
    ///
    /// Returns `Some(DiscoveredCompiler)` if installed, or `None` if `Missing`.
    #[must_use]
    pub fn into_discovered(self) -> Option<DiscoveredCompiler> {
        match self.outcome {
            ProbeOutcome::Installed {
                executable,
                runtime_executable,
                version,
                origin,
                extra_compile_args,
                extra_env,
            } => Some(DiscoveredCompiler {
                spec: self.spec,
                executable,
                runtime_executable,
                version,
                origin: *origin,
                extra_compile_args,
                extra_env: *extra_env,
            }),
            ProbeOutcome::Missing { .. } => None,
        }
    }
}

/// Ordered registry of built-in (R, OCaml, COBOL) and user-registered [`CompilerSpec`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerCatalog {
    /// Compiler definitions keyed in deterministic registration order by [`CompilerId`].
    specs: BTreeMap<CompilerId, CompilerSpec>,
}

impl Default for CompilerCatalog {
    /// Constructs a [`CompilerCatalog`] pre-populated with built-in R, OCaml, and COBOL compilers.
    ///
    /// # Returns
    ///
    /// Returns [`Self::with_builtins`].
    fn default() -> Self {
        Self::with_builtins()
    }
}

impl CompilerCatalog {
    /// Constructs an empty [`CompilerCatalog`] with zero built-in entries.
    ///
    /// # Returns
    ///
    /// Returns an empty [`CompilerCatalog`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            specs: BTreeMap::new(),
        }
    }

    /// Constructs a [`CompilerCatalog`] populated with all 15 built-in R, OCaml, and COBOL compilers.
    ///
    /// # Returns
    ///
    /// Returns the built-in catalog (`7` R, `3` OCaml, and `5` COBOL compiler definitions).
    #[must_use]
    pub fn with_builtins() -> Self {
        let mut catalog = Self::empty();
        for spec in builtin_r_specs() {
            catalog.register(spec);
        }
        for spec in builtin_ocaml_specs() {
            catalog.register(spec);
        }
        for spec in builtin_cobol_specs() {
            catalog.register(spec);
        }
        catalog
    }

    /// Inserts or replaces a [`CompilerSpec`] keyed by `spec.id`.
    ///
    /// # Arguments
    ///
    /// * `spec` - Compiler specification to register.
    pub fn register(&mut self, spec: CompilerSpec) {
        self.specs.insert(spec.id.clone(), spec);
    }

    /// Returns an iterator over all registered [`CompilerSpec`] entries.
    ///
    /// # Returns
    ///
    /// Returns an iterator yielding `&CompilerSpec` in [`CompilerId`] order.
    pub fn specs(&self) -> impl Iterator<Item = &CompilerSpec> {
        self.specs.values()
    }

    /// Probes all registered compilers on `PATH` and standard OS installation directories only.
    ///
    /// # Arguments
    ///
    /// * `probe` - Executable locator and `--version` runner.
    /// * `platform` - Target OS and architecture descriptor.
    ///
    /// # Returns
    ///
    /// Returns a [`CompilerProbeReport`] for every registered [`CompilerSpec`].
    #[must_use]
    pub fn probe_all(
        &self,
        probe: &dyn SystemProbe,
        platform: &PlatformInfo,
    ) -> Vec<CompilerProbeReport> {
        self.specs
            .values()
            .map(|spec| Self::probe_single_system_path(spec, probe, platform))
            .collect()
    }

    /// Returns only the installed [`DiscoveredCompiler`]s on `PATH` and standard OS directories.
    ///
    /// # Arguments
    ///
    /// * `probe` - Executable locator and `--version` runner.
    /// * `platform` - Target OS and architecture descriptor.
    ///
    /// # Returns
    ///
    /// Returns all discovered compilers ready for benchmarking.
    #[must_use]
    pub fn discover_installed(
        &self,
        probe: &dyn SystemProbe,
        platform: &PlatformInfo,
    ) -> Vec<DiscoveredCompiler> {
        self.probe_all(probe, platform)
            .into_iter()
            .filter_map(CompilerProbeReport::into_discovered)
            .collect()
    }

    /// Probes all registered compilers using the full two-tier (`../<repo>` `WiP` -> `PATH` -> GitHub Release) resolver.
    ///
    /// # Arguments
    ///
    /// * `ctx` - Full [`ResolverContext`] providing filesystem, probe, HTTP, archive, and cache policies.
    ///
    /// # Returns
    ///
    /// Returns a [`CompilerProbeReport`] for every registered [`CompilerSpec`].
    #[must_use]
    pub fn probe_all_with_resolver(&self, ctx: &ResolverContext<'_>) -> Vec<CompilerProbeReport> {
        self.probe_filtered_with_resolver(ctx, |_| true)
    }

    /// Probes only [`CompilerSpec`] entries matching `predicate` using the full two-tier resolver.
    ///
    /// Filtering prior to probing ensures `--language` / `--compiler` selections never download
    /// unrelated GitHub Release toolchains.
    ///
    /// # Arguments
    ///
    /// * `ctx` - Full [`ResolverContext`].
    /// * `predicate` - Filter selecting which [`CompilerSpec`] entries to probe.
    ///
    /// # Returns
    ///
    /// Returns [`CompilerProbeReport`] items for every matching [`CompilerSpec`].
    #[must_use]
    pub fn probe_filtered_with_resolver<F>(
        &self,
        ctx: &ResolverContext<'_>,
        predicate: F,
    ) -> Vec<CompilerProbeReport>
    where
        F: Fn(&CompilerSpec) -> bool,
    {
        self.specs
            .values()
            .filter(|spec| predicate(spec))
            .map(|spec| Self::probe_single_with_resolver(spec, ctx))
            .collect()
    }

    /// Discovers installed compilers matching `predicate` via the full two-tier resolver.
    ///
    /// # Arguments
    ///
    /// * `ctx` - Full [`ResolverContext`].
    /// * `predicate` - Filter selecting which [`CompilerSpec`] entries to probe.
    ///
    /// # Returns
    ///
    /// Returns discovered [`DiscoveredCompiler`] instances.
    #[must_use]
    pub fn discover_filtered_with_resolver<F>(
        &self,
        ctx: &ResolverContext<'_>,
        predicate: F,
    ) -> Vec<DiscoveredCompiler>
    where
        F: Fn(&CompilerSpec) -> bool,
    {
        self.probe_filtered_with_resolver(ctx, predicate)
            .into_iter()
            .filter_map(CompilerProbeReport::into_discovered)
            .collect()
    }

    /// Probes one [`CompilerSpec`] using two-tier resolution when `spec.source` is configured,
    /// or `PATH` + standard directories otherwise.
    ///
    /// # Arguments
    ///
    /// * `spec` - Compiler specification to probe.
    /// * `ctx` - Full [`ResolverContext`].
    ///
    /// # Returns
    ///
    /// Returns a [`CompilerProbeReport`].
    fn probe_single_with_resolver(
        spec: &CompilerSpec,
        ctx: &ResolverContext<'_>,
    ) -> CompilerProbeReport {
        let Some(maintained_src) = &spec.source else {
            return Self::probe_single_system_path(spec, ctx.probe, ctx.platform);
        };

        let resolved = match resolve_maintained_toolchain(
            &spec.id,
            &spec.language,
            &spec.binaries,
            maintained_src,
            ctx,
        ) {
            Ok(hit) => hit,
            Err(reason) => {
                return CompilerProbeReport {
                    spec: spec.clone(),
                    outcome: ProbeOutcome::Missing { reason },
                };
            }
        };

        Self::verify_resolved_toolchain(spec, resolved, ctx.probe, ctx.platform)
    }

    /// Verifies version banner and optional VM runtime for an already-located [`ResolvedToolchain`].
    ///
    /// # Arguments
    ///
    /// * `spec` - Compiler specification.
    /// * `resolved` - Resolved executable, provenance version, origin, and companion flags/env.
    /// * `probe` - System executable and version probe.
    /// * `platform` - Target platform descriptor.
    ///
    /// # Returns
    ///
    /// Returns [`CompilerProbeReport`] (`Installed` or `Missing`).
    fn verify_resolved_toolchain(
        spec: &CompilerSpec,
        resolved: ResolvedToolchain,
        probe: &dyn SystemProbe,
        platform: &PlatformInfo,
    ) -> CompilerProbeReport {
        let version = match Self::resolve_version_banner(
            spec,
            &resolved.executable,
            &resolved.provenance_version,
            probe,
        ) {
            Ok(ver) => ver,
            Err(reason) => {
                return CompilerProbeReport {
                    spec: spec.clone(),
                    outcome: ProbeOutcome::Missing { reason },
                };
            }
        };

        let extra_dirs = platform.standard_search_dirs(&spec.language);
        let runtime_executable = match Self::resolve_vm_runtime(spec, probe, &extra_dirs, platform)
        {
            Ok(rt) => rt,
            Err(reason) => {
                return CompilerProbeReport {
                    spec: spec.clone(),
                    outcome: ProbeOutcome::Missing { reason },
                };
            }
        };

        CompilerProbeReport {
            spec: spec.clone(),
            outcome: ProbeOutcome::Installed {
                executable: resolved.executable,
                runtime_executable,
                version,
                origin: Box::new(resolved.origin),
                extra_compile_args: resolved.extra_compile_args,
                extra_env: Box::new(resolved.extra_env),
            },
        }
    }

    /// Probes one [`CompilerSpec`] across `PATH` and standard OS installation directories.
    ///
    /// # Arguments
    ///
    /// * `spec` - Compiler specification to probe.
    /// * `probe` - System executable and version probe implementation.
    /// * `platform` - Target OS and architecture descriptor.
    ///
    /// # Returns
    ///
    /// Returns a [`CompilerProbeReport`] describing installation status.
    fn probe_single_system_path(
        spec: &CompilerSpec,
        probe: &dyn SystemProbe,
        platform: &PlatformInfo,
    ) -> CompilerProbeReport {
        let extra_dirs = platform.standard_search_dirs(&spec.language);
        let mut last_reason = format!(
            "none of {:?} found on PATH or standard directories",
            spec.binaries
        );

        for candidate in &spec.binaries {
            let Some(exe_path) = probe.find_executable(candidate, &extra_dirs, platform) else {
                continue;
            };
            let fallback = DetectedVersion::from_sanitized(candidate.as_str());
            let version = match Self::resolve_version_banner(spec, &exe_path, &fallback, probe) {
                Ok(ver) => ver,
                Err(reason) => {
                    last_reason = reason;
                    continue;
                }
            };

            let runtime_executable =
                match Self::resolve_vm_runtime(spec, probe, &extra_dirs, platform) {
                    Ok(rt) => rt,
                    Err(reason) => {
                        last_reason = reason;
                        continue;
                    }
                };

            return CompilerProbeReport {
                spec: spec.clone(),
                outcome: ProbeOutcome::Installed {
                    executable: exe_path,
                    runtime_executable,
                    version,
                    origin: Box::new(CompilerSourceOrigin::SystemPath),
                    extra_compile_args: Vec::new(),
                    extra_env: Box::new(BTreeMap::new()),
                },
            };
        }

        CompilerProbeReport {
            spec: spec.clone(),
            outcome: ProbeOutcome::Missing {
                reason: last_reason,
            },
        }
    }

    /// Queries `executable` with `spec.version_args` and applies `spec.version_strategy`.
    ///
    /// # Arguments
    ///
    /// * `spec` - Compiler specification governing version args, substring match, and strategy.
    /// * `executable` - Resolved compiler executable path.
    /// * `provenance_fallback` - Fallback [`DetectedVersion`] used by `CliBannerWithProvenanceFallback`.
    /// * `probe` - System version probe implementation.
    ///
    /// # Returns
    ///
    /// Returns `Ok(DetectedVersion)` when verified, or `Err(reason)` if broken/mismatched.
    fn resolve_version_banner(
        spec: &CompilerSpec,
        executable: &Path,
        provenance_fallback: &DetectedVersion,
        probe: &dyn SystemProbe,
    ) -> Result<DetectedVersion, String> {
        let raw_version = probe
            .probe_version(executable, &spec.version_args)
            .map_err(|err| format!("failed probing '{}': {err}", executable.display()))?;

        if spec.version_strategy == VersionProbeStrategy::CliBannerWithProvenanceFallback {
            let lower = raw_version.to_ascii_lowercase();
            let looks_like_unrecognized_flag = lower.contains("unknown")
                || lower.contains("usage:")
                || raw_version.trim().is_empty();
            if looks_like_unrecognized_flag {
                return Ok(provenance_fallback.clone());
            }
        }

        if let Some(expected_sub) = &spec.version_match
            && !version_matches_pattern(&raw_version, expected_sub)
        {
            return Err(format!(
                "binary '{}' version did not contain '{expected_sub}'",
                executable.display()
            ));
        }

        DetectedVersion::try_from_probe_output(&raw_version).map_err(|_| {
            format!(
                "binary '{}' returned empty version output",
                executable.display()
            )
        })
    }

    /// Resolves any required `BytecodeVm` runtime executable (`ocamlrun`, `Rscript`, etc.).
    ///
    /// # Arguments
    ///
    /// * `spec` - Compiler specification.
    /// * `probe` - System executable probe.
    /// * `extra_dirs` - Standard search directories for the compiler's language.
    /// * `platform` - Target platform descriptor.
    ///
    /// # Returns
    ///
    /// Returns `Ok(Some(PathBuf))` for `BytecodeVm`, `Ok(None)` for `AheadOfTime`/`DirectInterpret`,
    /// or `Err(reason)` if the VM runtime binary is missing.
    fn resolve_vm_runtime(
        spec: &CompilerSpec,
        probe: &dyn SystemProbe,
        extra_dirs: &[std::path::PathBuf],
        platform: &PlatformInfo,
    ) -> Result<Option<std::path::PathBuf>, String> {
        match &spec.mode {
            ExecutionMode::BytecodeVm {
                runtime_binaries, ..
            } => {
                let found_rt = runtime_binaries
                    .iter()
                    .find_map(|rt_bin| probe.find_executable(rt_bin, extra_dirs, platform));
                found_rt.map(Some).ok_or_else(|| {
                    format!(
                        "missing VM runtime binary {:?} for '{}'",
                        runtime_binaries, spec.id
                    )
                })
            }
            ExecutionMode::AheadOfTime { .. } | ExecutionMode::DirectInterpret { .. } => Ok(None),
        }
    }
}

/// Checks whether `raw_version` contains any `|`-delimited case-insensitive substring in `pattern`.
///
/// # Arguments
///
/// * `raw_version` - Captured compiler `--version` output text.
/// * `pattern` - Single required substring or `|`-separated alternative substrings.
///
/// # Returns
///
/// Returns `true` when at least one alternative substring appears in `raw_version`.
fn version_matches_pattern(raw_version: &str, pattern: &str) -> bool {
    let lower = raw_version.to_ascii_lowercase();
    pattern
        .split('|')
        .any(|alt| lower.contains(&alt.trim().to_ascii_lowercase()))
}

/// Builds static [`CommandArg`] vectors from string literal slices.
///
/// # Arguments
///
/// * `items` - Static string tokens.
///
/// # Returns
///
/// Returns `Vec<CommandArg>`.
fn static_args(items: &[&'static str]) -> Vec<CommandArg> {
    items.iter().copied().map(CommandArg::from_static).collect()
}

/// Builds the `R_ENABLE_JIT` [`ProfileConfig`] table used by GNU R implementations.
///
/// # Returns
///
/// Returns per-profile [`ProfileConfig`] map with `R_ENABLE_JIT` set to `0`/`2`/`3`/`3`.
fn gnu_r_profiles() -> BTreeMap<OptimizationProfile, ProfileConfig> {
    let jit_key = EnvVarName::from_static("R_ENABLE_JIT");
    let mut map = BTreeMap::new();
    map.insert(
        OptimizationProfile::Debug,
        ProfileConfig::new(Vec::new(), CommandArg::from_static("0"))
            .with_env(jit_key.clone(), EnvVarValue::from_static("0")),
    );
    map.insert(
        OptimizationProfile::Default,
        ProfileConfig::new(Vec::new(), CommandArg::from_static("2"))
            .with_env(jit_key.clone(), EnvVarValue::from_static("2")),
    );
    map.insert(
        OptimizationProfile::Release,
        ProfileConfig::new(Vec::new(), CommandArg::from_static("3"))
            .with_env(jit_key.clone(), EnvVarValue::from_static("3")),
    );
    map.insert(
        OptimizationProfile::MaxOpt,
        ProfileConfig::new(Vec::new(), CommandArg::from_static("3"))
            .with_env(jit_key, EnvVarValue::from_static("3")),
    );
    map
}

/// Constructs all 7 built-in R specifications (`rook`, `rook-jit`, `gnu-r`, `gnu-r-bytecode`, `fastr`, `pqr`, `renjin`).
///
/// # Returns
///
/// Returns built-in R [`CompilerSpec`] definitions.
fn builtin_r_specs() -> Vec<CompilerSpec> {
    let mut specs = rook_family_specs();
    specs.extend(gnu_r_family_specs());
    specs.extend(alternative_r_specs());
    specs
}

/// Constructs the maintained `rook` AOT (`rook build`) and JIT (`rook run`) R specifications (`../rook`, `SamuelMarks/rook`).
///
/// # Returns
///
/// Returns `rook` and `rook-jit` [`CompilerSpec`] entries.
fn rook_family_specs() -> Vec<CompilerSpec> {
    let rook_source = MaintainedSourceSpec::new(
        SiblingDirName::from_static("rook"),
        GithubRepoSlug::from_static("SamuelMarks", "rook"),
        CompanionLayout::StandaloneBinary,
    );
    let mut rook_profiles = four_profiles(&["-O0"], &["-O2"], &["-O2"], &["-O3"]);
    rook_profiles.insert(
        OptimizationProfile::Default,
        ProfileConfig::new(static_args(&["-O2"]), CommandArg::from_static("2")),
    );

    let rook_aot = CompilerSpec {
        id: CompilerId::from_static("rook"),
        name: CompilerDisplayName::from_static("Rook Native AOT Compiler (rook build)"),
        language: LanguageId::r(),
        binaries: vec![BinaryName::from_static("rook")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(rook_source.clone()),
        mode: ExecutionMode::AheadOfTime {
            compile_template: vec![
                "build".to_string(),
                "{input}".to_string(),
                "-o".to_string(),
                "{output}".to_string(),
                "{profile_flags}".to_string(),
            ],
            run_template: vec!["{program_args}".to_string()],
        },
        profiles: rook_profiles.clone(),
    };

    let rook_jit = CompilerSpec {
        id: CompilerId::from_static("rook-jit"),
        name: CompilerDisplayName::from_static("Rook ORC JIT / Evaluator (rook run)"),
        language: LanguageId::r(),
        binaries: vec![BinaryName::from_static("rook")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(rook_source),
        mode: ExecutionMode::DirectInterpret {
            run_template: vec![
                "run".to_string(),
                "{input}".to_string(),
                "{profile_flags}".to_string(),
                "--".to_string(),
                "{program_args}".to_string(),
            ],
        },
        profiles: rook_profiles,
    };

    vec![rook_aot, rook_jit]
}

/// Constructs the GNU R interpreter (`gnu-r`) and bytecode compiler (`gnu-r-bytecode`) specs.
///
/// # Returns
///
/// Returns the two GNU R [`CompilerSpec`] entries.
fn gnu_r_family_specs() -> Vec<CompilerSpec> {
    let gnu_r = CompilerSpec {
        id: CompilerId::from_static("gnu-r"),
        name: CompilerDisplayName::from_static("GNU R (Rscript)"),
        language: LanguageId::r(),
        binaries: vec![BinaryName::from_static("Rscript")],
        version_args: static_args(&["--version"]),
        version_match: Some("r scripting front-end|rscript (r)".to_string()),
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        mode: ExecutionMode::DirectInterpret {
            run_template: vec![
                "--vanilla".to_string(),
                "{input}".to_string(),
                "{program_args}".to_string(),
            ],
        },
        profiles: gnu_r_profiles(),
    };

    let gnu_r_bytecode = CompilerSpec {
        id: CompilerId::from_static("gnu-r-bytecode"),
        name: CompilerDisplayName::from_static("GNU R Bytecode Compiler (cmpfile)"),
        language: LanguageId::r(),
        binaries: vec![BinaryName::from_static("Rscript")],
        version_args: static_args(&["--version"]),
        version_match: Some("r scripting front-end|rscript (r)".to_string()),
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        mode: ExecutionMode::BytecodeVm {
            compile_template: vec![
                "--vanilla".to_string(),
                "-e".to_string(),
                "invisible(compiler::cmpfile('{input}', '{output}', options = list(optimize = {opt_level})))".to_string(),
            ],
            runtime_binaries: vec![BinaryName::from_static("Rscript")],
            runtime_template: vec![
                "--vanilla".to_string(),
                "-e".to_string(),
                "invisible(compiler::loadcmp('{output}'))".to_string(),
                "--args".to_string(),
                "{program_args}".to_string(),
            ],
            artifact_extension: Some("Rc".to_string()),
        },
        profiles: gnu_r_profiles(),
    };

    vec![gnu_r, gnu_r_bytecode]
}

/// Constructs the alternative R runtime/compiler specifications (`fastr`, `pqr`, `renjin`).
///
/// # Returns
///
/// Returns `fastr`, `pqr`, and `renjin` [`CompilerSpec`] definitions.
fn alternative_r_specs() -> Vec<CompilerSpec> {
    let mut fastr_profiles = BTreeMap::new();
    fastr_profiles.insert(
        OptimizationProfile::Release,
        ProfileConfig::new(static_args(&["--jvm"]), CommandArg::from_static("2")),
    );
    fastr_profiles.insert(
        OptimizationProfile::MaxOpt,
        ProfileConfig::new(static_args(&["--jvm"]), CommandArg::from_static("3")),
    );
    let fastr = CompilerSpec {
        id: CompilerId::from_static("fastr"),
        name: CompilerDisplayName::from_static("GraalVM FastR"),
        language: LanguageId::r(),
        binaries: vec![
            BinaryName::from_static("fastr"),
            BinaryName::from_static("Rscript"),
        ],
        version_args: static_args(&["--version"]),
        version_match: Some("fastr".to_string()),
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        mode: ExecutionMode::DirectInterpret {
            run_template: vec![
                "{profile_flags}".to_string(),
                "{input}".to_string(),
                "{program_args}".to_string(),
            ],
        },
        profiles: fastr_profiles,
    };

    let pqr = CompilerSpec {
        id: CompilerId::from_static("pqr"),
        name: CompilerDisplayName::from_static("pqR (Pretty Quick R)"),
        language: LanguageId::r(),
        binaries: vec![
            BinaryName::from_static("pqRscript"),
            BinaryName::from_static("Rscript"),
        ],
        version_args: static_args(&["--version"]),
        version_match: Some("pqr".to_string()),
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        mode: ExecutionMode::DirectInterpret {
            run_template: vec![
                "--vanilla".to_string(),
                "{input}".to_string(),
                "{program_args}".to_string(),
            ],
        },
        profiles: BTreeMap::new(),
    };

    let renjin = CompilerSpec {
        id: CompilerId::from_static("renjin"),
        name: CompilerDisplayName::from_static("Renjin JVM R"),
        language: LanguageId::r(),
        binaries: vec![BinaryName::from_static("renjin")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        mode: ExecutionMode::DirectInterpret {
            run_template: vec![
                "-f".to_string(),
                "{input}".to_string(),
                "{program_args}".to_string(),
            ],
        },
        profiles: BTreeMap::new(),
    };

    vec![fastr, pqr, renjin]
}

/// Constructs all 3 built-in OCaml compiler specifications (`olang`, `ocamlopt`, and `ocamlc`).
///
/// # Returns
///
/// Returns built-in OCaml [`CompilerSpec`] definitions.
fn builtin_ocaml_specs() -> Vec<CompilerSpec> {
    let olang = CompilerSpec {
        id: CompilerId::from_static("olang"),
        name: CompilerDisplayName::from_static("Olang OCaml 5 MLIR/LLVM Compiler (olang)"),
        language: LanguageId::ocaml(),
        binaries: vec![BinaryName::from_static("olang")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: Some(MaintainedSourceSpec::new(
            SiblingDirName::from_static("olang"),
            GithubRepoSlug::from_static("SamuelMarks", "olang"),
            CompanionLayout::OlangToolchainTree,
        )),
        mode: ExecutionMode::AheadOfTime {
            compile_template: vec![
                "{profile_flags}".to_string(),
                "{input}".to_string(),
                "-o".to_string(),
                "{output}".to_string(),
            ],
            run_template: vec!["{program_args}".to_string()],
        },
        profiles: four_profiles(&["-g", "-O0"], &["-O1"], &["-O2"], &["-O3"]),
    };

    let ocamlopt = CompilerSpec {
        id: CompilerId::from_static("ocamlopt"),
        name: CompilerDisplayName::from_static("OCaml Native Compiler (ocamlopt)"),
        language: LanguageId::ocaml(),
        binaries: vec![
            BinaryName::from_static("ocamlopt.opt"),
            BinaryName::from_static("ocamlopt"),
        ],
        version_args: static_args(&["-version"]),
        version_match: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        mode: ExecutionMode::AheadOfTime {
            compile_template: vec![
                "{profile_flags}".to_string(),
                "{input}".to_string(),
                "-o".to_string(),
                "{output}".to_string(),
            ],
            run_template: vec!["{program_args}".to_string()],
        },
        profiles: four_profiles(&["-g"], &[], &["-O2"], &["-O3"]),
    };

    let mut byte_profiles = BTreeMap::new();
    byte_profiles.insert(
        OptimizationProfile::Debug,
        ProfileConfig::new(static_args(&["-g"]), CommandArg::from_static("0")),
    );
    byte_profiles.insert(
        OptimizationProfile::MaxOpt,
        ProfileConfig::new(static_args(&["-compact"]), CommandArg::from_static("3")),
    );

    let ocamlc = CompilerSpec {
        id: CompilerId::from_static("ocamlc"),
        name: CompilerDisplayName::from_static("OCaml Bytecode Compiler (ocamlc)"),
        language: LanguageId::ocaml(),
        binaries: vec![
            BinaryName::from_static("ocamlc.opt"),
            BinaryName::from_static("ocamlc"),
        ],
        version_args: static_args(&["-version"]),
        version_match: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        mode: ExecutionMode::BytecodeVm {
            compile_template: vec![
                "{profile_flags}".to_string(),
                "{input}".to_string(),
                "-o".to_string(),
                "{output}".to_string(),
            ],
            runtime_binaries: vec![BinaryName::from_static("ocamlrun")],
            runtime_template: vec!["{output}".to_string(), "{program_args}".to_string()],
            artifact_extension: Some("bc".to_string()),
        },
        profiles: byte_profiles,
    };

    vec![olang, ocamlopt, ocamlc]
}

/// Constructs a 4-profile map from static flag slices.
///
/// # Arguments
///
/// * `debug` - Flags for [`OptimizationProfile::Debug`].
/// * `default` - Flags for [`OptimizationProfile::Default`].
/// * `release` - Flags for [`OptimizationProfile::Release`].
/// * `max_opt` - Flags for [`OptimizationProfile::MaxOpt`].
///
/// # Returns
///
/// Returns populated `BTreeMap<OptimizationProfile, ProfileConfig>`.
fn four_profiles(
    debug: &[&'static str],
    default: &[&'static str],
    release: &[&'static str],
    max_opt: &[&'static str],
) -> BTreeMap<OptimizationProfile, ProfileConfig> {
    let mut map = BTreeMap::new();
    map.insert(
        OptimizationProfile::Debug,
        ProfileConfig::new(static_args(debug), CommandArg::from_static("0")),
    );
    map.insert(
        OptimizationProfile::Default,
        ProfileConfig::new(static_args(default), CommandArg::from_static("1")),
    );
    map.insert(
        OptimizationProfile::Release,
        ProfileConfig::new(static_args(release), CommandArg::from_static("2")),
    );
    map.insert(
        OptimizationProfile::MaxOpt,
        ProfileConfig::new(static_args(max_opt), CommandArg::from_static("3")),
    );
    map
}

/// Constructs all 5 built-in COBOL compiler specifications (`coblang`, `gnucobol`, `gcobol`, `ibm-cobol`, `microfocus-cobol`).
///
/// # Returns
///
/// Returns built-in COBOL [`CompilerSpec`] definitions.
fn builtin_cobol_specs() -> Vec<CompilerSpec> {
    let aot_mode = ExecutionMode::AheadOfTime {
        compile_template: vec![
            "{profile_flags}".to_string(),
            "{input}".to_string(),
            "-o".to_string(),
            "{output}".to_string(),
        ],
        run_template: vec!["{program_args}".to_string()],
    };

    let coblang = CompilerSpec {
        id: CompilerId::from_static("coblang"),
        name: CompilerDisplayName::from_static("Coblang MLIR/LLVM COBOL Compiler (coblang)"),
        language: LanguageId::cobol(),
        binaries: vec![BinaryName::from_static("coblang")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: Some(MaintainedSourceSpec::new(
            SiblingDirName::from_static("coblang"),
            GithubRepoSlug::from_static("SamuelMarks", "coblang"),
            CompanionLayout::CoblangRuntimeLib,
        )),
        mode: aot_mode.clone(),
        profiles: four_profiles(
            &["-x", "-g", "-O0", "-debug"],
            &["-x"],
            &["-x", "-O2"],
            &["-x", "-O3"],
        ),
    };

    let gnucobol = build_system_cobol_spec(
        "gnucobol",
        "GnuCOBOL (cobc)",
        "cobc",
        "--version",
        &aot_mode,
        four_profiles(
            &["-x", "-g", "-debug"],
            &["-x"],
            &["-x", "-O2"],
            &["-x", "-O3"],
        ),
    );
    let gcobol = build_system_cobol_spec(
        "gcobol",
        "GCC COBOL (gcobol)",
        "gcobol",
        "--version",
        &aot_mode,
        four_profiles(&["-g", "-O0"], &[], &["-O2"], &["-O3"]),
    );
    let ibm = build_system_cobol_spec(
        "ibm-cobol",
        "IBM COBOL (cob2)",
        "cob2",
        "-qversion",
        &aot_mode,
        four_profiles(&["-g"], &[], &["-O2"], &["-O3"]),
    );
    let microfocus = build_system_cobol_spec(
        "microfocus-cobol",
        "Micro Focus / Rocket COBOL (cob)",
        "cob",
        "-V",
        &aot_mode,
        four_profiles(
            &["-x", "-g"],
            &["-x"],
            &["-x", "-C", "OPT(2)"],
            &["-x", "-C", "OPT(4)"],
        ),
    );

    vec![coblang, gnucobol, gcobol, ibm, microfocus]
}

/// Helper constructing a standard system-PATH AOT COBOL [`CompilerSpec`].
///
/// # Arguments
///
/// * `id` - Static compiler identifier.
/// * `title` - Human-readable compiler display name.
/// * `binary` - Candidate executable name.
/// * `ver_flag` - Version query flag.
/// * `aot_mode` - Shared AOT execution mode template.
/// * `profiles` - Per-profile compiler flag map.
///
/// # Returns
///
/// Returns the populated [`CompilerSpec`].
fn build_system_cobol_spec(
    id: &'static str,
    title: &'static str,
    binary: &'static str,
    ver_flag: &'static str,
    aot_mode: &ExecutionMode,
    profiles: BTreeMap<OptimizationProfile, ProfileConfig>,
) -> CompilerSpec {
    CompilerSpec {
        id: CompilerId::from_static(id),
        name: CompilerDisplayName::from_static(title),
        language: LanguageId::cobol(),
        binaries: vec![BinaryName::from_static(binary)],
        version_args: static_args(&[ver_flag]),
        version_match: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        mode: aot_mode.clone(),
        profiles,
    }
}
