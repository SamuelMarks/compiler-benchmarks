//! Environment lookup, GitHub Releases HTTP client traits, and safe archive extraction.
//!
//! Isolates `GITHUB_TOKEN`/`GH_TOKEN` environment inspection, HTTPS release queries/downloads,
//! and `.tar.gz`/`.zip` archive extraction behind deterministic traits so every online, offline,
//! rate-limited, and security-rejection branch is 100% unit-testable without network access.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use crate::error::{Error, Result};
use crate::io::FileSystem;
use crate::platform::{OsKind, PlatformInfo};
use crate::process::{CommandSpec, ProcessRunner};
use crate::types::{
    ArchiveFormat, BinaryName, CommandArg, CompilerId, DownloadUrl, ExitStatusCode, GithubRepoSlug,
};

/// Trait abstracting read-only process environment variable lookup (avoiding `unsafe` `set_var` in tests).
pub trait EnvLookup: core::fmt::Debug + Send + Sync {
    /// Looks up the value of `key` in the environment.
    ///
    /// # Arguments
    ///
    /// * `key` - Environment variable name (e.g., `"GITHUB_TOKEN"`, `"CBENCH_CACHE_DIR"`).
    ///
    /// # Returns
    ///
    /// Returns `Some(String)` if present and valid UTF-8, or `None` otherwise.
    fn get_env(&self, key: &str) -> Option<String>;
}

/// Production [`EnvLookup`] reading from `std::env::var`.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsEnvLookup;

impl OsEnvLookup {
    /// Constructs a new [`OsEnvLookup`].
    ///
    /// # Returns
    ///
    /// Returns `OsEnvLookup`.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl EnvLookup for OsEnvLookup {
    /// Queries `std::env::var(key)`.
    ///
    /// # Arguments
    ///
    /// * `key` - Environment variable key.
    ///
    /// # Returns
    ///
    /// Returns `Some(val)` when defined in the host environment.
    fn get_env(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }
}

/// Deterministic table-backed [`EnvLookup`] for unit and integration testing.
#[derive(Debug, Default, Clone)]
pub struct MapEnvLookup {
    /// Stored environment key-value map.
    vars: BTreeMap<String, String>,
}

impl MapEnvLookup {
    /// Constructs an empty [`MapEnvLookup`].
    ///
    /// # Returns
    ///
    /// Returns an empty [`MapEnvLookup`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces an environment variable in `self`.
    ///
    /// # Arguments
    ///
    /// * `key` - Environment variable name.
    /// * `value` - Environment variable value.
    ///
    /// # Returns
    ///
    /// Returns the updated [`MapEnvLookup`].
    #[must_use]
    pub fn with_var(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.vars.insert(key.into(), value.into());
        self
    }
}

impl EnvLookup for MapEnvLookup {
    /// Looks up `key` in `self.vars`.
    ///
    /// # Arguments
    ///
    /// * `key` - Environment variable name.
    ///
    /// # Returns
    ///
    /// Returns `Some(String)` when registered.
    fn get_env(&self, key: &str) -> Option<String> {
        self.vars.get(key).cloned()
    }
}

/// Trait abstracting HTTPS requests for GitHub Releases metadata and pre-built binary downloads.
pub trait ReleaseHttpClient: core::fmt::Debug + Send + Sync {
    /// Performs an HTTPS `GET` returning UTF-8 text (JSON metadata or `.sha256` manifest).
    ///
    /// # Arguments
    ///
    /// * `repo` - Target [`GithubRepoSlug`] reported in diagnostics.
    /// * `url` - Validated HTTPS endpoint URL.
    ///
    /// # Returns
    ///
    /// Returns the UTF-8 response body.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GithubApi`] if the request fails or returns a non-2xx HTTP status.
    fn get_text(&self, repo: &GithubRepoSlug, url: &DownloadUrl) -> Result<String>;

    /// Downloads a pre-built binary release asset directly to `dest_path`.
    ///
    /// # Arguments
    ///
    /// * `compiler_id` - Compiler identifier reported in diagnostics.
    /// * `url` - Validated HTTPS asset download URL.
    /// * `dest_path` - Destination file path on disk.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` when the download succeeds.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ReleaseDownloadFailed`] on network or HTTP failure.
    fn download_to_path(
        &self,
        compiler_id: &CompilerId,
        url: &DownloadUrl,
        dest_path: &Path,
    ) -> Result<()>;
}

/// Production [`ReleaseHttpClient`] invoking `curl` without an intermediate shell via [`ProcessRunner`].
#[derive(Debug)]
pub struct CurlReleaseHttpClient<'a> {
    /// Subprocess runner executing `curl`.
    runner: &'a dyn ProcessRunner,
    /// Environment lookup providing optional `GITHUB_TOKEN` / `GH_TOKEN` bearer authentication.
    env: &'a dyn EnvLookup,
    /// `curl` executable name (`"curl"` or `"curl.exe"`).
    curl_binary: BinaryName,
}

impl<'a> CurlReleaseHttpClient<'a> {
    /// Constructs a [`CurlReleaseHttpClient`] using the platform-appropriate `curl` binary.
    ///
    /// # Arguments
    ///
    /// * `runner` - Subprocess runner implementation.
    /// * `env` - Environment lookup for `GITHUB_TOKEN` / `GH_TOKEN`.
    /// * `platform` - Target platform governing `"curl.exe"` vs `"curl"`.
    ///
    /// # Returns
    ///
    /// Returns a configured [`CurlReleaseHttpClient`].
    #[must_use]
    pub fn new(
        runner: &'a dyn ProcessRunner,
        env: &'a dyn EnvLookup,
        platform: &PlatformInfo,
    ) -> Self {
        let curl_binary = match platform.os {
            OsKind::Windows => BinaryName::from_static("curl.exe"),
            OsKind::Linux | OsKind::MacOs | OsKind::Other(_) => BinaryName::from_static("curl"),
        };
        Self {
            runner,
            env,
            curl_binary,
        }
    }

    /// Resolves an optional GitHub bearer token from `GITHUB_TOKEN` or `GH_TOKEN`.
    ///
    /// # Returns
    ///
    /// Returns `Some(token)` when a non-empty token is configured.
    fn resolve_github_token(&self) -> Option<String> {
        self.env
            .get_env("GITHUB_TOKEN")
            .or_else(|| self.env.get_env("GH_TOKEN"))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// Builds discrete shell-free `curl` CLI arguments with GitHub API headers and optional auth.
    ///
    /// # Arguments
    ///
    /// * `url` - Validated HTTPS target URL.
    /// * `accept_header` - HTTP `Accept` header value.
    /// * `output_file` - Optional `-o <path>` destination file.
    ///
    /// # Returns
    ///
    /// Returns `Vec<CommandArg>` passed directly to `curl`.
    fn build_curl_args(
        &self,
        url: &DownloadUrl,
        accept_header: &str,
        output_file: Option<&Path>,
    ) -> Vec<CommandArg> {
        let mut args = vec![
            CommandArg::from_static("--fail"),
            CommandArg::from_static("--silent"),
            CommandArg::from_static("--show-error"),
            CommandArg::from_static("--location"),
            CommandArg::from_static("--proto"),
            CommandArg::from_static("=https"),
            CommandArg::from_static("--tlsv1.2"),
            CommandArg::from_static("--retry"),
            CommandArg::from_static("3"),
            CommandArg::from_static("-H"),
            CommandArg::from_sanitized(format!("Accept: {accept_header}")),
            CommandArg::from_static("-H"),
            CommandArg::from_static("X-GitHub-Api-Version: 2022-11-28"),
            CommandArg::from_static("-H"),
            CommandArg::from_static("User-Agent: compiler-benchmarks"),
        ];
        if let Some(token) = self.resolve_github_token() {
            args.push(CommandArg::from_static("-H"));
            args.push(CommandArg::from_sanitized(format!(
                "Authorization: Bearer {token}"
            )));
        }
        if let Some(dest) = output_file {
            args.push(CommandArg::from_static("-o"));
            args.push(CommandArg::from_sanitized(
                dest.to_string_lossy().into_owned(),
            ));
        }
        args.push(CommandArg::from_sanitized(url.as_str()));
        args
    }
}

impl ReleaseHttpClient for CurlReleaseHttpClient<'_> {
    /// Executes `curl` to fetch UTF-8 JSON or checksum text from `url`.
    ///
    /// # Arguments
    ///
    /// * `repo` - Target [`GithubRepoSlug`].
    /// * `url` - Validated HTTPS endpoint URL.
    ///
    /// # Returns
    ///
    /// Returns captured `stdout` on HTTP 2xx.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GithubApi`] (with `status_code: Some(404)` when `curl` reports HTTP 404).
    fn get_text(&self, repo: &GithubRepoSlug, url: &DownloadUrl) -> Result<String> {
        let args = self.build_curl_args(url, "application/vnd.github+json", None);
        let spec = CommandSpec::new(self.curl_binary.as_str().into()).with_args(args);
        let output = self
            .runner
            .run_captured(&spec)
            .map_err(|err| Error::GithubApi {
                repo: repo.as_slug(),
                url: url.to_string(),
                status_code: None,
                message: err.to_string(),
            })?;
        if output.exit_code == Some(ExitStatusCode::SUCCESS) {
            Ok(output.stdout)
        } else {
            let trimmed_err = output.stderr.trim().to_string();
            let status_code = trimmed_err.contains("404").then_some(404);
            Err(Error::GithubApi {
                repo: repo.as_slug(),
                url: url.to_string(),
                status_code,
                message: trimmed_err,
            })
        }
    }

    /// Executes `curl -o <dest_path>` to download a binary release archive.
    ///
    /// # Arguments
    ///
    /// * `compiler_id` - Compiler identifier reported on failure.
    /// * `url` - Validated HTTPS asset URL.
    /// * `dest_path` - Destination archive path.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` on HTTP 2xx completion.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ReleaseDownloadFailed`] if spawning `curl` or downloading fails.
    fn download_to_path(
        &self,
        compiler_id: &CompilerId,
        url: &DownloadUrl,
        dest_path: &Path,
    ) -> Result<()> {
        let args = self.build_curl_args(url, "application/octet-stream", Some(dest_path));
        let spec = CommandSpec::new(self.curl_binary.as_str().into()).with_args(args);
        let output =
            self.runner
                .run_captured(&spec)
                .map_err(|err| Error::ReleaseDownloadFailed {
                    compiler_id: compiler_id.to_string(),
                    url: url.to_string(),
                    reason: err.to_string(),
                })?;
        if output.exit_code == Some(ExitStatusCode::SUCCESS) {
            Ok(())
        } else {
            Err(Error::ReleaseDownloadFailed {
                compiler_id: compiler_id.to_string(),
                url: url.to_string(),
                reason: output.stderr.trim().to_string(),
            })
        }
    }
}

/// Memoized `get_text` outcome (`Ok(utf8_body)` or `Err((status_code, message))`).
type MemoizedTextOutcome = core::result::Result<String, (Option<u16>, String)>;

/// Session-scoped [`ReleaseHttpClient`] decorator memoizing [`Self::get_text`] responses by URL.
///
/// Prevents redundant `/releases/latest` and `SHA256SUMS.txt` requests within a single CLI run
/// when multiple compiler pipelines share the same upstream GitHub repository (such as `rook` +
/// `rook-jit` or the 12 EDG C/C++ pipelines).
#[derive(Debug)]
pub struct MemoizingReleaseHttpClient<'a> {
    /// Underlying transport client executing uncached HTTPS requests.
    inner: &'a dyn ReleaseHttpClient,
    /// Memoized UTF-8 text responses (`Ok(body)` or `Err((status_code, message))`) keyed by URL.
    text_cache: Mutex<BTreeMap<DownloadUrl, MemoizedTextOutcome>>,
}

impl<'a> MemoizingReleaseHttpClient<'a> {
    /// Wraps `inner` in an empty session-scoped [`MemoizingReleaseHttpClient`].
    ///
    /// # Arguments
    ///
    /// * `inner` - Underlying [`ReleaseHttpClient`] transport.
    ///
    /// # Returns
    ///
    /// Returns a new [`MemoizingReleaseHttpClient`].
    #[must_use]
    pub fn new(inner: &'a dyn ReleaseHttpClient) -> Self {
        Self {
            inner,
            text_cache: Mutex::new(BTreeMap::new()),
        }
    }
}

impl ReleaseHttpClient for MemoizingReleaseHttpClient<'_> {
    /// Returns a memoized UTF-8 text response for `url`, or fetches and caches it from `self.inner`.
    ///
    /// # Arguments
    ///
    /// * `repo` - Target [`GithubRepoSlug`] reported in diagnostics.
    /// * `url` - Validated HTTPS endpoint URL.
    ///
    /// # Returns
    ///
    /// Returns the UTF-8 response body.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GithubApi`] (or any non-API [`Error`] from `self.inner`) on failure.
    fn get_text(&self, repo: &GithubRepoSlug, url: &DownloadUrl) -> Result<String> {
        {
            let guard = self
                .text_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(cached) = guard.get(url) {
                return match cached {
                    Ok(body) => Ok(body.clone()),
                    Err((status_code, message)) => Err(Error::GithubApi {
                        repo: repo.as_slug(),
                        url: url.to_string(),
                        status_code: *status_code,
                        message: message.clone(),
                    }),
                };
            }
        }

        match self.inner.get_text(repo, url) {
            Ok(body) => {
                self.text_cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(url.clone(), Ok(body.clone()));
                Ok(body)
            }
            Err(Error::GithubApi {
                status_code,
                message,
                ..
            }) => {
                self.text_cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(url.clone(), Err((status_code, message.clone())));
                Err(Error::GithubApi {
                    repo: repo.as_slug(),
                    url: url.to_string(),
                    status_code,
                    message,
                })
            }
            Err(other) => Err(other),
        }
    }

    /// Delegates binary asset downloads directly to `self.inner`.
    ///
    /// # Arguments
    ///
    /// * `compiler_id` - Compiler identifier reported in diagnostics.
    /// * `url` - Validated HTTPS asset download URL.
    /// * `dest_path` - Destination file path on disk.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` when the download succeeds.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ReleaseDownloadFailed`] or [`Error::Io`] on failure.
    fn download_to_path(
        &self,
        compiler_id: &CompilerId,
        url: &DownloadUrl,
        dest_path: &Path,
    ) -> Result<()> {
        self.inner.download_to_path(compiler_id, url, dest_path)
    }
}

/// Deterministic in-memory [`ReleaseHttpClient`] writing downloaded payloads into a [`FileSystem`].
#[derive(Debug)]
pub struct MockReleaseHttpClient<'a> {
    /// Filesystem receiving downloaded archive bytes during [`Self::download_to_path`].
    fs: &'a dyn FileSystem,
    /// Scripted text responses (`Ok(body)` or `Err((status, msg))`) keyed by [`DownloadUrl`].
    text_routes: BTreeMap<DownloadUrl, core::result::Result<String, (Option<u16>, String)>>,
    /// Scripted binary download responses (`Ok(bytes)` or `Err(msg)`) keyed by [`DownloadUrl`].
    binary_routes: BTreeMap<DownloadUrl, core::result::Result<Vec<u8>, String>>,
    /// Total count of HTTP requests performed (for verifying offline and cache-hit fast paths).
    request_counter: Mutex<usize>,
}

impl<'a> MockReleaseHttpClient<'a> {
    /// Constructs an empty [`MockReleaseHttpClient`] backed by `fs`.
    ///
    /// # Arguments
    ///
    /// * `fs` - Filesystem into which mocked binary downloads are written.
    ///
    /// # Returns
    ///
    /// Returns a new [`MockReleaseHttpClient`].
    #[must_use]
    pub fn new(fs: &'a dyn FileSystem) -> Self {
        Self {
            fs,
            text_routes: BTreeMap::new(),
            binary_routes: BTreeMap::new(),
            request_counter: Mutex::new(0),
        }
    }

    /// Registers a successful UTF-8 text/JSON response for `url`.
    ///
    /// # Arguments
    ///
    /// * `url` - Request URL to match.
    /// * `body` - UTF-8 response payload.
    pub fn register_text(&mut self, url: DownloadUrl, body: impl Into<String>) {
        self.text_routes.insert(url, Ok(body.into()));
    }

    /// Registers an HTTP failure response for `get_text` on `url`.
    ///
    /// # Arguments
    ///
    /// * `url` - Request URL to match.
    /// * `status_code` - Optional simulated HTTP status (e.g., `Some(404)`).
    /// * `message` - Error message.
    pub fn register_text_error(
        &mut self,
        url: DownloadUrl,
        status_code: Option<u16>,
        message: impl Into<String>,
    ) {
        self.text_routes
            .insert(url, Err((status_code, message.into())));
    }

    /// Registers a binary payload written to `dest_path` when `download_to_path` requests `url`.
    ///
    /// # Arguments
    ///
    /// * `url` - Asset download URL to match.
    /// * `bytes` - Raw archive bytes to write.
    pub fn register_binary(&mut self, url: DownloadUrl, bytes: Vec<u8>) {
        self.binary_routes.insert(url, Ok(bytes));
    }

    /// Registers a simulated download error when `download_to_path` requests `url`.
    ///
    /// # Arguments
    ///
    /// * `url` - Asset download URL to match.
    /// * `reason` - Simulated failure message.
    pub fn register_binary_error(&mut self, url: DownloadUrl, reason: impl Into<String>) {
        self.binary_routes.insert(url, Err(reason.into()));
    }

    /// Returns the total number of `get_text` + `download_to_path` invocations recorded so far.
    ///
    /// # Returns
    ///
    /// Returns the request count.
    #[must_use]
    pub fn request_count(&self) -> usize {
        *self
            .request_counter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Increments `self.request_counter` by 1.
    fn record_request(&self) {
        let mut guard = self
            .request_counter
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard += 1;
    }
}

impl ReleaseHttpClient for MockReleaseHttpClient<'_> {
    /// Returns the scripted text response or [`Error::GithubApi`].
    ///
    /// # Arguments
    ///
    /// * `repo` - Target [`GithubRepoSlug`].
    /// * `url` - Requested HTTPS URL.
    ///
    /// # Returns
    ///
    /// Returns scripted response text.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GithubApi`] when unregistered or scripted to fail.
    fn get_text(&self, repo: &GithubRepoSlug, url: &DownloadUrl) -> Result<String> {
        self.record_request();
        match self.text_routes.get(url) {
            Some(Ok(body)) => Ok(body.clone()),
            Some(Err((code, msg))) => Err(Error::GithubApi {
                repo: repo.as_slug(),
                url: url.to_string(),
                status_code: *code,
                message: msg.clone(),
            }),
            None => Err(Error::GithubApi {
                repo: repo.as_slug(),
                url: url.to_string(),
                status_code: Some(404),
                message: "unregistered URL in MockReleaseHttpClient".to_string(),
            }),
        }
    }

    /// Writes the scripted binary payload to `dest_path` via `self.fs`.
    ///
    /// # Arguments
    ///
    /// * `compiler_id` - Compiler identifier.
    /// * `url` - Requested asset download URL.
    /// * `dest_path` - Destination path on `self.fs`.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` when written.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ReleaseDownloadFailed`] or [`Error::Io`] on failure.
    fn download_to_path(
        &self,
        compiler_id: &CompilerId,
        url: &DownloadUrl,
        dest_path: &Path,
    ) -> Result<()> {
        self.record_request();
        match self.binary_routes.get(url) {
            Some(Ok(bytes)) => self.fs.write_bytes(dest_path, bytes),
            Some(Err(reason)) => Err(Error::ReleaseDownloadFailed {
                compiler_id: compiler_id.to_string(),
                url: url.to_string(),
                reason: reason.clone(),
            }),
            None => Err(Error::ReleaseDownloadFailed {
                compiler_id: compiler_id.to_string(),
                url: url.to_string(),
                reason: "unregistered binary URL in MockReleaseHttpClient".to_string(),
            }),
        }
    }
}

/// Trait abstracting safe extraction of `.tar.gz` and `.zip` pre-built toolchain archives.
pub trait ArchiveExtractor: core::fmt::Debug + Send + Sync {
    /// Validates and extracts `archive_path` (`format`) into `dest_dir`, preserving subdirectories.
    ///
    /// # Arguments
    ///
    /// * `archive_path` - Path to the verified archive file.
    /// * `format` - Container format (`TarGz` or `Zip`).
    /// * `dest_dir` - Destination directory where archive contents are unpacked.
    /// * `platform` - Target platform descriptor governing OS archive tool flags.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` when extraction completes cleanly.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ArchiveExtraction`] or [`Error::Io`] on corrupt archives or path-traversal entries.
    fn extract(
        &self,
        archive_path: &Path,
        format: ArchiveFormat,
        dest_dir: &Path,
        platform: &PlatformInfo,
    ) -> Result<()>;
}

/// Validates a single archive entry path string to prevent zip-slip / path-traversal attacks.
///
/// # Arguments
///
/// * `archive_path` - Archive path reported on rejection.
/// * `entry` - Raw entry path listed inside the archive.
///
/// # Returns
///
/// Returns `Ok(())` if `entry` stays strictly inside the extraction root.
///
/// # Errors
///
/// Returns [`Error::ArchiveExtraction`] if `entry` is absolute, Windows drive-prefixed, or contains `..`.
pub fn validate_archive_entry_path(archive_path: &Path, entry: &str) -> Result<()> {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let has_drive_prefix = trimmed.as_bytes().get(1) == Some(&b':');
    if trimmed.starts_with('/') || trimmed.starts_with('\\') || has_drive_prefix {
        return Err(Error::ArchiveExtraction {
            archive_path: archive_path.to_path_buf(),
            reason: format!("archive contains unsafe absolute entry '{trimmed}'"),
        });
    }
    if trimmed.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(Error::ArchiveExtraction {
            archive_path: archive_path.to_path_buf(),
            reason: format!("archive contains path-traversal '..' entry '{trimmed}'"),
        });
    }
    Ok(())
}

/// Production [`ArchiveExtractor`] inspecting and unpacking archives via `tar` / `unzip` over [`ProcessRunner`].
#[derive(Debug)]
pub struct ProcessArchiveExtractor<'a> {
    /// Filesystem implementation used to prepare `dest_dir`.
    fs: &'a dyn FileSystem,
    /// Subprocess runner executing `tar` / `unzip`.
    runner: &'a dyn ProcessRunner,
}

impl<'a> ProcessArchiveExtractor<'a> {
    /// Constructs a [`ProcessArchiveExtractor`].
    ///
    /// # Arguments
    ///
    /// * `fs` - Filesystem implementation.
    /// * `runner` - Subprocess runner implementation.
    ///
    /// # Returns
    ///
    /// Returns a configured [`ProcessArchiveExtractor`].
    #[must_use]
    pub const fn new(fs: &'a dyn FileSystem, runner: &'a dyn ProcessRunner) -> Self {
        Self { fs, runner }
    }

    /// Builds the `(list_spec, extract_spec)` subprocess commands for `(format, platform)`.
    ///
    /// # Arguments
    ///
    /// * `archive_path` - Archive file path.
    /// * `format` - Archive format (`TarGz` or `Zip`).
    /// * `dest_dir` - Extraction destination directory.
    /// * `platform` - Target platform descriptor.
    ///
    /// # Returns
    ///
    /// Returns `(list_command, extract_command)`.
    fn build_commands(
        archive_path: &Path,
        format: ArchiveFormat,
        dest_dir: &Path,
        platform: &PlatformInfo,
    ) -> (CommandSpec, CommandSpec) {
        let archive_arg = CommandArg::from_sanitized(archive_path.to_string_lossy().into_owned());
        let dest_arg = CommandArg::from_sanitized(dest_dir.to_string_lossy().into_owned());

        match (&platform.os, format) {
            (OsKind::Windows, ArchiveFormat::TarGz | ArchiveFormat::Zip) => {
                let list = CommandSpec::new("tar.exe".into())
                    .with_args(vec![CommandArg::from_static("-tf"), archive_arg.clone()]);
                let unpack = CommandSpec::new("tar.exe".into()).with_args(vec![
                    CommandArg::from_static("-xf"),
                    archive_arg,
                    CommandArg::from_static("-C"),
                    dest_arg,
                ]);
                (list, unpack)
            }
            (OsKind::Linux | OsKind::MacOs | OsKind::Other(_), ArchiveFormat::TarGz) => {
                let list = CommandSpec::new("tar".into())
                    .with_args(vec![CommandArg::from_static("-tzf"), archive_arg.clone()]);
                let unpack = CommandSpec::new("tar".into()).with_args(vec![
                    CommandArg::from_static("-xzf"),
                    archive_arg,
                    CommandArg::from_static("-C"),
                    dest_arg,
                ]);
                (list, unpack)
            }
            (OsKind::Linux | OsKind::MacOs | OsKind::Other(_), ArchiveFormat::Zip) => {
                let list = CommandSpec::new("unzip".into())
                    .with_args(vec![CommandArg::from_static("-Z1"), archive_arg.clone()]);
                let unpack = CommandSpec::new("unzip".into()).with_args(vec![
                    CommandArg::from_static("-oq"),
                    archive_arg,
                    CommandArg::from_static("-d"),
                    dest_arg,
                ]);
                (list, unpack)
            }
        }
    }
}

impl ArchiveExtractor for ProcessArchiveExtractor<'_> {
    /// Lists archive entries to reject path traversal before unpacking into `dest_dir`.
    ///
    /// # Arguments
    ///
    /// * `archive_path` - Path to archive file.
    /// * `format` - Archive format (`TarGz` or `Zip`).
    /// * `dest_dir` - Destination extraction directory.
    /// * `platform` - Target platform descriptor.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` on clean extraction.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ArchiveExtraction`] or [`Error::Io`] if listing, path validation, or unpacking fails.
    fn extract(
        &self,
        archive_path: &Path,
        format: ArchiveFormat,
        dest_dir: &Path,
        platform: &PlatformInfo,
    ) -> Result<()> {
        let (list_cmd, unpack_cmd) = Self::build_commands(archive_path, format, dest_dir, platform);

        let list_out =
            self.runner
                .run_captured(&list_cmd)
                .map_err(|err| Error::ArchiveExtraction {
                    archive_path: archive_path.to_path_buf(),
                    reason: format!("failed listing archive contents: {err}"),
                })?;
        if list_out.exit_code != Some(ExitStatusCode::SUCCESS) {
            return Err(Error::ArchiveExtraction {
                archive_path: archive_path.to_path_buf(),
                reason: format!("archive listing failed: {}", list_out.stderr.trim()),
            });
        }
        for line in list_out.stdout.lines() {
            validate_archive_entry_path(archive_path, line)?;
        }

        self.fs.create_dir_all(dest_dir)?;
        let unpack_out =
            self.runner
                .run_captured(&unpack_cmd)
                .map_err(|err| Error::ArchiveExtraction {
                    archive_path: archive_path.to_path_buf(),
                    reason: format!("failed running archive extractor: {err}"),
                })?;
        if unpack_out.exit_code != Some(ExitStatusCode::SUCCESS) {
            return Err(Error::ArchiveExtraction {
                archive_path: archive_path.to_path_buf(),
                reason: format!("archive extraction failed: {}", unpack_out.stderr.trim()),
            });
        }
        Ok(())
    }
}

/// Deterministic in-memory [`ArchiveExtractor`] materializing scripted relative files into `dest_dir`.
#[derive(Debug)]
pub struct MockArchiveExtractor<'a> {
    /// Filesystem into which extracted virtual files are written.
    fs: &'a dyn FileSystem,
    /// Relative `(path, bytes)` entries populated on successful extraction.
    entries: Vec<(String, Vec<u8>)>,
    /// Optional forced extraction failure message.
    forced_error: Option<String>,
}

impl<'a> MockArchiveExtractor<'a> {
    /// Constructs a [`MockArchiveExtractor`] backed by `fs`.
    ///
    /// # Arguments
    ///
    /// * `fs` - Filesystem receiving unpacked virtual files.
    ///
    /// # Returns
    ///
    /// Returns an empty [`MockArchiveExtractor`].
    #[must_use]
    pub const fn new(fs: &'a dyn FileSystem) -> Self {
        Self {
            fs,
            entries: Vec::new(),
            forced_error: None,
        }
    }

    /// Adds a virtual file (`rel_path`, `bytes`) written under `dest_dir` on extraction.
    ///
    /// # Arguments
    ///
    /// * `rel_path` - Relative path inside the archive (e.g., `"rook-v0.1.0/bin/rook"`).
    /// * `bytes` - Raw file bytes.
    ///
    /// # Returns
    ///
    /// Returns the updated [`MockArchiveExtractor`].
    #[must_use]
    pub fn with_file(mut self, rel_path: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        self.entries.push((rel_path.into(), bytes.into()));
        self
    }

    /// Configures `extract` to fail with [`Error::ArchiveExtraction`].
    ///
    /// # Arguments
    ///
    /// * `reason` - Failure reason message.
    ///
    /// # Returns
    ///
    /// Returns the updated [`MockArchiveExtractor`].
    #[must_use]
    pub fn with_error(mut self, reason: impl Into<String>) -> Self {
        self.forced_error = Some(reason.into());
        self
    }
}

impl ArchiveExtractor for MockArchiveExtractor<'_> {
    /// Validates and writes scripted `self.entries` beneath `dest_dir`.
    ///
    /// # Arguments
    ///
    /// * `archive_path` - Archive path inspected.
    /// * `format` - Archive format (`TarGz` or `Zip`).
    /// * `dest_dir` - Destination directory.
    /// * `platform` - Target platform descriptor.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` on success.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ArchiveExtraction`] or [`Error::Io`] on scripted failure or invalid paths.
    fn extract(
        &self,
        archive_path: &Path,
        format: ArchiveFormat,
        dest_dir: &Path,
        platform: &PlatformInfo,
    ) -> Result<()> {
        let _ = (format, platform);
        if let Some(reason) = &self.forced_error {
            return Err(Error::ArchiveExtraction {
                archive_path: archive_path.to_path_buf(),
                reason: reason.clone(),
            });
        }
        self.fs.create_dir_all(dest_dir)?;
        for (rel, content) in &self.entries {
            validate_archive_entry_path(archive_path, rel)?;
            if let Some((dir_part, _)) = rel.rsplit_once(['/', '\\']) {
                self.fs.create_dir_all(&dest_dir.join(dir_part))?;
            }
            self.fs.write_bytes(&dest_dir.join(rel), content)?;
        }
        Ok(())
    }
}
