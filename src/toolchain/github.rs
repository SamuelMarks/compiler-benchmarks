//! Tier-2 GitHub latest tagged release resolver and persistent binary toolchain cache.
//!
//! Queries `https://api.github.com/repos/<owner>/<repo>/releases/latest`, selects pre-built
//! OS/architecture binary archives (never source tarballs), verifies `.sha256` / `SHA256SUMS.txt`
//! digests, unpacks full directory trees (`bin/`, `lib/`, `include/`, `share/`), and caches
//! installations via `.cbench-toolchain.json` receipts.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::io::FileSystem;
use crate::platform::{PlatformInfo, select_all_flavored_release_archive_assets_by};
use crate::process::SystemProbe;
use crate::toolchain::http::{ArchiveExtractor, EnvLookup, ReleaseHttpClient};
use crate::toolchain::sha256::{parse_sha256_manifest, verify_file_sha256};
use crate::toolchain::{
    CompanionCheckContext, CompilerSourceOrigin, MaintainedSourceSpec, ResolvedToolchain,
    resolve_companion_artifacts,
};
use crate::types::{
    ArchiveFormat, BinaryName, CacheRefreshPolicy, ChecksumPolicy, CompilerId, DetectedVersion,
    DownloadUrl, GithubRepoSlug, NetworkPolicy, ReleaseAssetName, ReleaseTag, Sha256Digest,
};

/// Current schema version (`1`) written to `.cbench-toolchain.json` cache receipts.
pub const CACHE_RECEIPT_SCHEMA_VERSION: u32 = 1;

/// Filename of the per-tag installation receipt inside a cached release directory.
const RECEIPT_FILENAME: &str = ".cbench-toolchain.json";

/// Filename of the shared per-slot archive extraction receipt inside `<tag>/<slot>/`.
const ARCHIVE_RECEIPT_FILENAME: &str = ".cbench-archive.json";

/// Shared receipt recording that a release archive was verified and unpacked into a cache slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ArchiveSlotReceipt {
    /// Receipt format version (`1`).
    schema_version: u32,
    /// Archive asset filename unpacked into this cache slot.
    asset_name: ReleaseAssetName,
    /// Target Rust triple (`aarch64-apple-darwin`, `x86_64-pc-windows-msvc`, etc.).
    target_triple: String,
    /// Verified SHA-256 digest when published on the release.
    sha256: Option<Sha256Digest>,
    /// Unpacked toolchain root directory (`<pkg>` wrapper or direct install slot).
    install_root: PathBuf,
}

/// Stability tier of a published GitHub Release (`prerelease == false` vs `prerelease == true`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseStability {
    /// Final non-prerelease GitHub tag (`prerelease: false`).
    #[default]
    Stable,
    /// Pre-release GitHub tag (`prerelease: true`).
    Prerelease,
}

/// Persistent receipt validating a cached GitHub Release binary installation on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolchainCacheReceipt {
    /// Receipt format version (`1`).
    pub schema_version: u32,
    /// Compiler identifier associated with this cached release.
    pub compiler_id: CompilerId,
    /// Upstream GitHub `owner/repo` coordinate.
    pub repo: GithubRepoSlug,
    /// Installed Git release tag (`v0.1.0`, etc.).
    pub tag: ReleaseTag,
    /// Target Rust triple (`aarch64-apple-darwin`, `x86_64-unknown-linux-gnu`, etc.).
    pub target_triple: String,
    /// Archive asset filename unpacked into this cache slot.
    pub asset_name: ReleaseAssetName,
    /// Verified SHA-256 digest when published on the release.
    pub sha256: Option<Sha256Digest>,
    /// Unpacked toolchain root directory (`<pkg>` wrapper or direct install slot).
    pub install_root: PathBuf,
    /// Compiler executable path relative to `install_root` (e.g., `bin/rook`).
    pub executable_rel_path: PathBuf,
    /// Optional companion runtime library directory relative to `install_root` (e.g., `lib`).
    #[serde(default)]
    pub runtime_lib_rel_dir: Option<PathBuf>,
    /// Release stability classification (`Stable` vs `Prerelease`).
    #[serde(default)]
    pub stability: ReleaseStability,
}

/// Subset of GitHub REST API `/repos/{owner}/{repo}/releases/latest` JSON payload.
///
/// Deliberately omits `tarball_url` and `zipball_url` so source code archives are never
/// downloaded or compiled.
#[derive(Debug, Deserialize)]
struct GithubReleaseDto {
    /// Published Git tag name (e.g., `"v0.1.0"`).
    tag_name: ReleaseTag,
    /// Raw GitHub REST API `draft` boolean (`true` for unpublished draft releases).
    #[serde(default)]
    draft: bool,
    /// Raw GitHub REST API `prerelease` boolean converted immediately into [`ReleaseStability`].
    #[serde(default)]
    prerelease: bool,
    /// Uploaded release binary & checksum assets.
    #[serde(default)]
    assets: Vec<GithubAssetDto>,
}

impl GithubReleaseDto {
    /// Converts the DTO `prerelease` flag into the domain [`ReleaseStability`] enum.
    ///
    /// # Returns
    ///
    /// Returns [`ReleaseStability::Prerelease`] when `self.prerelease` is `true`, else [`ReleaseStability::Stable`].
    const fn stability(&self) -> ReleaseStability {
        if self.prerelease {
            ReleaseStability::Prerelease
        } else {
            ReleaseStability::Stable
        }
    }
}

/// Single asset entry inside [`GithubReleaseDto`].
#[derive(Debug, Deserialize)]
struct GithubAssetDto {
    /// Asset filename.
    name: ReleaseAssetName,
    /// Direct HTTPS download URL.
    browser_download_url: DownloadUrl,
}

/// Bundled dependencies for resolving and caching a GitHub Release binary toolchain.
#[derive(Debug)]
pub struct GithubReleaseRequest<'a> {
    /// Compiler identifier being resolved.
    pub compiler_id: &'a CompilerId,
    /// Ordered candidate executable names (e.g., `["rook"]`, `["coblang"]`, `["olang"]`).
    pub binaries: &'a [BinaryName],
    /// Maintained GitHub repository and companion runtime specification.
    pub source: &'a MaintainedSourceSpec,
    /// Root cache directory under which `toolchains/<owner>-<repo>/<tag>/<triple>/` is stored.
    pub cache_root: &'a Path,
    /// Network access policy (`AllowNetwork` vs `OfflineCacheOnly`).
    pub network_policy: NetworkPolicy,
    /// Cache refresh policy (`CheckLatest`, `UseCached`, or `ForceRefresh`).
    pub cache_refresh: CacheRefreshPolicy,
    /// SHA-256 verification policy.
    pub checksum_policy: ChecksumPolicy,
    /// Filesystem implementation.
    pub fs: &'a dyn FileSystem,
    /// Executable/capability probe implementation.
    pub probe: &'a dyn SystemProbe,
    /// Environment lookup implementation.
    pub env: &'a dyn EnvLookup,
    /// HTTPS client implementation.
    pub http: &'a dyn ReleaseHttpClient,
    /// Safe archive extractor implementation.
    pub extractor: &'a dyn ArchiveExtractor,
    /// Target OS and CPU architecture descriptor.
    pub platform: &'a PlatformInfo,
}

impl<'a> GithubReleaseRequest<'a> {
    /// Builds the [`CompanionCheckContext`] from `self`.
    ///
    /// # Returns
    ///
    /// Returns a borrowed [`CompanionCheckContext`].
    const fn companion_context(&self) -> CompanionCheckContext<'a> {
        CompanionCheckContext {
            fs: self.fs,
            probe: self.probe,
            env: self.env,
            platform: self.platform,
        }
    }
}

/// Resolves the latest tagged GitHub Release binary toolchain (using cache or downloading).
///
/// Never downloads source code tarballs and never compiles from source.
///
/// # Arguments
///
/// * `req` - Complete [`GithubReleaseRequest`] parameters and injected traits.
///
/// # Returns
///
/// Returns the [`ResolvedToolchain`] ready for compilation and execution.
///
/// # Errors
///
/// Returns [`Error::ReleaseAssetNotFound`], [`Error::NoTaggedReleaseFound`], [`Error::GithubApi`],
/// [`Error::ReleaseDownloadFailed`], [`Error::ChecksumMismatch`], [`Error::ArchiveExtraction`], or
/// [`Error::ToolchainCache`] when resolution fails.
pub fn resolve_github_latest_release(req: &GithubReleaseRequest<'_>) -> Result<ResolvedToolchain> {
    let Some(target_triple) = req.platform.rust_target_triple() else {
        return Err(Error::ReleaseAssetNotFound {
            compiler_id: req.compiler_id.to_string(),
            repo: req.source.github_repo.as_slug(),
            tag: "latest".to_string(),
            target_triple: format!("{}-{}", req.platform.os, req.platform.arch),
            available_assets: Vec::new(),
        });
    };

    let repo_cache_dir = req
        .cache_root
        .join("toolchains")
        .join(req.source.github_repo.cache_dir_key());
    let latest_ptr_filename = if req.source.asset_prefixes.is_empty() {
        format!("latest-{target_triple}.json")
    } else {
        format!("latest-{}-{target_triple}.json", req.compiler_id)
    };
    let latest_ptr_path = repo_cache_dir.join(latest_ptr_filename);

    if req.network_policy == NetworkPolicy::OfflineCacheOnly
        || req.cache_refresh == CacheRefreshPolicy::UseCached
    {
        if let Some((cached, _)) = try_load_valid_receipt(&latest_ptr_path, req, target_triple)? {
            return Ok(cached);
        }
        if req.network_policy == NetworkPolicy::OfflineCacheOnly {
            return Err(Error::ToolchainCache {
                cache_path: latest_ptr_path,
                reason: format!(
                    "offline mode enabled and no cached GitHub release found for '{}' ({target_triple})",
                    req.source.github_repo
                ),
            });
        }
    }

    let release =
        match fetch_latest_release_metadata(req.compiler_id, &req.source.github_repo, req.http) {
            Ok(dto) => dto,
            Err(err) => {
                if req.cache_refresh == CacheRefreshPolicy::CheckLatest
                    && matches!(err, Error::GithubApi { .. })
                    && let Some((cached, _)) =
                        try_load_valid_receipt(&latest_ptr_path, req, target_triple)?
                {
                    return Ok(cached);
                }
                return Err(err);
            }
        };
    let platform_tokens = req.platform.release_platform_tokens();
    let candidates = select_all_flavored_release_archive_assets_by(
        &release.assets,
        |a| &a.name,
        &platform_tokens,
        &req.source.asset_prefixes,
        req.platform.preferred_archive_formats(),
    );
    let Some((first_candidate, remaining_candidates)) = candidates.split_first() else {
        return Err(Error::ReleaseAssetNotFound {
            compiler_id: req.compiler_id.to_string(),
            repo: req.source.github_repo.as_slug(),
            tag: release.tag_name.to_string(),
            target_triple: target_triple.to_string(),
            available_assets: release.assets.iter().map(|a| a.name.to_string()).collect(),
        });
    };

    let mut last_err = match resolve_or_install_candidate(
        req,
        &release,
        *first_candidate,
        target_triple,
        &repo_cache_dir,
        &latest_ptr_path,
    ) {
        Ok(resolved) => return Ok(resolved),
        Err(err) => err,
    };

    for candidate in remaining_candidates {
        match resolve_or_install_candidate(
            req,
            &release,
            *candidate,
            target_triple,
            &repo_cache_dir,
            &latest_ptr_path,
        ) {
            Ok(resolved) => return Ok(resolved),
            Err(err) => last_err = err,
        }
    }

    Err(last_err)
}

/// Resolves one candidate release archive from cache or by downloading and validating it.
///
/// # Arguments
///
/// * `req` - Active resolution request and injected I/O boundaries.
/// * `release` - Parsed GitHub Release metadata.
/// * `selected` - Candidate `(asset_dto, archive_format)` pair.
/// * `target_triple` - Host Rust target triple.
/// * `repo_cache_dir` - Per-repository cache directory.
/// * `latest_ptr_path` - Path to `latest-[<id>-]<triple>.json` pointer receipt.
///
/// # Returns
///
/// Returns the validated [`ResolvedToolchain`] for `selected`.
///
/// # Errors
///
/// Returns cache, download, checksum, or archive/companion validation errors if `selected` cannot satisfy `req`.
fn resolve_or_install_candidate(
    req: &GithubReleaseRequest<'_>,
    release: &GithubReleaseDto,
    selected: (&GithubAssetDto, ArchiveFormat),
    target_triple: &str,
    repo_cache_dir: &Path,
    latest_ptr_path: &Path,
) -> Result<ResolvedToolchain> {
    let (selected_asset, archive_format) = selected;
    let (slot_dir_name, receipt_filename) =
        compute_cache_slot_names(req, &selected_asset.name, target_triple);
    let tag_slot_dir = repo_cache_dir
        .join(release.tag_name.as_str())
        .join(slot_dir_name);
    let tag_receipt_path = tag_slot_dir.join(&receipt_filename);
    if let Some((existing_tag_hit, receipt_json)) =
        try_load_valid_receipt(&tag_receipt_path, req, target_triple)?
    {
        req.fs.create_dir_all(repo_cache_dir)?;
        req.fs
            .write_bytes(latest_ptr_path, receipt_json.as_bytes())?;
        return Ok(existing_tag_hit);
    }

    download_verify_and_install(
        req,
        release,
        (selected_asset, archive_format),
        target_triple,
        repo_cache_dir,
        (&tag_slot_dir, &receipt_filename),
        latest_ptr_path,
    )
}

/// Computes the cache slot subdirectory and receipt filename for `selected_asset`.
///
/// When `asset_prefixes` is empty, preserves single-flavor `<target_triple>` and `.cbench-toolchain.json`.
/// When `asset_prefixes` is non-empty, shares `<matched_prefix>-<target_triple>` across all compiler IDs
/// using the same multi-backend archive while storing `.cbench-toolchain-<compiler_id>.json` per binary.
///
/// # Arguments
///
/// * `req` - Active resolution request.
/// * `asset_name` - Matched GitHub Release archive filename.
/// * `target_triple` - Host Rust target triple.
///
/// # Returns
///
/// Returns `(slot_dir_name, receipt_filename)`.
fn compute_cache_slot_names(
    req: &GithubReleaseRequest<'_>,
    asset_name: &ReleaseAssetName,
    target_triple: &str,
) -> (String, String) {
    if req.source.asset_prefixes.is_empty() {
        return (target_triple.to_string(), RECEIPT_FILENAME.to_string());
    }
    let lower_asset = asset_name.as_str().to_ascii_lowercase();
    let matched_prefix = req
        .source
        .asset_prefixes
        .iter()
        .find(|p| lower_asset.starts_with(&format!("{}-", p.as_str())))
        .map_or("flavored", |p| p.as_str());
    (
        format!("{matched_prefix}-{target_triple}"),
        format!(".cbench-toolchain-{}.json", req.compiler_id),
    )
}

/// Queries `/repos/<owner>/<repo>/releases/latest` and falls back on HTTP 404 to
/// `/repos/<owner>/<repo>/releases?per_page=10` so tagged pre-releases are also discovered.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier reported on failure.
/// * `repo` - Target [`GithubRepoSlug`].
/// * `http` - HTTPS client implementation.
///
/// # Returns
///
/// Returns parsed [`GithubReleaseDto`] for the latest non-draft tagged release.
///
/// # Errors
///
/// Returns [`Error::NoTaggedReleaseFound`], [`Error::GithubApi`], or [`Error::Json`].
fn fetch_latest_release_metadata(
    compiler_id: &CompilerId,
    repo: &GithubRepoSlug,
    http: &dyn ReleaseHttpClient,
) -> Result<GithubReleaseDto> {
    let api_url = repo.latest_release_api_url();
    match http.get_text(repo, &api_url) {
        Ok(raw_json) => serde_json::from_str(&raw_json).map_err(Error::from),
        Err(Error::GithubApi {
            status_code: Some(404),
            ..
        }) => fetch_latest_tagged_from_releases_list(compiler_id, repo, http),
        Err(other) => Err(other),
    }
}

/// Queries `/repos/<owner>/<repo>/releases?per_page=10` and selects the newest non-draft tagged release.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier reported when no non-draft release exists.
/// * `repo` - Target [`GithubRepoSlug`].
/// * `http` - HTTPS client implementation.
///
/// # Returns
///
/// Returns the first non-draft [`GithubReleaseDto`].
///
/// # Errors
///
/// Returns [`Error::NoTaggedReleaseFound`], [`Error::GithubApi`], or [`Error::Json`].
fn fetch_latest_tagged_from_releases_list(
    compiler_id: &CompilerId,
    repo: &GithubRepoSlug,
    http: &dyn ReleaseHttpClient,
) -> Result<GithubReleaseDto> {
    let list_url = repo.releases_list_api_url();
    let raw_list = match http.get_text(repo, &list_url) {
        Ok(body) => body,
        Err(Error::GithubApi {
            status_code: Some(404),
            ..
        }) => {
            return Err(Error::NoTaggedReleaseFound {
                compiler_id: compiler_id.to_string(),
                repo: repo.as_slug(),
            });
        }
        Err(other) => return Err(other),
    };
    let releases: Vec<GithubReleaseDto> = serde_json::from_str(&raw_list)?;
    releases
        .into_iter()
        .find(|rel| !rel.draft)
        .ok_or_else(|| Error::NoTaggedReleaseFound {
            compiler_id: compiler_id.to_string(),
            repo: repo.as_slug(),
        })
}

/// Attempts to reuse an already-verified archive unpacked in `tag_slot_dir` across sibling compiler IDs.
///
/// # Arguments
///
/// * `tag_slot_dir` - Per-tag slot extraction directory.
/// * `expected_asset` - Expected archive asset filename.
/// * `target_triple` - Expected host Rust target triple.
/// * `fs` - Filesystem implementation.
///
/// # Returns
///
/// Returns `Some((install_root, sha256))` when `.cbench-archive.json` matches and `install_root` exists.
fn try_load_valid_archive_slot(
    tag_slot_dir: &Path,
    expected_asset: &ReleaseAssetName,
    target_triple: &str,
    fs: &dyn FileSystem,
) -> Option<(PathBuf, Option<Sha256Digest>)> {
    let raw = fs
        .read_to_string(&tag_slot_dir.join(ARCHIVE_RECEIPT_FILENAME))
        .ok()?;
    let receipt: ArchiveSlotReceipt = serde_json::from_str(&raw).ok()?;
    let valid = receipt.schema_version == CACHE_RECEIPT_SCHEMA_VERSION
        && &receipt.asset_name == expected_asset
        && receipt.target_triple == target_triple
        && fs.is_dir(&receipt.install_root);
    valid.then_some((receipt.install_root, receipt.sha256))
}

/// Obtains `(install_root, verified_sha, diag_archive_path)` by reusing a shared slot extraction or downloading fresh.
///
/// # Arguments
///
/// * `req` - Resolution request and injected dependencies.
/// * `release` - Parsed GitHub Release metadata.
/// * `selected` - Selected `(asset_dto, archive_format)` pair.
/// * `target_triple` - Host Rust target triple.
/// * `slot_and_receipt` - Destination `(tag_slot_dir, receipt_filename)` pair.
///
/// # Returns
///
/// Returns `(install_root, verified_sha, diagnostic_archive_path)`.
///
/// # Errors
///
/// Returns download, checksum, extraction, or I/O errors on failure.
fn obtain_unpacked_slot(
    req: &GithubReleaseRequest<'_>,
    release: &GithubReleaseDto,
    selected: (&GithubAssetDto, ArchiveFormat),
    target_triple: &str,
    slot_and_receipt: (&Path, &str),
) -> Result<(PathBuf, Option<Sha256Digest>, PathBuf)> {
    let (tag_slot_dir, receipt_filename) = slot_and_receipt;
    let (selected_asset, archive_format) = selected;
    let selected_name = &selected_asset.name;
    let has_stale_compiler_receipt = req.fs.exists(&tag_slot_dir.join(receipt_filename));

    if !has_stale_compiler_receipt
        && let Some((install_root, verified_sha)) =
            try_load_valid_archive_slot(tag_slot_dir, selected_name, target_triple, req.fs)
    {
        return Ok((
            install_root,
            verified_sha,
            tag_slot_dir.join(selected_name.as_str()),
        ));
    }

    let staging = req.fs.create_temp_dir()?;
    let staged_archive = staging.path().join(selected_name.as_str());
    req.http.download_to_path(
        req.compiler_id,
        &selected_asset.browser_download_url,
        &staged_archive,
    )?;
    let verified_sha = verify_release_checksum(req, release, selected_name, &staged_archive)?;

    req.fs.create_dir_all(tag_slot_dir)?;
    req.extractor
        .extract(&staged_archive, archive_format, tag_slot_dir, req.platform)?;
    let install_root = locate_unpacked_root(tag_slot_dir, req.fs)?;

    let slot_receipt = ArchiveSlotReceipt {
        schema_version: CACHE_RECEIPT_SCHEMA_VERSION,
        asset_name: selected_name.clone(),
        target_triple: target_triple.to_string(),
        sha256: verified_sha.clone(),
        install_root: install_root.clone(),
    };
    serde_json::to_vec_pretty(&slot_receipt)
        .map_err(Error::from)
        .and_then(|slot_bytes| {
            req.fs
                .write_bytes(&tag_slot_dir.join(ARCHIVE_RECEIPT_FILENAME), &slot_bytes)
        })?;

    Ok((install_root, verified_sha, staged_archive))
}

/// Downloads (or reuses shared slot), validates companion artifacts, and records `.cbench-toolchain.json`.
///
/// # Arguments
///
/// * `req` - Resolution request and injected dependencies.
/// * `release` - Parsed GitHub Release metadata.
/// * `selected` - Selected `(asset_dto, archive_format)` pair.
/// * `target_triple` - Host Rust target triple.
/// * `repo_cache_dir` - Per-repository cache directory.
/// * `slot_and_receipt` - Destination `(tag_slot_dir, receipt_filename)` pair.
/// * `latest_ptr_path` - Path to `latest-[<id>-]<triple>.json` pointer receipt.
///
/// # Returns
///
/// Returns the installed [`ResolvedToolchain`].
///
/// # Errors
///
/// Returns download, checksum, extraction, or cache errors on failure.
fn download_verify_and_install(
    req: &GithubReleaseRequest<'_>,
    release: &GithubReleaseDto,
    selected: (&GithubAssetDto, ArchiveFormat),
    target_triple: &str,
    repo_cache_dir: &Path,
    slot_and_receipt: (&Path, &str),
    latest_ptr_path: &Path,
) -> Result<ResolvedToolchain> {
    let (tag_slot_dir, receipt_filename) = slot_and_receipt;
    let selected_name = &selected.0.name;
    let (install_root, verified_sha, diag_archive) =
        obtain_unpacked_slot(req, release, selected, target_triple, slot_and_receipt)?;

    let (executable_path, executable_rel_path) =
        locate_extracted_binary(&install_root, req.binaries, req.fs, req.platform).ok_or_else(
            || Error::ArchiveExtraction {
                archive_path: diag_archive.clone(),
                reason: format!(
                    "extracted release archive did not contain any of {:?}",
                    req.binaries
                ),
            },
        )?;

    let (extra_compile_args, extra_env) = resolve_companion_artifacts(
        req.compiler_id,
        req.source.companion_layout,
        &executable_path,
        &install_root,
        req.companion_context(),
    )
    .map_err(|reason| Error::ArchiveExtraction {
        archive_path: diag_archive,
        reason,
    })?;

    let runtime_lib_rel_dir = req
        .fs
        .is_dir(&install_root.join("lib"))
        .then(|| PathBuf::from("lib"));

    let receipt = ToolchainCacheReceipt {
        schema_version: CACHE_RECEIPT_SCHEMA_VERSION,
        compiler_id: req.compiler_id.clone(),
        repo: req.source.github_repo.clone(),
        tag: release.tag_name.clone(),
        target_triple: target_triple.to_string(),
        asset_name: selected_name.clone(),
        sha256: verified_sha,
        install_root: install_root.clone(),
        executable_rel_path,
        runtime_lib_rel_dir,
        stability: release.stability(),
    };
    serde_json::to_vec_pretty(&receipt)
        .map_err(Error::from)
        .and_then(|receipt_bytes| {
            req.fs.create_dir_all(repo_cache_dir)?;
            req.fs
                .write_bytes(&tag_slot_dir.join(receipt_filename), &receipt_bytes)?;
            req.fs.write_bytes(latest_ptr_path, &receipt_bytes)
        })?;

    let provenance_version = format_release_version(&req.source.github_repo, &release.tag_name);
    Ok(ResolvedToolchain {
        executable: executable_path,
        provenance_version,
        origin: CompilerSourceOrigin::GithubRelease {
            repo: req.source.github_repo.clone(),
            tag: release.tag_name.clone(),
            asset_name: selected_name.clone(),
            cache_dir: install_root,
        },
        extra_compile_args,
        extra_env,
    })
}

/// Evaluates [`ChecksumPolicy`] against `<asset>.sha256` or `SHA256SUMS.txt` assets on `release`.
///
/// # Arguments
///
/// * `req` - Active resolution request.
/// * `release` - Parsed GitHub Release metadata.
/// * `selected_name` - Downloaded binary archive filename.
/// * `staged_archive` - Path to downloaded archive bytes on `req.fs`.
///
/// # Returns
///
/// Returns `Ok(Some(Sha256Digest))` when verified or `Ok(None)` when skipped/absent under permissive policy.
///
/// # Errors
///
/// Returns [`Error::ChecksumMismatch`], [`Error::GithubApi`], or [`Error::ReleaseDownloadFailed`] on failure.
fn verify_release_checksum(
    req: &GithubReleaseRequest<'_>,
    release: &GithubReleaseDto,
    selected_name: &ReleaseAssetName,
    staged_archive: &Path,
) -> Result<Option<Sha256Digest>> {
    if req.checksum_policy == ChecksumPolicy::SkipChecksum {
        return Ok(None);
    }

    let sidecar_name = format!("{selected_name}.sha256");
    let checksum_asset = release
        .assets
        .iter()
        .find(|a| a.name.as_str() == sidecar_name)
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|a| a.name.as_str().eq_ignore_ascii_case("SHA256SUMS.txt"))
        });

    let Some(sum_asset) = checksum_asset else {
        return match req.checksum_policy {
            ChecksumPolicy::VerifyWhenPublished | ChecksumPolicy::SkipChecksum => Ok(None),
            ChecksumPolicy::RequireSha256 => Err(Error::ReleaseDownloadFailed {
                compiler_id: req.compiler_id.to_string(),
                url: req.source.github_repo.web_url(),
                reason: format!(
                    "checksum policy requires SHA-256 sidecar, but neither '{sidecar_name}' nor 'SHA256SUMS.txt' was published"
                ),
            }),
        };
    };

    let manifest_text = req
        .http
        .get_text(&req.source.github_repo, &sum_asset.browser_download_url)?;
    let Some(expected_digest) = parse_sha256_manifest(&manifest_text, selected_name)? else {
        return match req.checksum_policy {
            ChecksumPolicy::VerifyWhenPublished | ChecksumPolicy::SkipChecksum => Ok(None),
            ChecksumPolicy::RequireSha256 => Err(Error::ReleaseDownloadFailed {
                compiler_id: req.compiler_id.to_string(),
                url: sum_asset.browser_download_url.to_string(),
                reason: format!(
                    "checksum manifest '{}' did not list '{}'",
                    sum_asset.name, selected_name
                ),
            }),
        };
    };

    verify_file_sha256(req.fs, staged_archive, selected_name, &expected_digest)?;
    Ok(Some(expected_digest))
}

/// Attempts to load and validate an existing `.cbench-toolchain.json` receipt.
///
/// # Arguments
///
/// * `receipt_path` - Path to `.cbench-toolchain.json` or `latest-<triple>.json`.
/// * `req` - Active resolution request.
/// * `target_triple` - Expected host Rust target triple.
///
/// # Returns
///
/// Returns `Ok(Some((ResolvedToolchain, raw_receipt_json)))` if the receipt and all files on disk are intact,
/// or `Ok(None)` if absent/stale.
///
/// # Errors
///
/// Returns [`Error::ToolchainCache`] if `receipt_path` exists with corrupt JSON or cannot be read.
fn try_load_valid_receipt(
    receipt_path: &Path,
    req: &GithubReleaseRequest<'_>,
    target_triple: &str,
) -> Result<Option<(ResolvedToolchain, String)>> {
    if !req.fs.exists(receipt_path) {
        return Ok(None);
    }
    let raw = req
        .fs
        .read_to_string(receipt_path)
        .map_err(|err| Error::ToolchainCache {
            cache_path: receipt_path.to_path_buf(),
            reason: format!("failed reading cache receipt: {err}"),
        })?;
    let receipt: ToolchainCacheReceipt =
        serde_json::from_str(&raw).map_err(|err| Error::ToolchainCache {
            cache_path: receipt_path.to_path_buf(),
            reason: format!("corrupt cache receipt JSON: {err}"),
        })?;

    let executable_path = receipt.install_root.join(&receipt.executable_rel_path);
    if receipt.schema_version != CACHE_RECEIPT_SCHEMA_VERSION
        || receipt.target_triple != target_triple
        || !req.fs.exists(&executable_path)
    {
        return Ok(None);
    }

    let Ok((extra_compile_args, extra_env)) = resolve_companion_artifacts(
        req.compiler_id,
        req.source.companion_layout,
        &executable_path,
        &receipt.install_root,
        req.companion_context(),
    ) else {
        return Ok(None);
    };

    let provenance_version = format_release_version(&receipt.repo, &receipt.tag);
    Ok(Some((
        ResolvedToolchain {
            executable: executable_path,
            provenance_version,
            origin: CompilerSourceOrigin::GithubRelease {
                repo: receipt.repo,
                tag: receipt.tag,
                asset_name: receipt.asset_name,
                cache_dir: receipt.install_root,
            },
            extra_compile_args,
            extra_env,
        },
        raw,
    )))
}

/// Resolves the inner toolchain root inside `extract_dir` (unwrapping a single `<pkg_name>/` folder when present).
///
/// # Arguments
///
/// * `extract_dir` - Directory into which the release archive was unpacked.
/// * `fs` - Filesystem implementation.
///
/// # Returns
///
/// Returns the inner wrapper directory if `extract_dir` has no `bin/` directly and exactly one child directory, else `extract_dir`.
///
/// # Errors
///
/// Returns [`Error::Io`] if directory enumeration fails.
fn locate_unpacked_root(extract_dir: &Path, fs: &dyn FileSystem) -> Result<PathBuf> {
    if fs.is_dir(&extract_dir.join("bin")) {
        return Ok(extract_dir.to_path_buf());
    }
    let entries = fs.read_dir_entries(extract_dir)?;
    let subdirs: Vec<PathBuf> = entries
        .into_iter()
        .filter(|e| e.is_dir && !e.file_name.starts_with('.'))
        .map(|e| e.path)
        .collect();
    if let [only_subdir] = subdirs.as_slice() {
        Ok(only_subdir.clone())
    } else {
        Ok(extract_dir.to_path_buf())
    }
}

/// Searches `<toolchain_root>/bin` and `<toolchain_root>` for any candidate binary name.
///
/// # Arguments
///
/// * `toolchain_root` - Unpacked toolchain root directory.
/// * `binaries` - Candidate executable names.
/// * `fs` - Filesystem implementation.
/// * `platform` - Target platform governing `.exe` suffixes.
///
/// # Returns
///
/// Returns `Some((full_path, relative_path))` when a matching file is located.
fn locate_extracted_binary(
    toolchain_root: &Path,
    binaries: &[BinaryName],
    fs: &dyn FileSystem,
    platform: &PlatformInfo,
) -> Option<(PathBuf, PathBuf)> {
    let search_dirs = [
        (toolchain_root.join("bin"), Some("bin")),
        (toolchain_root.to_path_buf(), None),
    ];
    for (dir, rel_prefix) in &search_dirs {
        for base in binaries {
            for candidate in platform.binary_lookup_names(base) {
                let full = dir.join(&candidate);
                if fs.exists(&full) && !fs.is_dir(&full) {
                    let rel = rel_prefix.map_or_else(
                        || PathBuf::from(&candidate),
                        |prefix| PathBuf::from(prefix).join(&candidate),
                    );
                    return Some((full, rel));
                }
            }
        }
    }
    None
}

/// Formats a fallback [`DetectedVersion`] banner for a GitHub Release installation.
///
/// # Arguments
///
/// * `repo` - GitHub `owner/repo` slug.
/// * `tag` - Release tag name.
///
/// # Returns
///
/// Returns a validated [`DetectedVersion`].
fn format_release_version(repo: &GithubRepoSlug, tag: &ReleaseTag) -> DetectedVersion {
    let text = format!("{} {tag} (github:{repo})", repo.repo);
    DetectedVersion::from_sanitized(text)
}
