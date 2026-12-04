//! Unified crate-wide error enumeration and `Result` type alias.
//!
//! All fallible operations in `compiler_benchmarks` and `cbench` return [`Result<T>`],
//! backed by a single strongly typed [`Error`] enum powered by `derive_more` without
//! `anyhow`, `thiserror`, or trait-object error boxing.

use std::path::PathBuf;

use crate::types::TranspileStage;

/// Unified error type covering all library, backend, configuration, and CLI failures.
#[derive(Debug, derive_more::Display, derive_more::Error, derive_more::From)]
pub enum Error {
    /// Underlying filesystem or child-process I/O error.
    #[display("I/O error: {_0}")]
    Io(
        /// Source standard library I/O error.
        std::io::Error,
    ),

    /// JSON serialization or deserialization failure.
    #[display("JSON error: {_0}")]
    Json(
        /// Source `serde_json` error.
        serde_json::Error,
    ),

    /// TOML manifest deserialization failure.
    #[display("TOML parse error: {_0}")]
    TomlDeserialize(
        /// Source TOML deserialization error.
        toml::de::Error,
    ),

    /// TOML manifest serialization failure.
    #[display("TOML serialize error: {_0}")]
    TomlSerialize(
        /// Source TOML serialization error.
        toml::ser::Error,
    ),

    /// CSV report serialization failure.
    #[display("CSV error: {_0}")]
    Csv(
        /// Source CSV reader/writer error.
        csv::Error,
    ),

    /// UTF-8 byte sequence decoding failure.
    #[display("UTF-8 decode error: {_0}")]
    Utf8(
        /// Source UTF-8 conversion error.
        std::string::FromUtf8Error,
    ),

    /// Executable path lookup failure via `which`.
    #[display("executable lookup error: {_0}")]
    Which(
        /// Source `which` lookup error.
        which::Error,
    ),

    /// Domain identifier failed strong-type validation.
    #[display("invalid {kind} identifier '{value}': {reason}")]
    #[from(ignore)]
    InvalidIdentifier {
        /// Category of identifier being constructed (e.g., `"compiler_id"`).
        kind: &'static str,
        /// Rejected raw string value.
        value: String,
        /// Explanation of why validation failed.
        reason: &'static str,
    },

    /// Numeric measurement or count failed strong-type invariant validation.
    #[display("invalid {metric} value '{value}': {reason}")]
    #[from(ignore)]
    InvalidMetricValue {
        /// Name of the domain value type (e.g., `"duration_seconds"`).
        metric: &'static str,
        /// String representation of the rejected numeric input.
        value: String,
        /// Explanation of the violated invariant.
        reason: &'static str,
    },

    /// Benchmark configuration or manifest failed semantic validation.
    #[display("configuration error: {message}")]
    #[from(ignore)]
    ConfigValidation {
        /// Detailed validation message.
        message: String,
    },

    /// Automatic benchmark directory discovery encountered an invalid layout or conflict.
    #[display("suite discovery error at '{}': {reason}", path.display())]
    #[from(ignore)]
    SuiteDiscovery {
        /// Filesystem path where the discovery error occurred.
        path: PathBuf,
        /// Diagnostic description of the discovery problem.
        reason: String,
    },

    /// Required compiler or virtual-machine runtime binary could not be located.
    #[display("compiler '{compiler_id}' was not found (searched: {searched_binaries:?})")]
    #[from(ignore)]
    CompilerNotFound {
        /// Identifier of the missing compiler.
        compiler_id: String,
        /// Candidate executable names or paths searched.
        searched_binaries: Vec<String>,
    },

    /// No installed compilers matched the active suite languages and user filters.
    #[display("no installed compilers matched selection: {filter_description}")]
    #[from(ignore)]
    NoCompilersMatched {
        /// Human-readable summary of the active compiler/language filters.
        filter_description: String,
    },

    /// No benchmark tests matched the active suite and user filters.
    #[display("no benchmark tests matched selection: {filter_description}")]
    #[from(ignore)]
    NoTestsMatched {
        /// Human-readable summary of the active test/language filters.
        filter_description: String,
    },

    /// Compiler command template contained an unknown `{...}` placeholder token.
    #[display("unknown placeholder '{placeholder}' in command template '{template}'")]
    #[from(ignore)]
    TemplateInterpolation {
        /// Full raw command template argument.
        template: String,
        /// Unrecognized placeholder token.
        placeholder: String,
    },

    /// Ahead-of-time or bytecode compiler exited with a non-zero status code.
    #[display(
        "compilation failed for test '{test_name}' with compiler '{compiler_id}' (exit {exit_code:?}): {stderr}"
    )]
    #[from(ignore)]
    CompilationFailed {
        /// Identifier of the failing compiler.
        compiler_id: String,
        /// Canonical test name being compiled.
        test_name: String,
        /// Exit code returned by the compiler process, if any.
        exit_code: Option<i32>,
        /// Captured standard error output from the compiler.
        stderr: String,
    },

    /// Compiled artifact, VM, or interpreter exited with an unexpected failure during execution.
    #[display(
        "execution failed for test '{test_name}' with compiler '{compiler_id}' (exit {exit_code:?}): {stderr}"
    )]
    #[from(ignore)]
    ExecutionFailed {
        /// Identifier of the compiler under test.
        compiler_id: String,
        /// Canonical test name being executed.
        test_name: String,
        /// Exit code returned by the executed program, if any.
        exit_code: Option<i32>,
        /// Captured standard error output from the executed program.
        stderr: String,
    },

    /// Executed program output or exit code disagreed with the benchmark's expected result.
    #[display(
        "output verification failed for test '{test_name}' with compiler '{compiler_id}': expected {expected}, got {actual}"
    )]
    #[from(ignore)]
    OutputMismatch {
        /// Identifier of the compiler whose output diverged.
        compiler_id: String,
        /// Canonical test name being verified.
        test_name: String,
        /// Expected exit code or stdout description.
        expected: String,
        /// Observed exit code or stdout description.
        actual: String,
    },

    /// `hyperfine` subprocess failed or emitted an unsupported/corrupt JSON payload.
    #[display("hyperfine backend error: {reason}")]
    #[from(ignore)]
    Hyperfine {
        /// Diagnostic message describing the `hyperfine` failure.
        reason: String,
    },

    /// Statistical aggregation was requested for an empty sample slice.
    #[display("cannot compute statistics from empty sample set in '{context}'")]
    #[from(ignore)]
    EmptyMeasurements {
        /// Metric or phase context where samples were empty.
        context: String,
    },

    /// Project scaffolding refused to overwrite an existing file or directory.
    #[display("scaffold target '{}' already exists (pass --force to allow overwrite)", path.display())]
    #[from(ignore)]
    ScaffoldTargetExists {
        /// Existing path blocking scaffolding.
        path: PathBuf,
    },

    /// Command-line argument parsing or CLI invocation error.
    #[display("CLI error: {message}")]
    #[from(ignore)]
    CliArgument {
        /// Diagnostic message produced by CLI parsing or validation.
        message: String,
    },

    /// Local sibling work-in-progress repository was missing required files or artifacts.
    #[display(
        "sibling repository for compiler '{compiler_id}' at '{}' is invalid: {reason}",
        repo_path.display()
    )]
    #[from(ignore)]
    SiblingRepoInvalid {
        /// Identifier of the maintained compiler being probed.
        compiler_id: String,
        /// Path to the candidate sibling repository directory.
        repo_path: PathBuf,
        /// Explanation of why the sibling repository could not satisfy discovery.
        reason: String,
    },

    /// HTTP or JSON contract failure while querying the GitHub Releases API.
    #[display("GitHub API error for '{repo}' ({url}, status {status_code:?}): {message}")]
    #[from(ignore)]
    GithubApi {
        /// GitHub `owner/repo` slug queried.
        repo: String,
        /// Sanitized request URL (never containing authentication secrets).
        url: String,
        /// Optional HTTP status code reported by the client.
        status_code: Option<u16>,
        /// Human-readable error message.
        message: String,
    },

    /// GitHub repository has no published tagged release matching the active policy.
    #[display("no tagged GitHub release found for compiler '{compiler_id}' in '{repo}'")]
    #[from(ignore)]
    NoTaggedReleaseFound {
        /// Identifier of the compiler being resolved.
        compiler_id: String,
        /// GitHub `owner/repo` slug queried.
        repo: String,
    },

    /// Tagged GitHub release did not contain a pre-compiled binary archive for the host target triple.
    #[display(
        "release '{tag}' of '{repo}' for compiler '{compiler_id}' has no binary archive for target '{target_triple}' (assets: {available_assets:?})"
    )]
    #[from(ignore)]
    ReleaseAssetNotFound {
        /// Identifier of the compiler being resolved.
        compiler_id: String,
        /// GitHub `owner/repo` slug.
        repo: String,
        /// Release tag name inspected.
        tag: String,
        /// Host Rust target triple requested.
        target_triple: String,
        /// Names of assets attached to the inspected release.
        available_assets: Vec<String>,
    },

    /// Downloading a pre-built release archive or checksum file failed.
    #[display(
        "failed downloading release asset for compiler '{compiler_id}' from '{url}': {reason}"
    )]
    #[from(ignore)]
    ReleaseDownloadFailed {
        /// Identifier of the compiler being downloaded.
        compiler_id: String,
        /// Sanitized asset download URL.
        url: String,
        /// Failure diagnostic.
        reason: String,
    },

    /// Downloaded release archive SHA-256 digest did not match the published `.sha256` manifest.
    #[display(
        "SHA-256 checksum mismatch for '{asset_name}': expected {expected_sha256}, computed {actual_sha256}"
    )]
    #[from(ignore)]
    ChecksumMismatch {
        /// Downloaded release archive filename.
        asset_name: String,
        /// Expected lowercase hex SHA-256 digest from release checksum metadata.
        expected_sha256: String,
        /// Actual lowercase hex SHA-256 digest computed from downloaded bytes.
        actual_sha256: String,
    },

    /// Extracting or validating a downloaded binary release archive failed.
    #[display("archive extraction failed for '{}': {reason}", archive_path.display())]
    #[from(ignore)]
    ArchiveExtraction {
        /// Path to the archive being inspected or extracted.
        archive_path: PathBuf,
        /// Failure or security-rejection reason.
        reason: String,
    },

    /// Toolchain release cache receipt or directory state was unreadable or corrupt.
    #[display("toolchain cache error at '{}': {reason}", cache_path.display())]
    #[from(ignore)]
    ToolchainCache {
        /// Cache file or directory path where the failure occurred.
        cache_path: PathBuf,
        /// Diagnostic description of the cache problem.
        reason: String,
    },

    /// Configuration or caller attempted to compile a fallback compiler from source instead of downloading binaries.
    #[display(
        "compiling compiler '{compiler_id}' from source is forbidden (must use pre-built sibling binary or GitHub release binary asset): {reason}"
    )]
    #[from(ignore)]
    SourceCompilationForbidden {
        /// Identifier of the compiler whose configuration requested source compilation.
        compiler_id: String,
        /// Explanation of the rejected source-build setting or URL.
        reason: String,
    },

    /// Git tag did not match the allowed automated release patterns (`v*` or `YYYY-MM-DD[_<number>]`).
    #[display(
        "tag '{tag}' is not eligible for automated release (expected 'v*' or 'YYYY-MM-DD' optionally suffixed with '_<number>', e.g. '2026-10-10_0')"
    )]
    #[from(ignore)]
    UnsupportedReleaseTag {
        /// Rejected Git tag string.
        tag: String,
    },

    /// Multi-platform release report aggregation was invoked with zero input reports.
    #[display("cannot aggregate multi-platform release report from zero benchmark reports")]
    EmptyReleaseAggregation,

    /// Two benchmark reports targeted the exact same `(os, arch)` runner during release aggregation.
    #[display(
        "duplicate benchmark report for platform '{platform_slug}' in multi-platform release aggregation"
    )]
    #[from(ignore)]
    DuplicatePlatformReport {
        /// Canonical `<os>-<arch>` platform slug that appeared more than once.
        platform_slug: String,
    },

    /// One stage of a two-stage transpiler pipeline (`TranspiledAheadOfTime`) exited with a non-zero status.
    #[display(
        "transpilation stage '{stage}' failed for test '{test_name}' with compiler '{compiler_id}' (exit {exit_code:?}): {stderr}"
    )]
    #[from(ignore)]
    TranspilationStageFailed {
        /// Identifier of the failing two-stage compiler pipeline.
        compiler_id: String,
        /// Canonical test name being compiled.
        test_name: String,
        /// Stage (`stage1-frontend-emit` or `stage2-downstream-compile`) that failed.
        stage: TranspileStage,
        /// Exit code returned by the child process, if any.
        exit_code: Option<i32>,
        /// Captured standard error output from the failing stage.
        stderr: String,
    },

    /// Downstream host C/C++ compiler required by a two-stage transpiler pipeline was not found.
    #[display(
        "downstream compiler for two-stage pipeline '{compiler_id}' was not found (searched: {searched_binaries:?})"
    )]
    #[from(ignore)]
    DownstreamCompilerNotFound {
        /// Identifier of the two-stage compiler pipeline.
        compiler_id: String,
        /// Candidate downstream executable names searched.
        searched_binaries: Vec<String>,
    },
}

/// Crate-wide `Result` alias parameterized over the unified [`Error`] enum.
pub type Result<T> = core::result::Result<T, Error>;
