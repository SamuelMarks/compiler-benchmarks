//! Data-driven operating system and CPU architecture modeling.
//!
//! Represents target platforms (`Linux`, `Windows`, `MacOs` across `x86_64` and `aarch64`)
//! as runtime values rather than scattered `#[cfg(...)]` attributes so cross-platform
//! executable naming, search directories, and newline normalization can be 100% unit-tested
//! on every host operating system.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::types::{
    ArchiveFormat, BinaryName, EnvVarName, LanguageId, ReleaseAssetName, ReleaseAssetPrefix,
    TestName,
};

/// Operating system family of the benchmark host.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OsKind {
    /// Linux (`x86_64` or `aarch64`).
    Linux,
    /// Microsoft Windows (`x86_64` or `aarch64`).
    Windows,
    /// Apple macOS (`aarch64`).
    MacOs,
    /// Any additional operating system reported by `std::env::consts::OS`.
    Other(
        /// Raw operating system identifier.
        String,
    ),
}

impl OsKind {
    /// Parses an OS string (such as `std::env::consts::OS`) into an [`OsKind`].
    ///
    /// # Arguments
    ///
    /// * `raw` - Operating system identifier string (e.g., `"linux"`, `"windows"`, `"macos"`).
    ///
    /// # Returns
    ///
    /// Returns the corresponding [`OsKind`] variant.
    #[must_use]
    pub fn from_os_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "linux" => Self::Linux,
            "windows" => Self::Windows,
            "macos" | "darwin" => Self::MacOs,
            other => Self::Other(other.to_string()),
        }
    }

    /// Canonical lowercase label for reports and diagnostics.
    ///
    /// # Returns
    ///
    /// Returns `"linux"`, `"windows"`, `"macos"`, or the custom OS string.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        match self {
            Self::Linux => "linux",
            Self::Windows => "windows",
            Self::MacOs => "macos",
            Self::Other(name) => name.as_str(),
        }
    }
}

impl core::fmt::Display for OsKind {
    /// Formats the canonical OS label.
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

/// CPU instruction set architecture of the benchmark host.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArchKind {
    /// 64-bit x86 (`x86_64` / `amd64`).
    X86_64,
    /// 64-bit ARM (`aarch64` / `arm64`).
    Aarch64,
    /// Any additional architecture reported by `std::env::consts::ARCH`.
    Other(
        /// Raw architecture identifier.
        String,
    ),
}

impl ArchKind {
    /// Parses an architecture string (such as `std::env::consts::ARCH`) into an [`ArchKind`].
    ///
    /// # Arguments
    ///
    /// * `raw` - CPU architecture identifier (e.g., `"x86_64"`, `"aarch64"`).
    ///
    /// # Returns
    ///
    /// Returns the corresponding [`ArchKind`] variant.
    #[must_use]
    pub fn from_arch_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "x86_64" | "amd64" => Self::X86_64,
            "aarch64" | "arm64" => Self::Aarch64,
            other => Self::Other(other.to_string()),
        }
    }

    /// Canonical lowercase architecture string.
    ///
    /// # Returns
    ///
    /// Returns `"x86_64"`, `"aarch64"`, or the custom architecture label.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
            Self::Other(arch) => arch.as_str(),
        }
    }
}

impl core::fmt::Display for ArchKind {
    /// Formats the canonical architecture label.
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

/// Combined operating system and architecture descriptor.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PlatformInfo {
    /// Operating system family.
    pub os: OsKind,
    /// CPU instruction set architecture.
    pub arch: ArchKind,
}

impl PlatformInfo {
    /// Constructs a [`PlatformInfo`] from explicit [`OsKind`] and [`ArchKind`] values.
    ///
    /// # Arguments
    ///
    /// * `os` - Host operating system kind.
    /// * `arch` - Host CPU architecture kind.
    ///
    /// # Returns
    ///
    /// Returns the combined [`PlatformInfo`].
    #[must_use]
    pub const fn new(os: OsKind, arch: ArchKind) -> Self {
        Self { os, arch }
    }

    /// Parses OS and architecture strings into a [`PlatformInfo`].
    ///
    /// # Arguments
    ///
    /// * `os_str` - Operating system identifier (e.g., `"linux"`, `"windows"`, `"macos"`).
    /// * `arch_str` - Architecture identifier (e.g., `"x86_64"`, `"aarch64"`).
    ///
    /// # Returns
    ///
    /// Returns the parsed [`PlatformInfo`].
    #[must_use]
    pub fn from_os_and_arch(os_str: &str, arch_str: &str) -> Self {
        Self {
            os: OsKind::from_os_str(os_str),
            arch: ArchKind::from_arch_str(arch_str),
        }
    }

    /// Detects the active host platform from compile-time `std::env::consts`.
    ///
    /// # Returns
    ///
    /// Returns [`PlatformInfo`] representing the running machine.
    #[must_use]
    pub fn current() -> Self {
        Self::from_os_and_arch(std::env::consts::OS, std::env::consts::ARCH)
    }

    /// Formats the canonical hyphen-separated `<os>-<arch>` slug used in release asset filenames.
    ///
    /// # Returns
    ///
    /// Returns strings such as `"linux-x86_64"`, `"macos-aarch64"`, or `"windows-aarch64"`.
    #[must_use]
    pub fn os_arch_slug(&self) -> String {
        format!("{}-{}", self.os.as_str(), self.arch.as_str())
    }

    /// Formats the slash-separated `<os>/<arch>` label used in cross-platform Markdown table headers.
    ///
    /// # Returns
    ///
    /// Returns strings such as `"linux/x86_64"`, `"macos/aarch64"`, or `"windows/aarch64"`.
    #[must_use]
    pub fn os_arch_label(&self) -> String {
        format!("{}/{}", self.os.as_str(), self.arch.as_str())
    }

    /// Returns a deterministic `(os_rank, arch_rank, os_str, arch_str)` sort key for multi-platform tables.
    ///
    /// Orders platforms as `Linux`, `MacOs`, `Windows`, `Other` and architectures as `X86_64`, `Aarch64`, `Other`.
    ///
    /// # Returns
    ///
    /// Returns a tuple suitable for total lexicographical ordering across platforms.
    #[must_use]
    pub const fn canonical_sort_key(&self) -> (u8, u8, &str, &str) {
        let os_rank = match self.os {
            OsKind::Linux => 0,
            OsKind::MacOs => 1,
            OsKind::Windows => 2,
            OsKind::Other(_) => 3,
        };
        let arch_rank = match self.arch {
            ArchKind::X86_64 => 0,
            ArchKind::Aarch64 => 1,
            ArchKind::Other(_) => 2,
        };
        (os_rank, arch_rank, self.os.as_str(), self.arch.as_str())
    }

    /// Computes the output filename for an ahead-of-time native executable.
    ///
    /// # Arguments
    ///
    /// * `stem` - Logical benchmark test name used as the executable stem.
    ///
    /// # Returns
    ///
    /// Returns `"<stem>.exe"` on Windows and `"<stem>"` on Unix-like platforms.
    #[must_use]
    pub fn executable_filename(&self, stem: &TestName) -> String {
        match self.os {
            OsKind::Windows => format!("{}.exe", stem.as_str()),
            OsKind::Linux | OsKind::MacOs | OsKind::Other(_) => stem.as_str().to_string(),
        }
    }

    /// Expands a [`BinaryName`] into ordered OS-appropriate executable filenames to probe.
    ///
    /// # Arguments
    ///
    /// * `base` - Base executable name (e.g., `"Rscript"`, `"ocamlopt.opt"`, `"cobc.exe"`).
    ///
    /// # Returns
    ///
    /// Returns candidate binary names (adding `.exe` and `.cmd` on Windows when no Windows executable suffix is present).
    #[must_use]
    pub fn binary_lookup_names(&self, base: &BinaryName) -> Vec<String> {
        let raw = base.as_str();
        match self.os {
            OsKind::Windows => {
                let has_win_ext = Path::new(raw).extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("exe")
                        || ext.eq_ignore_ascii_case("cmd")
                        || ext.eq_ignore_ascii_case("bat")
                });
                if has_win_ext {
                    vec![raw.to_string()]
                } else {
                    vec![format!("{raw}.exe"), format!("{raw}.cmd"), raw.to_string()]
                }
            }
            OsKind::Linux | OsKind::MacOs | OsKind::Other(_) => vec![raw.to_string()],
        }
    }

    /// Returns well-known fallback compiler installation directories for `language` on this platform.
    ///
    /// # Arguments
    ///
    /// * `language` - Canonical language identifier being probed (`"r"`, `"ocaml"`, `"cobol"`, etc.).
    ///
    /// # Returns
    ///
    /// Returns ordered fallback directories to inspect after searching `PATH`.
    #[must_use]
    pub fn standard_search_dirs(&self, language: &LanguageId) -> Vec<PathBuf> {
        let lang = language.as_str();
        match (&self.os, &self.arch) {
            (OsKind::Windows, ArchKind::Aarch64) => Self::windows_dirs(lang, "clangarm64"),
            (OsKind::Windows, ArchKind::X86_64 | ArchKind::Other(_)) => {
                Self::windows_dirs(lang, "ucrt64")
            }
            (OsKind::MacOs, _) => Self::macos_dirs(lang),
            (OsKind::Linux | OsKind::Other(_), _) => Self::linux_dirs(lang),
        }
    }

    /// Builds fallback search directories for Windows (`x86_64` and `aarch64`).
    ///
    /// # Arguments
    ///
    /// * `lang` - Canonical lowercase language identifier.
    /// * `msys_env` - MSYS2 subsystem directory (`"ucrt64"` or `"clangarm64"`).
    ///
    /// # Returns
    ///
    /// Returns candidate Windows installation directories.
    fn windows_dirs(lang: &str, msys_env: &str) -> Vec<PathBuf> {
        let msys_bin = PathBuf::from(format!(r"C:\msys64\{msys_env}\bin"));
        match lang {
            "r" => vec![PathBuf::from(r"C:\Program Files\R\bin"), msys_bin],
            "ocaml" => vec![PathBuf::from(r"C:\opam\default\bin"), msys_bin],
            "cobol" => vec![PathBuf::from(r"C:\GnuCOBOL\bin"), msys_bin],
            _ => vec![msys_bin],
        }
    }

    /// Builds fallback search directories for macOS (`aarch64`).
    ///
    /// # Arguments
    ///
    /// * `lang` - Canonical lowercase language identifier.
    ///
    /// # Returns
    ///
    /// Returns candidate macOS installation directories.
    fn macos_dirs(lang: &str) -> Vec<PathBuf> {
        let mut dirs = vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ];
        if lang == "r" {
            dirs.insert(
                0,
                PathBuf::from("/Library/Frameworks/R.framework/Resources/bin"),
            );
        } else if lang == "c" || lang == "cpp" {
            dirs.insert(0, PathBuf::from("/usr/local/opt/llvm/bin"));
            dirs.insert(0, PathBuf::from("/opt/homebrew/opt/llvm/bin"));
        }
        dirs
    }

    /// Builds fallback search directories for Linux (`x86_64` and `aarch64`).
    ///
    /// # Arguments
    ///
    /// * `lang` - Canonical lowercase language identifier.
    ///
    /// # Returns
    ///
    /// Returns candidate Linux installation directories.
    fn linux_dirs(lang: &str) -> Vec<PathBuf> {
        let mut dirs = vec![PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")];
        if lang == "cobol" {
            dirs.push(PathBuf::from("/opt/ibm/cobol/1.2.0/bin"));
        }
        dirs
    }

    /// Maps `(self.os, self.arch)` to the canonical Rust target triple used in GitHub Release assets.
    ///
    /// # Returns
    ///
    /// Returns `Some(triple)` for supported Linux, Windows, and macOS `x86_64`/`aarch64` targets, or `None` for custom platforms.
    #[must_use]
    pub const fn rust_target_triple(&self) -> Option<&'static str> {
        match (&self.os, &self.arch) {
            (OsKind::Linux, ArchKind::X86_64) => Some("x86_64-unknown-linux-gnu"),
            (OsKind::Linux, ArchKind::Aarch64) => Some("aarch64-unknown-linux-gnu"),
            (OsKind::Windows, ArchKind::X86_64) => Some("x86_64-pc-windows-msvc"),
            (OsKind::Windows, ArchKind::Aarch64) => Some("aarch64-pc-windows-msvc"),
            (OsKind::MacOs, ArchKind::Aarch64) => Some("aarch64-apple-darwin"),
            (OsKind::MacOs, ArchKind::X86_64) => Some("x86_64-apple-darwin"),
            (OsKind::Other(_), _) | (_, ArchKind::Other(_)) => None,
        }
    }

    /// Returns ordered lowercase platform tokens matched against GitHub Release asset filenames.
    ///
    /// Includes the canonical Rust target triple (when defined) plus `<os>-<arch>` slugs used by
    /// CMake/CPack multi-OS workflows (including `"windows-arm64"` on `Windows/Aarch64`).
    ///
    /// # Returns
    ///
    /// Returns lowercase platform substrings for release archive matching.
    #[must_use]
    pub fn release_platform_tokens(&self) -> Vec<String> {
        let mut tokens = Vec::with_capacity(3);
        if let Some(triple) = self.rust_target_triple() {
            tokens.push(triple.to_string());
        }
        tokens.push(self.os_arch_slug());
        if self.os == OsKind::Windows && self.arch == ArchKind::Aarch64 {
            tokens.push("windows-arm64".to_string());
        }
        tokens
    }

    /// Returns archive formats in priority order for downloading pre-built release binaries on this OS.
    ///
    /// # Returns
    ///
    /// Returns `[Zip, TarGz]` on Windows and `[TarGz, Zip]` on Unix-like systems.
    #[must_use]
    pub const fn preferred_archive_formats(&self) -> &'static [ArchiveFormat] {
        match self.os {
            OsKind::Windows => &[ArchiveFormat::Zip, ArchiveFormat::TarGz],
            OsKind::Linux | OsKind::MacOs | OsKind::Other(_) => {
                &[ArchiveFormat::TarGz, ArchiveFormat::Zip]
            }
        }
    }

    /// Returns candidate shared/companion runtime library file extensions (`libcoblang_rt.*`) on this OS.
    ///
    /// # Returns
    ///
    /// Returns static slice of library extensions without leading dots.
    #[must_use]
    pub const fn shared_library_extensions(&self) -> &'static [&'static str] {
        match self.os {
            OsKind::Windows => &["dll", "lib"],
            OsKind::MacOs => &["dylib", "a"],
            OsKind::Linux | OsKind::Other(_) => &["so", "a"],
        }
    }

    /// Returns the OS environment variable governing dynamic shared-library lookup at run time.
    ///
    /// # Returns
    ///
    /// Returns `"PATH"` on Windows, `"DYLD_LIBRARY_PATH"` on macOS, and `"LD_LIBRARY_PATH"` on Linux/Unix.
    #[must_use]
    pub fn dynamic_library_env_var(&self) -> EnvVarName {
        match self.os {
            OsKind::Windows => EnvVarName::from_static("PATH"),
            OsKind::MacOs => EnvVarName::from_static("DYLD_LIBRARY_PATH"),
            OsKind::Linux | OsKind::Other(_) => EnvVarName::from_static("LD_LIBRARY_PATH"),
        }
    }

    /// Returns the OS environment search-path list delimiter (`";"` on Windows, `":"` on Unix).
    ///
    /// # Returns
    ///
    /// Returns `";"` or `":"`.
    #[must_use]
    pub const fn path_list_separator(&self) -> &'static str {
        match self.os {
            OsKind::Windows => ";",
            OsKind::Linux | OsKind::MacOs | OsKind::Other(_) => ":",
        }
    }

    /// Formats `path` using the target platform's native directory separator (`'\\'` on Windows, `'/'` on Unix).
    ///
    /// Normalizes forward slashes to backslashes when `self.os == OsKind::Windows` so companion environment
    /// variables (`COB_CONFIG_DIR`, `COB_COPY_DIR`, `COB_LIBRARY_PATH`, `PATH`) never emit mixed `'/'`/`'\\'`
    /// separators and produce identical deterministic values regardless of the host OS running the resolver.
    ///
    /// # Arguments
    ///
    /// * `path` - Filesystem path to format.
    ///
    /// # Returns
    ///
    /// Returns the platform-normalized path string.
    #[must_use]
    pub fn format_native_path(&self, path: &Path) -> String {
        let raw = path.to_string_lossy();
        match self.os {
            OsKind::Windows => raw.replace('/', "\\"),
            OsKind::Linux | OsKind::MacOs | OsKind::Other(_) => raw.into_owned(),
        }
    }

    /// Computes the default local release toolchain cache directory purely from injected environment values.
    ///
    /// # Arguments
    ///
    /// * `cbench_cache_env` - Optional `CBENCH_CACHE_DIR` override.
    /// * `xdg_cache_env` - Optional `XDG_CACHE_HOME` directory (Linux/Unix).
    /// * `home_env` - Optional `HOME` directory (macOS/Linux).
    /// * `local_app_data_env` - Optional `LOCALAPPDATA` directory (Windows).
    /// * `temp_dir` - Fallback OS temporary directory.
    ///
    /// # Returns
    ///
    /// Returns the resolved cache directory [`PathBuf`].
    #[must_use]
    pub fn resolve_default_cache_dir(
        &self,
        cbench_cache_env: Option<&str>,
        xdg_cache_env: Option<&str>,
        home_env: Option<&str>,
        local_app_data_env: Option<&str>,
        temp_dir: &Path,
    ) -> PathBuf {
        if let Some(explicit) = non_empty_trimmed(cbench_cache_env) {
            return PathBuf::from(explicit);
        }
        match self.os {
            OsKind::Windows => non_empty_trimmed(local_app_data_env).map_or_else(
                || temp_dir.join("compiler-benchmarks-cache"),
                |app_data| {
                    PathBuf::from(app_data)
                        .join("compiler-benchmarks")
                        .join("cache")
                },
            ),
            OsKind::MacOs => non_empty_trimmed(home_env).map_or_else(
                || temp_dir.join("compiler-benchmarks-cache"),
                |home| {
                    PathBuf::from(home)
                        .join("Library")
                        .join("Caches")
                        .join("compiler-benchmarks")
                },
            ),
            OsKind::Linux | OsKind::Other(_) => non_empty_trimmed(xdg_cache_env).map_or_else(
                || {
                    non_empty_trimmed(home_env).map_or_else(
                        || temp_dir.join("compiler-benchmarks-cache"),
                        |home| {
                            PathBuf::from(home)
                                .join(".cache")
                                .join("compiler-benchmarks")
                        },
                    )
                },
                |xdg| PathBuf::from(xdg).join("compiler-benchmarks"),
            ),
        }
    }
}

/// Filters an optional environment string to `Some(trimmed)` when non-empty.
///
/// # Arguments
///
/// * `raw` - Optional raw environment variable value.
///
/// # Returns
///
/// Returns `Some(&str)` when `raw` trims to a non-empty string, or `None` otherwise.
fn non_empty_trimmed(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

/// Selects the highest-priority pre-built binary archive matching `target_triple` and `preferred_formats`.
///
/// Matches naming conventions across `rook` (`rook-vX.Y.Z-<triple>.{tar.gz,zip}`),
/// `coblang` (`coblang-vX.Y.Z-<triple>.tar.gz`), and `olang` (`olang-vX.Y.Z-<platform>-<triple>.tar.gz`),
/// while rejecting checksum files (`.sha256`) and source archives (`-src.`, `source`).
///
/// # Arguments
///
/// * `asset_names` - Slice of release asset filenames attached to a GitHub Release.
/// * `target_triple` - Required Rust target triple substring (e.g., `"aarch64-apple-darwin"`).
/// * `preferred_formats` - Ordered archive format preferences for the target OS.
///
/// # Returns
///
/// Returns `Some(&ReleaseAssetName)` for the best matching binary archive, or `None` if no binary asset matches.
#[must_use]
pub fn select_release_archive_asset<'a>(
    asset_names: &'a [ReleaseAssetName],
    target_triple: &str,
    preferred_formats: &[ArchiveFormat],
) -> Option<&'a ReleaseAssetName> {
    select_release_archive_asset_by(asset_names, |a| a, target_triple, preferred_formats)
        .map(|(asset, _)| asset)
}

/// Selects the highest-priority pre-built binary archive item and its [`ArchiveFormat`] via a key extractor.
///
/// # Arguments
///
/// * `items` - Slice of release asset records.
/// * `name_of` - Projection returning the [`ReleaseAssetName`] for each item.
/// * `target_triple` - Required Rust target triple substring (e.g., `"aarch64-apple-darwin"`).
/// * `preferred_formats` - Ordered archive format preferences for the target OS.
///
/// # Returns
///
/// Returns `Some((&T, ArchiveFormat))` for the best matching binary archive, or `None` if none match.
pub fn select_release_archive_asset_by<'a, T, F>(
    items: &'a [T],
    name_of: F,
    target_triple: &str,
    preferred_formats: &[ArchiveFormat],
) -> Option<(&'a T, ArchiveFormat)>
where
    F: Fn(&T) -> &ReleaseAssetName,
{
    let triple_tokens = [target_triple.trim().to_ascii_lowercase()];
    select_flavored_release_archive_asset_by(items, name_of, &triple_tokens, &[], preferred_formats)
}

/// Selects the highest-priority pre-built binary archive matching `platform_tokens`, optional
/// multi-flavor `preferred_prefixes` (e.g., `["edgcpp+llvm+gcc", "edgcpp+llvm"]`), and `preferred_formats`.
///
/// Iterates `preferred_prefixes` outer-first so a unified multi-backend archive (`edgcpp+llvm+gcc`)
/// is shared across all pipelines whenever published, while falling back to single-flavor archives.
///
/// # Arguments
///
/// * `items` - Slice of release asset records.
/// * `name_of` - Projection returning the [`ReleaseAssetName`] for each item.
/// * `platform_tokens` - Lowercase target triple or `<os>-<arch>` substrings accepted for the host.
/// * `preferred_prefixes` - Optional ordered flavor prefixes (`<prefix>-...`); empty accepts any prefix.
/// * `preferred_formats` - Ordered archive format preferences for the target OS.
///
/// # Returns
///
/// Returns `Some((&T, ArchiveFormat))` for the best matching binary archive, or `None` if none match.
pub fn select_flavored_release_archive_asset_by<'a, T, F>(
    items: &'a [T],
    name_of: F,
    platform_tokens: &[String],
    preferred_prefixes: &[ReleaseAssetPrefix],
    preferred_formats: &[ArchiveFormat],
) -> Option<(&'a T, ArchiveFormat)>
where
    F: Fn(&T) -> &ReleaseAssetName,
{
    select_all_flavored_release_archive_assets_by(
        items,
        name_of,
        platform_tokens,
        preferred_prefixes,
        preferred_formats,
    )
    .into_iter()
    .next()
}

/// Selects all matching pre-built binary archives in `(preferred_prefixes, preferred_formats)` order.
///
/// Enables callers to fall back to secondary flavors when a primary flavor's runtime dependencies
/// or companion artifacts are unavailable on the host.
///
/// # Arguments
///
/// * `items` - Slice of release asset records.
/// * `name_of` - Projection returning the [`ReleaseAssetName`] for each item.
/// * `platform_tokens` - Lowercase target triple or `<os>-<arch>` substrings accepted for the host.
/// * `preferred_prefixes` - Optional ordered flavor prefixes (`<prefix>-...`); empty accepts any prefix.
/// * `preferred_formats` - Ordered archive format preferences for the target OS.
///
/// # Returns
///
/// Returns ordered `(&T, ArchiveFormat)` candidates matching the host platform and flavor rules.
pub fn select_all_flavored_release_archive_assets_by<'a, T, F>(
    items: &'a [T],
    name_of: F,
    platform_tokens: &[String],
    preferred_prefixes: &[ReleaseAssetPrefix],
    preferred_formats: &[ArchiveFormat],
) -> Vec<(&'a T, ArchiveFormat)>
where
    F: Fn(&T) -> &ReleaseAssetName,
{
    let names: Vec<&ReleaseAssetName> = items.iter().map(name_of).collect();
    find_matching_asset_indices(
        &names,
        platform_tokens,
        preferred_prefixes,
        preferred_formats,
    )
    .into_iter()
    .filter_map(|(idx, fmt)| items.get(idx).map(|item| (item, fmt)))
    .collect()
}

/// Locates the ordered indices and archive formats of all matching release assets in `names`.
///
/// # Arguments
///
/// * `names` - Slice of candidate [`ReleaseAssetName`] references.
/// * `platform_tokens` - Lowercase target triple or `<os>-<arch>` substrings accepted for the host.
/// * `preferred_prefixes` - Optional ordered flavor prefixes (`<prefix>-...`); empty accepts any prefix.
/// * `preferred_formats` - Ordered archive format preferences for the target OS.
///
/// # Returns
///
/// Returns ordered `(index, ArchiveFormat)` pairs for all matching binary archives.
fn find_matching_asset_indices(
    names: &[&ReleaseAssetName],
    platform_tokens: &[String],
    preferred_prefixes: &[ReleaseAssetPrefix],
    preferred_formats: &[ArchiveFormat],
) -> Vec<(usize, ArchiveFormat)> {
    let prefix_filters: Vec<Option<String>> = if preferred_prefixes.is_empty() {
        vec![None]
    } else {
        preferred_prefixes
            .iter()
            .map(|p| Some(format!("{}-", p.as_str())))
            .collect()
    };

    let mut matches = Vec::new();
    for prefix_dash in &prefix_filters {
        for wanted_fmt in preferred_formats {
            for (idx, asset_name) in names.iter().enumerate() {
                if asset_matches_criteria(
                    asset_name,
                    prefix_dash.as_deref(),
                    platform_tokens,
                    *wanted_fmt,
                ) {
                    matches.push((idx, *wanted_fmt));
                }
            }
        }
    }
    matches
}

/// Evaluates whether a single `asset_name` satisfies flavor prefix, platform token, and binary archive rules.
///
/// # Arguments
///
/// * `asset_name` - Candidate release asset filename.
/// * `prefix_dash` - Optional required `<prefix>-` lowercase prefix.
/// * `platform_tokens` - Lowercase target triple or `<os>-<arch>` substrings accepted for the host.
/// * `wanted_fmt` - Required [`ArchiveFormat`].
///
/// # Returns
///
/// Returns `true` if `asset_name` is a non-source binary archive matching all criteria.
fn asset_matches_criteria(
    asset_name: &ReleaseAssetName,
    prefix_dash: Option<&str>,
    platform_tokens: &[String],
    wanted_fmt: ArchiveFormat,
) -> bool {
    let lower = asset_name.as_str().to_ascii_lowercase();
    let is_source = lower.contains("-src.") || lower.contains("source");
    let prefix_ok = prefix_dash.is_none_or(|p| lower.starts_with(p));
    let token_ok = platform_tokens
        .iter()
        .any(|tok| !tok.is_empty() && lower.contains(tok));
    !is_source && prefix_ok && token_ok && ArchiveFormat::from_filename(&lower) == Some(wanted_fmt)
}

/// Normalizes Windows `\r\n` line endings to `\n` for portable cross-platform output comparison.
///
/// # Arguments
///
/// * `input` - Raw captured output string.
///
/// # Returns
///
/// Returns an owned `String` with all `\r\n` sequences replaced by `\n`.
#[must_use]
pub fn normalize_line_endings(input: &str) -> String {
    input.replace("\r\n", "\n")
}
