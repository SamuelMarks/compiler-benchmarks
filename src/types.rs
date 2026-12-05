//! Strongly typed domain identifiers, measurement value objects, and policy enums.
//!
//! Eliminates primitive obsession and boolean-flag parameters across the benchmark
//! library by enforcing structural and numerical invariants at construction time.

use std::num::{NonZeroU32, NonZeroUsize};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Validates that `raw` trims to a non-empty string without null bytes.
///
/// # Arguments
///
/// * `kind` - Identifier category label reported on validation failure.
/// * `raw` - Raw input string to validate and trim.
///
/// # Returns
///
/// Returns the trimmed owned `String` when non-empty and free of `'\0'`.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `raw` trims to empty or contains `'\0'`.
fn validate_non_empty_text(kind: &'static str, raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::InvalidIdentifier {
            kind,
            value: raw.to_string(),
            reason: "value must not be empty",
        });
    }
    if trimmed.contains('\0') {
        return Err(Error::InvalidIdentifier {
            kind,
            value: raw.to_string(),
            reason: "value must not contain NUL bytes",
        });
    }
    Ok(trimmed.to_string())
}

/// Validates a canonical ASCII/slug-like identifier (`[a-zA-Z0-9._+-]`, no path separators or spaces).
///
/// # Arguments
///
/// * `kind` - Identifier category label reported on validation failure.
/// * `raw` - Raw candidate identifier string.
/// * `lowercase` - `true` to normalize ASCII characters to lowercase.
///
/// # Returns
///
/// Returns the normalized identifier string.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `raw` is empty, `"."`, `".."`, or contains disallowed characters.
fn validate_slug(kind: &'static str, raw: &str, lowercase: bool) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Error::InvalidIdentifier {
            kind,
            value: raw.to_string(),
            reason: "identifier must not be empty",
        });
    }
    if trimmed == "." || trimmed == ".." {
        return Err(Error::InvalidIdentifier {
            kind,
            value: raw.to_string(),
            reason: "identifier must not be a relative path segment",
        });
    }
    let valid_chars = trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '+' | '.'));
    if !valid_chars {
        return Err(Error::InvalidIdentifier {
            kind,
            value: raw.to_string(),
            reason: "identifier may only contain ASCII alphanumerics, '_', '-', '+', or '.'",
        });
    }
    if lowercase {
        Ok(trimmed.to_ascii_lowercase())
    } else {
        Ok(trimmed.to_string())
    }
}

/// Non-empty trimmed name of a benchmark suite (e.g., `"compiler-shootout"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct SuiteName(
    /// Validated non-empty suite title.
    String,
);

impl SuiteName {
    /// Constructs a [`SuiteName`] from a known-valid static string inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_name` - Non-empty compile-time constant suite name.
    ///
    /// # Returns
    ///
    /// Returns `SuiteName`.
    #[must_use]
    pub(crate) fn from_static(static_name: &'static str) -> Self {
        Self(static_name.to_string())
    }

    /// Validates and constructs a [`SuiteName`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate suite name string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`SuiteName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is blank or contains NUL bytes.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_non_empty_text("suite_name", raw.as_ref()).map(Self)
    }

    /// Borrows the underlying suite name string slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SuiteName {
    /// Error returned when suite name validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`SuiteName`].
    ///
    /// # Arguments
    ///
    /// * `value` - Raw string to validate.
    ///
    /// # Returns
    ///
    /// Returns a validated [`SuiteName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` is empty or contains NUL bytes.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<SuiteName> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`SuiteName`] to unwrap into `String`.
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: SuiteName) -> Self {
        value.0
    }
}

/// Canonical identifier for a logical cross-language benchmark test (e.g., `"fibonacci"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct TestName(
    /// Validated test slug free of path separators.
    String,
);

impl TestName {
    /// Constructs a [`TestName`] from a known-valid static string inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_name` - Compile-time constant test slug.
    ///
    /// # Returns
    ///
    /// Returns `TestName`.
    #[must_use]
    pub(crate) fn from_static(static_name: &'static str) -> Self {
        Self(static_name.to_string())
    }

    /// Validates and constructs a [`TestName`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate test identifier string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`TestName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty, `"."`/`".."`, or contains illegal characters.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_slug("test_name", raw.as_ref(), false).map(Self)
    }

    /// Borrows the canonical test name string slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for TestName {
    /// Error returned when test name validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`TestName`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate test identifier.
    ///
    /// # Returns
    ///
    /// Returns a validated [`TestName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` violates slug rules.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<TestName> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`TestName`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: TestName) -> Self {
        value.0
    }
}

/// Canonical lowercase programming language identifier (e.g., `"r"`, `"ocaml"`, `"cobol"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct LanguageId(
    /// Lowercase validated language slug.
    String,
);

impl LanguageId {
    /// Canonical language identifier for R (`"r"`).
    ///
    /// # Returns
    ///
    /// Returns `LanguageId("r")`.
    #[must_use]
    pub fn r() -> Self {
        Self("r".to_string())
    }

    /// Canonical language identifier for OCaml (`"ocaml"`).
    ///
    /// # Returns
    ///
    /// Returns `LanguageId("ocaml")`.
    #[must_use]
    pub fn ocaml() -> Self {
        Self("ocaml".to_string())
    }

    /// Canonical language identifier for COBOL (`"cobol"`).
    ///
    /// # Returns
    ///
    /// Returns `LanguageId("cobol")`.
    #[must_use]
    pub fn cobol() -> Self {
        Self("cobol".to_string())
    }

    /// Canonical language identifier for ISO C (`"c"`).
    ///
    /// # Returns
    ///
    /// Returns `LanguageId("c")`.
    #[must_use]
    pub fn c() -> Self {
        Self("c".to_string())
    }

    /// Canonical language identifier for ISO C++ (`"cpp"`).
    ///
    /// # Returns
    ///
    /// Returns `LanguageId("cpp")`.
    #[must_use]
    pub fn cpp() -> Self {
        Self("cpp".to_string())
    }

    /// Validates and normalizes a custom or built-in [`LanguageId`] to ASCII lowercase.
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate language identifier (e.g., `"R"`, `"OCaml"`, `"COBOL"`, `"c"`).
    ///
    /// # Returns
    ///
    /// Returns a lowercase validated [`LanguageId`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty or contains disallowed characters.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_slug("language_id", raw.as_ref(), true).map(Self)
    }

    /// Borrows the canonical lowercase language identifier slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for LanguageId {
    /// Error returned when language identifier validation fails.
    type Error = Error;

    /// Converts an owned `String` into a lowercase [`LanguageId`].
    ///
    /// # Arguments
    ///
    /// * `value` - Raw language identifier string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`LanguageId`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` violates slug rules.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<LanguageId> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`LanguageId`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: LanguageId) -> Self {
        value.0
    }
}

/// Canonical lowercase identifier for a registered compiler (e.g., `"gnu-r"`, `"ocamlopt"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct CompilerId(
    /// Lowercase validated compiler slug.
    String,
);

impl CompilerId {
    /// Constructs a [`CompilerId`] from a known-valid lowercase static slug inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_id` - Compile-time constant lowercase compiler ID.
    ///
    /// # Returns
    ///
    /// Returns `CompilerId`.
    #[must_use]
    pub(crate) fn from_static(static_id: &'static str) -> Self {
        Self(static_id.to_string())
    }

    /// Validates and normalizes a [`CompilerId`] to ASCII lowercase.
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate compiler slug string.
    ///
    /// # Returns
    ///
    /// Returns a lowercase validated [`CompilerId`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty or contains invalid characters.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_slug("compiler_id", raw.as_ref(), true).map(Self)
    }

    /// Borrows the canonical compiler identifier slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CompilerId {
    /// Error returned when compiler ID validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`CompilerId`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate compiler slug.
    ///
    /// # Returns
    ///
    /// Returns a validated [`CompilerId`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` violates slug rules.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<CompilerId> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`CompilerId`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: CompilerId) -> Self {
        value.0
    }
}

/// Human-readable display title of a compiler (e.g., `"GnuCOBOL (cobc)"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct CompilerDisplayName(
    /// Validated non-empty display title.
    String,
);

impl CompilerDisplayName {
    /// Constructs a [`CompilerDisplayName`] from a known-valid static string inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_title` - Compile-time constant human-readable display name.
    ///
    /// # Returns
    ///
    /// Returns `CompilerDisplayName`.
    #[must_use]
    pub(crate) fn from_static(static_title: &'static str) -> Self {
        Self(static_title.to_string())
    }

    /// Validates and constructs a [`CompilerDisplayName`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate human-readable compiler name.
    ///
    /// # Returns
    ///
    /// Returns a validated [`CompilerDisplayName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty or contains NUL bytes.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_non_empty_text("compiler_display_name", raw.as_ref()).map(Self)
    }

    /// Borrows the human-readable compiler name slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for CompilerDisplayName {
    /// Error returned when compiler display name validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`CompilerDisplayName`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate display name.
    ///
    /// # Returns
    ///
    /// Returns a validated [`CompilerDisplayName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` is empty or contains NUL bytes.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<CompilerDisplayName> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`CompilerDisplayName`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: CompilerDisplayName) -> Self {
        value.0
    }
}

/// Executable binary name or path token (e.g., `"ocamlopt.opt"` or `"./bin/my-rc"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct BinaryName(
    /// Validated non-empty binary name or path string.
    String,
);

impl BinaryName {
    /// Constructs a [`BinaryName`] from a known-valid static string inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_bin` - Compile-time constant executable name.
    ///
    /// # Returns
    ///
    /// Returns `BinaryName`.
    #[must_use]
    pub(crate) fn from_static(static_bin: &'static str) -> Self {
        Self(static_bin.to_string())
    }

    /// Validates and constructs a [`BinaryName`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate executable name or path string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`BinaryName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty or contains NUL bytes.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_non_empty_text("binary_name", raw.as_ref()).map(Self)
    }

    /// Borrows the binary name string slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for BinaryName {
    /// Error returned when binary name validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`BinaryName`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate binary name string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`BinaryName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` is empty or contains NUL bytes.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<BinaryName> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`BinaryName`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: BinaryName) -> Self {
        value.0
    }
}

/// Normalized single-line version string reported by an installed compiler.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct DetectedVersion(
    /// Single-line normalized version text.
    String,
);

impl DetectedVersion {
    /// Constructs a single-line [`DetectedVersion`] from an internal non-empty string, stripping NUL/newlines.
    ///
    /// # Arguments
    ///
    /// * `value` - Non-empty internal provenance version text.
    ///
    /// # Returns
    ///
    /// Returns a normalized [`DetectedVersion`].
    #[must_use]
    pub(crate) fn from_sanitized(value: impl AsRef<str>) -> Self {
        let cleaned = value.as_ref().replace(['\0', '\r', '\n'], " ");
        Self(cleaned.trim().to_string())
    }

    /// Extracts the first non-empty line from `raw_output` to construct a [`DetectedVersion`].
    ///
    /// # Arguments
    ///
    /// * `raw_output` - Raw stdout/stderr captured from `<compiler> --version`.
    ///
    /// # Returns
    ///
    /// Returns a normalized single-line [`DetectedVersion`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw_output` has no non-empty lines or contains NUL bytes.
    pub fn try_from_probe_output(raw_output: impl AsRef<str>) -> Result<Self> {
        parse_detected_version(raw_output.as_ref()).map(Self)
    }

    /// Borrows the normalized single-line version string.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Extracts and validates a single-line compiler version banner from `text`.
///
/// # Arguments
///
/// * `text` - Raw stdout/stderr probe output.
///
/// # Returns
///
/// Returns the first non-empty trimmed line.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `text` contains NUL bytes or has no non-empty lines.
fn parse_detected_version(text: &str) -> Result<String> {
    if text.contains('\0') {
        return Err(Error::InvalidIdentifier {
            kind: "detected_version",
            value: text.to_string(),
            reason: "version output must not contain NUL bytes",
        });
    }
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| Error::InvalidIdentifier {
            kind: "detected_version",
            value: text.to_string(),
            reason: "version output contained no non-empty lines",
        })?;
    Ok(first_line.to_string())
}

impl TryFrom<String> for DetectedVersion {
    /// Error returned when version text validation fails.
    type Error = Error;

    /// Converts an owned `String` into a normalized [`DetectedVersion`].
    ///
    /// # Arguments
    ///
    /// * `value` - Raw version text.
    ///
    /// # Returns
    ///
    /// Returns a validated [`DetectedVersion`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` is blank or contains NUL bytes.
    fn try_from(value: String) -> Result<Self> {
        Self::try_from_probe_output(value)
    }
}

impl From<DetectedVersion> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`DetectedVersion`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: DetectedVersion) -> Self {
        value.0
    }
}

/// Validated OS environment variable key (non-empty, free of `'='` and `'\0'`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct EnvVarName(
    /// Validated environment variable name.
    String,
);

impl EnvVarName {
    /// Constructs an [`EnvVarName`] from a known-valid static string inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_key` - Compile-time constant environment variable key.
    ///
    /// # Returns
    ///
    /// Returns `EnvVarName`.
    #[must_use]
    pub(crate) fn from_static(static_key: &'static str) -> Self {
        Self(static_key.to_string())
    }

    /// Validates and constructs an [`EnvVarName`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate environment variable name (e.g., `"R_ENABLE_JIT"`).
    ///
    /// # Returns
    ///
    /// Returns a validated [`EnvVarName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty or contains `'='` or `'\0'`.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_env_var_name(raw.as_ref()).map(Self)
    }

    /// Borrows the environment variable key slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validates an environment variable key (`non-empty`, free of `'='` and `'\0'`).
///
/// # Arguments
///
/// * `raw` - Candidate environment variable key.
///
/// # Returns
///
/// Returns the trimmed validated key string.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `raw` is empty or contains `'='` or `'\0'`.
fn validate_env_var_name(raw: &str) -> Result<String> {
    let text = validate_non_empty_text("env_var_name", raw)?;
    if text.contains('=') {
        return Err(Error::InvalidIdentifier {
            kind: "env_var_name",
            value: text,
            reason: "environment variable name must not contain '='",
        });
    }
    Ok(text)
}

impl TryFrom<String> for EnvVarName {
    /// Error returned when environment variable name validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`EnvVarName`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate environment variable key.
    ///
    /// # Returns
    ///
    /// Returns a validated [`EnvVarName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` is empty or contains `'='` or `'\0'`.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<EnvVarName> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`EnvVarName`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: EnvVarName) -> Self {
        value.0
    }
}

/// Validated OS environment variable value (may be empty, free of `'\0'`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct EnvVarValue(
    /// Validated environment variable value string.
    String,
);

impl EnvVarValue {
    /// Constructs an [`EnvVarValue`] from a known-valid static string inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_val` - Compile-time constant environment variable value.
    ///
    /// # Returns
    ///
    /// Returns `EnvVarValue`.
    #[must_use]
    pub(crate) fn from_static(static_val: &'static str) -> Self {
        Self(static_val.to_string())
    }

    /// Constructs an [`EnvVarValue`] from an internal string, stripping any NUL bytes.
    ///
    /// # Arguments
    ///
    /// * `value` - Internal path or value string.
    ///
    /// # Returns
    ///
    /// Returns a NUL-free [`EnvVarValue`].
    #[must_use]
    pub(crate) fn from_sanitized(value: impl AsRef<str>) -> Self {
        Self(value.as_ref().replace('\0', ""))
    }

    /// Validates and constructs an [`EnvVarValue`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate environment variable value.
    ///
    /// # Returns
    ///
    /// Returns a validated [`EnvVarValue`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` contains a NUL byte (`'\0'`).
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_no_nul(
            "env_var_value",
            "environment variable value must not contain NUL bytes",
            raw.as_ref(),
        )
        .map(Self)
    }

    /// Borrows the environment variable value slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for EnvVarValue {
    /// Error returned when environment variable value validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`EnvVarValue`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate environment variable value.
    ///
    /// # Returns
    ///
    /// Returns a validated [`EnvVarValue`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` contains NUL bytes.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<EnvVarValue> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`EnvVarValue`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: EnvVarValue) -> Self {
        value.0
    }
}

/// Validated discrete command-line argument token (free of NUL bytes).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct CommandArg(
    /// Validated single process argument string.
    String,
);

impl CommandArg {
    /// Constructs a [`CommandArg`] from a known-valid static string inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_arg` - Compile-time constant argument token.
    ///
    /// # Returns
    ///
    /// Returns `CommandArg`.
    #[must_use]
    pub(crate) fn from_static(static_arg: &'static str) -> Self {
        Self(static_arg.to_string())
    }

    /// Constructs a [`CommandArg`] from an internal string, stripping any NUL bytes if present.
    ///
    /// # Arguments
    ///
    /// * `value` - String value to wrap safely as a [`CommandArg`].
    ///
    /// # Returns
    ///
    /// Returns a NUL-free [`CommandArg`].
    #[must_use]
    pub(crate) fn from_sanitized(value: impl Into<String>) -> Self {
        Self(value.into().replace('\0', ""))
    }

    /// Returns the default `"0"` scalar optimization level token.
    ///
    /// # Returns
    ///
    /// Returns `CommandArg("0")`.
    #[must_use]
    pub fn default_opt_level() -> Self {
        Self("0".to_string())
    }

    /// Returns the standard `"--version"` flag argument.
    ///
    /// # Returns
    ///
    /// Returns `CommandArg("--version")`.
    #[must_use]
    pub fn version_flag() -> Self {
        Self("--version".to_string())
    }

    /// Validates and constructs a [`CommandArg`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate command-line argument string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`CommandArg`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` contains a NUL byte (`'\0'`).
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_no_nul(
            "command_arg",
            "command argument must not contain NUL bytes",
            raw.as_ref(),
        )
        .map(Self)
    }

    /// Borrows the command argument slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validates that `text` contains zero NUL (`'\0'`) characters without trimming whitespace.
///
/// # Arguments
///
/// * `kind` - Identifier category label reported on validation failure.
/// * `reason` - Diagnostic message reported on NUL byte rejection.
/// * `text` - Candidate text slice.
///
/// # Returns
///
/// Returns an owned `String` copy of `text`.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `text` contains `'\0'`.
fn validate_no_nul(kind: &'static str, reason: &'static str, text: &str) -> Result<String> {
    if text.contains('\0') {
        return Err(Error::InvalidIdentifier {
            kind,
            value: text.to_string(),
            reason,
        });
    }
    Ok(text.to_string())
}

impl TryFrom<String> for CommandArg {
    /// Error returned when command argument validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`CommandArg`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate command argument string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`CommandArg`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` contains NUL bytes.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<CommandArg> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`CommandArg`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: CommandArg) -> Self {
        value.0
    }
}

/// Number of unmeasured warmup iterations executed prior to timed runs.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    derive_more::Display,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct WarmupCount(
    /// Raw warmup count (`0` disables warmup runs).
    u32,
);

impl WarmupCount {
    /// Zero warmup iterations.
    pub const ZERO: Self = Self(0);

    /// Default warmup iteration count (`3`).
    pub const DEFAULT: Self = Self(3);

    /// Constructs a [`WarmupCount`].
    ///
    /// # Arguments
    ///
    /// * `count` - Number of warmup iterations to perform.
    ///
    /// # Returns
    ///
    /// Returns `WarmupCount(count)`.
    #[must_use]
    pub const fn new(count: u32) -> Self {
        Self(count)
    }

    /// Returns the numeric warmup iteration count.
    ///
    /// # Returns
    ///
    /// Returns the `u32` warmup count.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Positive ($\ge 1$) count of timed benchmark runs.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    derive_more::Display,
    Serialize,
    Deserialize,
)]
#[serde(try_from = "u32", into = "u32")]
pub struct RunCount(
    /// Guaranteed non-zero run count.
    NonZeroU32,
);

impl RunCount {
    /// Default minimum timed benchmark runs (`10`, matching `hyperfine`).
    pub const DEFAULT_MIN: Self = Self(NonZeroU32::MIN.saturating_add(9));
    /// Validates and constructs a non-zero [`RunCount`].
    ///
    /// # Arguments
    ///
    /// * `count` - Requested number of timed runs (must be $\ge 1$).
    ///
    /// # Returns
    ///
    /// Returns a validated [`RunCount`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidMetricValue`] if `count == 0`.
    pub fn try_new(count: u32) -> Result<Self> {
        NonZeroU32::new(count)
            .map(Self)
            .ok_or_else(|| Error::InvalidMetricValue {
                metric: "run_count",
                value: count.to_string(),
                reason: "run count must be at least 1",
            })
    }

    /// Constructs a [`RunCount`] from an existing [`NonZeroU32`].
    ///
    /// # Arguments
    ///
    /// * `nonzero` - Validated non-zero integer.
    ///
    /// # Returns
    ///
    /// Returns `RunCount(nonzero)`.
    #[must_use]
    pub const fn from_nonzero(nonzero: NonZeroU32) -> Self {
        Self(nonzero)
    }

    /// Returns the underlying `u32` run count.
    ///
    /// # Returns
    ///
    /// Returns the positive `u32` run count.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

impl TryFrom<u32> for RunCount {
    /// Error returned when `count == 0`.
    type Error = Error;

    /// Converts a `u32` into a validated [`RunCount`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate run count.
    ///
    /// # Returns
    ///
    /// Returns a validated [`RunCount`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidMetricValue`] if `value == 0`.
    fn try_from(value: u32) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<RunCount> for u32 {
    /// Extracts the `u32` run count from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`RunCount`].
    ///
    /// # Returns
    ///
    /// Returns `value.get()`.
    fn from(value: RunCount) -> Self {
        value.get()
    }
}

/// Positive ($\ge 1$) count of collected statistical samples.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    derive_more::Display,
    Serialize,
    Deserialize,
)]
#[serde(try_from = "usize", into = "usize")]
pub struct SampleCount(
    /// Guaranteed non-zero sample count.
    NonZeroUsize,
);

impl SampleCount {
    /// Converts a known-positive run vector length into a [`SampleCount`] saturating at 1 if zero.
    ///
    /// # Arguments
    ///
    /// * `len` - Positive slice length (`>= 1`).
    ///
    /// # Returns
    ///
    /// Returns `SampleCount`.
    #[must_use]
    pub(crate) const fn from_run_len(len: usize) -> Self {
        Self(NonZeroUsize::MIN.saturating_add(len.saturating_sub(1)))
    }

    /// Validates and constructs a [`SampleCount`].
    ///
    /// # Arguments
    ///
    /// * `count` - Number of samples (must be $\ge 1$).
    ///
    /// # Returns
    ///
    /// Returns a validated [`SampleCount`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidMetricValue`] if `count == 0`.
    pub fn try_new(count: usize) -> Result<Self> {
        NonZeroUsize::new(count)
            .map(Self)
            .ok_or_else(|| Error::InvalidMetricValue {
                metric: "sample_count",
                value: count.to_string(),
                reason: "sample count must be at least 1",
            })
    }

    /// Returns the underlying `usize` sample count.
    ///
    /// # Returns
    ///
    /// Returns the positive `usize` value.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0.get()
    }
}

impl TryFrom<usize> for SampleCount {
    /// Error returned when `value == 0`.
    type Error = Error;

    /// Converts a `usize` into a validated [`SampleCount`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate sample count.
    ///
    /// # Returns
    ///
    /// Returns a validated [`SampleCount`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidMetricValue`] if `value == 0`.
    fn try_from(value: usize) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<SampleCount> for usize {
    /// Extracts the `usize` count from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`SampleCount`].
    ///
    /// # Returns
    ///
    /// Returns `value.get()`.
    fn from(value: SampleCount) -> Self {
        value.get()
    }
}

/// Validated finite, non-negative duration measured in seconds.
#[derive(
    Debug, Clone, Copy, PartialEq, PartialOrd, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "f64", into = "f64")]
pub struct DurationSeconds(
    /// Finite duration in seconds (`>= 0.0`).
    f64,
);

impl DurationSeconds {
    /// Zero seconds (`0.0`).
    pub const ZERO: Self = Self(0.0);

    /// Converts an unsigned [`std::time::Duration`] into [`DurationSeconds`] infallibly.
    ///
    /// # Arguments
    ///
    /// * `duration` - Standard library unsigned duration.
    ///
    /// # Returns
    ///
    /// Returns `DurationSeconds(duration.as_secs_f64())`.
    #[must_use]
    pub const fn from_std_duration(duration: std::time::Duration) -> Self {
        Self(duration.as_secs_f64())
    }

    /// Validates that `seconds` is finite and non-negative.
    ///
    /// # Arguments
    ///
    /// * `seconds` - Duration in seconds.
    ///
    /// # Returns
    ///
    /// Returns a validated [`DurationSeconds`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidMetricValue`] if `seconds` is `NaN`, infinite, or `< 0.0`.
    pub fn try_new(seconds: f64) -> Result<Self> {
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(Error::InvalidMetricValue {
                metric: "duration_seconds",
                value: seconds.to_string(),
                reason: "duration must be finite and non-negative",
            });
        }
        Ok(Self(seconds))
    }

    /// Returns the raw `f64` duration in seconds.
    ///
    /// # Returns
    ///
    /// Returns the finite non-negative `f64` value.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for DurationSeconds {
    /// Error returned when `value` is negative or non-finite.
    type Error = Error;

    /// Converts an `f64` into a validated [`DurationSeconds`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate seconds value.
    ///
    /// # Returns
    ///
    /// Returns a validated [`DurationSeconds`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidMetricValue`] if `value` is negative, `NaN`, or infinite.
    fn try_from(value: f64) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<DurationSeconds> for f64 {
    /// Extracts the `f64` seconds value from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`DurationSeconds`].
    ///
    /// # Returns
    ///
    /// Returns `value.get()`.
    fn from(value: DurationSeconds) -> Self {
        value.0
    }
}

/// Explicit byte size quantity used for compiled artifacts and peak resident memory (`RSS`).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    derive_more::Display,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct ByteSize(
    /// Exact quantity in bytes.
    u64,
);

impl ByteSize {
    /// Constructs a [`ByteSize`] from a byte count.
    ///
    /// # Arguments
    ///
    /// * `bytes` - Exact number of bytes.
    ///
    /// # Returns
    ///
    /// Returns `ByteSize(bytes)`.
    #[must_use]
    pub const fn new(bytes: u64) -> Self {
        Self(bytes)
    }

    /// Returns the exact count in bytes.
    ///
    /// # Returns
    ///
    /// Returns the `u64` byte count.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Hardware performance counter measurement (e.g., CPU cycles or retired instructions).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    derive_more::Display,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct HardwareCounter(
    /// Raw hardware counter event count.
    u64,
);

impl HardwareCounter {
    /// Constructs a [`HardwareCounter`].
    ///
    /// # Arguments
    ///
    /// * `count` - Event count reported by the OS/PMU.
    ///
    /// # Returns
    ///
    /// Returns `HardwareCounter(count)`.
    #[must_use]
    pub const fn new(count: u64) -> Self {
        Self(count)
    }

    /// Returns the raw hardware counter event count.
    ///
    /// # Returns
    ///
    /// Returns the `u64` counter value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Positive finite relative performance ratio (`candidate_mean / fastest_mean`).
#[derive(
    Debug, Clone, Copy, PartialEq, PartialOrd, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "f64", into = "f64")]
pub struct SpeedupRatio(
    /// Finite positive ratio (`> 0.0`).
    f64,
);

impl SpeedupRatio {
    /// Unit speedup ratio (`1.0x`, representing the fastest baseline).
    pub const UNIT: Self = Self(1.0);

    /// Validates that `ratio` is finite and strictly positive.
    ///
    /// # Arguments
    ///
    /// * `ratio` - Relative performance factor (`> 0.0`).
    ///
    /// # Returns
    ///
    /// Returns a validated [`SpeedupRatio`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidMetricValue`] if `ratio` is `<= 0.0`, `NaN`, or infinite.
    pub fn try_new(ratio: f64) -> Result<Self> {
        if !ratio.is_finite() || ratio <= 0.0 {
            return Err(Error::InvalidMetricValue {
                metric: "speedup_ratio",
                value: ratio.to_string(),
                reason: "speedup ratio must be finite and strictly positive",
            });
        }
        Ok(Self(ratio))
    }

    /// Returns the raw `f64` ratio.
    ///
    /// # Returns
    ///
    /// Returns the positive `f64` speedup ratio.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for SpeedupRatio {
    /// Error returned when `value` is non-positive or non-finite.
    type Error = Error;

    /// Converts an `f64` into a validated [`SpeedupRatio`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate speedup ratio.
    ///
    /// # Returns
    ///
    /// Returns a validated [`SpeedupRatio`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidMetricValue`] if `value <= 0.0` or non-finite.
    fn try_from(value: f64) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<SpeedupRatio> for f64 {
    /// Extracts the `f64` value from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`SpeedupRatio`].
    ///
    /// # Returns
    ///
    /// Returns `value.get()`.
    fn from(value: SpeedupRatio) -> Self {
        value.0
    }
}

/// Strongly typed child-process exit status code.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    derive_more::Display,
    Serialize,
    Deserialize,
)]
#[serde(transparent)]
pub struct ExitStatusCode(
    /// Process exit code (`0` conventionally denotes success).
    i32,
);

impl ExitStatusCode {
    /// Standard successful process exit code (`0`).
    pub const SUCCESS: Self = Self(0);

    /// Constructs an [`ExitStatusCode`].
    ///
    /// # Arguments
    ///
    /// * `code` - Signed OS exit status code.
    ///
    /// # Returns
    ///
    /// Returns `ExitStatusCode(code)`.
    #[must_use]
    pub const fn new(code: i32) -> Self {
        Self(code)
    }

    /// Returns the raw `i32` exit status code.
    ///
    /// # Returns
    ///
    /// Returns the signed `i32` code.
    #[must_use]
    pub const fn get(self) -> i32 {
        self.0
    }

    /// Checks whether this exit code equals [`Self::SUCCESS`] (`0`).
    ///
    /// # Returns
    ///
    /// Returns `true` if the code is `0`.
    #[must_use]
    pub const fn is_success(self) -> bool {
        self.0 == 0
    }
}

/// Controls whether program output is checked against expected `stdout` and exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VerificationPolicy {
    /// Run a verification check and reject benchmarks whose output diverges.
    VerifyOutput,
    /// Skip output verification and execute timed runs directly.
    SkipVerification,
}

/// Controls whether scaffolding (`init`) is permitted to overwrite existing files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverwritePolicy {
    /// Abort with [`Error::ScaffoldTargetExists`] if target files already exist.
    ForbidOverwrite,
    /// Overwrite existing `bench.toml` and sample files in place.
    AllowOverwrite,
}

/// Selects between full statistical benchmarking and fast single-shot verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunScope {
    /// Measure compilation, artifact size, correctness, and execution timing.
    FullBenchmark,
    /// Compile once and verify program output without timing loops.
    VerifyOnly,
}

/// Named compiler optimization profile applied across discovered compilers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum OptimizationProfile {
    /// Compiler's out-of-the-box default behavior.
    Default,
    /// Unoptimized build with debug symbols/checks (`-O0` / `-g`).
    Debug,
    /// Standard production optimization (`-O2`).
    Release,
    /// Aggressive optimization (`-O3` / maximum inlining).
    MaxOpt,
}

impl OptimizationProfile {
    /// Ordered array of all supported [`OptimizationProfile`] variants.
    pub const ALL: [Self; 4] = [Self::Default, Self::Debug, Self::Release, Self::MaxOpt];

    /// Canonical kebab-case identifier of this profile.
    ///
    /// # Returns
    ///
    /// Returns `"default"`, `"debug"`, `"release"`, or `"max-opt"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Debug => "debug",
            Self::Release => "release",
            Self::MaxOpt => "max-opt",
        }
    }
}

impl core::fmt::Display for OptimizationProfile {
    /// Formats the canonical kebab-case profile name.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for OptimizationProfile {
    /// Error returned when `raw` does not match a known profile name.
    type Err = Error;

    /// Parses `"default"`, `"debug"`, `"release"`, or `"max-opt"` (case-insensitive).
    ///
    /// # Arguments
    ///
    /// * `raw` - Input profile string.
    ///
    /// # Returns
    ///
    /// Returns the matching [`OptimizationProfile`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is not one of the four profile names.
    fn from_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "debug" => Ok(Self::Debug),
            "release" => Ok(Self::Release),
            "max-opt" | "max_opt" | "maxopt" => Ok(Self::MaxOpt),
            _ => Err(Error::InvalidIdentifier {
                kind: "optimization_profile",
                value: raw.to_string(),
                reason: "expected one of: default, debug, release, max-opt",
            }),
        }
    }
}

impl TryFrom<String> for OptimizationProfile {
    /// Error returned when `value` is not a recognized profile.
    type Error = Error;

    /// Parses an owned `String` into an [`OptimizationProfile`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate profile string.
    ///
    /// # Returns
    ///
    /// Returns the parsed [`OptimizationProfile`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn try_from(value: String) -> Result<Self> {
        Self::from_str(&value)
    }
}

impl From<OptimizationProfile> for String {
    /// Converts `value` into its canonical owned `String`.
    ///
    /// # Arguments
    ///
    /// * `value` - Profile enum variant.
    ///
    /// # Returns
    ///
    /// Returns `value.as_str().to_string()`.
    fn from(value: OptimizationProfile) -> Self {
        value.as_str().to_string()
    }
}

/// Strategy for selecting the underlying benchmark measurement backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum BackendSelection {
    /// Prefer `hyperfine` when installed on the system, falling back to the pure-Rust runner.
    Auto,
    /// Require `hyperfine` and fail if it is not installed.
    HyperfineOnly,
    /// Always use the built-in pure-Rust statistical runner (`Instant` + `wait4`).
    NativeOnly,
}

impl BackendSelection {
    /// Canonical string representation (`"auto"`, `"hyperfine"`, or `"native"`).
    ///
    /// # Returns
    ///
    /// Returns the lowercase selection name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::HyperfineOnly => "hyperfine",
            Self::NativeOnly => "native",
        }
    }
}

impl core::fmt::Display for BackendSelection {
    /// Formats the backend selection identifier.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for BackendSelection {
    /// Error returned when `raw` is not a valid backend name.
    type Err = Error;

    /// Parses `"auto"`, `"hyperfine"`, or `"native"` (case-insensitive).
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate backend selection string.
    ///
    /// # Returns
    ///
    /// Returns the parsed [`BackendSelection`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if unrecognized.
    fn from_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "hyperfine" => Ok(Self::HyperfineOnly),
            "native" => Ok(Self::NativeOnly),
            _ => Err(Error::InvalidIdentifier {
                kind: "backend_selection",
                value: raw.to_string(),
                reason: "expected one of: auto, hyperfine, native",
            }),
        }
    }
}

impl TryFrom<String> for BackendSelection {
    /// Error returned when `value` is unrecognized.
    type Error = Error;

    /// Parses an owned `String` into a [`BackendSelection`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate backend string.
    ///
    /// # Returns
    ///
    /// Returns the parsed [`BackendSelection`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn try_from(value: String) -> Result<Self> {
        Self::from_str(&value)
    }
}

impl From<BackendSelection> for String {
    /// Converts `value` into its canonical owned `String`.
    ///
    /// # Arguments
    ///
    /// * `value` - Backend selection variant.
    ///
    /// # Returns
    ///
    /// Returns `value.as_str().to_string()`.
    fn from(value: BackendSelection) -> Self {
        value.as_str().to_string()
    }
}

/// Output serialization format for benchmark and compiler inventory reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ReportFormat {
    /// Structured JSON report (`schema_version: 1`).
    Json,
    /// Tidy flat CSV table with base-unit columns.
    Csv,
    /// Human-readable GitHub-Flavored Markdown tables.
    Markdown,
}

impl ReportFormat {
    /// Canonical lowercase format name (`"json"`, `"csv"`, or `"markdown"`).
    ///
    /// # Returns
    ///
    /// Returns the format identifier slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Markdown => "markdown",
        }
    }
}

impl core::fmt::Display for ReportFormat {
    /// Formats the canonical report format name.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ReportFormat {
    /// Error returned when `raw` is not a supported report format.
    type Err = Error;

    /// Parses `"json"`, `"csv"`, or `"markdown"`/`"md"` (case-insensitive).
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate report format string.
    ///
    /// # Returns
    ///
    /// Returns the matching [`ReportFormat`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if unrecognized.
    fn from_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "json" => Ok(Self::Json),
            "csv" => Ok(Self::Csv),
            "markdown" | "md" => Ok(Self::Markdown),
            _ => Err(Error::InvalidIdentifier {
                kind: "report_format",
                value: raw.to_string(),
                reason: "expected one of: json, csv, markdown",
            }),
        }
    }
}

impl TryFrom<String> for ReportFormat {
    /// Error returned when `value` is unrecognized.
    type Error = Error;

    /// Parses an owned `String` into a [`ReportFormat`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate format string.
    ///
    /// # Returns
    ///
    /// Returns the parsed [`ReportFormat`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn try_from(value: String) -> Result<Self> {
        Self::from_str(&value)
    }
}

impl From<ReportFormat> for String {
    /// Converts `value` into its canonical owned `String`.
    ///
    /// # Arguments
    ///
    /// * `value` - Report format variant.
    ///
    /// # Returns
    ///
    /// Returns `value.as_str().to_string()`.
    fn from(value: ReportFormat) -> Self {
        value.as_str().to_string()
    }
}

/// Validated GitHub account or organization owner identifier (e.g., `"SamuelMarks"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct GithubOwner(
    /// Validated GitHub owner handle.
    String,
);

impl GithubOwner {
    /// Constructs a [`GithubOwner`] from a known-valid static handle inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_owner` - Compile-time constant GitHub owner string.
    ///
    /// # Returns
    ///
    /// Returns `GithubOwner`.
    #[must_use]
    pub(crate) fn from_static(static_owner: &'static str) -> Self {
        Self(static_owner.to_string())
    }

    /// Validates and constructs a [`GithubOwner`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate GitHub owner handle.
    ///
    /// # Returns
    ///
    /// Returns a validated [`GithubOwner`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty, starts/ends with `'-'`, or contains non-alphanumeric characters other than `'-'`.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_github_owner(raw.as_ref()).map(Self)
    }

    /// Borrows the GitHub owner slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validates a GitHub owner/organization handle (`[A-Za-z0-9-]+`, non-empty, no leading/trailing `'-'`).
///
/// # Arguments
///
/// * `raw` - Candidate GitHub owner string.
///
/// # Returns
///
/// Returns the trimmed validated owner string.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] when `raw` violates GitHub owner handle rules.
fn validate_github_owner(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let valid = !trimmed.is_empty()
        && !trimmed.starts_with('-')
        && !trimmed.ends_with('-')
        && trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-');
    if !valid {
        return Err(Error::InvalidIdentifier {
            kind: "github_owner",
            value: raw.to_string(),
            reason: "GitHub owner must be non-empty ASCII alphanumeric/hyphen without leading or trailing '-'",
        });
    }
    Ok(trimmed.to_string())
}

impl TryFrom<String> for GithubOwner {
    /// Error returned when owner validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`GithubOwner`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate owner handle.
    ///
    /// # Returns
    ///
    /// Returns a validated [`GithubOwner`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when invalid.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<GithubOwner> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`GithubOwner`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: GithubOwner) -> Self {
        value.0
    }
}

impl AsRef<str> for GithubOwner {
    /// Borrows the GitHub owner handle as `&str`.
    ///
    /// # Returns
    ///
    /// Returns `self.as_str()`.
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Validated GitHub repository name without owner prefix (e.g., `"rook"`, `"coblang"`, `"olang"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct GithubRepoName(
    /// Validated GitHub repository name.
    String,
);

impl GithubRepoName {
    /// Constructs a [`GithubRepoName`] from a known-valid static name inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_repo` - Compile-time constant repository name.
    ///
    /// # Returns
    ///
    /// Returns `GithubRepoName`.
    #[must_use]
    pub(crate) fn from_static(static_repo: &'static str) -> Self {
        Self(static_repo.to_string())
    }

    /// Validates and constructs a [`GithubRepoName`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate repository name.
    ///
    /// # Returns
    ///
    /// Returns a validated [`GithubRepoName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` violates slug rules.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_slug("github_repo_name", raw.as_ref(), false).map(Self)
    }

    /// Borrows the repository name slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for GithubRepoName {
    /// Error returned when repository name validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`GithubRepoName`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate repository name.
    ///
    /// # Returns
    ///
    /// Returns a validated [`GithubRepoName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when invalid.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<GithubRepoName> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`GithubRepoName`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: GithubRepoName) -> Self {
        value.0
    }
}

impl AsRef<str> for GithubRepoName {
    /// Borrows the GitHub repository name as `&str`.
    ///
    /// # Returns
    ///
    /// Returns `self.as_str()`.
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Strongly typed GitHub `owner/repo` coordinate (e.g., `"SamuelMarks/rook"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct GithubRepoSlug {
    /// Repository owner or organization handle.
    pub owner: GithubOwner,
    /// Repository name under `owner`.
    pub repo: GithubRepoName,
}

impl GithubRepoSlug {
    /// Constructs a [`GithubRepoSlug`] from known-valid compile-time owner and repo constants.
    ///
    /// # Arguments
    ///
    /// * `owner` - Static GitHub owner handle.
    /// * `repo` - Static GitHub repository name.
    ///
    /// # Returns
    ///
    /// Returns `GithubRepoSlug`.
    #[must_use]
    pub(crate) fn from_static(owner: &'static str, repo: &'static str) -> Self {
        Self {
            owner: GithubOwner::from_static(owner),
            repo: GithubRepoName::from_static(repo),
        }
    }

    /// Parses `"owner/repo"` (or `"https://github.com/owner/repo"`) into a [`GithubRepoSlug`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate slug or HTTPS GitHub repository URL.
    ///
    /// # Returns
    ///
    /// Returns a validated [`GithubRepoSlug`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` does not contain exactly two valid path segments.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        parse_github_repo_slug(raw.as_ref())
    }

    /// Formats the canonical `"owner/repo"` string.
    ///
    /// # Returns
    ///
    /// Returns `"<owner>/<repo>"`.
    #[must_use]
    pub fn as_slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// Returns the canonical browser URL (`https://github.com/<owner>/<repo>`).
    ///
    /// # Returns
    ///
    /// Returns the HTTPS repository URL string.
    #[must_use]
    pub fn web_url(&self) -> String {
        format!("https://github.com/{}/{}", self.owner, self.repo)
    }

    /// Returns the GitHub REST API endpoint URL for the latest published release.
    ///
    /// # Returns
    ///
    /// Returns a validated [`DownloadUrl`] pointing to `/repos/<owner>/<repo>/releases/latest`.
    #[must_use]
    pub fn latest_release_api_url(&self) -> DownloadUrl {
        DownloadUrl(format!(
            "https://api.github.com/repos/{}/{}/releases/latest",
            self.owner, self.repo
        ))
    }

    /// Returns the GitHub REST API endpoint URL listing recent tagged releases (including pre-releases).
    ///
    /// # Returns
    ///
    /// Returns a validated [`DownloadUrl`] pointing to `/repos/<owner>/<repo>/releases?per_page=10`.
    #[must_use]
    pub fn releases_list_api_url(&self) -> DownloadUrl {
        DownloadUrl(format!(
            "https://api.github.com/repos/{}/{}/releases?per_page=10",
            self.owner, self.repo
        ))
    }

    /// Returns a filesystem-safe directory key (`"<owner>-<repo>"`) for local release caching.
    ///
    /// # Returns
    ///
    /// Returns `"<owner>-<repo>"`.
    #[must_use]
    pub fn cache_dir_key(&self) -> String {
        format!("{}-{}", self.owner, self.repo)
    }
}

/// Parses `"owner/repo"` or `"https://github.com/owner/repo"` into a [`GithubRepoSlug`].
///
/// # Arguments
///
/// * `raw` - Candidate slug or HTTPS GitHub repository URL.
///
/// # Returns
///
/// Returns a validated [`GithubRepoSlug`].
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `raw` does not contain two valid segments.
fn parse_github_repo_slug(raw: &str) -> Result<GithubRepoSlug> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("https://github.com/")
        .unwrap_or(trimmed)
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let Some((owner_part, repo_part)) = stripped.split_once('/') else {
        return Err(Error::InvalidIdentifier {
            kind: "github_repo_slug",
            value: raw.to_string(),
            reason: "expected 'owner/repo' or 'https://github.com/owner/repo'",
        });
    };
    if repo_part.contains('/') {
        return Err(Error::InvalidIdentifier {
            kind: "github_repo_slug",
            value: raw.to_string(),
            reason: "GitHub repository slug must contain exactly one '/' separator",
        });
    }
    Ok(GithubRepoSlug {
        owner: GithubOwner::try_new(owner_part)?,
        repo: GithubRepoName::try_new(repo_part)?,
    })
}

impl core::fmt::Display for GithubRepoSlug {
    /// Formats `"<owner>/<repo>"`.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}/{}", self.owner, self.repo)
    }
}

impl FromStr for GithubRepoSlug {
    /// Error returned when slug parsing fails.
    type Err = Error;

    /// Parses `"owner/repo"` into [`GithubRepoSlug`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Input repository coordinate string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`GithubRepoSlug`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when invalid.
    fn from_str(raw: &str) -> Result<Self> {
        Self::try_new(raw)
    }
}

impl TryFrom<String> for GithubRepoSlug {
    /// Error returned when slug validation fails.
    type Error = Error;

    /// Converts an owned `String` into a [`GithubRepoSlug`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate slug string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`GithubRepoSlug`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when invalid.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<GithubRepoSlug> for String {
    /// Converts `value` into `"<owner>/<repo>"`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`GithubRepoSlug`].
    ///
    /// # Returns
    ///
    /// Returns `value.as_slug()`.
    fn from(value: GithubRepoSlug) -> Self {
        value.as_slug()
    }
}

/// Validated single-component sibling directory name probed under `..` (e.g., `"rook"` -> `../rook`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct SiblingDirName(
    /// Single directory basename without leading `../` or path separators.
    String,
);

impl SiblingDirName {
    /// Constructs a [`SiblingDirName`] from a known-valid compile-time directory name.
    ///
    /// # Arguments
    ///
    /// * `static_dir` - Static directory basename (e.g., `"rook"`).
    ///
    /// # Returns
    ///
    /// Returns `SiblingDirName`.
    #[must_use]
    pub(crate) fn from_static(static_dir: &'static str) -> Self {
        Self(static_dir.to_string())
    }

    /// Validates a sibling directory name (accepting optional leading `"../"` shorthand in config).
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate sibling directory name such as `"rook"` or `"../rook"`.
    ///
    /// # Returns
    ///
    /// Returns a validated [`SiblingDirName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty or contains nested path segments.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        let trimmed = raw.as_ref().trim();
        let cleaned = trimmed.strip_prefix("../").unwrap_or(trimmed);
        validate_slug("sibling_dir_name", cleaned, false).map(Self)
    }

    /// Borrows the sibling directory basename slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SiblingDirName {
    /// Error returned when sibling directory validation fails.
    type Error = Error;

    /// Converts an owned `String` into a [`SiblingDirName`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate sibling directory string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`SiblingDirName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when invalid.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<SiblingDirName> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`SiblingDirName`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: SiblingDirName) -> Self {
        value.0
    }
}

impl AsRef<str> for SiblingDirName {
    /// Borrows the sibling directory basename as `&str`.
    ///
    /// # Returns
    ///
    /// Returns `self.as_str()`.
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Validated Git release tag name safe to embed in cache paths (e.g., `"v0.1.0"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct ReleaseTag(
    /// Validated tag identifier free of path separators.
    String,
);

impl ReleaseTag {
    /// Validates and constructs a [`ReleaseTag`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate Git release tag string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`ReleaseTag`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty, `"."`/`".."`, or contains path separators/spaces.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_slug("release_tag", raw.as_ref(), false).map(Self)
    }

    /// Parses a [`ReleaseTag`] from either a bare tag (`"v0.1.0"`) or a Git tag ref (`"refs/tags/v0.1.0"`).
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate tag name or `refs/tags/<tag>` reference string.
    ///
    /// # Returns
    ///
    /// Returns the validated [`ReleaseTag`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if the stripped tag is empty or contains invalid characters.
    pub fn try_from_git_ref(raw: impl AsRef<str>) -> Result<Self> {
        let trimmed = raw.as_ref().trim();
        let stripped = trimmed.strip_prefix("refs/tags/").unwrap_or(trimmed);
        Self::try_new(stripped)
    }

    /// Borrows the release tag slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Classifies `self` if it satisfies the automated GitHub Release tag policy (`v*` or `YYYY-MM-DD[_<number>]`).
    ///
    /// # Returns
    ///
    /// Returns `Some(ReleaseTagKind)` when `self` begins with `'v'` followed by at least one character
    /// or matches a valid Gregorian calendar date `YYYY-MM-DD` with an optional `_<u32>` sequence suffix;
    /// returns `None` otherwise.
    #[must_use]
    pub fn classify_release_tag(&self) -> Option<ReleaseTagKind> {
        if let Some(version) = self.0.strip_prefix('v') {
            if version.is_empty() {
                return None;
            }
            return Some(ReleaseTagKind::VersionPrefixed {
                version: version.to_string(),
            });
        }
        parse_calendar_release_tag(&self.0)
    }

    /// Verifies that `self` is eligible to trigger an automated GitHub Release.
    ///
    /// # Returns
    ///
    /// Returns the matched [`ReleaseTagKind`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::UnsupportedReleaseTag`] if `self` matches neither `v*` nor `YYYY-MM-DD[_<number>]`.
    pub fn require_publishable(&self) -> Result<ReleaseTagKind> {
        self.classify_release_tag()
            .ok_or_else(|| Error::UnsupportedReleaseTag {
                tag: self.0.clone(),
            })
    }
}

/// Classification of Git tags eligible to publish automated benchmark GitHub Releases.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReleaseTagKind {
    /// Version-prefixed release tag starting with `'v'` followed by a non-empty version slug (e.g., `"v0.1.0"`).
    VersionPrefixed {
        /// Version suffix following the leading `'v'` character.
        version: String,
    },
    /// Calendar-dated release tag `YYYY-MM-DD` optionally suffixed with `_<number>` (e.g., `"2026-10-10"` or `"2026-10-10_0"`).
    CalendarDate {
        /// Four-digit calendar year (`0000..=9999`).
        year: u16,
        /// Calendar month (`1..=12`).
        month: u8,
        /// Valid calendar day for `(year, month)` (`1..=31`, Gregorian leap-year aware).
        day: u8,
        /// Optional non-negative integer sequence number following `'_'`.
        sequence: Option<u32>,
    },
}

impl ReleaseTagKind {
    /// Canonical `snake_case` category identifier (`"version_prefixed"` or `"calendar_date"`).
    ///
    /// # Returns
    ///
    /// Returns `"version_prefixed"` or `"calendar_date"`.
    #[must_use]
    pub const fn kind_label(&self) -> &'static str {
        match self {
            Self::VersionPrefixed { .. } => "version_prefixed",
            Self::CalendarDate { .. } => "calendar_date",
        }
    }
}

impl core::fmt::Display for ReleaseTagKind {
    /// Formats the canonical release tag category label.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.kind_label())
    }
}

/// Parses a `YYYY-MM-DD` or `YYYY-MM-DD_<u32>` calendar release tag into [`ReleaseTagKind::CalendarDate`].
///
/// # Arguments
///
/// * `raw` - Candidate tag slice.
///
/// # Returns
///
/// Returns `Some(ReleaseTagKind::CalendarDate)` when `raw` is a valid Gregorian date with optional `_<u32>` suffix.
#[allow(clippy::cast_possible_truncation)]
fn parse_calendar_release_tag(raw: &str) -> Option<ReleaseTagKind> {
    let (date_part, sequence) = match raw.split_once('_') {
        Some((date_raw, seq_raw)) => (date_raw, Some(parse_decimal_u32_exact(seq_raw)?)),
        None => (raw, None),
    };
    let (year_str, month_day) = date_part.split_once('-')?;
    let (month_str, day_str) = month_day.split_once('-')?;

    let year = parse_fixed_digits(year_str, 4)? as u16;
    let month = parse_fixed_digits(month_str, 2)? as u8;
    let day = parse_fixed_digits(day_str, 2)? as u8;
    let max_day = days_in_month(year, month)?;
    if day == 0 || day > max_day {
        return None;
    }
    Some(ReleaseTagKind::CalendarDate {
        year,
        month,
        day,
        sequence,
    })
}

/// Parses a non-empty ASCII decimal digit sequence into `u32` (rejecting `'+'` signs and non-digits).
///
/// # Arguments
///
/// * `raw` - Candidate digit string following `'_'`.
///
/// # Returns
///
/// Returns `Some(u32)` if `raw` consists strictly of `1..` ASCII digits within `0..=u32::MAX`.
fn parse_decimal_u32_exact(raw: &str) -> Option<u32> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u32>().ok()
}

/// Parses an exact-length ASCII digit token (`expected_len <= 4`) into a `u32`.
///
/// # Arguments
///
/// * `raw` - Candidate digit slice.
/// * `expected_len` - Required byte/character length (e.g., `4` for `YYYY`, `2` for `MM`/`DD`).
///
/// # Returns
///
/// Returns `Some(value)` when `raw` has exact length `expected_len` and contains only ASCII digits.
fn parse_fixed_digits(raw: &str, expected_len: usize) -> Option<u32> {
    if raw.len() != expected_len {
        return None;
    }
    let mut acc: u32 = 0;
    for byte in raw.bytes() {
        if !byte.is_ascii_digit() {
            return None;
        }
        acc = acc * 10 + u32::from(byte - b'0');
    }
    Some(acc)
}

/// Determines whether `year` is a Gregorian leap year.
///
/// # Arguments
///
/// * `year` - Four-digit Gregorian calendar year.
///
/// # Returns
///
/// Returns `true` if `year` is divisible by 4 (except centuries not divisible by 400).
const fn is_leap_year(year: u16) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

/// Returns the number of valid calendar days in `(year, month)`.
///
/// # Arguments
///
/// * `year` - Four-digit Gregorian calendar year.
/// * `month` - One-based calendar month (`1..=12`).
///
/// # Returns
///
/// Returns `Some(28..=31)` for months `1..=12`, or `None` when `month` is outside `1..=12`.
const fn days_in_month(year: u16, month: u8) -> Option<u8> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if is_leap_year(year) { 29 } else { 28 }),
        _ => None,
    }
}

impl TryFrom<String> for ReleaseTag {
    /// Error returned when release tag validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`ReleaseTag`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate tag string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`ReleaseTag`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when invalid.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<ReleaseTag> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`ReleaseTag`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: ReleaseTag) -> Self {
        value.0
    }
}

impl AsRef<str> for ReleaseTag {
    /// Borrows the release tag as `&str`.
    ///
    /// # Returns
    ///
    /// Returns `self.as_str()`.
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Validated single-filename GitHub release asset name (e.g., `"rook-v0.1.0-aarch64-apple-darwin.tar.gz"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct ReleaseAssetName(
    /// Validated asset filename free of path separators.
    String,
);

impl ReleaseAssetName {
    /// Validates and constructs a [`ReleaseAssetName`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate release asset filename.
    ///
    /// # Returns
    ///
    /// Returns a validated [`ReleaseAssetName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty or contains illegal/path-traversal characters.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_slug("release_asset_name", raw.as_ref(), false).map(Self)
    }

    /// Borrows the asset filename slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ReleaseAssetName {
    /// Error returned when asset filename validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`ReleaseAssetName`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate asset filename.
    ///
    /// # Returns
    ///
    /// Returns a validated [`ReleaseAssetName`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when invalid.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<ReleaseAssetName> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`ReleaseAssetName`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: ReleaseAssetName) -> Self {
        value.0
    }
}

impl AsRef<str> for ReleaseAssetName {
    /// Borrows the release asset filename as `&str`.
    ///
    /// # Returns
    ///
    /// Returns `self.as_str()`.
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Validated HTTPS URL used for GitHub API queries and release binary downloads.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct DownloadUrl(
    /// Validated `https://` URL string free of whitespace and control characters.
    String,
);

impl DownloadUrl {
    /// Validates that `raw` is a well-formed `https://` URL without whitespace or control bytes.
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate HTTPS URL string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`DownloadUrl`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` does not begin with `"https://"` or contains whitespace/control characters.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        parse_download_url(raw.as_ref()).map(Self)
    }

    /// Borrows the HTTPS URL slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validates a non-empty `https://` URL free of whitespace and control characters.
///
/// # Arguments
///
/// * `raw` - Candidate URL string.
///
/// # Returns
///
/// Returns the trimmed validated HTTPS URL string.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `raw` lacks `"https://"` or contains whitespace/control characters.
fn parse_download_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .ok_or_else(|| Error::InvalidIdentifier {
            kind: "download_url",
            value: raw.to_string(),
            reason: "download URL must use https://",
        })?;
    if rest.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(Error::InvalidIdentifier {
            kind: "download_url",
            value: raw.to_string(),
            reason: "download URL must have a host and contain no whitespace or control bytes",
        });
    }
    Ok(trimmed.to_string())
}

impl TryFrom<String> for DownloadUrl {
    /// Error returned when URL validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`DownloadUrl`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate URL string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`DownloadUrl`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when invalid.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<DownloadUrl> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`DownloadUrl`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: DownloadUrl) -> Self {
        value.0
    }
}

impl AsRef<str> for DownloadUrl {
    /// Borrows the HTTPS download URL as `&str`.
    ///
    /// # Returns
    ///
    /// Returns `self.as_str()`.
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Validated 64-character lowercase hexadecimal SHA-256 digest.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256Digest(
    /// Normalized 64-char lowercase hex string.
    String,
);

impl Sha256Digest {
    /// Formats a 32-byte raw SHA-256 state into a lowercase [`Sha256Digest`].
    ///
    /// # Arguments
    ///
    /// * `bytes` - Raw 32-byte SHA-256 digest.
    ///
    /// # Returns
    ///
    /// Returns the 64-character lowercase hexadecimal [`Sha256Digest`].
    #[must_use]
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        use core::fmt::Write as _;
        let mut hex = String::with_capacity(64);
        for byte in bytes {
            let _ = write!(hex, "{byte:02x}");
        }
        Self(hex)
    }

    /// Validates that `raw` consists of exactly 64 ASCII hexadecimal characters.
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate hexadecimal SHA-256 string.
    ///
    /// # Returns
    ///
    /// Returns a lowercase validated [`Sha256Digest`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is not 64 ASCII hex digits.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_sha256_digest(raw.as_ref()).map(Self)
    }

    /// Borrows the 64-character lowercase hex digest slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validates a 64-character ASCII hexadecimal SHA-256 string and normalizes it to lowercase.
///
/// # Arguments
///
/// * `raw` - Candidate hex digest string.
///
/// # Returns
///
/// Returns the 64-character lowercase hex string.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `raw` is not 64 ASCII hex digits.
fn validate_sha256_digest(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.len() != 64 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::InvalidIdentifier {
            kind: "sha256_digest",
            value: raw.to_string(),
            reason: "SHA-256 digest must be exactly 64 hexadecimal characters",
        });
    }
    Ok(trimmed.to_ascii_lowercase())
}

impl TryFrom<String> for Sha256Digest {
    /// Error returned when SHA-256 validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`Sha256Digest`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate hex digest string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`Sha256Digest`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when invalid.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<Sha256Digest> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`Sha256Digest`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: Sha256Digest) -> Self {
        value.0
    }
}

impl AsRef<str> for Sha256Digest {
    /// Borrows the 64-character lowercase hex digest as `&str`.
    ///
    /// # Returns
    ///
    /// Returns `self.as_str()`.
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Validated hexadecimal Git commit revision (`7..=40` hex characters) from `.git/HEAD`.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct GitCommitShort(
    /// Normalized 7-character lowercase hex commit prefix.
    String,
);

impl GitCommitShort {
    /// Validates a 7..=40 hex Git commit hash and normalizes it to its 7-character short prefix.
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate hexadecimal Git commit SHA.
    ///
    /// # Returns
    ///
    /// Returns a 7-character lowercase [`GitCommitShort`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is outside `7..=40` ASCII hex characters.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_git_commit_short(raw.as_ref()).map(Self)
    }

    /// Borrows the 7-character short commit SHA slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validates a `7..=40` hex Git commit hash and returns its 7-character lowercase prefix.
///
/// # Arguments
///
/// * `raw` - Candidate hexadecimal Git commit SHA.
///
/// # Returns
///
/// Returns the 7-character lowercase commit prefix.
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `raw` is outside `7..=40` ASCII hex characters.
fn validate_git_commit_short(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if !(7..=40).contains(&trimmed.len()) || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::InvalidIdentifier {
            kind: "git_commit_short",
            value: raw.to_string(),
            reason: "Git commit hash must be 7..=40 hexadecimal characters",
        });
    }
    let lower = trimmed.to_ascii_lowercase();
    Ok(lower.get(..7).unwrap_or(lower.as_str()).to_string())
}

impl TryFrom<String> for GitCommitShort {
    /// Error returned when commit SHA validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`GitCommitShort`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate commit hash string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`GitCommitShort`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when invalid.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<GitCommitShort> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`GitCommitShort`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: GitCommitShort) -> Self {
        value.0
    }
}

impl AsRef<str> for GitCommitShort {
    /// Borrows the 7-character short commit SHA as `&str`.
    ///
    /// # Returns
    ///
    /// Returns `self.as_str()`.
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// Supported binary release archive container formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    /// Gzip-compressed POSIX tar archive (`.tar.gz` or `.tgz`).
    TarGz,
    /// ZIP archive (`.zip`).
    Zip,
}

impl ArchiveFormat {
    /// Detects the [`ArchiveFormat`] of an asset filename, ignoring `.sha256`/`.sig` sidecars.
    ///
    /// # Arguments
    ///
    /// * `filename` - Candidate release asset filename.
    ///
    /// # Returns
    ///
    /// Returns `Some(ArchiveFormat)` for `.tar.gz`, `.tgz`, or `.zip`, or `None` otherwise.
    #[must_use]
    pub fn from_filename(filename: &str) -> Option<Self> {
        let lower = filename.trim().to_ascii_lowercase();
        let ext = std::path::Path::new(&lower).extension();
        if lower.ends_with(".tar.gz") || ext.is_some_and(|e| e.eq_ignore_ascii_case("tgz")) {
            Some(Self::TarGz)
        } else if ext.is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
            Some(Self::Zip)
        } else {
            None
        }
    }

    /// Returns the canonical extension label (`"tar.gz"` or `"zip"`).
    ///
    /// # Returns
    ///
    /// Returns `"tar.gz"` or `"zip"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TarGz => "tar.gz",
            Self::Zip => "zip",
        }
    }
}

/// Describes whether a local sibling repository's `HEAD` is untagged `WiP` or matches a release tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "tag", rename_all = "snake_case")]
pub enum GitWorktreeState {
    /// Local work-in-progress commit with no exact release tag on `HEAD`.
    UntaggedWip,
    /// `HEAD` points directly to a tagged commit.
    TaggedHead(
        /// Matching release tag on `HEAD`.
        ReleaseTag,
    ),
}

/// Controls whether `target/release` or `target/debug` is probed first in sibling `WiP` repositories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TargetBuildProfilePreference {
    /// Prefer `target/[<triple>/]release` ahead of `debug`.
    ReleasePreferred,
    /// Prefer `target/[<triple>/]debug` ahead of `release`.
    DebugPreferred,
}

impl TargetBuildProfilePreference {
    /// Derives the default Cargo target directory preference from `profile`.
    ///
    /// # Arguments
    ///
    /// * `profile` - Active benchmark [`OptimizationProfile`].
    ///
    /// # Returns
    ///
    /// Returns [`Self::DebugPreferred`] for [`OptimizationProfile::Debug`] and [`Self::ReleasePreferred`] otherwise.
    #[must_use]
    pub const fn for_optimization_profile(profile: OptimizationProfile) -> Self {
        match profile {
            OptimizationProfile::Debug => Self::DebugPreferred,
            OptimizationProfile::Default
            | OptimizationProfile::Release
            | OptimizationProfile::MaxOpt => Self::ReleasePreferred,
        }
    }
}

/// Strategy governing how maintained compilers (`rook`, `coblang`, `olang`) are located.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ResolutionPolicy {
    /// Try `../<repo>` `WiP` binary first, then `PATH`, then download latest GitHub release binary.
    #[default]
    SiblingFirstThenGithub,
    /// Probe only `../<repo>` sibling `WiP` directories (never `PATH` or GitHub).
    SiblingOnly,
    /// Skip `../<repo>` and `PATH`; resolve strictly from cached/downloaded GitHub latest release.
    GithubReleaseOnly,
    /// Probe only `PATH` and standard OS installation directories (skip sibling `WiP` and GitHub).
    SystemPathOnly,
}

impl ResolutionPolicy {
    /// All supported [`ResolutionPolicy`] variants in canonical order.
    pub const ALL: [Self; 4] = [
        Self::SiblingFirstThenGithub,
        Self::SiblingOnly,
        Self::GithubReleaseOnly,
        Self::SystemPathOnly,
    ];

    /// Canonical kebab-case identifier of this policy.
    ///
    /// # Returns
    ///
    /// Returns `"sibling-first"`, `"sibling-only"`, `"github-release-only"`, or `"system-path-only"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SiblingFirstThenGithub => "sibling-first",
            Self::SiblingOnly => "sibling-only",
            Self::GithubReleaseOnly => "github-release-only",
            Self::SystemPathOnly => "system-path-only",
        }
    }
}

impl core::fmt::Display for ResolutionPolicy {
    /// Formats the canonical policy slug.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ResolutionPolicy {
    /// Error returned when `raw` does not match a known resolution policy.
    type Err = Error;

    /// Parses a [`ResolutionPolicy`] slug (case-insensitive).
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate resolution policy string.
    ///
    /// # Returns
    ///
    /// Returns the matching [`ResolutionPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn from_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sibling-first" | "auto" => Ok(Self::SiblingFirstThenGithub),
            "sibling-only" => Ok(Self::SiblingOnly),
            "github-release-only" | "github-only" => Ok(Self::GithubReleaseOnly),
            "system-path-only" | "path-only" => Ok(Self::SystemPathOnly),
            _ => Err(Error::InvalidIdentifier {
                kind: "resolution_policy",
                value: raw.to_string(),
                reason: "expected one of: sibling-first, sibling-only, github-release-only, system-path-only",
            }),
        }
    }
}

impl TryFrom<String> for ResolutionPolicy {
    /// Error returned when `value` is unrecognized.
    type Error = Error;

    /// Parses an owned `String` into a [`ResolutionPolicy`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate policy string.
    ///
    /// # Returns
    ///
    /// Returns the parsed [`ResolutionPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn try_from(value: String) -> Result<Self> {
        Self::from_str(&value)
    }
}

impl From<ResolutionPolicy> for String {
    /// Converts `value` into its canonical owned `String`.
    ///
    /// # Arguments
    ///
    /// * `value` - Policy enum variant.
    ///
    /// # Returns
    ///
    /// Returns `value.as_str().to_string()`.
    fn from(value: ResolutionPolicy) -> Self {
        value.as_str().to_string()
    }
}

/// Controls whether Tier-2 GitHub release resolution may perform network requests on cache misses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum NetworkPolicy {
    /// Query GitHub Releases API and download binary archives on cache miss.
    #[default]
    AllowNetwork,
    /// Never perform network I/O; use only already-cached releases on disk.
    OfflineCacheOnly,
}

impl NetworkPolicy {
    /// Canonical kebab-case identifier (`"allow-network"` or `"offline"`).
    ///
    /// # Returns
    ///
    /// Returns `"allow-network"` or `"offline"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AllowNetwork => "allow-network",
            Self::OfflineCacheOnly => "offline",
        }
    }
}

impl core::fmt::Display for NetworkPolicy {
    /// Formats the network policy identifier.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for NetworkPolicy {
    /// Error returned when `raw` is unrecognized.
    type Err = Error;

    /// Parses `"allow-network"` or `"offline"` (case-insensitive).
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate network policy string.
    ///
    /// # Returns
    ///
    /// Returns the parsed [`NetworkPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn from_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "allow-network" | "online" => Ok(Self::AllowNetwork),
            "offline" | "offline-cache-only" => Ok(Self::OfflineCacheOnly),
            _ => Err(Error::InvalidIdentifier {
                kind: "network_policy",
                value: raw.to_string(),
                reason: "expected one of: allow-network, offline",
            }),
        }
    }
}

impl TryFrom<String> for NetworkPolicy {
    /// Error returned when `value` is unrecognized.
    type Error = Error;

    /// Parses an owned `String` into a [`NetworkPolicy`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate network policy string.
    ///
    /// # Returns
    ///
    /// Returns the parsed [`NetworkPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn try_from(value: String) -> Result<Self> {
        Self::from_str(&value)
    }
}

impl From<NetworkPolicy> for String {
    /// Converts `value` into its canonical owned `String`.
    ///
    /// # Arguments
    ///
    /// * `value` - Network policy variant.
    ///
    /// # Returns
    ///
    /// Returns `value.as_str().to_string()`.
    fn from(value: NetworkPolicy) -> Self {
        value.as_str().to_string()
    }
}

/// Controls whether cached GitHub release installations are re-checked against `/releases/latest` or reused immediately.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum CacheRefreshPolicy {
    /// Query `/releases/latest` when online to pick up new tags automatically, falling back to a valid cached release on transient API errors.
    #[default]
    CheckLatest,
    /// Reuse valid cached installations immediately without querying GitHub.
    UseCached,
    /// Strictly query GitHub `/releases/latest` and surface API errors even when a cached version exists.
    ForceRefresh,
}

impl CacheRefreshPolicy {
    /// Ordered array of all canonical [`CacheRefreshPolicy`] variants.
    pub const ALL: [Self; 3] = [Self::CheckLatest, Self::UseCached, Self::ForceRefresh];

    /// Canonical kebab-case identifier.
    ///
    /// # Returns
    ///
    /// Returns `"check-latest"`, `"use-cached"`, or `"force-refresh"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CheckLatest => "check-latest",
            Self::UseCached => "use-cached",
            Self::ForceRefresh => "force-refresh",
        }
    }
}

impl core::fmt::Display for CacheRefreshPolicy {
    /// Formats the canonical cache refresh policy identifier.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CacheRefreshPolicy {
    /// Error returned when `raw` is unrecognized.
    type Err = Error;

    /// Parses `"check-latest"`, `"use-cached"`, or `"force-refresh"` (plus `"auto"`, `"cached"`, `"always"` aliases).
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate cache refresh policy string.
    ///
    /// # Returns
    ///
    /// Returns the matching [`CacheRefreshPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn from_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "check-latest" | "auto" => Ok(Self::CheckLatest),
            "use-cached" | "cached" => Ok(Self::UseCached),
            "force-refresh" | "always" => Ok(Self::ForceRefresh),
            _ => Err(Error::InvalidIdentifier {
                kind: "cache_refresh_policy",
                value: raw.to_string(),
                reason: "expected one of: check-latest, use-cached, force-refresh",
            }),
        }
    }
}

impl TryFrom<String> for CacheRefreshPolicy {
    /// Error returned when `value` is unrecognized.
    type Error = Error;

    /// Parses an owned `String` into a [`CacheRefreshPolicy`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate cache refresh policy string.
    ///
    /// # Returns
    ///
    /// Returns the parsed [`CacheRefreshPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn try_from(value: String) -> Result<Self> {
        Self::from_str(&value)
    }
}

impl From<CacheRefreshPolicy> for String {
    /// Converts `value` into its canonical owned `String`.
    ///
    /// # Arguments
    ///
    /// * `value` - Cache refresh policy variant.
    ///
    /// # Returns
    ///
    /// Returns `value.as_str().to_string()`.
    fn from(value: CacheRefreshPolicy) -> Self {
        value.as_str().to_string()
    }
}

/// Policy governing cryptographic SHA-256 verification of downloaded release archives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum ChecksumPolicy {
    /// Verify SHA-256 whenever `<asset>.sha256` or `SHA256SUMS.txt` is published on the release.
    #[default]
    VerifyWhenPublished,
    /// Require a published SHA-256 checksum sidecar and fail if absent or mismatched.
    RequireSha256,
    /// Skip checksum verification.
    SkipChecksum,
}

impl ChecksumPolicy {
    /// Canonical kebab-case identifier.
    ///
    /// # Returns
    ///
    /// Returns `"verify-when-published"`, `"require-sha256"`, or `"skip-checksum"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VerifyWhenPublished => "verify-when-published",
            Self::RequireSha256 => "require-sha256",
            Self::SkipChecksum => "skip-checksum",
        }
    }
}

impl core::fmt::Display for ChecksumPolicy {
    /// Formats the canonical checksum policy identifier.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ChecksumPolicy {
    /// Error returned when `raw` is unrecognized.
    type Err = Error;

    /// Parses `"verify-when-published"`, `"require-sha256"`, or `"skip-checksum"`.
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate checksum policy string.
    ///
    /// # Returns
    ///
    /// Returns the matching [`ChecksumPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn from_str(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "verify-when-published" => Ok(Self::VerifyWhenPublished),
            "require-sha256" => Ok(Self::RequireSha256),
            "skip-checksum" => Ok(Self::SkipChecksum),
            _ => Err(Error::InvalidIdentifier {
                kind: "checksum_policy",
                value: raw.to_string(),
                reason: "expected one of: verify-when-published, require-sha256, skip-checksum",
            }),
        }
    }
}

impl TryFrom<String> for ChecksumPolicy {
    /// Error returned when `value` is unrecognized.
    type Error = Error;

    /// Parses an owned `String` into a [`ChecksumPolicy`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate policy string.
    ///
    /// # Returns
    ///
    /// Returns the parsed [`ChecksumPolicy`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when unrecognized.
    fn try_from(value: String) -> Result<Self> {
        Self::from_str(&value)
    }
}

impl From<ChecksumPolicy> for String {
    /// Converts `value` into its canonical owned `String`.
    ///
    /// # Arguments
    ///
    /// * `value` - Checksum policy variant.
    ///
    /// # Returns
    ///
    /// Returns `value.as_str().to_string()`.
    fn from(value: ChecksumPolicy) -> Self {
        value.as_str().to_string()
    }
}

/// Concise machine-readable origin tier from which an installed compiler was resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompilerOriginKind {
    /// Discovered via `PATH` or standard OS installation directories.
    #[default]
    SystemPath,
    /// Resolved from a local sibling work-in-progress repository (`../rook`, `../coblang`, `../olang`).
    SiblingWip,
    /// Resolved from a downloaded (or cached) pre-built GitHub Release archive.
    GithubRelease,
}

impl CompilerOriginKind {
    /// Canonical kebab-case label for tables and CSV exports.
    ///
    /// # Returns
    ///
    /// Returns `"system-path"`, `"sibling-wip"`, or `"github-release"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SystemPath => "system-path",
            Self::SiblingWip => "sibling-wip",
            Self::GithubRelease => "github-release",
        }
    }
}

impl core::fmt::Display for CompilerOriginKind {
    /// Formats the canonical origin tier label.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Identifies which stage of a two-stage transpiler pipeline (`TranspiledAheadOfTime`) executed or failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranspileStage {
    /// Stage 1: Frontend source-to-source transpilation emitting `.int.c` or `.int.cpp`.
    Stage1FrontendEmit,
    /// Stage 2: Downstream host C/C++ compiler compiling the intermediate source to native code.
    Stage2DownstreamCompile,
}

impl TranspileStage {
    /// Canonical kebab-case stage label.
    ///
    /// # Returns
    ///
    /// Returns `"stage1-frontend-emit"` or `"stage2-downstream-compile"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stage1FrontendEmit => "stage1-frontend-emit",
            Self::Stage2DownstreamCompile => "stage2-downstream-compile",
        }
    }
}

impl core::fmt::Display for TranspileStage {
    /// Formats the canonical transpilation stage label.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Identifies the parser/semantic-analysis frontend family in a `(Frontend × Backend)` pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CompilerFrontend {
    /// Edison Design Group C/C++ Front End (`cpfe` / `edg++` / `cpfe-cp`).
    Edg,
    /// LLVM Clang C/C++ Frontend (`clang` / `clang++`).
    Clang,
    /// GNU Compiler Collection C/C++ Frontend (`gcc` / `g++`).
    Gcc,
    /// Other or custom language frontend.
    Custom,
}

impl CompilerFrontend {
    /// Canonical kebab-case frontend label.
    ///
    /// # Returns
    ///
    /// Returns `"edg"`, `"clang"`, `"gcc"`, or `"custom"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Edg => "edg",
            Self::Clang => "clang",
            Self::Gcc => "gcc",
            Self::Custom => "custom",
        }
    }
}

impl core::fmt::Display for CompilerFrontend {
    /// Formats the canonical frontend identifier.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Identifies the shared downstream optimizer family used for matched-backend comparisons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OptimizerFamily {
    /// LLVM `PassBuilder` + `TargetMachine` mid-end/back-end (`edg-llvm`, `clang`, `edg-c-clang`, `edgxx-cp-clangxx`).
    Llvm,
    /// GCC GIMPLE/RTL mid-end/back-end (`edg-gcc`, `gcc`, `edg-c-gcc`, `edgxx-cp-gxx`).
    Gcc,
    /// Pure frontend syntax/semantic/IL analysis with zero backend optimizer (`*-fe-*`).
    FrontendOnly,
    /// Custom or language-specific optimizer/runtime.
    Custom,
}

impl OptimizerFamily {
    /// Canonical kebab-case optimizer family label.
    ///
    /// # Returns
    ///
    /// Returns `"llvm"`, `"gcc"`, `"frontend-only"`, or `"custom"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Llvm => "llvm",
            Self::Gcc => "gcc",
            Self::FrontendOnly => "frontend-only",
            Self::Custom => "custom",
        }
    }
}

impl core::fmt::Display for OptimizerFamily {
    /// Formats the canonical optimizer family label.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Identifies the specific code-generation backend architecture in a `(Frontend × Backend)` pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackendFamily {
    /// Direct in-memory LLVM IR code generation (`llvm_gen_be` or `clang::CodeGen`).
    Llvm,
    /// Direct in-memory GCC GIMPLE/RTL code generation (`gcc_gen_be` via `libgccjit` or native `cc1`/`cc1plus`).
    Gcc,
    /// Two-stage source-to-source C emission (`c_gen_be` `.int.c`) compiled by Clang/LLVM.
    TranspiledCLlvm,
    /// Two-stage source-to-source C emission (`c_gen_be` `.int.c`) compiled by GCC.
    TranspiledCGcc,
    /// Two-stage source-to-source C++ emission (`cp_gen_be` `.int.cpp`) compiled by Clang++/LLVM.
    TranspiledCppLlvm,
    /// Two-stage source-to-source C++ emission (`cp_gen_be` `.int.cpp`) compiled by G++.
    TranspiledCppGcc,
    /// Syntax, semantic, and IL analysis only (`--fe_only` / `-fsyntax-only`), emitting no code.
    FrontendOnly,
    /// Custom or non-C/C++ backend pipeline.
    Custom,
}

impl BackendFamily {
    /// Canonical kebab-case backend family label.
    ///
    /// # Returns
    ///
    /// Returns the kebab-case identifier string for this [`BackendFamily`].
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Llvm => "llvm",
            Self::Gcc => "gcc",
            Self::TranspiledCLlvm => "transpiled-c-llvm",
            Self::TranspiledCGcc => "transpiled-c-gcc",
            Self::TranspiledCppLlvm => "transpiled-cpp-llvm",
            Self::TranspiledCppGcc => "transpiled-cpp-gcc",
            Self::FrontendOnly => "frontend-only",
            Self::Custom => "custom",
        }
    }

    /// Maps `self` to its default downstream [`OptimizerFamily`].
    ///
    /// # Returns
    ///
    /// Returns the corresponding [`OptimizerFamily`].
    #[must_use]
    pub const fn default_optimizer_family(self) -> OptimizerFamily {
        match self {
            Self::Llvm | Self::TranspiledCLlvm | Self::TranspiledCppLlvm => OptimizerFamily::Llvm,
            Self::Gcc | Self::TranspiledCGcc | Self::TranspiledCppGcc => OptimizerFamily::Gcc,
            Self::FrontendOnly => OptimizerFamily::FrontendOnly,
            Self::Custom => OptimizerFamily::Custom,
        }
    }
}

impl core::fmt::Display for BackendFamily {
    /// Formats the canonical backend family label.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Compilation and execution lifecycle target of an individual [`crate::model::BenchmarkTest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestKind {
    /// Compile a runnable program, verify stdout/exit code, and benchmark execution (`default`).
    #[default]
    Executable,
    /// Compile a translation unit without `main()` to a relocatable `.o` object file (skipping execution).
    ObjectCompileOnly,
    /// Run pure frontend syntax, semantic, and IL verification (`-fsyntax-only` / `--fe_only`) only.
    FrontendSyntaxOnly,
}

impl TestKind {
    /// Canonical snake-case identifier of this test kind.
    ///
    /// # Returns
    ///
    /// Returns `"executable"`, `"object_compile_only"`, or `"frontend_syntax_only"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Executable => "executable",
            Self::ObjectCompileOnly => "object_compile_only",
            Self::FrontendSyntaxOnly => "frontend_syntax_only",
        }
    }
}

impl core::fmt::Display for TestKind {
    /// Formats the canonical test kind label.
    ///
    /// # Arguments
    ///
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    ///
    /// Returns `core::fmt::Result`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Build-tree convention inspected when probing a Tier-1 local sibling `WiP` repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SiblingBuildSystem {
    /// Rust Cargo workspace (`Cargo.toml` + `target/[<triple>/]{release,debug}`).
    #[default]
    CargoWorkspace,
    /// EDG `CMake` build tree (`CMakeLists.txt` + `src/version.h` + `build*/.../bin/{cpfe,edg++,cpfe-cp}`).
    EdgCmake,
}

/// Validated lowercase filename prefix selecting a specific flavor among multi-flavor GitHub Release assets
/// (such as `"edgcpp+llvm+gcc"`, `"edgcpp+llvm"`, or `"edgcpp+gcc"`).
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, derive_more::Display, Serialize, Deserialize,
)]
#[serde(try_from = "String", into = "String")]
pub struct ReleaseAssetPrefix(
    /// Lowercase validated release asset filename prefix.
    String,
);

impl ReleaseAssetPrefix {
    /// Constructs a [`ReleaseAssetPrefix`] from a known-valid static string inside this crate.
    ///
    /// # Arguments
    ///
    /// * `static_prefix` - Compile-time constant lowercase asset prefix.
    ///
    /// # Returns
    ///
    /// Returns `ReleaseAssetPrefix`.
    #[must_use]
    pub(crate) fn from_static(static_prefix: &'static str) -> Self {
        Self(static_prefix.to_string())
    }

    /// Validates and normalizes a [`ReleaseAssetPrefix`] to ASCII lowercase.
    ///
    /// # Arguments
    ///
    /// * `raw` - Candidate prefix string (e.g., `"edgcpp+llvm+gcc"`).
    ///
    /// # Returns
    ///
    /// Returns a validated [`ReleaseAssetPrefix`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] if `raw` is empty, `"."`/`".."`, or contains path separators/spaces.
    pub fn try_new(raw: impl AsRef<str>) -> Result<Self> {
        validate_slug("release_asset_prefix", raw.as_ref(), true).map(Self)
    }

    /// Borrows the canonical lowercase asset prefix slice.
    ///
    /// # Returns
    ///
    /// Returns the validated `&str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ReleaseAssetPrefix {
    /// Error returned when asset prefix validation fails.
    type Error = Error;

    /// Converts an owned `String` into a validated [`ReleaseAssetPrefix`].
    ///
    /// # Arguments
    ///
    /// * `value` - Candidate asset prefix string.
    ///
    /// # Returns
    ///
    /// Returns a validated [`ReleaseAssetPrefix`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidIdentifier`] when `value` violates slug rules.
    fn try_from(value: String) -> Result<Self> {
        Self::try_new(value)
    }
}

impl From<ReleaseAssetPrefix> for String {
    /// Extracts the inner `String` from `value`.
    ///
    /// # Arguments
    ///
    /// * `value` - Validated [`ReleaseAssetPrefix`].
    ///
    /// # Returns
    ///
    /// Returns the inner `String`.
    fn from(value: ReleaseAssetPrefix) -> Self {
        value.0
    }
}
