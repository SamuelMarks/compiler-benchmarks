//! Built-in compiler catalog (R, OCaml, COBOL, C, and C++), extension mapping, and two-tier auto-discovery.
//!
//! Ships out-of-the-box discovery definitions for **35 compiler pipelines** across R (`rook`,
//! `rook-jit`, `gnu-r`, `gnu-r-bytecode`, `fastr`, `pqr`, `renjin`), OCaml (`olang`,
//! `ocamlopt`, `ocamlc`), COBOL (`coblang`, `gnucobol`, `gcobol`, `ibm-cobol`,
//! `microfocus-cobol`), C (`edg-llvm`, `edg-gcc`, `edg-c-clang`, `edg-c-gcc`, `clang`, `gcc`,
//! `edg-fe-c`, `clang-fe-c`, `gcc-fe-c`), and C++ (`edgxx-llvm`, `edgxx-gcc`, `edgxx-c-clang`,
//! `edgxx-c-gcc`, `edgxx-cp-clangxx`, `edgxx-cp-gxx`, `clangxx`, `gxx`, `edg-fe-cpp`,
//! `clang-fe-cpp`, `gcc-fe-cpp`), resolving maintained compilers (`rook`, `coblang`, `olang`,
//! `edgcpp-compiler-multibackend`) from sibling `WiP` builds first and falling back to GitHub
//! latest tagged binary releases without ever compiling from source.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::io::FileSystem;
use crate::model::{
    CompilerSpec, DiscoveredCompiler, ExecutionMode, PipelineTaxonomy, ProfileConfig,
    VersionProbeStrategy,
};
use crate::platform::{OsKind, PlatformInfo};
use crate::process::SystemProbe;
use crate::toolchain::http::EnvLookup;
use crate::toolchain::{
    CompanionLayout, CompilerSourceOrigin, MaintainedSourceSpec, ResolvedToolchain,
    ResolverContext, prepend_env_search_path, resolve_maintained_toolchain,
};
use crate::types::{
    BackendFamily, BinaryName, CommandArg, CompilerDisplayName, CompilerFrontend, CompilerId,
    DetectedVersion, EnvVarName, EnvVarValue, GithubRepoSlug, LanguageId, OptimizationProfile,
    ReleaseAssetPrefix, SiblingBuildSystem, SiblingDirName,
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
        mappings.insert("c".to_string(), LanguageId::c());
        mappings.insert("cpp".to_string(), LanguageId::cpp());
        mappings.insert("cc".to_string(), LanguageId::cpp());
        mappings.insert("cxx".to_string(), LanguageId::cpp());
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
    /// Compiler (and any required VM runtime or Stage-2 downstream compiler) was located and version-verified.
    Installed {
        /// Resolved executable path.
        executable: std::path::PathBuf,
        /// Optional resolved VM runtime executable path.
        runtime_executable: Option<std::path::PathBuf>,
        /// Optional resolved Stage-2 downstream C/C++ compiler executable path (`TranspiledAheadOfTime`).
        #[serde(default)]
        downstream_executable: Option<std::path::PathBuf>,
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
                downstream_executable,
                version,
                origin,
                extra_compile_args,
                extra_env,
            } => Some(DiscoveredCompiler {
                spec: self.spec,
                executable,
                runtime_executable,
                downstream_executable,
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

    /// Constructs a [`CompilerCatalog`] populated with all 35 built-in R, OCaml, COBOL, C, and C++ pipelines.
    ///
    /// # Returns
    ///
    /// Returns the built-in catalog (`7` R, `3` OCaml, `5` COBOL, `9` C, and `11` C++ definitions).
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
        for spec in builtin_c_specs() {
            catalog.register(spec);
        }
        for spec in builtin_cpp_specs() {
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
            return Self::probe_single_system_path_inner(
                spec,
                ctx.probe,
                ctx.platform,
                Some((ctx.fs, ctx.env)),
            );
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
        let downstream_executable =
            match Self::resolve_downstream_compiler(spec, probe, &extra_dirs, platform) {
                Ok(ds) => ds,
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
                downstream_executable,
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
        Self::probe_single_system_path_inner(spec, probe, platform, None)
    }

    /// Probes one [`CompilerSpec`] across `PATH` and standard OS directories, optionally resolving
    /// relocated companion environment variables (such as MSYS2 `GnuCOBOL` `COB_CONFIG_DIR` on Windows).
    ///
    /// # Arguments
    ///
    /// * `spec` - Compiler specification to probe.
    /// * `probe` - System executable and version probe implementation.
    /// * `platform` - Target OS and architecture descriptor.
    /// * `companion_io` - Optional `(FileSystem, EnvLookup)` used to inspect relocated config/runtime directories.
    ///
    /// # Returns
    ///
    /// Returns a [`CompilerProbeReport`] describing installation status.
    fn probe_single_system_path_inner(
        spec: &CompilerSpec,
        probe: &dyn SystemProbe,
        platform: &PlatformInfo,
        companion_io: Option<(&dyn FileSystem, &dyn EnvLookup)>,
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
            let downstream_executable =
                match Self::resolve_downstream_compiler(spec, probe, &extra_dirs, platform) {
                    Ok(ds) => ds,
                    Err(reason) => {
                        last_reason = reason;
                        continue;
                    }
                };

            let extra_env = companion_io.map_or_else(BTreeMap::new, |(fs, env)| {
                resolve_system_companion_env(spec, &exe_path, fs, env, platform)
            });

            return CompilerProbeReport {
                spec: spec.clone(),
                outcome: ProbeOutcome::Installed {
                    executable: exe_path,
                    runtime_executable,
                    downstream_executable,
                    version,
                    origin: Box::new(CompilerSourceOrigin::SystemPath),
                    extra_compile_args: Vec::new(),
                    extra_env: Box::new(extra_env),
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

        if let Some(excluded_sub) = &spec.version_exclude
            && version_matches_pattern(&raw_version, excluded_sub)
        {
            return Err(format!(
                "binary '{}' version matched excluded pattern '{excluded_sub}'",
                executable.display()
            ));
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
            ExecutionMode::AheadOfTime { .. }
            | ExecutionMode::TranspiledAheadOfTime { .. }
            | ExecutionMode::DirectInterpret { .. }
            | ExecutionMode::FrontendOnly { .. } => Ok(None),
        }
    }

    /// Resolves any required Stage-2 downstream C/C++ compiler (`clang`, `gcc`, `clang++`, `g++`)
    /// for [`ExecutionMode::TranspiledAheadOfTime`].
    ///
    /// # Arguments
    ///
    /// * `spec` - Compiler specification.
    /// * `probe` - System executable and version probe.
    /// * `extra_dirs` - Standard search directories for the compiler's language.
    /// * `platform` - Target platform descriptor.
    ///
    /// # Returns
    ///
    /// Returns `Ok(Some(PathBuf))` for `TranspiledAheadOfTime`, `Ok(None)` for single-stage modes,
    /// or `Err(reason)` if no non-excluded downstream binary is installed.
    fn resolve_downstream_compiler(
        spec: &CompilerSpec,
        probe: &dyn SystemProbe,
        extra_dirs: &[std::path::PathBuf],
        platform: &PlatformInfo,
    ) -> Result<Option<std::path::PathBuf>, String> {
        match &spec.mode {
            ExecutionMode::TranspiledAheadOfTime {
                downstream_binaries,
                downstream_version_exclude,
                ..
            } => {
                for cand in downstream_binaries {
                    let Some(exe) = probe.find_executable(cand, extra_dirs, platform) else {
                        continue;
                    };
                    if let Some(excluded) = downstream_version_exclude {
                        let Ok(ver_text) = probe.probe_version(&exe, &[CommandArg::version_flag()])
                        else {
                            continue;
                        };
                        if version_matches_pattern(&ver_text, excluded) {
                            continue;
                        }
                    }
                    return Ok(Some(exe));
                }
                Err(format!(
                    "missing downstream compiler {:?} for '{}'",
                    downstream_binaries, spec.id
                ))
            }
            ExecutionMode::AheadOfTime { .. }
            | ExecutionMode::BytecodeVm { .. }
            | ExecutionMode::DirectInterpret { .. }
            | ExecutionMode::FrontendOnly { .. } => Ok(None),
        }
    }
}

/// Resolves relocated companion environment variables (such as MSYS2 `GnuCOBOL` `COB_CONFIG_DIR`,
/// `COB_COPY_DIR`, `COB_LIBRARY_PATH`, and `PATH`) for system-installed Windows compilers.
///
/// MSYS2's `mingw-w64-*-gnucobol` builds `cobc.exe` as a native `Win32` PE executable with POSIX
/// prefixes (`/ucrt64/share/gnucobol/config`, `/clangarm64/share/gnucobol/config`) compiled into
/// `defaults.h`. Injecting native `Win32` paths relative to `<prefix>/bin/cobc.exe` allows `cobc.exe`
/// and its compiled `.exe` artifacts to run directly without an MSYS2 shell or `cobenv.cmd`.
///
/// # Arguments
///
/// * `spec` - Compiler specification being probed.
/// * `executable` - Resolved compiler binary path on disk.
/// * `fs` - Filesystem implementation inspecting `<prefix>/share/gnucobol/config/default.conf`.
/// * `env` - Environment lookup honoring any caller-supplied `COB_*` overrides.
/// * `platform` - Target platform descriptor.
///
/// # Returns
///
/// Returns companion environment variables to inject during compilation and execution.
fn resolve_system_companion_env(
    spec: &CompilerSpec,
    executable: &Path,
    fs: &dyn FileSystem,
    env: &dyn EnvLookup,
    platform: &PlatformInfo,
) -> BTreeMap<EnvVarName, EnvVarValue> {
    let mut extra_env = BTreeMap::new();
    if platform.os != OsKind::Windows || spec.id.as_str() != "gnucobol" {
        return extra_env;
    }
    let Some(exe_dir) = executable.parent() else {
        return extra_env;
    };
    let Some(prefix) = exe_dir.parent() else {
        return extra_env;
    };
    let config_dir = prefix.join("share").join("gnucobol").join("config");
    if !fs.exists(&config_dir.join("default.conf")) {
        return extra_env;
    }

    insert_env_if_unset(&mut extra_env, env, "COB_CONFIG_DIR", &config_dir, platform);
    let copy_dir = prefix.join("share").join("gnucobol").join("copy");
    if fs.is_dir(&copy_dir) {
        insert_env_if_unset(&mut extra_env, env, "COB_COPY_DIR", &copy_dir, platform);
    }
    let lib_dir = prefix.join("lib").join("gnucobol");
    if fs.is_dir(&lib_dir) {
        insert_env_if_unset(&mut extra_env, env, "COB_LIBRARY_PATH", &lib_dir, platform);
    }
    extra_env.insert(
        EnvVarName::from_static("PATH"),
        prepend_env_search_path(exe_dir, "PATH", env, platform),
    );
    extra_env
}

/// Inserts `key = dir` (formatted with `platform` separators) into `extra_env` when `key` is absent or blank in `env`.
///
/// # Arguments
///
/// * `extra_env` - Mutable companion environment map.
/// * `env` - Host/mock environment lookup.
/// * `key` - Static environment variable name (`"COB_CONFIG_DIR"`, etc.).
/// * `dir` - Directory path value to inject when `key` is unset.
/// * `platform` - Target platform descriptor governing path separators.
fn insert_env_if_unset(
    extra_env: &mut BTreeMap<EnvVarName, EnvVarValue>,
    env: &dyn EnvLookup,
    key: &'static str,
    dir: &Path,
    platform: &PlatformInfo,
) {
    let already_set = env.get_env(key).is_some_and(|v| !v.trim().is_empty());
    if !already_set {
        extra_env.insert(
            EnvVarName::from_static(key),
            EnvVarValue::from_sanitized(platform.format_native_path(dir)),
        );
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(rook_source.clone()),
        taxonomy: None,
        phase_timing_flag: None,
        mode: ExecutionMode::AheadOfTime {
            compile_template: vec![
                "build".to_string(),
                "{input}".to_string(),
                "-o".to_string(),
                "{output}".to_string(),
                "{profile_flags}".to_string(),
            ],
            object_compile_template: None,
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(rook_source),
        taxonomy: None,
        phase_timing_flag: None,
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: None,
        phase_timing_flag: None,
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: None,
        phase_timing_flag: None,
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: None,
        phase_timing_flag: None,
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: None,
        phase_timing_flag: None,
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: None,
        phase_timing_flag: None,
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: Some(MaintainedSourceSpec::new(
            SiblingDirName::from_static("olang"),
            GithubRepoSlug::from_static("SamuelMarks", "olang"),
            CompanionLayout::OlangToolchainTree,
        )),
        taxonomy: None,
        phase_timing_flag: None,
        mode: ExecutionMode::AheadOfTime {
            compile_template: vec![
                "{profile_flags}".to_string(),
                "{input}".to_string(),
                "-o".to_string(),
                "{output}".to_string(),
            ],
            object_compile_template: None,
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: None,
        phase_timing_flag: None,
        mode: ExecutionMode::AheadOfTime {
            compile_template: vec![
                "{profile_flags}".to_string(),
                "{input}".to_string(),
                "-o".to_string(),
                "{output}".to_string(),
            ],
            object_compile_template: None,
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: None,
        phase_timing_flag: None,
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
        object_compile_template: None,
        run_template: vec!["{program_args}".to_string()],
    };

    let coblang = CompilerSpec {
        id: CompilerId::from_static("coblang"),
        name: CompilerDisplayName::from_static("Coblang MLIR/LLVM COBOL Compiler (coblang)"),
        language: LanguageId::cobol(),
        binaries: vec![BinaryName::from_static("coblang")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: Some(MaintainedSourceSpec::new(
            SiblingDirName::from_static("coblang"),
            GithubRepoSlug::from_static("SamuelMarks", "coblang"),
            CompanionLayout::CoblangRuntimeLib,
        )),
        taxonomy: None,
        phase_timing_flag: None,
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
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: None,
        phase_timing_flag: None,
        mode: aot_mode.clone(),
        profiles,
    }
}

/// Constructs matched optimization profiles (`-O0 -g`, `-O0`, `-O2`, `-O3`) shared across all C and C++ pipelines.
///
/// # Returns
///
/// Returns per-profile [`ProfileConfig`] map guaranteeing matched optimization tiers across frontends and backends.
fn matched_c_cxx_profiles() -> BTreeMap<OptimizationProfile, ProfileConfig> {
    let mut map = BTreeMap::new();
    map.insert(
        OptimizationProfile::Debug,
        ProfileConfig::new(static_args(&["-O0", "-g"]), CommandArg::from_static("0")),
    );
    map.insert(
        OptimizationProfile::Default,
        ProfileConfig::new(static_args(&["-O0"]), CommandArg::from_static("0")),
    );
    map.insert(
        OptimizationProfile::Release,
        ProfileConfig::new(static_args(&["-O2"]), CommandArg::from_static("2")),
    );
    map.insert(
        OptimizationProfile::MaxOpt,
        ProfileConfig::new(static_args(&["-O3"]), CommandArg::from_static("3")),
    );
    map
}

/// Builds a [`MaintainedSourceSpec`] targeting `edgcpp-compiler-multibackend` (`SamuelMarks/edgcpp-compiler`).
///
/// # Arguments
///
/// * `layout` - Required EDG backend capability or companion layout.
/// * `prefixes` - Ordered release archive flavor prefixes (e.g., `["edgcpp+llvm+gcc", "edgcpp+llvm"]`).
///
/// # Returns
///
/// Returns the configured [`MaintainedSourceSpec`].
fn edg_maintained_source(
    layout: CompanionLayout,
    prefixes: &[&'static str],
) -> MaintainedSourceSpec {
    MaintainedSourceSpec::new(
        SiblingDirName::from_static("edgcpp-compiler-multibackend"),
        GithubRepoSlug::from_static("SamuelMarks", "edgcpp-compiler"),
        layout,
    )
    .with_sibling_alias(SiblingDirName::from_static("edgcpp-compiler"))
    .with_build_system(SiblingBuildSystem::EdgCmake)
    .with_asset_prefixes(
        prefixes
            .iter()
            .copied()
            .map(ReleaseAssetPrefix::from_static)
            .collect(),
    )
}

/// Ordered candidate GNU C compiler executable names (preferring versioned Homebrew/Linux binaries ahead of bare `gcc`).
///
/// # Returns
///
/// Returns `Vec<BinaryName>` for GNU `gcc`.
fn gnu_gcc_binaries() -> Vec<BinaryName> {
    vec![
        BinaryName::from_static("gcc-16"),
        BinaryName::from_static("gcc-15"),
        BinaryName::from_static("gcc-14"),
        BinaryName::from_static("gcc-13"),
        BinaryName::from_static("gcc"),
    ]
}

/// Ordered candidate GNU C++ compiler executable names (preferring versioned Homebrew/Linux binaries ahead of bare `g++`).
///
/// # Returns
///
/// Returns `Vec<BinaryName>` for GNU `g++`.
fn gnu_gxx_binaries() -> Vec<BinaryName> {
    vec![
        BinaryName::from_static("g++-16"),
        BinaryName::from_static("g++-15"),
        BinaryName::from_static("g++-14"),
        BinaryName::from_static("g++-13"),
        BinaryName::from_static("g++"),
    ]
}

/// Converts a slice of static string literals into `Vec<String>` template tokens.
///
/// # Arguments
///
/// * `tokens` - Static command-template tokens.
///
/// # Returns
///
/// Returns `Vec<String>`.
fn tpl_vec(tokens: &[&'static str]) -> Vec<String> {
    tokens.iter().map(|s| (*s).to_string()).collect()
}

/// Constructs all 9 built-in ISO C `(Frontend × Backend)` pipeline specifications.
///
/// # Returns
///
/// Returns built-in C [`CompilerSpec`] definitions (`edg-llvm`, `edg-gcc`, `edg-c-clang`, `edg-c-gcc`,
/// `clang`, `gcc`, `edg-fe-c`, `clang-fe-c`, `gcc-fe-c`).
fn builtin_c_specs() -> Vec<CompilerSpec> {
    let mut specs = edg_native_c_specs();
    specs.extend(edg_legacy_c_specs());
    specs.extend(system_c_specs());
    specs.extend(frontend_only_c_specs());
    specs
}

/// Constructs native single-stage EDG C pipelines (`edg-llvm` and `edg-gcc`).
///
/// # Returns
///
/// Returns `edg-llvm` and `edg-gcc` [`CompilerSpec`] entries.
fn edg_native_c_specs() -> Vec<CompilerSpec> {
    let profiles = matched_c_cxx_profiles();
    let edg_llvm = CompilerSpec {
        id: CompilerId::from_static("edg-llvm"),
        name: CompilerDisplayName::from_static("EDG cpfe + Native LLVM Backend (--backend=llvm)"),
        language: LanguageId::c(),
        binaries: vec![BinaryName::from_static("cpfe")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(edg_maintained_source(
            CompanionLayout::EdgLlvmBackend,
            &["edgcpp+llvm+gcc", "edgcpp+llvm"],
        )),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::Llvm,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: ExecutionMode::AheadOfTime {
            compile_template: tpl_vec(&[
                "--backend=llvm",
                "-std=gnu17",
                "{profile_flags}",
                "{input}",
                "-o",
                "{output}",
            ]),
            object_compile_template: Some(tpl_vec(&[
                "--backend=llvm",
                "-std=gnu17",
                "{profile_flags}",
                "-c",
                "{input}",
                "-o",
                "{output}",
            ])),
            run_template: tpl_vec(&["{program_args}"]),
        },
        profiles: profiles.clone(),
    };

    let edg_gcc = CompilerSpec {
        id: CompilerId::from_static("edg-gcc"),
        name: CompilerDisplayName::from_static(
            "EDG cpfe + Native GCC/libgccjit Backend (--backend=gcc)",
        ),
        language: LanguageId::c(),
        binaries: vec![BinaryName::from_static("cpfe")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(edg_maintained_source(
            CompanionLayout::EdgGccBackend,
            &["edgcpp+llvm+gcc", "edgcpp+gcc"],
        )),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::Gcc,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: ExecutionMode::AheadOfTime {
            compile_template: tpl_vec(&[
                "--backend=gcc",
                "-std=gnu17",
                "{profile_flags}",
                "{input}",
                "-o",
                "{output}",
            ]),
            object_compile_template: Some(tpl_vec(&[
                "--backend=gcc",
                "-std=gnu17",
                "{profile_flags}",
                "-c",
                "{input}",
                "-o",
                "{output}",
            ])),
            run_template: tpl_vec(&["{program_args}"]),
        },
        profiles,
    };

    vec![edg_llvm, edg_gcc]
}

/// Constructs two-stage legacy `c_gen_be` (`.int.c`) C pipelines (`edg-c-clang` and `edg-c-gcc`).
///
/// # Returns
///
/// Returns `edg-c-clang` and `edg-c-gcc` [`CompilerSpec`] entries.
fn edg_legacy_c_specs() -> Vec<CompilerSpec> {
    let profiles = matched_c_cxx_profiles();
    let c_source = edg_maintained_source(
        CompanionLayout::EdgCBackend,
        &["edgcpp+llvm+gcc", "edgcpp+llvm", "edgcpp+gcc"],
    );
    let stage1 = tpl_vec(&[
        "--backend=c",
        "-std=gnu17",
        "--gen_c_file_name={intermediate}",
        "{input}",
    ]);
    let stage2_exe = tpl_vec(&[
        "-x",
        "c",
        "{profile_flags}",
        "-w",
        "{intermediate}",
        "-o",
        "{output}",
    ]);
    let stage2_obj = tpl_vec(&[
        "-x",
        "c",
        "{profile_flags}",
        "-w",
        "-c",
        "{intermediate}",
        "-o",
        "{output}",
    ]);

    let edg_c_clang = CompilerSpec {
        id: CompilerId::from_static("edg-c-clang"),
        name: CompilerDisplayName::from_static("EDG Legacy c_gen_be (.int.c) + Clang"),
        language: LanguageId::c(),
        binaries: vec![BinaryName::from_static("cpfe")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(c_source.clone()),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::TranspiledCLlvm,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: ExecutionMode::TranspiledAheadOfTime {
            stage1_template: stage1.clone(),
            intermediate_extension: "int.c".to_string(),
            downstream_binaries: vec![BinaryName::from_static("clang")],
            downstream_version_exclude: None,
            stage2_compile_template: stage2_exe.clone(),
            stage2_object_template: Some(stage2_obj.clone()),
            run_template: tpl_vec(&["{program_args}"]),
        },
        profiles: profiles.clone(),
    };

    let edg_c_gcc = CompilerSpec {
        id: CompilerId::from_static("edg-c-gcc"),
        name: CompilerDisplayName::from_static("EDG Legacy c_gen_be (.int.c) + GCC"),
        language: LanguageId::c(),
        binaries: vec![BinaryName::from_static("cpfe")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(c_source),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::TranspiledCGcc,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: ExecutionMode::TranspiledAheadOfTime {
            stage1_template: stage1,
            intermediate_extension: "int.c".to_string(),
            downstream_binaries: gnu_gcc_binaries(),
            downstream_version_exclude: Some("clang".to_string()),
            stage2_compile_template: stage2_exe,
            stage2_object_template: Some(stage2_obj),
            run_template: tpl_vec(&["{program_args}"]),
        },
        profiles,
    };

    vec![edg_c_clang, edg_c_gcc]
}

/// Constructs native reference C compilers (`clang` and `gcc`).
///
/// # Returns
///
/// Returns `clang` and `gcc` [`CompilerSpec`] entries.
fn system_c_specs() -> Vec<CompilerSpec> {
    let profiles = matched_c_cxx_profiles();
    let c_aot = ExecutionMode::AheadOfTime {
        compile_template: tpl_vec(&["-std=gnu17", "{profile_flags}", "{input}", "-o", "{output}"]),
        object_compile_template: Some(tpl_vec(&[
            "-std=gnu17",
            "{profile_flags}",
            "-c",
            "{input}",
            "-o",
            "{output}",
        ])),
        run_template: tpl_vec(&["{program_args}"]),
    };

    let clang = CompilerSpec {
        id: CompilerId::from_static("clang"),
        name: CompilerDisplayName::from_static("Clang Native C Compiler (clang)"),
        language: LanguageId::c(),
        binaries: vec![BinaryName::from_static("clang")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Clang,
            BackendFamily::Llvm,
        )),
        phase_timing_flag: None,
        mode: c_aot.clone(),
        profiles: profiles.clone(),
    };

    let gcc = CompilerSpec {
        id: CompilerId::from_static("gcc"),
        name: CompilerDisplayName::from_static("GNU C Compiler (gcc)"),
        language: LanguageId::c(),
        binaries: gnu_gcc_binaries(),
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: Some("clang".to_string()),
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Gcc,
            BackendFamily::Gcc,
        )),
        phase_timing_flag: None,
        mode: c_aot,
        profiles,
    };

    vec![clang, gcc]
}

/// Constructs C frontend-only syntax/semantic check pipelines (`edg-fe-c`, `clang-fe-c`, `gcc-fe-c`).
///
/// # Returns
///
/// Returns 3 C [`CompilerSpec`] entries.
fn frontend_only_c_specs() -> Vec<CompilerSpec> {
    let c_fe_mode = ExecutionMode::FrontendOnly {
        check_template: tpl_vec(&["-std=gnu17", "-fsyntax-only", "{input}"]),
    };

    let edg_fe = CompilerSpec {
        id: CompilerId::from_static("edg-fe-c"),
        name: CompilerDisplayName::from_static("EDG cpfe C Front-End Only (-fsyntax-only)"),
        language: LanguageId::c(),
        binaries: vec![BinaryName::from_static("cpfe")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(edg_maintained_source(
            CompanionLayout::EdgCBackend,
            &["edgcpp+llvm+gcc", "edgcpp+llvm", "edgcpp+gcc"],
        )),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::FrontendOnly,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: c_fe_mode.clone(),
        profiles: BTreeMap::new(),
    };

    let clang_fe = CompilerSpec {
        id: CompilerId::from_static("clang-fe-c"),
        name: CompilerDisplayName::from_static("Clang C Front-End Only (-fsyntax-only)"),
        language: LanguageId::c(),
        binaries: vec![BinaryName::from_static("clang")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Clang,
            BackendFamily::FrontendOnly,
        )),
        phase_timing_flag: None,
        mode: c_fe_mode.clone(),
        profiles: BTreeMap::new(),
    };

    let gcc_fe = CompilerSpec {
        id: CompilerId::from_static("gcc-fe-c"),
        name: CompilerDisplayName::from_static("GCC C Front-End Only (-fsyntax-only)"),
        language: LanguageId::c(),
        binaries: gnu_gcc_binaries(),
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: Some("clang".to_string()),
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Gcc,
            BackendFamily::FrontendOnly,
        )),
        phase_timing_flag: None,
        mode: c_fe_mode,
        profiles: BTreeMap::new(),
    };

    vec![edg_fe, clang_fe, gcc_fe]
}

/// Constructs all 11 built-in ISO C++ `(Frontend × Backend)` pipeline specifications.
///
/// # Returns
///
/// Returns built-in C++ [`CompilerSpec`] definitions (`edgxx-llvm`, `edgxx-gcc`, `edgxx-c-clang`,
/// `edgxx-c-gcc`, `edgxx-cp-clangxx`, `edgxx-cp-gxx`, `clangxx`, `gxx`, `edg-fe-cpp`,
/// `clang-fe-cpp`, `gcc-fe-cpp`).
fn builtin_cpp_specs() -> Vec<CompilerSpec> {
    let mut specs = edg_native_cpp_specs();
    specs.extend(edg_c_backend_cpp_specs());
    specs.extend(edg_cp_backend_cpp_specs());
    specs.extend(system_cpp_specs());
    specs.extend(frontend_only_cpp_specs());
    specs
}

/// Constructs native single-stage EDG C++20 pipelines (`edgxx-llvm` and `edgxx-gcc`).
///
/// # Returns
///
/// Returns `edgxx-llvm` and `edgxx-gcc` [`CompilerSpec`] entries.
fn edg_native_cpp_specs() -> Vec<CompilerSpec> {
    let profiles = matched_c_cxx_profiles();
    let edg_cxx_bins = vec![
        BinaryName::from_static("edg++"),
        BinaryName::from_static("cpfe"),
    ];

    let edgxx_llvm = CompilerSpec {
        id: CompilerId::from_static("edgxx-llvm"),
        name: CompilerDisplayName::from_static("EDG edg++ + Native LLVM Backend (--backend=llvm)"),
        language: LanguageId::cpp(),
        binaries: edg_cxx_bins.clone(),
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(edg_maintained_source(
            CompanionLayout::EdgLlvmBackend,
            &["edgcpp+llvm+gcc", "edgcpp+llvm"],
        )),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::Llvm,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: ExecutionMode::AheadOfTime {
            compile_template: tpl_vec(&[
                "--backend=llvm",
                "-std=c++20",
                "{profile_flags}",
                "{input}",
                "-o",
                "{output}",
            ]),
            object_compile_template: Some(tpl_vec(&[
                "--backend=llvm",
                "-std=c++20",
                "{profile_flags}",
                "-c",
                "{input}",
                "-o",
                "{output}",
            ])),
            run_template: tpl_vec(&["{program_args}"]),
        },
        profiles: profiles.clone(),
    };

    let edgxx_gcc = CompilerSpec {
        id: CompilerId::from_static("edgxx-gcc"),
        name: CompilerDisplayName::from_static(
            "EDG edg++ + Native GCC/libgccjit Backend (--backend=gcc)",
        ),
        language: LanguageId::cpp(),
        binaries: edg_cxx_bins,
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(edg_maintained_source(
            CompanionLayout::EdgGccBackend,
            &["edgcpp+llvm+gcc", "edgcpp+gcc"],
        )),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::Gcc,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: ExecutionMode::AheadOfTime {
            compile_template: tpl_vec(&[
                "--backend=gcc",
                "-std=c++20",
                "{profile_flags}",
                "{input}",
                "-o",
                "{output}",
            ]),
            object_compile_template: Some(tpl_vec(&[
                "--backend=gcc",
                "-std=c++20",
                "{profile_flags}",
                "-c",
                "{input}",
                "-o",
                "{output}",
            ])),
            run_template: tpl_vec(&["{program_args}"]),
        },
        profiles,
    };

    vec![edgxx_llvm, edgxx_gcc]
}

/// Constructs two-stage legacy `c_gen_be` (`.int.c`) C++ transpiler pipelines (`edgxx-c-clang` and `edgxx-c-gcc`).
///
/// # Returns
///
/// Returns `edgxx-c-clang` and `edgxx-c-gcc` [`CompilerSpec`] entries.
fn edg_c_backend_cpp_specs() -> Vec<CompilerSpec> {
    let profiles = matched_c_cxx_profiles();
    let edg_cxx_bins = vec![
        BinaryName::from_static("edg++"),
        BinaryName::from_static("cpfe"),
    ];
    let source = edg_maintained_source(
        CompanionLayout::EdgCBackend,
        &["edgcpp+llvm+gcc", "edgcpp+llvm", "edgcpp+gcc"],
    );
    let stage1 = tpl_vec(&[
        "--backend=c",
        "-std=c++20",
        "--gen_c_file_name={intermediate}",
        "{input}",
    ]);
    let stage2_exe = tpl_vec(&[
        "-x",
        "c",
        "{profile_flags}",
        "-w",
        "{intermediate}",
        "-o",
        "{output}",
    ]);
    let stage2_obj = tpl_vec(&[
        "-x",
        "c",
        "{profile_flags}",
        "-w",
        "-c",
        "{intermediate}",
        "-o",
        "{output}",
    ]);

    let edgxx_c_clang = CompilerSpec {
        id: CompilerId::from_static("edgxx-c-clang"),
        name: CompilerDisplayName::from_static("EDG Legacy c_gen_be (.int.c) + Clang++ Link"),
        language: LanguageId::cpp(),
        binaries: edg_cxx_bins.clone(),
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(source.clone()),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::TranspiledCLlvm,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: ExecutionMode::TranspiledAheadOfTime {
            stage1_template: stage1.clone(),
            intermediate_extension: "int.c".to_string(),
            downstream_binaries: vec![BinaryName::from_static("clang++")],
            downstream_version_exclude: None,
            stage2_compile_template: stage2_exe.clone(),
            stage2_object_template: Some(stage2_obj.clone()),
            run_template: tpl_vec(&["{program_args}"]),
        },
        profiles: profiles.clone(),
    };

    let edgxx_c_gcc = CompilerSpec {
        id: CompilerId::from_static("edgxx-c-gcc"),
        name: CompilerDisplayName::from_static("EDG Legacy c_gen_be (.int.c) + G++ Link"),
        language: LanguageId::cpp(),
        binaries: edg_cxx_bins,
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(source),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::TranspiledCGcc,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: ExecutionMode::TranspiledAheadOfTime {
            stage1_template: stage1,
            intermediate_extension: "int.c".to_string(),
            downstream_binaries: gnu_gxx_binaries(),
            downstream_version_exclude: Some("clang".to_string()),
            stage2_compile_template: stage2_exe,
            stage2_object_template: Some(stage2_obj),
            run_template: tpl_vec(&["{program_args}"]),
        },
        profiles,
    };

    vec![edgxx_c_clang, edgxx_c_gcc]
}

/// Constructs two-stage legacy `cp_gen_be` (`.int.cpp`) C++ transpiler pipelines (`edgxx-cp-clangxx` and `edgxx-cp-gxx`).
///
/// # Returns
///
/// Returns `edgxx-cp-clangxx` and `edgxx-cp-gxx` [`CompilerSpec`] entries.
fn edg_cp_backend_cpp_specs() -> Vec<CompilerSpec> {
    let profiles = matched_c_cxx_profiles();
    let source = edg_maintained_source(
        CompanionLayout::EdgCpBackend,
        &["edgcpp+llvm+gcc", "edgcpp+llvm", "edgcpp+gcc"],
    );
    let stage1 = tpl_vec(&["--c++20", "--gen_c_file_name={intermediate}", "{input}"]);
    let stage2_exe = tpl_vec(&[
        "-std=c++20",
        "-fsized-deallocation",
        "-Davailability(...)=",
        "-D__availability__(...)=",
        "-DATOMIC_VAR_INIT(x)=(x)",
        "{profile_flags}",
        "-w",
        "{intermediate}",
        "-o",
        "{output}",
    ]);
    let stage2_obj = tpl_vec(&[
        "-std=c++20",
        "-fsized-deallocation",
        "-Davailability(...)=",
        "-D__availability__(...)=",
        "-DATOMIC_VAR_INIT(x)=(x)",
        "{profile_flags}",
        "-w",
        "-c",
        "{intermediate}",
        "-o",
        "{output}",
    ]);

    let edgxx_cp_clangxx = CompilerSpec {
        id: CompilerId::from_static("edgxx-cp-clangxx"),
        name: CompilerDisplayName::from_static("EDG Legacy cp_gen_be (.int.cpp) + Clang++"),
        language: LanguageId::cpp(),
        binaries: vec![BinaryName::from_static("cpfe-cp")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(source.clone()),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::TranspiledCppLlvm,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: ExecutionMode::TranspiledAheadOfTime {
            stage1_template: stage1.clone(),
            intermediate_extension: "int.cpp".to_string(),
            downstream_binaries: vec![BinaryName::from_static("clang++")],
            downstream_version_exclude: None,
            stage2_compile_template: stage2_exe.clone(),
            stage2_object_template: Some(stage2_obj.clone()),
            run_template: tpl_vec(&["{program_args}"]),
        },
        profiles: profiles.clone(),
    };

    let edgxx_cp_gxx = CompilerSpec {
        id: CompilerId::from_static("edgxx-cp-gxx"),
        name: CompilerDisplayName::from_static("EDG Legacy cp_gen_be (.int.cpp) + G++"),
        language: LanguageId::cpp(),
        binaries: vec![BinaryName::from_static("cpfe-cp")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(source),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::TranspiledCppGcc,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: ExecutionMode::TranspiledAheadOfTime {
            stage1_template: stage1,
            intermediate_extension: "int.cpp".to_string(),
            downstream_binaries: gnu_gxx_binaries(),
            downstream_version_exclude: Some("clang".to_string()),
            stage2_compile_template: stage2_exe,
            stage2_object_template: Some(stage2_obj),
            run_template: tpl_vec(&["{program_args}"]),
        },
        profiles,
    };

    vec![edgxx_cp_clangxx, edgxx_cp_gxx]
}

/// Constructs native reference C++ compilers (`clangxx` and `gxx`).
///
/// # Returns
///
/// Returns `clangxx` and `gxx` [`CompilerSpec`] entries.
fn system_cpp_specs() -> Vec<CompilerSpec> {
    let profiles = matched_c_cxx_profiles();
    let cxx_aot = ExecutionMode::AheadOfTime {
        compile_template: tpl_vec(&["-std=c++20", "{profile_flags}", "{input}", "-o", "{output}"]),
        object_compile_template: Some(tpl_vec(&[
            "-std=c++20",
            "{profile_flags}",
            "-c",
            "{input}",
            "-o",
            "{output}",
        ])),
        run_template: tpl_vec(&["{program_args}"]),
    };

    let clangxx = CompilerSpec {
        id: CompilerId::from_static("clangxx"),
        name: CompilerDisplayName::from_static("Clang++ Native C++ Compiler (clang++)"),
        language: LanguageId::cpp(),
        binaries: vec![BinaryName::from_static("clang++")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Clang,
            BackendFamily::Llvm,
        )),
        phase_timing_flag: None,
        mode: cxx_aot.clone(),
        profiles: profiles.clone(),
    };

    let gxx = CompilerSpec {
        id: CompilerId::from_static("gxx"),
        name: CompilerDisplayName::from_static("GNU C++ Compiler (g++)"),
        language: LanguageId::cpp(),
        binaries: gnu_gxx_binaries(),
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: Some("clang".to_string()),
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Gcc,
            BackendFamily::Gcc,
        )),
        phase_timing_flag: None,
        mode: cxx_aot,
        profiles,
    };

    vec![clangxx, gxx]
}

/// Constructs C++ frontend-only syntax/semantic check pipelines (`edg-fe-cpp`, `clang-fe-cpp`, `gcc-fe-cpp`).
///
/// # Returns
///
/// Returns 3 C++ [`CompilerSpec`] entries.
fn frontend_only_cpp_specs() -> Vec<CompilerSpec> {
    let cxx_fe_mode = ExecutionMode::FrontendOnly {
        check_template: tpl_vec(&["-std=c++20", "-fsyntax-only", "{input}"]),
    };

    let edg_fe = CompilerSpec {
        id: CompilerId::from_static("edg-fe-cpp"),
        name: CompilerDisplayName::from_static("EDG edg++ C++ Front-End Only (-fsyntax-only)"),
        language: LanguageId::cpp(),
        binaries: vec![
            BinaryName::from_static("edg++"),
            BinaryName::from_static("cpfe"),
        ],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBannerWithProvenanceFallback,
        source: Some(edg_maintained_source(
            CompanionLayout::EdgCBackend,
            &["edgcpp+llvm+gcc", "edgcpp+llvm", "edgcpp+gcc"],
        )),
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Edg,
            BackendFamily::FrontendOnly,
        )),
        phase_timing_flag: Some(CommandArg::from_static("--timing")),
        mode: cxx_fe_mode.clone(),
        profiles: BTreeMap::new(),
    };

    let clang_fe = CompilerSpec {
        id: CompilerId::from_static("clang-fe-cpp"),
        name: CompilerDisplayName::from_static("Clang++ C++ Front-End Only (-fsyntax-only)"),
        language: LanguageId::cpp(),
        binaries: vec![BinaryName::from_static("clang++")],
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: None,
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Clang,
            BackendFamily::FrontendOnly,
        )),
        phase_timing_flag: None,
        mode: cxx_fe_mode.clone(),
        profiles: BTreeMap::new(),
    };

    let gcc_fe = CompilerSpec {
        id: CompilerId::from_static("gcc-fe-cpp"),
        name: CompilerDisplayName::from_static("G++ C++ Front-End Only (-fsyntax-only)"),
        language: LanguageId::cpp(),
        binaries: gnu_gxx_binaries(),
        version_args: static_args(&["--version"]),
        version_match: None,
        version_exclude: Some("clang".to_string()),
        version_strategy: VersionProbeStrategy::CliBanner,
        source: None,
        taxonomy: Some(PipelineTaxonomy::new(
            CompilerFrontend::Gcc,
            BackendFamily::FrontendOnly,
        )),
        phase_timing_flag: None,
        mode: cxx_fe_mode,
        profiles: BTreeMap::new(),
    };

    vec![edg_fe, clang_fe, gcc_fe]
}
