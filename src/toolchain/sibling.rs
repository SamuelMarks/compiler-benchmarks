//! Tier-1 local sibling work-in-progress repository resolver (`../rook`, `../coblang`, `../olang`).
//!
//! Inspects sibling Cargo workspaces one directory above the active project without compiling
//! from source, extracting Cargo package versions and `.git/HEAD` untagged/tagged provenance
//! while verifying pre-built binaries and companion runtime libraries.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::io::FileSystem;
use crate::platform::PlatformInfo;
use crate::toolchain::{
    CompilerSourceOrigin, MaintainedSourceSpec, ResolvedToolchain, resolve_companion_artifacts,
};
use crate::types::{
    BinaryName, CompilerId, DetectedVersion, GitCommitShort, GitWorktreeState, ReleaseTag,
    TargetBuildProfilePreference,
};

/// Outcome of probing a single sibling `WiP` repository (`../<sibling_dir>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiblingProbeOutcome {
    /// Pre-built compiler binary and all companion runtime artifacts were located.
    Found(
        /// Boxed resolved sibling `WiP` toolchain metadata.
        Box<ResolvedToolchain>,
    ),
    /// Sibling repository was absent or had no pre-built binary/runtime in `target/`.
    Missed {
        /// Diagnostic summary explaining why Tier-1 sibling discovery did not match.
        reason: String,
    },
}

/// Probes `sibling_roots` for `<root>/<source.sibling_dir>` without compiling from source.
///
/// # Arguments
///
/// * `compiler_id` - Identifier of the compiler being resolved.
/// * `binaries` - Candidate executable names for the compiler.
/// * `source` - Maintained sibling directory and companion runtime specification.
/// * `sibling_roots` - Ordered parent directories searched for `<sibling_dir>`.
/// * `profile_pref` - Whether `release` or `debug` Cargo build artifacts are preferred first.
/// * `fs` - Filesystem abstraction used to inspect `Cargo.toml`, `.git/`, and `target/`.
/// * `platform` - Target OS and CPU architecture descriptor.
///
/// # Returns
///
/// Returns [`SiblingProbeOutcome::Found`] on hit or [`SiblingProbeOutcome::Missed`] with diagnostics.
#[must_use]
pub fn probe_sibling_wip(
    compiler_id: &CompilerId,
    binaries: &[BinaryName],
    source: &MaintainedSourceSpec,
    sibling_roots: &[PathBuf],
    profile_pref: TargetBuildProfilePreference,
    fs: &dyn FileSystem,
    platform: &PlatformInfo,
) -> SiblingProbeOutcome {
    if sibling_roots.is_empty() {
        return SiblingProbeOutcome::Missed {
            reason: format!(
                "no sibling search roots configured for '../{}'",
                source.sibling_dir
            ),
        };
    }

    let mut last_reason = String::new();
    for root in sibling_roots {
        let repo_dir = root.join(source.sibling_dir.as_str());
        match inspect_single_sibling_repo(
            compiler_id,
            binaries,
            source,
            &repo_dir,
            profile_pref,
            fs,
            platform,
        ) {
            Ok(resolved) => return SiblingProbeOutcome::Found(Box::new(resolved)),
            Err(err) => {
                last_reason = err.to_string();
            }
        }
    }

    SiblingProbeOutcome::Missed {
        reason: last_reason,
    }
}

/// Inspects a single `<repo_dir>` candidate for `Cargo.toml`, `.git`, pre-built binaries, and runtime files.
///
/// # Arguments
///
/// * `compiler_id` - Compiler identifier reported on failure.
/// * `binaries` - Candidate executable names.
/// * `source` - Maintained sibling and companion layout specification.
/// * `repo_dir` - Candidate sibling repository root path (e.g., `../rook`).
/// * `profile_pref` - Preferred Cargo profile order (`ReleasePreferred` or `DebugPreferred`).
/// * `fs` - Filesystem implementation.
/// * `platform` - Target platform descriptor.
///
/// # Returns
///
/// Returns [`ResolvedToolchain`] when a runnable pre-built toolchain exists in `repo_dir`.
///
/// # Errors
///
/// Returns [`Error::SiblingRepoInvalid`] if `Cargo.toml`, the binary, or companion files are absent.
pub fn inspect_single_sibling_repo(
    compiler_id: &CompilerId,
    binaries: &[BinaryName],
    source: &MaintainedSourceSpec,
    repo_dir: &Path,
    profile_pref: TargetBuildProfilePreference,
    fs: &dyn FileSystem,
    platform: &PlatformInfo,
) -> Result<ResolvedToolchain> {
    let cargo_toml_path = repo_dir.join("Cargo.toml");
    if !fs.exists(&cargo_toml_path) {
        return Err(Error::SiblingRepoInvalid {
            compiler_id: compiler_id.to_string(),
            repo_path: repo_dir.to_path_buf(),
            reason: "Cargo.toml not found".to_string(),
        });
    }

    let cargo_toml_raw =
        fs.read_to_string(&cargo_toml_path)
            .map_err(|err| Error::SiblingRepoInvalid {
                compiler_id: compiler_id.to_string(),
                repo_path: repo_dir.to_path_buf(),
                reason: format!("failed reading Cargo.toml: {err}"),
            })?;
    let cargo_version =
        parse_cargo_version(&cargo_toml_raw).map_err(|err| Error::SiblingRepoInvalid {
            compiler_id: compiler_id.to_string(),
            repo_path: repo_dir.to_path_buf(),
            reason: format!("invalid Cargo.toml: {err}"),
        })?;

    let provenance = inspect_git_provenance(repo_dir, fs);
    let candidate_dirs = candidate_target_profile_dirs(repo_dir, profile_pref, platform);

    let mut found_bin: Option<(PathBuf, String)> = None;
    'dir_loop: for (profile_dir, profile_label) in &candidate_dirs {
        for base_bin in binaries {
            for lookup_name in platform.binary_lookup_names(base_bin) {
                let candidate_exe = profile_dir.join(&lookup_name);
                if fs.exists(&candidate_exe) && !fs.is_dir(&candidate_exe) {
                    found_bin = Some((candidate_exe, profile_label.clone()));
                    break 'dir_loop;
                }
            }
        }
    }

    let Some((executable, profile_label)) = found_bin else {
        return Err(Error::SiblingRepoInvalid {
            compiler_id: compiler_id.to_string(),
            repo_path: repo_dir.to_path_buf(),
            reason:
                "no pre-built binary found in target/{release,debug} (source compilation disabled)"
                    .to_string(),
        });
    };

    let (extra_compile_args, extra_env) = resolve_companion_artifacts(
        compiler_id,
        source.companion_layout,
        &executable,
        repo_dir,
        fs,
        platform,
    )
    .map_err(|reason| Error::SiblingRepoInvalid {
        compiler_id: compiler_id.to_string(),
        repo_path: repo_dir.to_path_buf(),
        reason,
    })?;

    let provenance_version =
        format_sibling_version(source.sibling_dir.as_str(), &cargo_version, &provenance);
    let worktree_state = provenance.into_worktree_state();

    Ok(ResolvedToolchain {
        executable,
        provenance_version,
        origin: CompilerSourceOrigin::SiblingWip {
            repo_dir: repo_dir.to_path_buf(),
            profile_dir: profile_label,
            worktree_state,
        },
        extra_compile_args,
        extra_env,
    })
}

/// Extracts `[workspace.package].version` or `[package].version` from `Cargo.toml` text.
///
/// # Arguments
///
/// * `cargo_toml_raw` - Raw UTF-8 contents of `Cargo.toml`.
///
/// # Returns
///
/// Returns the version string (defaulting to `"0.0.0"` when neither table sets `version`).
///
/// # Errors
///
/// Returns [`Error::TomlDeserialize`] or [`Error::ConfigValidation`] if `cargo_toml_raw` is not a valid Cargo manifest.
fn parse_cargo_version(cargo_toml_raw: &str) -> Result<String> {
    let doc: toml::Value = toml::from_str(cargo_toml_raw)?;
    if doc.get("workspace").is_none() && doc.get("package").is_none() {
        return Err(Error::ConfigValidation {
            message: "Cargo.toml must contain a [workspace] or [package] table".to_string(),
        });
    }
    let ws_ver = doc
        .get("workspace")
        .and_then(|w| w.get("package"))
        .and_then(|p| p.get("version"))
        .and_then(toml::Value::as_str);
    let pkg_ver = doc
        .get("package")
        .and_then(|p| p.get("version"))
        .and_then(toml::Value::as_str);
    Ok(ws_ver.or(pkg_ver).unwrap_or("0.0.0").trim().to_string())
}

/// Builds ordered `(directory_path, profile_label)` Cargo target output directories to search.
///
/// # Arguments
///
/// * `repo_dir` - Sibling repository root directory.
/// * `profile_pref` - Preferred build profile order (`ReleasePreferred` or `DebugPreferred`).
/// * `platform` - Target platform providing an optional Rust target triple subdirectory.
///
/// # Returns
///
/// Returns ordered `(PathBuf, String)` pairs under `<repo_dir>/target`.
fn candidate_target_profile_dirs(
    repo_dir: &Path,
    profile_pref: TargetBuildProfilePreference,
    platform: &PlatformInfo,
) -> Vec<(PathBuf, String)> {
    let target_base = repo_dir.join("target");
    let ordered_profiles = match profile_pref {
        TargetBuildProfilePreference::ReleasePreferred => ["release", "debug"],
        TargetBuildProfilePreference::DebugPreferred => ["debug", "release"],
    };

    let mut dirs = Vec::with_capacity(4);
    for prof in ordered_profiles {
        if let Some(triple) = platform.rust_target_triple() {
            dirs.push((
                target_base.join(triple).join(prof),
                format!("{triple}/{prof}"),
            ));
        }
        dirs.push((target_base.join(prof), prof.to_string()));
    }
    dirs
}

/// Validated `.git/HEAD` commit and release-tag provenance of a local sibling repository.
#[derive(Debug, Clone, PartialEq, Eq)]
enum GitProvenance {
    /// Repository has no `.git` directory or an unborn/uncommitted `HEAD`.
    Unborn,
    /// `HEAD` resolves to an untagged commit SHA.
    Untagged(
        /// Short 7-hex commit hash of `HEAD`.
        GitCommitShort,
    ),
    /// `HEAD` resolves directly to a tagged commit.
    Tagged {
        /// Release tag matching `HEAD`.
        tag: ReleaseTag,
        /// Short 7-hex commit hash of `HEAD`.
        commit: GitCommitShort,
    },
}

impl GitProvenance {
    /// Converts `self` into the public [`GitWorktreeState`] discriminator.
    ///
    /// # Returns
    ///
    /// Returns [`GitWorktreeState::TaggedHead`] when tagged or [`GitWorktreeState::UntaggedWip`] otherwise.
    fn into_worktree_state(self) -> GitWorktreeState {
        match self {
            Self::Unborn | Self::Untagged(_) => GitWorktreeState::UntaggedWip,
            Self::Tagged { tag, .. } => GitWorktreeState::TaggedHead(tag),
        }
    }
}

/// Formats a normalized single-line [`DetectedVersion`] banner for a local sibling `WiP` build.
///
/// # Arguments
///
/// * `dir_name` - Sibling directory basename (e.g., `"rook"`).
/// * `cargo_version` - Workspace/package `SemVer` string from `Cargo.toml`.
/// * `provenance` - Validated `.git/HEAD` commit and tag provenance.
///
/// # Returns
///
/// Returns a validated [`DetectedVersion`].
fn format_sibling_version(
    dir_name: &str,
    cargo_version: &str,
    provenance: &GitProvenance,
) -> DetectedVersion {
    let text = match provenance {
        GitProvenance::Tagged { tag, commit } => {
            format!("{dir_name} {tag} ({commit}, ../{dir_name})")
        }
        GitProvenance::Untagged(sha) => {
            format!("{dir_name} {cargo_version}-wip+{sha} (untagged, ../{dir_name})")
        }
        GitProvenance::Unborn => {
            format!("{dir_name} {cargo_version}-wip (untagged, ../{dir_name})")
        }
    };
    DetectedVersion::from_sanitized(text)
}

/// Inspects `<repo_dir>/.git` via `fs` to determine [`GitProvenance`].
///
/// # Arguments
///
/// * `repo_dir` - Sibling repository root directory.
/// * `fs` - Filesystem abstraction.
///
/// # Returns
///
/// Returns [`GitProvenance`], defaulting to [`GitProvenance::Unborn`] if `.git` is absent or unborn.
fn inspect_git_provenance(repo_dir: &Path, fs: &dyn FileSystem) -> GitProvenance {
    let dot_git = repo_dir.join(".git");
    let git_dir = if fs.is_dir(&dot_git) {
        dot_git
    } else if let Ok(gitfile) = fs.read_to_string(&dot_git)
        && let Some(rel_or_abs) = gitfile.trim().strip_prefix("gitdir:")
    {
        let target = Path::new(rel_or_abs.trim());
        if target.is_absolute() {
            target.to_path_buf()
        } else {
            normalize_lexical_path(&repo_dir.join(target))
        }
    } else {
        return GitProvenance::Unborn;
    };

    let Ok(head_raw) = fs.read_to_string(&git_dir.join("HEAD")) else {
        return GitProvenance::Unborn;
    };
    let head_trimmed = head_raw.trim();

    let full_sha = head_trimmed.strip_prefix("ref:").map_or_else(
        || Some(head_trimmed.to_string()),
        |sym_ref| resolve_git_ref(&git_dir, sym_ref.trim(), fs),
    );

    let Some(sha_hex) = full_sha else {
        return GitProvenance::Unborn;
    };
    let Ok(short_commit) = GitCommitShort::try_new(&sha_hex) else {
        return GitProvenance::Unborn;
    };

    match find_matching_tag(&git_dir, &sha_hex, fs) {
        Some(tag) => GitProvenance::Tagged {
            tag,
            commit: short_commit,
        },
        None => GitProvenance::Untagged(short_commit),
    }
}

/// Normalizes `.` and `..` path components lexically without querying the host filesystem.
///
/// # Arguments
///
/// * `path` - Candidate filesystem path (such as `<repo_dir>/../wt/rook`).
///
/// # Returns
///
/// Returns the lexically normalized [`PathBuf`].
fn normalize_lexical_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        if comp == Component::ParentDir {
            let _ = out.pop();
        } else if comp != Component::CurDir {
            out.push(comp.as_os_str());
        }
    }
    out
}

/// Resolves a symbolic Git reference (e.g., `"refs/heads/master"`) from loose refs or `packed-refs`.
///
/// # Arguments
///
/// * `git_dir` - Resolved `.git` metadata directory.
/// * `ref_name` - Reference path relative to `git_dir`.
/// * `fs` - Filesystem implementation.
///
/// # Returns
///
/// Returns `Some(full_hex_sha)` when found.
fn resolve_git_ref(git_dir: &Path, ref_name: &str, fs: &dyn FileSystem) -> Option<String> {
    let loose_path = git_dir.join(ref_name);
    if let Ok(contents) = fs.read_to_string(&loose_path) {
        let trimmed = contents.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let packed = fs.read_to_string(&git_dir.join("packed-refs")).ok()?;
    for line in packed.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('^') {
            continue;
        }
        if let Some((sha, name)) = trimmed.split_once(' ')
            && name.trim() == ref_name
        {
            return Some(sha.trim().to_string());
        }
    }
    None
}

/// Checks loose `.git/refs/tags/*` and `packed-refs` for a release tag pointing to `head_sha`.
///
/// # Arguments
///
/// * `git_dir` - Resolved `.git` metadata directory.
/// * `head_sha` - Full commit SHA of `HEAD`.
/// * `fs` - Filesystem implementation.
///
/// # Returns
///
/// Returns `Some(ReleaseTag)` if `head_sha` matches a tag.
fn find_matching_tag(git_dir: &Path, head_sha: &str, fs: &dyn FileSystem) -> Option<ReleaseTag> {
    let head_lower = head_sha.trim().to_ascii_lowercase();
    let tags_dir = git_dir.join("refs").join("tags");
    if let Ok(entries) = fs.read_dir_entries(&tags_dir) {
        for entry in entries {
            if !entry.is_dir
                && let Ok(tag_sha) = fs.read_to_string(&entry.path)
                && tag_sha.trim().eq_ignore_ascii_case(&head_lower)
                && let Ok(tag) = ReleaseTag::try_new(&entry.file_name)
            {
                return Some(tag);
            }
        }
    }

    let packed = fs.read_to_string(&git_dir.join("packed-refs")).ok()?;
    let mut pending_annotated_tag: Option<String> = None;
    for line in packed.lines() {
        let trimmed = line.trim();
        if let Some(peeled_sha) = trimmed.strip_prefix('^') {
            if let Some(tag_name) = pending_annotated_tag.take()
                && peeled_sha.trim().eq_ignore_ascii_case(&head_lower)
                && let Ok(tag) = ReleaseTag::try_new(tag_name)
            {
                return Some(tag);
            }
            continue;
        }
        pending_annotated_tag = None;
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((sha, ref_path)) = trimmed.split_once(' ')
            && let Some(tag_name) = ref_path.trim().strip_prefix("refs/tags/")
        {
            if sha.trim().eq_ignore_ascii_case(&head_lower)
                && let Ok(tag) = ReleaseTag::try_new(tag_name)
            {
                return Some(tag);
            }
            pending_annotated_tag = Some(tag_name.to_string());
        }
    }
    None
}
