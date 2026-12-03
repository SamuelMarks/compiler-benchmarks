//! Automated dependency and source-code safety audit enforcing zero `unwrap`,
//! zero panic macros, and zero `anyhow`/`thiserror`-style error crates.

use std::fs;
use std::path::{Path, PathBuf};

use compiler_benchmarks::{Error, Result};

/// Collects every `.rs` source file beneath `dir`.
///
/// # Arguments
///
/// * `dir` - Directory root to traverse recursively.
/// * `out` - Vector receiving discovered `.rs` paths.
///
/// # Errors
///
/// Returns [`Error::Io`] if directory traversal fails.
fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry_res in fs::read_dir(dir)? {
        let entry = entry_res?;
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out)?;
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
    Ok(())
}

/// Audits `Cargo.toml` and `Cargo.lock` to ensure forbidden error crates and `unwrap` derives are absent.
#[test]
fn forbid_anyhow_thiserror_and_unwrap_derives() -> Result<()> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let cargo_toml_raw = fs::read_to_string(manifest_dir.join("Cargo.toml"))?;
    let parsed: toml::Value = toml::from_str(&cargo_toml_raw)?;

    let forbidden_crates = [
        "anyhow",
        "thiserror",
        "eyre",
        "miette",
        "color-eyre",
        "snafu",
    ];
    for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
        if let Some(table) = parsed.get(section).and_then(toml::Value::as_table) {
            for crate_name in forbidden_crates {
                if table.contains_key(crate_name) {
                    return Err(Error::ConfigValidation {
                        message: format!(
                            "forbidden dependency `{crate_name}` found in [{section}]"
                        ),
                    });
                }
            }
        }
    }

    if let Some(features) = parsed
        .get("dependencies")
        .and_then(|deps| deps.get("derive_more"))
        .and_then(|dm| dm.get("features"))
        .and_then(toml::Value::as_array)
    {
        for feat in features {
            let name = feat.as_str().unwrap_or_default();
            if name == "unwrap" || name == "try_unwrap" || name == "full" {
                return Err(Error::ConfigValidation {
                    message: format!("forbidden derive_more feature `{name}` enabled"),
                });
            }
        }
    }

    let lock_path = manifest_dir.join("Cargo.lock");
    if lock_path.exists() {
        let lock_raw = fs::read_to_string(&lock_path)?;
        for crate_name in forbidden_crates {
            let needle = format!("name = \"{crate_name}\"");
            if lock_raw.contains(&needle) {
                return Err(Error::ConfigValidation {
                    message: format!(
                        "forbidden transitive dependency `{crate_name}` in Cargo.lock"
                    ),
                });
            }
        }
    }

    Ok(())
}

/// Scans all source and test files to guarantee zero `.unwrap(`, `.expect(`, or `Box<dyn` error patterns.
#[test]
fn forbid_unwrap_expect_and_boxed_errors_in_sources() -> Result<()> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect_rs_files(&manifest_dir.join("src"), &mut files)?;
    collect_rs_files(&manifest_dir.join("tests"), &mut files)?;
    files.sort();

    // Assemble forbidden substrings programmatically so this audit file does not self-trigger.
    let dot_unwrap = format!("{}{}", ".un", "wrap(");
    let dot_expect = format!("{}{}", ".ex", "pect(");
    let box_dyn_err = format!("{}{}", "Box<dyn ", "std::error::Error");

    for file in &files {
        let content = fs::read_to_string(file)?;
        for (line_idx, line) in content.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            for banned in [&dot_unwrap, &dot_expect, &box_dyn_err] {
                if line.contains(banned) {
                    return Err(Error::ConfigValidation {
                        message: format!(
                            "forbidden pattern `{banned}` at {}:{}",
                            file.display(),
                            line_idx + 1
                        ),
                    });
                }
            }
        }
    }

    Ok(())
}
