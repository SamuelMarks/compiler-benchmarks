//! Unit and integration tests for `compiler_benchmarks::report::shields`.
//!
//! Exercises 100% of coverage percentage validation, badge rendering, Markdown insertion
//! and updating, `llvm-cov` JSON summary parsing, and filesystem shield synchronization.

use std::path::{Path, PathBuf};

use compiler_benchmarks::io::{FileSystem, InMemoryFileSystem, StdFileSystem};
use compiler_benchmarks::{
    CoveragePercentage, CoverageShieldKind, Error, Result, parse_llvm_cov_summary_percent,
    render_shield_markdown, sync_readme_shield, upsert_shield_in_markdown,
};

/// Returns `Ok(())` when `condition` holds, or [`Error::ConfigValidation`] with `context`.
///
/// # Arguments
///
/// * `condition` - Boolean assertion predicate.
/// * `context` - Failure diagnostic message if `condition` is `false`.
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] when `!condition`.
fn ensure(condition: bool, context: &str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(Error::ConfigValidation {
            message: context.to_string(),
        })
    }
}

/// Synchronizes a `% test coverage` shield from an `llvm-cov` summary JSON file.
///
/// Updates `readme_path` first and then verifies that measured coverage equals `100%`.
///
/// # Arguments
///
/// * `fs` - Filesystem handle used to read `summary_json_path` and update `readme_path`.
/// * `summary_json_path` - Path to the `cargo llvm-cov --json --summary-only` JSON payload.
/// * `readme_path` - Destination `README.md` path to create or update.
///
/// # Errors
///
/// Returns [`Error`] on I/O failure, invalid JSON, or test coverage below `100.0%`.
fn apply_test_shield_from_summary_file(
    fs: &dyn FileSystem,
    summary_json_path: &Path,
    readme_path: &Path,
) -> Result<()> {
    let raw_json = fs.read_to_string(summary_json_path)?;
    let percentage = parse_llvm_cov_summary_percent(&raw_json)?;
    sync_readme_shield(
        fs,
        readme_path,
        CoverageShieldKind::TestCoverage,
        percentage,
    )?;
    ensure(
        (percentage.get() - 100.0).abs() < 1e-9,
        &format!(
            "expected 100% test coverage, observed {}%",
            percentage.format_value()
        ),
    )
}

/// Validates `CoveragePercentage` bounds, count ratios, colors, comparisons, and formatting.
#[test]
fn coverage_percentage_validation_colors_and_formatting() -> Result<()> {
    ensure(
        CoveragePercentage::try_new(f64::NAN).is_err(),
        "NaN must be rejected",
    )?;
    ensure(
        CoveragePercentage::try_new(f64::INFINITY).is_err(),
        "infinity must be rejected",
    )?;
    ensure(
        CoveragePercentage::try_new(-0.1).is_err(),
        "negative percentage must be rejected",
    )?;
    ensure(
        CoveragePercentage::try_new(100.1).is_err(),
        ">100 percentage must be rejected",
    )?;

    let zero_total = CoveragePercentage::from_counts(0, 0)?;
    ensure(
        (zero_total.get() - 100.0).abs() < 1e-9,
        "0/0 defaults to 100%",
    )?;
    ensure(
        CoveragePercentage::from_counts(11, 10).is_err(),
        "covered > total must fail",
    )?;

    let full = CoveragePercentage::from_counts(200, 200)?;
    ensure(full.badge_color() == "brightgreen", "100% brightgreen")?;
    ensure(full.format_value() == "100", "100 whole format")?;

    let high = CoveragePercentage::try_new(85.0)?;
    ensure(high.badge_color() == "green", "85% green")?;

    let mid = CoveragePercentage::try_new(72.34)?;
    ensure(mid.badge_color() == "yellow", "72.3% yellow")?;
    ensure(mid.format_value() == "72.3", "72.3 decimal format")?;

    let low = CoveragePercentage::try_new(45.0)?;
    ensure(low.badge_color() == "orange", "45% orange")?;

    let critical = CoveragePercentage::try_new(19.95)?;
    ensure(critical.badge_color() == "red", "19.95% red")?;
    ensure(critical.format_value() == "20", "19.95 rounds to 20")?;

    ensure(
        (high.min(full).get() - 85.0).abs() < 1e-9,
        "min when self <= other",
    )?;
    ensure(
        (full.min(high).get() - 85.0).abs() < 1e-9,
        "min when self > other",
    )?;

    Ok(())
}

/// Exercises Markdown badge rendering, insertion, updating, and filesystem I/O branches.
#[test]
fn shield_markdown_upsert_and_filesystem_sync_branches() -> Result<()> {
    let pct_100 = CoveragePercentage::try_new(100.0)?;
    let pct_88 = CoveragePercentage::try_new(88.5)?;

    let doc_badge = render_shield_markdown(CoverageShieldKind::DocCoverage, pct_100);
    ensure(
        doc_badge
            == "![doc coverage](https://img.shields.io/badge/doc%20coverage-100%25-brightgreen)",
        "rendered doc badge",
    )?;

    // Empty / whitespace document insertion
    let from_empty = upsert_shield_in_markdown("   \n", CoverageShieldKind::DocCoverage, pct_100);
    ensure(
        from_empty == format!("{doc_badge}\n"),
        "insert into empty markdown",
    )?;

    // Single-line `# Title` without trailing newline
    let single_heading =
        upsert_shield_in_markdown("# My Crate", CoverageShieldKind::DocCoverage, pct_100);
    ensure(
        single_heading == format!("# My Crate\n\n{doc_badge}\n"),
        "insert after single-line heading",
    )?;

    // `# Title\n\n` with empty body after heading
    let empty_body_heading =
        upsert_shield_in_markdown("# My Crate\n\n", CoverageShieldKind::DocCoverage, pct_100);
    ensure(
        empty_body_heading == format!("# My Crate\n\n{doc_badge}\n"),
        "insert after heading with empty body",
    )?;

    // `# Title\n\nBody` -> inserts doc shield first, then test shield appended right below it
    let with_body = "# My Crate\n\nBody paragraph.\n";
    let step1 = upsert_shield_in_markdown(with_body, CoverageShieldKind::DocCoverage, pct_100);
    let step2 = upsert_shield_in_markdown(&step1, CoverageShieldKind::TestCoverage, pct_88);
    let test_badge_88 = render_shield_markdown(CoverageShieldKind::TestCoverage, pct_88);
    ensure(
        step2 == format!("# My Crate\n\n{doc_badge}\n{test_badge_88}\n\nBody paragraph.\n"),
        "grouped badges under heading",
    )?;

    // `# Title\n\n![existing]` without trailing newline appends second badge cleanly
    let heading_and_single_badge_no_nl = format!("# My Crate\n\n{doc_badge}");
    let appended_no_nl = upsert_shield_in_markdown(
        &heading_and_single_badge_no_nl,
        CoverageShieldKind::TestCoverage,
        pct_88,
    );
    ensure(
        appended_no_nl == format!("# My Crate\n\n{doc_badge}\n{test_badge_88}\n"),
        "append second badge when first badge lacks trailing newline",
    )?;

    // Update existing test shield in-place from 88.5% to 100%
    let test_badge_100 = render_shield_markdown(CoverageShieldKind::TestCoverage, pct_100);
    let step3 = upsert_shield_in_markdown(&step2, CoverageShieldKind::TestCoverage, pct_100);
    ensure(
        step3 == format!("# My Crate\n\n{doc_badge}\n{test_badge_100}\n\nBody paragraph.\n"),
        "in-place update of existing shield",
    )?;

    // Malformed unclosed badge URL falls back to clean insertion without panicking
    let unclosed = "Intro without h1\n![doc coverage](https://img.shields.io/badge/doc%20coverage-90%25-green\n";
    let repaired = upsert_shield_in_markdown(unclosed, CoverageShieldKind::DocCoverage, pct_100);
    ensure(
        repaired == format!("{doc_badge}\n\n{unclosed}"),
        "prepend when document does not start with # heading or valid badge",
    )?;

    // Filesystem sync: create missing file, idempotent no-op, update on change, and I/O errors
    let fs = InMemoryFileSystem::new();
    let readme = PathBuf::from("/repo/README.md");
    let created = sync_readme_shield(&fs, &readme, CoverageShieldKind::DocCoverage, pct_100)?;
    ensure(created, "missing README should be created")?;

    let unchanged = sync_readme_shield(&fs, &readme, CoverageShieldKind::DocCoverage, pct_100)?;
    ensure(!unchanged, "identical shield must not rewrite README")?;

    let modified = sync_readme_shield(&fs, &readme, CoverageShieldKind::DocCoverage, pct_88)?;
    ensure(modified, "changed percentage must rewrite README")?;

    fs.fail_next_operation("simulated read failure");
    ensure(
        sync_readme_shield(&fs, &readme, CoverageShieldKind::DocCoverage, pct_100).is_err(),
        "read error propagates",
    )?;

    fs.fail_after_operations(1, "simulated write failure");
    ensure(
        sync_readme_shield(&fs, &readme, CoverageShieldKind::DocCoverage, pct_100).is_err(),
        "write error propagates",
    )?;

    Ok(())
}

/// Exercises `parse_llvm_cov_summary_percent` across valid stable/nightly exports and all error paths.
#[test]
fn parse_llvm_cov_summary_json_branches() -> Result<()> {
    ensure(
        parse_llvm_cov_summary_percent("not-json").is_err(),
        "malformed JSON must error",
    )?;
    ensure(
        parse_llvm_cov_summary_percent(r#"{"data":[]}"#).is_err(),
        "empty data array must error",
    )?;

    // Stable export (branches omitted / 0)
    let stable_json = r#"{
        "data": [{
            "totals": {
                "lines": {"count": 100, "covered": 100},
                "functions": {"count": 50, "covered": 45},
                "regions": {"count": 80, "covered": 80}
            }
        }]
    }"#;
    let stable_pct = parse_llvm_cov_summary_percent(stable_json)?;
    ensure(
        (stable_pct.get() - 90.0).abs() < 1e-9,
        "minimum across lines/functions/regions (90%)",
    )?;

    // Nightly export with active branch counter lower than line counter
    let nightly_json = r#"{
        "data": [{
            "totals": {
                "lines": {"count": 100, "covered": 100},
                "functions": {"count": 50, "covered": 50},
                "regions": {"count": 80, "covered": 80},
                "branches": {"count": 40, "covered": 38}
            }
        }]
    }"#;
    let nightly_pct = parse_llvm_cov_summary_percent(nightly_json)?;
    ensure(
        (nightly_pct.get() - 95.0).abs() < 1e-9,
        "branch counter participates when count > 0 (95%)",
    )?;

    // Invalid covered > count on each individual counter dimension
    let bad_payloads = [
        r#"{"data":[{"totals":{"lines":{"count":5,"covered":6},"functions":{"count":10,"covered":10},"regions":{"count":10,"covered":10},"branches":{"count":10,"covered":10}}}]}"#,
        r#"{"data":[{"totals":{"lines":{"count":10,"covered":10},"functions":{"count":5,"covered":6},"regions":{"count":10,"covered":10},"branches":{"count":10,"covered":10}}}]}"#,
        r#"{"data":[{"totals":{"lines":{"count":10,"covered":10},"functions":{"count":10,"covered":10},"regions":{"count":5,"covered":6},"branches":{"count":10,"covered":10}}}]}"#,
        r#"{"data":[{"totals":{"lines":{"count":10,"covered":10},"functions":{"count":10,"covered":10},"regions":{"count":10,"covered":10},"branches":{"count":5,"covered":6}}}]}"#,
    ];
    for payload in bad_payloads {
        ensure(
            parse_llvm_cov_summary_percent(payload).is_err(),
            "covered > count must error",
        )?;
    }

    Ok(())
}

/// Synchronizes the `% test coverage` shield when `CBENCH_UPDATE_TEST_SHIELD` is set.
#[test]
fn sync_test_coverage_shield_from_env() -> Result<()> {
    let mem_fs = InMemoryFileSystem::new();
    let summary_path = PathBuf::from("/virtual/llvm-cov-summary.json");
    let readme_path = PathBuf::from("/virtual/README.md");
    mem_fs.write_bytes(
        &summary_path,
        br#"{"data":[{"totals":{"lines":{"count":10,"covered":10},"functions":{"count":4,"covered":4},"regions":{"count":8,"covered":8},"branches":{"count":6,"covered":6}}}]}"#,
    )?;
    mem_fs.write_bytes(&readme_path, b"# Demo\n")?;
    apply_test_shield_from_summary_file(&mem_fs, &summary_path, &readme_path)?;
    let updated_readme = mem_fs.read_to_string(&readme_path)?;
    ensure(
        updated_readme.contains("test%20coverage-100%25-brightgreen"),
        "virtual README received 100% test shield",
    )?;

    mem_fs.write_bytes(
        &summary_path,
        br#"{"data":[{"totals":{"lines":{"count":10,"covered":9},"functions":{"count":4,"covered":4},"regions":{"count":8,"covered":8}}}]}"#,
    )?;
    ensure(
        apply_test_shield_from_summary_file(&mem_fs, &summary_path, &readme_path).is_err(),
        "<100% coverage must return Err after updating shield",
    )?;

    if let Some(env_json_path) = std::env::var_os("CBENCH_UPDATE_TEST_SHIELD") {
        let os_fs = StdFileSystem::new();
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let real_readme = manifest_dir.join("README.md");
        apply_test_shield_from_summary_file(&os_fs, Path::new(&env_json_path), &real_readme)?;
    }

    Ok(())
}
