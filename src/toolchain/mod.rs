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
    ArchiveExtractor, CurlReleaseHttpClient, EnvLookup, OsEnvLookup, ProcessArchiveExtractor,
    ReleaseHttpClient,
};
use crate::toolchain::sibling::{SiblingProbeOutcome, probe_sibling_wip};
use crate::types::{
    BinaryName, CacheRefreshPolicy, ChecksumPolicy, CommandArg, CompilerId, CompilerOriginKind,
    DetectedVersion, EnvVarName, EnvVarValue, GitWorktreeState, GithubRepoSlug, LanguageId,
    NetworkPolicy, OptimizationProfile, ReleaseAssetName, ReleaseTag, ResolutionPolicy,
    SiblingDirName, TargetBuildProfilePreference,
};

/// Companion runtime or standard-library directory layout required alongside a compiler binary.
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
}

/// Declarative source coordinates for a maintained compiler resolved via `../<dir>` or GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintainedSourceSpec {
    /// Sibling directory name probed under `..` (e.g., `"rook"` -> `../rook`).
    pub sibling_dir: SiblingDirName,
    /// Upstream GitHub `owner/repo` hosting tagged binary releases (e.g., `"SamuelMarks/rook"`).
    pub github_repo: GithubRepoSlug,
    /// Required companion runtime/stdlib layout.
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
    /// * `sibling_dir` - Sibling directory name probed under `..`.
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
            github_repo,
            companion_layout,
            build_from_source: false,
            tarball_url: None,
            zipball_url: None,
            build_command: None,
        }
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
    /// Defaults to `[".."]` sibling root, `SiblingFirstThenGithub`, `AllowNetwork`, `UseCached`, `VerifyWhenPublished`, and `ReleasePreferred`.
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
            cache_refresh: CacheRefreshPolicy::UseCached,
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
    let http = CurlReleaseHttpClient::new(runner, &env, platform);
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
            ctx.fs,
            ctx.platform,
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
        let extra_dirs = ctx.platform.standard_search_dirs(language);
        for candidate in binaries {
            if let Some(exe_path) = ctx
                .probe
                .find_executable(candidate, &extra_dirs, ctx.platform)
            {
                let fallback_ver = DetectedVersion::from_sanitized(candidate.as_str());
                return Ok(ResolvedToolchain {
                    executable: exe_path,
                    provenance_version: fallback_ver,
                    origin: CompilerSourceOrigin::SystemPath,
                    extra_compile_args: Vec::new(),
                    extra_env: BTreeMap::new(),
                });
            }
        }
        tier_notes.push(format!("system PATH {binaries:?}: not found"));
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

/// Validates companion runtime/stdlib files for `layout` and builds required compiler flags and env vars.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier for diagnostics.
/// * `layout` - Companion layout requirement (`StandaloneBinary`, `CoblangRuntimeLib`, `OlangToolchainTree`).
/// * `executable` - Resolved compiler binary path.
/// * `install_root` - Sibling repo root or extracted release root directory.
/// * `fs` - Filesystem implementation.
/// * `platform` - Target platform descriptor.
///
/// # Returns
///
/// Returns `Ok((extra_compile_args, extra_env))` when all required companion files are present.
///
/// # Errors
///
/// Returns a descriptive `String` reason if required runtime libraries or `stdlib` sources are missing.
pub fn resolve_companion_artifacts(
    compiler_id: &CompilerId,
    layout: CompanionLayout,
    executable: &Path,
    install_root: &Path,
    fs: &dyn FileSystem,
    platform: &PlatformInfo,
) -> Result<(Vec<CommandArg>, BTreeMap<EnvVarName, EnvVarValue>), String> {
    match layout {
        CompanionLayout::StandaloneBinary => Ok((Vec::new(), BTreeMap::new())),
        CompanionLayout::CoblangRuntimeLib => {
            resolve_coblang_runtime(compiler_id, executable, install_root, fs, platform)
        }
        CompanionLayout::OlangToolchainTree => {
            verify_olang_tree(compiler_id, executable, install_root, fs)
        }
    }
}

/// Locates `libcoblang_rt.*` / `coblang_rt.*` and produces `-L` linker flags plus runtime search env vars.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier for diagnostics.
/// * `executable` - Resolved `coblang` executable path.
/// * `install_root` - Sibling repo or unpacked release root.
/// * `fs` - Filesystem implementation.
/// * `platform` - Target platform descriptor.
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
    fs: &dyn FileSystem,
    platform: &PlatformInfo,
) -> Result<(Vec<CommandArg>, BTreeMap<EnvVarName, EnvVarValue>), String> {
    let mut candidate_dirs = Vec::with_capacity(2);
    if let Some(exe_dir) = executable.parent() {
        candidate_dirs.push(exe_dir.to_path_buf());
    }
    candidate_dirs.push(install_root.join("lib"));

    let found_dir = candidate_dirs.into_iter().find(|dir| {
        platform.shared_library_extensions().iter().any(|ext| {
            fs.exists(&dir.join(format!("libcoblang_rt.{ext}")))
                || fs.exists(&dir.join(format!("coblang_rt.{ext}")))
        })
    });

    let Some(rt_dir) = found_dir else {
        return Err(format!(
            "missing companion runtime library 'libcoblang_rt' for '{compiler_id}' under '{}'",
            install_root.display()
        ));
    };

    let rt_dir_str = rt_dir.to_string_lossy().into_owned();
    let extra_args = vec![
        CommandArg::from_static("-L"),
        CommandArg::from_sanitized(&rt_dir_str),
    ];
    let mut extra_env = BTreeMap::new();
    extra_env.insert(
        EnvVarName::from_static("COB_LIBRARY_PATH"),
        EnvVarValue::from_sanitized(&rt_dir_str),
    );
    extra_env.insert(
        platform.dynamic_library_env_var(),
        EnvVarValue::from_sanitized(&rt_dir_str),
    );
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
