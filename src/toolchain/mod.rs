//! Two-tier maintained toolchain resolution (`../<repo>` `WiP` -> GitHub latest tagged release).
//!
//! Coordinates Tier-1 local sibling repository inspection ([`crate::toolchain::sibling`]) and Tier-2 pre-built
//! GitHub Release binary downloading, SHA-256 verification, and caching ([`crate::toolchain::github`]) without
//! ever compiling fallback compilers from source.

/// GitHub Release discovery, binary archive downloading, checksum verification, and `.cbench-toolchain.json` caching.
pub mod github;
/// Environment variable lookup, HTTPS release client traits, and path-safe archive extractors.
pub mod http;
/// Pure-Rust FIPS 180-4 SHA-256 implementation and `.sha256` / `SHA256SUMS.txt` parser.
pub mod sha256;
/// Local sibling `WiP` Cargo workspace resolver (`../rook`, `../coblang`, `../olang`).
pub mod sibling;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::io::FileSystem;
use crate::platform::PlatformInfo;
use crate::process::{ProcessRunner, SystemProbe};
pub use crate::toolchain::github::ReleaseStability;
use crate::toolchain::github::{GithubReleaseRequest, resolve_github_latest_release};
use crate::toolchain::http::{
    ArchiveExtractor, CurlReleaseHttpClient, EnvLookup, MemoizingReleaseHttpClient, OsEnvLookup,
    ProcessArchiveExtractor, ReleaseHttpClient,
};
use crate::toolchain::sibling::{SiblingProbeOutcome, probe_sibling_wip};
use crate::types::{
    BinaryName, CacheRefreshPolicy, ChecksumPolicy, CommandArg, CompilerId, CompilerOriginKind,
    DetectedVersion, EnvVarName, EnvVarValue, GitWorktreeState, GithubRepoSlug, LanguageId,
    NetworkPolicy, OptimizationProfile, ReleaseAssetName, ReleaseAssetPrefix, ReleaseTag,
    ResolutionPolicy, SiblingBuildSystem, SiblingDirName, TargetBuildProfilePreference,
};

/// Companion runtime, backend capability, or standard-library layout required alongside a compiler binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompanionLayout {
    /// Self-contained compiler driver binary (`rook`, `rook-jit`).
    #[default]
    StandaloneBinary,
    /// Requires `libcoblang_rt.*` and injects `-L <rt_dir>` + `COB_LIBRARY_PATH` + OS shared-lib path (`coblang`).
    CoblangRuntimeLib,
    /// Requires `libolang_rt.a` and relocatable `stdlib/stdlib.ml` or `share/olang/stdlib/stdlib.ml` (`olang`).
    OlangToolchainTree,
    /// Requires `cpfe --dump_configuration` to advertise `#define BACK_END_IS_LLVM_GEN_BE 1`.
    EdgLlvmBackend,
    /// Requires `#define BACK_END_IS_GCC_GEN_BE 1`, `libedg_gcc_eh_rt.a`, and loadable `libgccjit` (`EDG_LIBGCCJIT_PATH`).
    EdgGccBackend,
    /// Requires `cpfe --dump_configuration` to advertise `#define BACK_END_IS_C_GEN_BE 1`.
    EdgCBackend,
    /// Requires `cpfe-cp --dump_configuration` (`#define BACK_END_IS_CP_GEN_BE 1`) and injects host C++ `--sys_include <dir>` search paths.
    EdgCpBackend,
}

/// Bundled OS/mock boundary references used when validating [`CompanionLayout`] requirements.
#[derive(Debug, Clone, Copy)]
pub struct CompanionCheckContext<'a> {
    /// Filesystem implementation.
    pub fs: &'a dyn FileSystem,
    /// Executable locator and `--dump_configuration` / `-v` probe implementation.
    pub probe: &'a dyn SystemProbe,
    /// Environment variable lookup (`EDG_LIBGCCJIT_PATH`, etc.).
    pub env: &'a dyn EnvLookup,
    /// Target OS and CPU architecture descriptor.
    pub platform: &'a PlatformInfo,
}

/// Declarative source coordinates for a maintained compiler resolved via `../<dir>` or GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintainedSourceSpec {
    /// Primary sibling directory name probed under `..` (e.g., `"rook"` -> `../rook`).
    pub sibling_dir: SiblingDirName,
    /// Additional sibling directory aliases probed under `..` (e.g., `"edgcpp-compiler"`).
    #[serde(default)]
    pub sibling_dir_aliases: Vec<SiblingDirName>,
    /// Upstream GitHub `owner/repo` hosting tagged binary releases (e.g., `"SamuelMarks/rook"`).
    pub github_repo: GithubRepoSlug,
    /// Build-tree convention probed in local sibling checkouts (`CargoWorkspace` or `EdgCmake`).
    #[serde(default)]
    pub build_system: SiblingBuildSystem,
    /// Optional ordered filename prefixes selecting among multi-flavor release archives (e.g., `"edgcpp+llvm+gcc"`).
    #[serde(default)]
    pub asset_prefixes: Vec<ReleaseAssetPrefix>,
    /// Required companion runtime/stdlib/backend layout.
    #[serde(default)]
    pub companion_layout: CompanionLayout,
    /// Guard flag rejecting forbidden `build_from_source = true` configurations in `bench.toml`.
    #[serde(default, skip_serializing)]
    pub build_from_source: bool,
    /// Guard field rejecting forbidden source `tarball_url` configurations in `bench.toml`.
    #[serde(default, skip_serializing)]
    pub tarball_url: Option<String>,
    /// Guard field rejecting forbidden source `zipball_url` configurations in `bench.toml`.
    #[serde(default, skip_serializing)]
    pub zipball_url: Option<String>,
    /// Guard field rejecting forbidden source `build_command` configurations in `bench.toml`.
    #[serde(default, skip_serializing)]
    pub build_command: Option<Vec<String>>,
}

impl MaintainedSourceSpec {
    /// Constructs a validated binary-only [`MaintainedSourceSpec`].
    ///
    /// # Arguments
    ///
    /// * `sibling_dir` - Primary sibling directory name probed under `..`.
    /// * `github_repo` - Upstream GitHub `owner/repo` hosting pre-built binary releases.
    /// * `companion_layout` - Required companion runtime/stdlib layout.
    ///
    /// # Returns
    ///
    /// Returns a [`MaintainedSourceSpec`] with source compilation strictly disabled.
    #[must_use]
    pub const fn new(
        sibling_dir: SiblingDirName,
        github_repo: GithubRepoSlug,
        companion_layout: CompanionLayout,
    ) -> Self {
        Self {
            sibling_dir,
            sibling_dir_aliases: Vec::new(),
            github_repo,
            build_system: SiblingBuildSystem::CargoWorkspace,
            asset_prefixes: Vec::new(),
            companion_layout,
            build_from_source: false,
            tarball_url: None,
            zipball_url: None,
            build_command: None,
        }
    }

    /// Appends an alternate sibling directory alias searched alongside `sibling_dir`.
    ///
    /// # Arguments
    ///
    /// * `alias` - Alternate repository directory name under `sibling_roots`.
    ///
    /// # Returns
    ///
    /// Returns the updated [`MaintainedSourceSpec`].
    #[must_use]
    pub fn with_sibling_alias(mut self, alias: SiblingDirName) -> Self {
        self.sibling_dir_aliases.push(alias);
        self
    }

    /// Sets the [`SiblingBuildSystem`] (`CargoWorkspace` or `EdgCmake`) on `self`.
    ///
    /// # Arguments
    ///
    /// * `build_system` - Sibling build-tree layout convention.
    ///
    /// # Returns
    ///
    /// Returns the updated [`MaintainedSourceSpec`].
    #[must_use]
    pub const fn with_build_system(mut self, build_system: SiblingBuildSystem) -> Self {
        self.build_system = build_system;
        self
    }

    /// Sets ordered [`ReleaseAssetPrefix`] flavor preferences for GitHub Release selection.
    ///
    /// # Arguments
    ///
    /// * `prefixes` - Ordered release archive flavor prefixes (e.g., `["edgcpp+llvm+gcc", "edgcpp+llvm"]`).
    ///
    /// # Returns
    ///
    /// Returns the updated [`MaintainedSourceSpec`].
    #[must_use]
    pub fn with_asset_prefixes(mut self, prefixes: Vec<ReleaseAssetPrefix>) -> Self {
        self.asset_prefixes = prefixes;
        self
    }

    /// Rejects any configuration attempting to fetch source tarballs or run source build commands.
    ///
    /// # Arguments
    ///
    /// * `compiler_id` - Compiler identifier reported on failure.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` when only pre-built binary assets are configured.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::SourceCompilationForbidden`] if source tarballs or build commands are set.
    pub fn validate_binary_only(&self, compiler_id: &CompilerId) -> crate::Result<()> {
        if self.build_from_source
            || self.tarball_url.is_some()
            || self.zipball_url.is_some()
            || self.build_command.is_some()
        {
            return Err(crate::Error::SourceCompilationForbidden {
                compiler_id: compiler_id.to_string(),
                reason: "only pre-built sibling binaries or GitHub Release binary assets are permitted; build_from_source, build_command, tarball_url, and zipball_url are forbidden".to_string(),
            });
        }
        Ok(())
    }
}

/// Provenance record describing where an installed compiler executable was resolved from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "origin_kind", rename_all = "snake_case")]
pub enum CompilerSourceOrigin {
    /// Located on `PATH` or in standard OS installation directories.
    #[default]
    SystemPath,
    /// Located in a local sibling work-in-progress repository (`../rook`, `../coblang`, `../olang`).
    SiblingWip {
        /// Sibling repository root directory.
        repo_dir: PathBuf,
        /// Matched Cargo profile subdirectory (`"release"`, `"debug"`, `"<triple>/release"`).
        profile_dir: String,
        /// Tagged vs untagged `.git/HEAD` state.
        worktree_state: GitWorktreeState,
    },
    /// Downloaded (or loaded from cache) from a pre-built GitHub Release archive.
    GithubRelease {
        /// GitHub `owner/repo` coordinate.
        repo: GithubRepoSlug,
        /// Release tag (`v0.1.0`, etc.).
        tag: ReleaseTag,
        /// Archive filename unpacked into `cache_dir`.
        asset_name: ReleaseAssetName,
        /// Local cache directory holding the unpacked release.
        cache_dir: PathBuf,
    },
}

impl CompilerSourceOrigin {
    /// Returns the concise [`CompilerOriginKind`] discriminator.
    ///
    /// # Returns
    ///
    /// Returns [`CompilerOriginKind::SystemPath`], [`CompilerOriginKind::SiblingWip`], or [`CompilerOriginKind::GithubRelease`].
    #[must_use]
    pub const fn kind(&self) -> CompilerOriginKind {
        match self {
            Self::SystemPath => CompilerOriginKind::SystemPath,
            Self::SiblingWip { .. } => CompilerOriginKind::SiblingWip,
            Self::GithubRelease { .. } => CompilerOriginKind::GithubRelease,
        }
    }

    /// Formats a concise human-readable provenance summary for Markdown and inventory reports.
    ///
    /// # Returns
    ///
    /// Returns e.g. `"system-path"`, `"sibling-wip (../rook, debug, untagged)"`, or `"github-release (SamuelMarks/rook@v0.1.0)"`.
    #[must_use]
    pub fn summary_label(&self) -> String {
        match self {
            Self::SystemPath => "system-path".to_string(),
            Self::SiblingWip {
                repo_dir,
                profile_dir,
                worktree_state,
            } => {
                let state_str = match worktree_state {
                    GitWorktreeState::UntaggedWip => "untagged".to_string(),
                    GitWorktreeState::TaggedHead(tag) => tag.to_string(),
                };
                format!(
                    "sibling-wip ({}, {profile_dir}, {state_str})",
                    repo_dir.display()
                )
            }
            Self::GithubRelease { repo, tag, .. } => {
                format!("github-release ({repo}@{tag})")
            }
        }
    }
}

/// Complete resolved compiler binary, provenance banner, origin, and companion flags/env.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedToolchain {
    /// Resolved executable path on disk.
    pub executable: PathBuf,
    /// Provenance-derived single-line version banner (used when `--version` is unavailable or supplemented).
    pub provenance_version: DetectedVersion,
    /// Tier from which this compiler was resolved.
    pub origin: CompilerSourceOrigin,
    /// Additional flags prepended during compilation (e.g., `-L <rt_lib_dir>` for `coblang`).
    pub extra_compile_args: Vec<CommandArg>,
    /// Additional environment variables injected during compilation and execution.
    pub extra_env: BTreeMap<EnvVarName, EnvVarValue>,
}

/// User- and manifest-configurable policies governing two-tier compiler discovery and caching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryConfig {
    /// Ordered parent directories searched for `<root>/<sibling_dir>` (e.g., `[".."]`).
    pub sibling_roots: Vec<PathBuf>,
    /// Optional explicit toolchain download cache directory override.
    pub cache_dir: Option<PathBuf>,
    /// Tier resolution order (`SiblingFirstThenGithub`, `SiblingOnly`, `GithubReleaseOnly`, `SystemPathOnly`).
    pub resolution_policy: ResolutionPolicy,
    /// Online vs offline cache behavior for Tier-2 GitHub Release lookups.
    pub network_policy: NetworkPolicy,
    /// Reuse vs force-refresh behavior for cached GitHub Releases.
    pub cache_refresh: CacheRefreshPolicy,
    /// Cryptographic SHA-256 verification policy for downloaded archives.
    pub checksum_policy: ChecksumPolicy,
    /// Cargo `release` vs `debug` preference when inspecting sibling `target/` directories.
    pub profile_preference: TargetBuildProfilePreference,
}

impl Default for DiscoveryConfig {
    /// Defaults to `[".."]` sibling root, `SiblingFirstThenGithub`, `AllowNetwork`, `CheckLatest`, `VerifyWhenPublished`, and `ReleasePreferred`.
    ///
    /// # Returns
    ///
    /// Returns the default [`DiscoveryConfig`].
    fn default() -> Self {
        Self {
            sibling_roots: vec![PathBuf::from("..")],
            cache_dir: None,
            resolution_policy: ResolutionPolicy::SiblingFirstThenGithub,
            network_policy: NetworkPolicy::AllowNetwork,
            cache_refresh: CacheRefreshPolicy::CheckLatest,
            checksum_policy: ChecksumPolicy::VerifyWhenPublished,
            profile_preference: TargetBuildProfilePreference::ReleasePreferred,
        }
    }
}

impl DiscoveryConfig {
    /// Computes ordered deduplicated sibling search roots from an optional explicit root, manifest path, and `cwd`.
    ///
    /// # Arguments
    ///
    /// * `explicit_root` - Highest-priority `--sibling-root` or `suite.sibling_root` directory.
    /// * `manifest_path` - Optional `bench.toml` path whose parent's `..` is searched next.
    /// * `cwd` - Current working directory whose `..` is searched as fallback.
    ///
    /// # Returns
    ///
    /// Returns deduplicated candidate parent directories.
    #[must_use]
    pub fn build_sibling_roots(
        explicit_root: Option<&Path>,
        manifest_path: Option<&Path>,
        cwd: Option<&Path>,
    ) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Some(exp) = explicit_root {
            push_unique_path(&mut roots, exp.to_path_buf());
        }
        if let Some(mp) = manifest_path
            && let Some(proj_dir) = mp.parent().filter(|p| !p.as_os_str().is_empty())
        {
            let parent = proj_dir
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map_or_else(|| proj_dir.join(".."), Path::to_path_buf);
            push_unique_path(&mut roots, parent);
        }
        if let Some(work_dir) = cwd {
            let parent = work_dir
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map_or_else(|| work_dir.join(".."), Path::to_path_buf);
            push_unique_path(&mut roots, parent);
        }
        if roots.is_empty() {
            roots.push(PathBuf::from(".."));
        }
        roots
    }

    /// Updates `profile_preference` to match `profile`.
    ///
    /// # Arguments
    ///
    /// * `profile` - Active [`OptimizationProfile`].
    ///
    /// # Returns
    ///
    /// Returns the updated [`DiscoveryConfig`].
    #[must_use]
    pub const fn with_optimization_profile(mut self, profile: OptimizationProfile) -> Self {
        self.profile_preference = TargetBuildProfilePreference::for_optimization_profile(profile);
        self
    }

    /// Resolves the effective toolchain cache directory using `self.cache_dir`, `env`, and `platform`.
    ///
    /// # Arguments
    ///
    /// * `env` - Environment lookup implementation.
    /// * `platform` - Target platform descriptor.
    /// * `fallback_temp` - Fallback temporary directory path.
    ///
    /// # Returns
    ///
    /// Returns the resolved cache root [`PathBuf`].
    #[must_use]
    pub fn effective_cache_dir(
        &self,
        env: &dyn EnvLookup,
        platform: &PlatformInfo,
        fallback_temp: &Path,
    ) -> PathBuf {
        if let Some(explicit) = &self.cache_dir {
            return explicit.clone();
        }
        let cbench_env = env.get_env("CBENCH_CACHE_DIR");
        let xdg_env = env.get_env("XDG_CACHE_HOME");
        let home_env = env.get_env("HOME");
        let app_data_env = env.get_env("LOCALAPPDATA");
        platform.resolve_default_cache_dir(
            cbench_env.as_deref(),
            xdg_env.as_deref(),
            home_env.as_deref(),
            app_data_env.as_deref(),
            fallback_temp,
        )
    }
}

/// Appends `candidate` to `list` if not already present.
///
/// # Arguments
///
/// * `list` - Mutable accumulator of unique paths.
/// * `candidate` - Path to insert if absent.
fn push_unique_path(list: &mut Vec<PathBuf>, candidate: PathBuf) {
    if !list.contains(&candidate) {
        list.push(candidate);
    }
}

/// Bundle of trait references required for full two-tier (`SiblingWip` -> `SystemPath` -> `GithubRelease`) resolution.
#[derive(Debug)]
pub struct ResolverContext<'a> {
    /// Discovery policy and search root configuration.
    pub discovery: &'a DiscoveryConfig,
    /// Filesystem implementation.
    pub fs: &'a dyn FileSystem,
    /// `PATH` and `--version` probe implementation.
    pub probe: &'a dyn SystemProbe,
    /// HTTPS client for GitHub Releases API and binary downloads.
    pub http: &'a dyn ReleaseHttpClient,
    /// Safe archive extractor for `.tar.gz` and `.zip` assets.
    pub extractor: &'a dyn ArchiveExtractor,
    /// Environment variable lookup (`GITHUB_TOKEN`, `CBENCH_CACHE_DIR`, etc.).
    pub env: &'a dyn EnvLookup,
    /// Target OS and CPU architecture descriptor.
    pub platform: &'a PlatformInfo,
}

impl<'a> ResolverContext<'a> {
    /// Constructs a [`ResolverContext`] from explicit trait dependencies.
    ///
    /// # Arguments
    ///
    /// * `discovery` - Discovery policy configuration.
    /// * `fs` - Filesystem implementation.
    /// * `probe` - System executable/version probe.
    /// * `http` - GitHub Releases HTTP client.
    /// * `extractor` - Archive extractor.
    /// * `env` - Environment lookup.
    /// * `platform` - Target platform descriptor.
    ///
    /// # Returns
    ///
    /// Returns a configured [`ResolverContext`].
    #[must_use]
    pub const fn new(
        discovery: &'a DiscoveryConfig,
        fs: &'a dyn FileSystem,
        probe: &'a dyn SystemProbe,
        http: &'a dyn ReleaseHttpClient,
        extractor: &'a dyn ArchiveExtractor,
        env: &'a dyn EnvLookup,
        platform: &'a PlatformInfo,
    ) -> Self {
        Self {
            discovery,
            fs,
            probe,
            http,
            extractor,
            env,
            platform,
        }
    }
}

/// Convenience helper invoking `callback` with production `CurlReleaseHttpClient`, `ProcessArchiveExtractor`, and `OsEnvLookup`.
///
/// # Arguments
///
/// * `discovery` - Discovery policy configuration.
/// * `fs` - Filesystem implementation.
/// * `runner` - Subprocess runner implementation.
/// * `probe` - System probe implementation.
/// * `platform` - Target platform descriptor.
/// * `callback` - Closure executed with the assembled [`ResolverContext`].
///
/// # Returns
///
/// Returns the value produced by `callback`.
pub fn with_process_backed_resolver<R, F>(
    discovery: &DiscoveryConfig,
    fs: &dyn FileSystem,
    runner: &dyn ProcessRunner,
    probe: &dyn SystemProbe,
    platform: &PlatformInfo,
    callback: F,
) -> R
where
    F: FnOnce(&ResolverContext<'_>) -> R,
{
    let env = OsEnvLookup::new();
    let curl_http = CurlReleaseHttpClient::new(runner, &env, platform);
    let http = MemoizingReleaseHttpClient::new(&curl_http);
    let extractor = ProcessArchiveExtractor::new(fs, runner);
    let ctx = ResolverContext::new(discovery, fs, probe, &http, &extractor, &env, platform);
    callback(&ctx)
}

/// Resolves a maintained compiler according to `ctx.discovery.resolution_policy`:
/// Tier 1 (`../<sibling_dir>` `WiP`) -> System `PATH` -> Tier 2 (GitHub latest tagged release binary).
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier.
/// * `language` - Language handled by this compiler.
/// * `binaries` - Candidate executable names.
/// * `source` - Maintained sibling and GitHub repository coordinates.
/// * `ctx` - Injected [`ResolverContext`] dependencies.
///
/// # Returns
///
/// Returns `Ok(ResolvedToolchain)` when any permitted tier succeeds, or `Err(diagnostic_reason)` summarizing every attempted tier.
///
/// # Errors
///
/// Returns a human-readable `String` diagnostic when all permitted resolution tiers miss.
pub fn resolve_maintained_toolchain(
    compiler_id: &CompilerId,
    language: &LanguageId,
    binaries: &[BinaryName],
    source: &MaintainedSourceSpec,
    ctx: &ResolverContext<'_>,
) -> Result<ResolvedToolchain, String> {
    let policy = ctx.discovery.resolution_policy;
    let mut tier_notes: Vec<String> = Vec::new();

    let companion_ctx = CompanionCheckContext {
        fs: ctx.fs,
        probe: ctx.probe,
        env: ctx.env,
        platform: ctx.platform,
    };

    if matches!(
        policy,
        ResolutionPolicy::SiblingFirstThenGithub | ResolutionPolicy::SiblingOnly
    ) {
        match probe_sibling_wip(
            compiler_id,
            binaries,
            source,
            &ctx.discovery.sibling_roots,
            ctx.discovery.profile_preference,
            companion_ctx,
        ) {
            SiblingProbeOutcome::Found(hit) => return Ok(*hit),
            SiblingProbeOutcome::Missed { reason } => {
                tier_notes.push(format!(
                    "tier-1 sibling '../{}': {reason}",
                    source.sibling_dir
                ));
            }
        }
        if policy == ResolutionPolicy::SiblingOnly {
            return Err(tier_notes.join("; "));
        }
    }

    if matches!(
        policy,
        ResolutionPolicy::SiblingFirstThenGithub | ResolutionPolicy::SystemPathOnly
    ) {
        match probe_maintained_on_system_path(
            compiler_id,
            language,
            binaries,
            source.companion_layout,
            companion_ctx,
        ) {
            Ok(hit) => return Ok(hit),
            Err(path_msg) => tier_notes.push(path_msg),
        }
        if policy == ResolutionPolicy::SystemPathOnly {
            return Err(tier_notes.join("; "));
        }
    }

    let fallback_tmp = PathBuf::from("/tmp");
    let cache_root = ctx
        .discovery
        .effective_cache_dir(ctx.env, ctx.platform, &fallback_tmp);
    let gh_req = GithubReleaseRequest {
        compiler_id,
        binaries,
        source,
        cache_root: &cache_root,
        network_policy: ctx.discovery.network_policy,
        cache_refresh: ctx.discovery.cache_refresh,
        checksum_policy: ctx.discovery.checksum_policy,
        fs: ctx.fs,
        probe: ctx.probe,
        env: ctx.env,
        http: ctx.http,
        extractor: ctx.extractor,
        platform: ctx.platform,
    };
    match resolve_github_latest_release(&gh_req) {
        Ok(resolved) => Ok(resolved),
        Err(err) => {
            tier_notes.push(format!("tier-2 github '{}': {err}", source.github_repo));
            Err(tier_notes.join("; "))
        }
    }
}

/// Probes `PATH` and standard OS installation directories for a maintained compiler and its companion layout.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier reported on failure.
/// * `language` - Language identifier selecting OS search directories.
/// * `binaries` - Candidate executable names.
/// * `layout` - Companion runtime or backend macro requirement.
/// * `ctx` - Bundled filesystem, probe, environment, and platform references.
///
/// # Returns
///
/// Returns `Ok(ResolvedToolchain)` with [`CompilerSourceOrigin::SystemPath`] on hit, or `Err(path_msg)` on miss.
fn probe_maintained_on_system_path(
    compiler_id: &CompilerId,
    language: &LanguageId,
    binaries: &[BinaryName],
    layout: CompanionLayout,
    ctx: CompanionCheckContext<'_>,
) -> Result<ResolvedToolchain, String> {
    let extra_dirs = ctx.platform.standard_search_dirs(language);
    let mut path_miss_detail: Option<String> = None;
    for candidate in binaries {
        if let Some(exe_path) = ctx
            .probe
            .find_executable(candidate, &extra_dirs, ctx.platform)
        {
            let install_root = exe_path
                .parent()
                .and_then(Path::parent)
                .unwrap_or_else(|| Path::new("."));
            match resolve_companion_artifacts(compiler_id, layout, &exe_path, install_root, ctx) {
                Ok((extra_compile_args, extra_env)) => {
                    let fallback_ver = DetectedVersion::from_sanitized(candidate.as_str());
                    return Ok(ResolvedToolchain {
                        executable: exe_path,
                        provenance_version: fallback_ver,
                        origin: CompilerSourceOrigin::SystemPath,
                        extra_compile_args,
                        extra_env,
                    });
                }
                Err(reason) => {
                    path_miss_detail = Some(reason);
                }
            }
        }
    }
    Err(path_miss_detail.map_or_else(
        || format!("system PATH {binaries:?}: not found"),
        |detail| format!("system PATH {binaries:?}: {detail}"),
    ))
}

/// Validates companion runtime/stdlib/backend files for `layout` and builds required compiler flags and env vars.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier for diagnostics.
/// * `layout` - Companion layout requirement (`StandaloneBinary`, `CoblangRuntimeLib`, `OlangToolchainTree`, `Edg*`).
/// * `executable` - Resolved compiler binary path.
/// * `install_root` - Sibling repo root or extracted release root directory.
/// * `ctx` - Bundled filesystem, probe, environment, and platform references.
///
/// # Returns
///
/// Returns `Ok((extra_compile_args, extra_env))` when all required companion capabilities and files are present.
///
/// # Errors
///
/// Returns a descriptive `String` reason if required runtime libraries, `stdlib` sources, or backend macros are missing.
pub fn resolve_companion_artifacts(
    compiler_id: &CompilerId,
    layout: CompanionLayout,
    executable: &Path,
    install_root: &Path,
    ctx: CompanionCheckContext<'_>,
) -> Result<(Vec<CommandArg>, BTreeMap<EnvVarName, EnvVarValue>), String> {
    match layout {
        CompanionLayout::StandaloneBinary => Ok((Vec::new(), BTreeMap::new())),
        CompanionLayout::CoblangRuntimeLib => {
            resolve_coblang_runtime(compiler_id, executable, install_root, ctx)
        }
        CompanionLayout::OlangToolchainTree => {
            verify_olang_tree(compiler_id, executable, install_root, ctx.fs)
        }
        CompanionLayout::EdgLlvmBackend => {
            verify_edg_dump_macro(
                compiler_id,
                executable,
                "#define BACK_END_IS_LLVM_GEN_BE 1",
                ctx.probe,
            )?;
            Ok((Vec::new(), BTreeMap::new()))
        }
        CompanionLayout::EdgCBackend => {
            verify_edg_dump_macro(
                compiler_id,
                executable,
                "#define BACK_END_IS_C_GEN_BE 1",
                ctx.probe,
            )?;
            Ok((Vec::new(), BTreeMap::new()))
        }
        CompanionLayout::EdgGccBackend => {
            verify_edg_dump_macro(
                compiler_id,
                executable,
                "#define BACK_END_IS_GCC_GEN_BE 1",
                ctx.probe,
            )?;
            resolve_edg_gcc_companion(compiler_id, executable, install_root, ctx)
        }
        CompanionLayout::EdgCpBackend => {
            verify_edg_dump_macro(
                compiler_id,
                executable,
                "#define BACK_END_IS_CP_GEN_BE 1",
                ctx.probe,
            )?;
            Ok((
                discover_edg_cp_sys_includes(compiler_id, executable, install_root, ctx),
                BTreeMap::new(),
            ))
        }
    }
}

/// Verifies that `cpfe --dump_configuration` contains `expected_macro_line`.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier for diagnostics.
/// * `executable` - Resolved `cpfe` binary path.
/// * `expected_macro_line` - Exact `#define BACK_END_IS_* 1` line expected.
/// * `probe` - System probe executing `--dump_configuration`.
///
/// # Returns
///
/// Returns `Ok(())` when `expected_macro_line` is present.
///
/// # Errors
///
/// Returns a descriptive `String` reason when `--dump_configuration` fails or lacks `expected_macro_line`.
fn verify_edg_dump_macro(
    compiler_id: &CompilerId,
    executable: &Path,
    expected_macro_line: &str,
    probe: &dyn SystemProbe,
) -> Result<(), String> {
    let dump_args = [CommandArg::from_static("--dump_configuration")];
    let dump_text = probe.probe_version(executable, &dump_args).map_err(|err| {
        format!(
            "failed probing '--dump_configuration' on '{}': {err}",
            executable.display()
        )
    })?;
    if dump_text
        .lines()
        .any(|line| line.trim() == expected_macro_line)
    {
        Ok(())
    } else {
        Err(format!(
            "EDG binary '{}' for '{compiler_id}' does not enable '{expected_macro_line}'",
            executable.display()
        ))
    }
}

/// Verifies `libedg_gcc_eh_rt.a` and resolves `EDG_LIBGCCJIT_PATH` for `cpfe --backend=gcc`.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier for diagnostics.
/// * `executable` - Resolved `cpfe` executable path.
/// * `install_root` - Sibling repo root or unpacked release directory.
/// * `ctx` - Bundled filesystem, probe, environment, and platform references.
///
/// # Returns
///
/// Returns `Ok((Vec::new(), extra_env))` containing `EDG_LIBGCCJIT_PATH`.
///
/// # Errors
///
/// Returns a descriptive `String` if `libedg_gcc_eh_rt.a` or `libgccjit` cannot be located.
fn resolve_edg_gcc_companion(
    compiler_id: &CompilerId,
    executable: &Path,
    install_root: &Path,
    ctx: CompanionCheckContext<'_>,
) -> Result<(Vec<CommandArg>, BTreeMap<EnvVarName, EnvVarValue>), String> {
    let mut eh_rt_candidates = Vec::with_capacity(5);
    if let Some(exe_dir) = executable.parent() {
        eh_rt_candidates.push(exe_dir.join("libedg_gcc_eh_rt.a"));
        if let Some(build_dir) = exe_dir.parent() {
            eh_rt_candidates.push(build_dir.join("lib").join("libedg_gcc_eh_rt.a"));
            eh_rt_candidates.push(build_dir.join("lib_src").join("libedg_gcc_eh_rt.a"));
        }
    }
    eh_rt_candidates.push(install_root.join("lib").join("libedg_gcc_eh_rt.a"));
    eh_rt_candidates.push(install_root.join("lib_src").join("libedg_gcc_eh_rt.a"));

    if !eh_rt_candidates.iter().any(|p| ctx.fs.exists(p)) {
        return Err(format!(
            "missing companion EH runtime 'libedg_gcc_eh_rt.a' for '{compiler_id}' under '{}'",
            install_root.display()
        ));
    }

    let libgccjit_path = locate_libgccjit_library(executable, ctx).ok_or_else(|| {
        format!(
            "missing shared library 'libgccjit' for '{compiler_id}' (set EDG_LIBGCCJIT_PATH or install libgccjit)"
        )
    })?;

    let mut extra_env = BTreeMap::new();
    extra_env.insert(
        EnvVarName::from_static("EDG_LIBGCCJIT_PATH"),
        EnvVarValue::from_sanitized(libgccjit_path.to_string_lossy()),
    );
    Ok((Vec::new(), extra_env))
}

/// Searches `EDG_LIBGCCJIT_PATH`, `<exe_dir>`, and standard OS directories for `libgccjit`.
///
/// # Arguments
///
/// * `executable` - Resolved `cpfe` binary path.
/// * `ctx` - Bundled filesystem, environment, and platform references.
///
/// # Returns
///
/// Returns `Some(PathBuf)` pointing to the `libgccjit` shared library when found.
fn locate_libgccjit_library(executable: &Path, ctx: CompanionCheckContext<'_>) -> Option<PathBuf> {
    if let Some(raw_env) = ctx.env.get_env("EDG_LIBGCCJIT_PATH") {
        let trimmed = raw_env.trim();
        if !trimmed.is_empty() {
            let explicit = PathBuf::from(trimmed);
            if ctx.fs.exists(&explicit) {
                return Some(explicit);
            }
        }
    }

    let mut candidates = Vec::with_capacity(14);
    if let Some(exe_dir) = executable.parent() {
        candidates.push(exe_dir.join("libgccjit-0.dll"));
        candidates.push(exe_dir.join("libgccjit.0.dylib"));
        candidates.push(exe_dir.join("libgccjit.so.0"));
    }
    candidates.extend([
        PathBuf::from("/opt/homebrew/opt/libgccjit/lib/gcc/current/libgccjit.0.dylib"),
        PathBuf::from("/opt/homebrew/opt/gcc/lib/gcc/current/libgccjit.0.dylib"),
        PathBuf::from("/usr/local/opt/libgccjit/lib/gcc/current/libgccjit.0.dylib"),
        PathBuf::from("/usr/lib/x86_64-linux-gnu/libgccjit.so.0"),
        PathBuf::from("/usr/lib/aarch64-linux-gnu/libgccjit.so.0"),
        PathBuf::from("/usr/lib64/libgccjit.so.0"),
        PathBuf::from("/usr/lib/libgccjit.so.0"),
        PathBuf::from(r"C:\msys64\ucrt64\bin\libgccjit-0.dll"),
        PathBuf::from(r"C:\msys64\clangarm64\bin\libgccjit-0.dll"),
        PathBuf::from(r"C:\msys64\mingw64\bin\libgccjit-0.dll"),
    ]);

    candidates.into_iter().find(|p| ctx.fs.exists(p))
}

/// Appends EDG GNU `g++` / `libstdc++` C++20 dialect and integer-limit macros onto `flags`.
///
/// # Arguments
///
/// * `flags` - Mutable argument vector for `cpfe-cp`.
fn push_edg_gnu_cp_mode_flags(flags: &mut Vec<CommandArg>) {
    for tok in [
        "--g++",
        "--gnu_version=140200",
        "-D__GLIBCXX_TYPE_INT_N_0=__int128",
        "-D__GLIBCXX_BITSIZE_INT_N_0=128",
        "-D__float128=long double",
        "-D__SCHAR_MAX__=127",
        "-D__SHRT_MAX__=32767",
        "-D__INT_MAX__=2147483647",
        "-D__LONG_MAX__=9223372036854775807L",
        "-D__LONG_LONG_MAX__=9223372036854775807LL",
    ] {
        flags.push(CommandArg::from_static(tok));
    }
}

/// Queries the host C++ compiler (`clang++` or `g++`) for default `-isystem` search paths and target dialect
/// flags so `cpfe-cp` (`cp_gen_be`) resolves standard `<vector>`, `<coroutine>`, and CRT headers cleanly.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier selecting downstream Clang vs GNU `g++` dialect on macOS.
/// * `executable` - Resolved `cpfe-cp` binary path.
/// * `install_root` - Sibling repo root or unpacked release directory.
/// * `ctx` - Bundled filesystem, probe, and platform references.
///
/// # Returns
///
/// Returns EDG dialect, preinclude, and `"--sys_include"` arguments for `cpfe-cp`.
fn discover_edg_cp_sys_includes(
    compiler_id: &CompilerId,
    executable: &Path,
    install_root: &Path,
    ctx: CompanionCheckContext<'_>,
) -> Vec<CommandArg> {
    use crate::platform::{ArchKind, OsKind};

    let prefer_gnu = compiler_id.as_str().ends_with("-gxx");
    let mut flags = vec![
        CommandArg::from_static("--clear_flag=use_predefined_macro_file"),
        CommandArg::from_static("--instantiate=used"),
    ];

    match ctx.platform.os {
        OsKind::MacOs => {
            let edg_target = match ctx.platform.arch {
                ArchKind::Aarch64 => "--target=macos_arm64",
                ArchKind::X86_64 | ArchKind::Other(_) => "--target=macos_x86_64",
            };
            flags.push(CommandArg::from_static(edg_target));
            if prefer_gnu {
                push_edg_gnu_cp_mode_flags(&mut flags);
            } else {
                flags.push(CommandArg::from_static("--clang"));
                flags.push(CommandArg::from_static("--clang_version=190100"));
            }
            if let Some(exe_dir) = executable.parent()
                && let Some(build_dir) = exe_dir.parent()
            {
                let predef = build_dir
                    .join("tests")
                    .join("gcc_be")
                    .join("host_stl_predef.h");
                if ctx.fs.exists(&predef) {
                    flags.push(CommandArg::from_sanitized(format!(
                        "--preinclude={}",
                        predef.display()
                    )));
                }
            }
            let root_predef = install_root.join("include_c++").join("host_stl_predef.h");
            if ctx.fs.exists(&root_predef) {
                flags.push(CommandArg::from_sanitized(format!(
                    "--preinclude={}",
                    root_predef.display()
                )));
            }
        }
        OsKind::Windows => {
            flags.push(CommandArg::from_static("--microsoft"));
            flags.push(CommandArg::from_static("--microsoft_version=1939"));
        }
        OsKind::Linux | OsKind::Other(_) => {
            push_edg_gnu_cp_mode_flags(&mut flags);
        }
    }

    let extra_dirs = ctx.platform.standard_search_dirs(&LanguageId::cpp());
    let gnu_first = [
        BinaryName::from_static("g++-16"),
        BinaryName::from_static("g++-15"),
        BinaryName::from_static("g++-14"),
        BinaryName::from_static("g++-13"),
        BinaryName::from_static("g++"),
        BinaryName::from_static("clang++"),
    ];
    let clang_first = [
        BinaryName::from_static("clang++"),
        BinaryName::from_static("g++-16"),
        BinaryName::from_static("g++-15"),
        BinaryName::from_static("g++-14"),
        BinaryName::from_static("g++-13"),
        BinaryName::from_static("g++"),
    ];
    let host_candidates = if prefer_gnu { &gnu_first } else { &clang_first };
    let Some(host_cxx) = host_candidates
        .iter()
        .find_map(|bin| ctx.probe.find_executable(bin, &extra_dirs, ctx.platform))
    else {
        return flags;
    };

    let query_args = [
        CommandArg::from_static("-E"),
        CommandArg::from_static("-x"),
        CommandArg::from_static("c++"),
        CommandArg::from_static("-"),
        CommandArg::from_static("-v"),
    ];
    let Ok(verbose_out) = ctx.probe.probe_version(&host_cxx, &query_args) else {
        return flags;
    };

    flags.extend(parse_preprocessor_sys_includes(&verbose_out, ctx.fs));
    flags
}

/// Parses `#include <...> search starts here:` .. `End of search list.` lines into `--sys_include` flags.
///
/// # Arguments
///
/// * `verbose_output` - Combined `clang++`/`g++` `-E -x c++ - -v` output.
/// * `fs` - Filesystem implementation verifying each directory exists.
///
/// # Returns
///
/// Returns alternating `"--sys_include"` and `"<dir>"` [`CommandArg`] tokens.
pub(crate) fn parse_preprocessor_sys_includes(
    verbose_output: &str,
    fs: &dyn FileSystem,
) -> Vec<CommandArg> {
    let mut flags = Vec::new();
    let mut in_block = false;
    for line in verbose_output.lines() {
        if line.contains("#include <...> search starts here:") {
            in_block = true;
            continue;
        }
        if in_block && line.contains("End of search list.") {
            break;
        }
        if in_block {
            let trimmed = line.trim();
            if !trimmed.is_empty()
                && !trimmed.ends_with("(framework directory)")
                && fs.is_dir(Path::new(trimmed))
            {
                flags.push(CommandArg::from_static("--sys_include"));
                flags.push(CommandArg::from_sanitized(trimmed));
            }
        }
    }
    flags
}

/// Prepends `dir` ahead of any non-empty existing `var_name` value in `env` using `platform.path_list_separator()`.
///
/// # Arguments
///
/// * `dir` - Directory path to prepend at the front of the search list.
/// * `var_name` - Environment variable key (e.g., `"PATH"`, `"DYLD_LIBRARY_PATH"`, `"LD_LIBRARY_PATH"`).
/// * `env` - Environment lookup implementation.
/// * `platform` - Target platform governing `";"` vs `":"` delimiters.
///
/// # Returns
///
/// Returns the combined [`EnvVarValue`].
pub(crate) fn prepend_env_search_path(
    dir: &Path,
    var_name: &str,
    env: &dyn EnvLookup,
    platform: &PlatformInfo,
) -> EnvVarValue {
    let dir_str = platform.format_native_path(dir);
    match env
        .get_env(var_name)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    {
        Some(existing) => EnvVarValue::from_sanitized(format!(
            "{dir_str}{}{existing}",
            platform.path_list_separator()
        )),
        None => EnvVarValue::from_sanitized(dir_str),
    }
}

/// Locates `libcoblang_rt.*` / `coblang_rt.*` and produces `-L` linker flags plus runtime search env vars.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier for diagnostics.
/// * `executable` - Resolved `coblang` executable path.
/// * `install_root` - Sibling repo or unpacked release root.
/// * `ctx` - Bundled filesystem, probe, environment, and platform references.
///
/// # Returns
///
/// Returns `Ok((extra_compile_args, extra_env))` when `libcoblang_rt` is found.
///
/// # Errors
///
/// Returns an explanation `String` when no `libcoblang_rt` artifact exists.
fn resolve_coblang_runtime(
    compiler_id: &CompilerId,
    executable: &Path,
    install_root: &Path,
    ctx: CompanionCheckContext<'_>,
) -> Result<(Vec<CommandArg>, BTreeMap<EnvVarName, EnvVarValue>), String> {
    let mut candidate_dirs = Vec::with_capacity(2);
    if let Some(exe_dir) = executable.parent() {
        candidate_dirs.push(exe_dir.to_path_buf());
    }
    candidate_dirs.push(install_root.join("lib"));

    let found_dir = candidate_dirs.into_iter().find(|dir| {
        ctx.platform.shared_library_extensions().iter().any(|ext| {
            ctx.fs.exists(&dir.join(format!("libcoblang_rt.{ext}")))
                || ctx.fs.exists(&dir.join(format!("coblang_rt.{ext}")))
        })
    });

    let Some(rt_dir) = found_dir else {
        return Err(format!(
            "missing companion runtime library 'libcoblang_rt' for '{compiler_id}' under '{}'",
            install_root.display()
        ));
    };

    let rt_dir_str = ctx.platform.format_native_path(&rt_dir);
    let extra_args = vec![
        CommandArg::from_static("-L"),
        CommandArg::from_sanitized(&rt_dir_str),
    ];
    let dyn_lib_key = ctx.platform.dynamic_library_env_var();
    let search_path = prepend_env_search_path(&rt_dir, dyn_lib_key.as_str(), ctx.env, ctx.platform);
    let mut extra_env = BTreeMap::new();
    extra_env.insert(
        EnvVarName::from_static("COB_LIBRARY_PATH"),
        EnvVarValue::from_sanitized(&rt_dir_str),
    );
    extra_env.insert(dyn_lib_key, search_path);
    Ok((extra_args, extra_env))
}

/// Verifies that `libolang_rt.a` and `stdlib.ml` exist for an `olang` installation.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier for diagnostics.
/// * `executable` - Resolved `olang` binary path.
/// * `install_root` - Sibling repo or unpacked release root.
/// * `fs` - Filesystem implementation.
///
/// # Returns
///
/// Returns `Ok((Vec::new(), BTreeMap::new()))` when both `libolang_rt.a` and `stdlib.ml` exist.
///
/// # Errors
///
/// Returns an explanation `String` if `libolang_rt.a` or `stdlib/stdlib.ml` is absent.
fn verify_olang_tree(
    compiler_id: &CompilerId,
    executable: &Path,
    install_root: &Path,
    fs: &dyn FileSystem,
) -> Result<(Vec<CommandArg>, BTreeMap<EnvVarName, EnvVarValue>), String> {
    let mut rt_candidates = Vec::with_capacity(4);
    if let Some(exe_dir) = executable.parent() {
        rt_candidates.push(exe_dir.join("libolang_rt.a"));
    }
    rt_candidates.push(install_root.join("lib").join("libolang_rt.a"));
    rt_candidates.push(
        install_root
            .join("target")
            .join("release")
            .join("libolang_rt.a"),
    );
    rt_candidates.push(
        install_root
            .join("target")
            .join("debug")
            .join("libolang_rt.a"),
    );

    if !rt_candidates.iter().any(|p| fs.exists(p)) {
        return Err(format!(
            "missing companion static runtime 'libolang_rt.a' for '{compiler_id}' under '{}'",
            install_root.display()
        ));
    }

    let stdlib_dirs = [
        install_root.join("stdlib"),
        install_root.join("share").join("olang").join("stdlib"),
    ];
    let Some(stdlib_dir) = stdlib_dirs
        .into_iter()
        .find(|dir| fs.exists(&dir.join("stdlib.ml")))
    else {
        return Err(format!(
            "missing companion OCaml 5 'stdlib/stdlib.ml' for '{compiler_id}' under '{}'",
            install_root.display()
        ));
    };

    let stdlib_dir_str = stdlib_dir.to_string_lossy().into_owned();
    let extra_args = vec![
        CommandArg::from_static("-I"),
        CommandArg::from_sanitized(stdlib_dir_str),
    ];
    Ok((extra_args, BTreeMap::new()))
}
