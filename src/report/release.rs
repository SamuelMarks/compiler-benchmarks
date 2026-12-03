//! Multi-platform release reports, `SHA256SUMS.txt`, and Markdown tables.
//!
//! Combines per-runner [`BenchmarkReport`] documents and optional compiler probe inventories
//! across `(OS, Arch)` runners into unified **JSON**, tidy **CSV**, and wide comparative
//! GitHub-Flavored **Markdown** tables suitable for GitHub Releases.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::catalog::ProbeOutcome;
use crate::error::{Error, Result};
use crate::io::FileSystem;
use crate::platform::PlatformInfo;
use crate::report::{
    BenchmarkReport, CompilerBenchmarkRecord, REPORT_SCHEMA_VERSION, format_bytes, format_duration,
    format_speedup,
};
use crate::stats::MetricSummary;
use crate::toolchain::sha256::compute_sha256;
use crate::types::{
    ByteSize, CompilerId, DurationSeconds, LanguageId, ReleaseAssetName, ReleaseTag,
    ReleaseTagKind, ReportFormat, Sha256Digest, SuiteName, TestName,
};

/// Canonical checksum filename skipped when scanning a directory of release assets to hash.
pub const SHA256SUMS_FILENAME: &str = "SHA256SUMS.txt";

/// Cryptographic digest and byte-size record for a single file attached to a GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ReleaseAssetMetadata {
    /// Validated single-component filename of the release asset.
    pub name: ReleaseAssetName,
    /// Size of the release asset in bytes.
    pub size_bytes: ByteSize,
    /// Lowercase 64-character hexadecimal FIPS 180-4 SHA-256 digest.
    pub sha256: Sha256Digest,
}

/// Deserializable compiler inventory entry produced by `cbench compilers --format json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventorySummaryEntry {
    /// Canonical compiler identifier.
    pub id: CompilerId,
    /// Human-readable compiler display name.
    pub name: String,
    /// Programming language handled by this compiler.
    pub language: LanguageId,
    /// Probe installation status and provenance details.
    #[serde(flatten)]
    pub outcome: ProbeOutcome,
}

/// Deserializable per-platform compiler inventory document from `cbench compilers --format json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventorySummaryDocument {
    /// Schema version (`1`).
    pub schema_version: u32,
    /// Host operating system label (`"linux"`, `"macos"`, `"windows"`, etc.).
    pub os: String,
    /// Host CPU architecture label (`"x86_64"`, `"aarch64"`, etc.).
    pub arch: String,
    /// Probed compiler entries on this runner.
    pub compilers: Vec<InventorySummaryEntry>,
}

impl InventorySummaryDocument {
    /// Returns the runtime [`PlatformInfo`] corresponding to `(self.os, self.arch)`.
    ///
    /// # Returns
    ///
    /// Returns the parsed [`PlatformInfo`].
    #[must_use]
    pub fn platform_info(&self) -> PlatformInfo {
        PlatformInfo::from_os_and_arch(&self.os, &self.arch)
    }
}

/// Aggregated multi-platform benchmark report spanning one or more `(OS, Arch)` runners.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MultiPlatformBenchmarkReport {
    /// Schema version (`1`).
    pub schema_version: u32,
    /// Suite name taken from the primary benchmark report.
    pub suite_name: SuiteName,
    /// Optional validated Git release tag associated with this release run.
    pub release_tag: Option<ReleaseTag>,
    /// Optional classification (`version_prefixed` or `calendar_date`) of `release_tag`.
    pub release_tag_kind: Option<ReleaseTagKind>,
    /// Canonically ordered per-platform benchmark reports.
    pub platforms: Vec<BenchmarkReport>,
    /// Optional canonically ordered per-platform compiler probe inventories.
    #[serde(default)]
    pub inventories: Vec<InventorySummaryDocument>,
    /// Optional metadata and SHA-256 checksums for uploaded release asset files.
    #[serde(default)]
    pub assets: Vec<ReleaseAssetMetadata>,
}

/// Flattened multi-platform CSV row prepending `os`, `arch`, and `os_arch` to per-record telemetry.
#[derive(Debug, Serialize)]
struct MultiPlatformCsvRow<'a> {
    /// Suite name.
    suite: &'a str,
    /// Release tag when present, or `""`.
    release_tag: &'a str,
    /// Runner operating system (`"linux"`, `"macos"`, `"windows"`, etc.).
    os: &'a str,
    /// Runner CPU architecture (`"x86_64"`, `"aarch64"`, etc.).
    arch: &'a str,
    /// Combined `<os>-<arch>` runner slug.
    os_arch: &'a str,
    /// Canonical benchmark test name.
    test_name: &'a str,
    /// Programming language identifier.
    language: &'a str,
    /// Compiler identifier.
    compiler_id: &'a str,
    /// Human-readable compiler display name.
    compiler_name: &'a str,
    /// Probed compiler version banner.
    compiler_version: &'a str,
    /// Resolution tier (`"system-path"`, `"sibling-wip"`, `"github-release"`).
    compiler_origin: &'a str,
    /// Optimization profile (`"default"`, `"debug"`, `"release"`, `"max-opt"`).
    profile: &'a str,
    /// Active measurement backend short name (`"hyperfine"`, `"native"`, or `"none"`).
    backend: &'a str,
    /// Whether output correctness verification succeeded.
    verified: bool,
    /// Compiled artifact size in bytes.
    artifact_size_bytes: Option<u64>,
    /// Mean compilation wall time in seconds.
    compile_mean_s: Option<f64>,
    /// Compilation wall-time sample standard deviation in seconds.
    compile_stddev_s: Option<f64>,
    /// Median compilation wall time in seconds.
    compile_median_s: Option<f64>,
    /// Mean peak RSS during compilation in bytes.
    compile_peak_rss_bytes: Option<f64>,
    /// Mean execution wall time in seconds.
    exec_mean_s: Option<f64>,
    /// Execution wall-time sample standard deviation in seconds.
    exec_stddev_s: Option<f64>,
    /// Median execution wall time in seconds.
    exec_median_s: Option<f64>,
    /// Minimum execution wall time in seconds.
    exec_min_s: Option<f64>,
    /// Maximum execution wall time in seconds.
    exec_max_s: Option<f64>,
    /// Mean user CPU time in seconds.
    exec_user_s: Option<f64>,
    /// Mean system CPU time in seconds.
    exec_system_s: Option<f64>,
    /// Mean execution peak RSS in bytes.
    exec_peak_rss_bytes: Option<f64>,
    /// Mean hardware CPU cycles (`hyperfine` v2).
    exec_cpu_cycles: Option<f64>,
    /// Mean retired CPU instructions (`hyperfine` v2).
    exec_instructions: Option<f64>,
    /// Relative execution speedup within the same language on the same runner (`1.0` = fastest).
    relative_exec_lang: Option<f64>,
    /// Relative execution speedup across all languages on the same runner (`1.0` = fastest).
    relative_exec_overall: Option<f64>,
}

/// Distinct compiler descriptor aggregated across benchmark reports and probe inventories.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AggregatedCompilerMeta {
    /// Human-readable compiler display name.
    name: String,
    /// Programming language identifier.
    language: LanguageId,
}

impl MultiPlatformBenchmarkReport {
    /// Aggregates one or more per-platform [`BenchmarkReport`] documents in canonical `(OS, Arch)` order.
    ///
    /// # Arguments
    ///
    /// * `reports` - Non-empty collection of per-runner [`BenchmarkReport`] values.
    /// * `release_tag` - Optional Git tag associated with the release; when provided, it must satisfy
    ///   [`ReleaseTag::require_publishable`].
    ///
    /// # Returns
    ///
    /// Returns a validated, canonically ordered [`MultiPlatformBenchmarkReport`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::EmptyReleaseAggregation`] if `reports` is empty,
    /// [`Error::DuplicatePlatformReport`] if two reports share the same `<os>-<arch>` slug, or
    /// [`Error::UnsupportedReleaseTag`] if `release_tag` is not publishable.
    pub fn try_new(
        mut reports: Vec<BenchmarkReport>,
        release_tag: Option<ReleaseTag>,
    ) -> Result<Self> {
        let release_tag_kind = match &release_tag {
            Some(tag) => Some(tag.require_publishable()?),
            None => None,
        };

        reports.sort_by(|left, right| {
            let left_plat =
                PlatformInfo::from_os_and_arch(&left.environment.os, &left.environment.arch);
            let right_plat =
                PlatformInfo::from_os_and_arch(&right.environment.os, &right.environment.arch);
            left_plat
                .canonical_sort_key()
                .cmp(&right_plat.canonical_sort_key())
        });

        let Some(first) = reports.first() else {
            return Err(Error::EmptyReleaseAggregation);
        };
        let suite_name = first.suite_name.clone();

        let mut seen_slugs = BTreeSet::new();
        for report in &reports {
            let slug =
                PlatformInfo::from_os_and_arch(&report.environment.os, &report.environment.arch)
                    .os_arch_slug();
            if !seen_slugs.insert(slug.clone()) {
                return Err(Error::DuplicatePlatformReport {
                    platform_slug: slug,
                });
            }
        }

        Ok(Self {
            schema_version: REPORT_SCHEMA_VERSION,
            suite_name,
            release_tag,
            release_tag_kind,
            platforms: reports,
            inventories: Vec::new(),
            assets: Vec::new(),
        })
    }

    /// Attaches optional per-platform compiler inventory documents, sorted canonically by `(OS, Arch)`.
    ///
    /// # Arguments
    ///
    /// * `inventories` - Per-platform inventory documents parsed from `compilers-<os>-<arch>.json`.
    ///
    /// # Returns
    ///
    /// Returns `self` with sorted `inventories` attached.
    #[must_use]
    pub fn with_inventories(mut self, mut inventories: Vec<InventorySummaryDocument>) -> Self {
        inventories.sort_by(|left, right| {
            let lp = left.platform_info();
            let rp = right.platform_info();
            lp.canonical_sort_key().cmp(&rp.canonical_sort_key())
        });
        self.inventories = inventories;
        self
    }

    /// Attaches release asset checksum records sorted lexicographically by asset filename.
    ///
    /// # Arguments
    ///
    /// * `assets` - Release asset size and SHA-256 metadata entries.
    ///
    /// # Returns
    ///
    /// Returns `self` with sorted `assets` attached.
    #[must_use]
    pub fn with_assets(mut self, mut assets: Vec<ReleaseAssetMetadata>) -> Self {
        assets.sort();
        self.assets = assets;
        self
    }

    /// Renders `self` in the requested [`ReportFormat`] (`Markdown`, `Json`, or `Csv`).
    ///
    /// # Arguments
    ///
    /// * `format` - Target serialization format.
    ///
    /// # Returns
    ///
    /// Returns the formatted multi-platform report text.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Json`] or [`Error::Csv`] if serialization fails.
    pub fn render(&self, format: ReportFormat) -> Result<String> {
        match format {
            ReportFormat::Markdown => Ok(self.render_markdown()),
            ReportFormat::Json => self.render_json(),
            ReportFormat::Csv => self.render_csv(),
        }
    }

    /// Serializes `self` as pretty-printed versioned JSON (`benchmarks-all-platforms.json`).
    ///
    /// # Returns
    ///
    /// Returns pretty-printed JSON text.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Json`] if JSON serialization fails.
    pub fn render_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self).map_err(Error::from)
    }

    /// Serializes `self` as a unified tidy CSV (`benchmarks-all-platforms.csv`) across all runners.
    ///
    /// # Returns
    ///
    /// Returns UTF-8 CSV text with a 31-column header row.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Csv`] or [`Error::Io`] if CSV serialization fails.
    pub fn render_csv(&self) -> Result<String> {
        let mut buf = Vec::new();
        self.write_csv(&mut buf)
            .map(|()| String::from_utf8_lossy(&buf).into_owned())
    }

    /// Writes `self` as tidy multi-platform CSV rows into `sink`.
    ///
    /// # Arguments
    ///
    /// * `sink` - Destination byte stream.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` once all rows are serialized and flushed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Csv`] or [`Error::Io`] if serialization or flushing fails.
    pub fn write_csv<W: std::io::Write>(&self, sink: W) -> Result<()> {
        let mut writer = csv::Writer::from_writer(sink);
        let tag_str = self.release_tag.as_ref().map_or("", ReleaseTag::as_str);

        for report in &self.platforms {
            let plat =
                PlatformInfo::from_os_and_arch(&report.environment.os, &report.environment.arch);
            let os_arch = plat.os_arch_slug();
            for group in &report.tests {
                for rec in &group.records {
                    let row = build_multi_csv_row(
                        self.suite_name.as_str(),
                        tag_str,
                        &report.environment.os,
                        &report.environment.arch,
                        &os_arch,
                        group.test_name.as_str(),
                        rec,
                    );
                    writer.serialize(row)?;
                }
            }
        }
        writer.flush().map_err(Error::from)
    }

    /// Renders GitHub-Flavored Markdown release notes containing comparative cross-platform tables.
    ///
    /// # Returns
    ///
    /// Returns the complete Markdown document suitable for GitHub Release bodies and Job Summaries.
    #[must_use]
    pub fn render_markdown(&self) -> String {
        let mut out = String::new();
        self.append_header_and_runner_overview(&mut out);
        self.append_exec_pivot_tables(&mut out);
        self.append_compile_and_size_pivot_table(&mut out);
        self.append_full_telemetry_tables(&mut out);
        self.append_compiler_availability_matrix(&mut out);
        self.append_release_assets_table(&mut out);
        out
    }

    /// Collects ordered [`PlatformInfo`] descriptors for all benchmarked runners in `self.platforms`.
    ///
    /// # Returns
    ///
    /// Returns a `Vec<PlatformInfo>` matching `self.platforms` order.
    fn ordered_platforms(&self) -> Vec<PlatformInfo> {
        self.platforms
            .iter()
            .map(|r| PlatformInfo::from_os_and_arch(&r.environment.os, &r.environment.arch))
            .collect()
    }

    /// Collects sorted deduplicated [`TestName`] identifiers across all benchmarked runners.
    ///
    /// # Returns
    ///
    /// Returns a `BTreeSet<TestName>`.
    fn all_test_names(&self) -> BTreeSet<TestName> {
        let mut names = BTreeSet::new();
        for report in &self.platforms {
            for group in &report.tests {
                names.insert(group.test_name.clone());
            }
        }
        names
    }

    /// Appends the release header metadata and the **Benchmarked Runners Overview** Markdown table.
    ///
    /// # Arguments
    ///
    /// * `out` - Destination Markdown buffer.
    fn append_header_and_runner_overview(&self, out: &mut String) {
        if let Some(tag) = &self.release_tag {
            let kind_str = self
                .release_tag_kind
                .as_ref()
                .map_or("custom", ReleaseTagKind::kind_label);
            let _ = writeln!(out, "# Compiler Benchmarks — `{tag}`\n");
            let _ = writeln!(out, "- **Suite:** `{}`", self.suite_name);
            let _ = writeln!(out, "- **Release Tag:** `{tag}` (`{kind_str}`)");
        } else {
            let _ = writeln!(out, "# Compiler Benchmarks — `{}`\n", self.suite_name);
            let _ = writeln!(out, "- **Suite:** `{}`", self.suite_name);
        }

        let platforms = self.ordered_platforms();
        let platform_list = platforms
            .iter()
            .map(|p| format!("`{}`", p.os_arch_label()))
            .collect::<Vec<_>>()
            .join(", ");
        let tests = self.all_test_names();
        let test_list = tests
            .iter()
            .map(|t| format!("`{t}`"))
            .collect::<Vec<_>>()
            .join(", ");

        let _ = writeln!(
            out,
            "- **Platforms Benchmarked ({}):** {}",
            platforms.len(),
            platform_list
        );
        let _ = writeln!(
            out,
            "- **Tests Executed ({}):** {}\n",
            tests.len(),
            if test_list.is_empty() {
                "—"
            } else {
                &test_list
            }
        );

        let _ = writeln!(out, "## Benchmarked Runners Overview\n");
        let _ = writeln!(
            out,
            "| Runner (`OS / Arch`) | Target Triple | Profile | Backend | Active Compilers | Verified Pairs | Fastest Execution Highlights |"
        );
        let _ = writeln!(out, "| :--- | :--- | :---: | :---: | ---: | ---: | :--- |");

        for report in &self.platforms {
            let plat =
                PlatformInfo::from_os_and_arch(&report.environment.os, &report.environment.arch);
            let triple = plat.rust_target_triple().unwrap_or("custom");
            let verified_pairs = report
                .tests
                .iter()
                .flat_map(|g| &g.records)
                .filter(|rec| rec.verified)
                .count();
            let highlights = summarize_fastest_per_test(report);
            let _ = writeln!(
                out,
                "| `{}` | `{}` | `{}` | `{}` | {} | {} | {} |",
                plat.os_arch_label(),
                triple,
                report.environment.profile,
                report.environment.backend_selection,
                report.compilers.len(),
                verified_pairs,
                highlights
            );
        }
        let _ = writeln!(out);
    }

    /// Appends one wide **Cross-Platform Execution Time Matrix** table per benchmark test.
    ///
    /// # Arguments
    ///
    /// * `out` - Destination Markdown buffer.
    fn append_exec_pivot_tables(&self, out: &mut String) {
        let tests = self.all_test_names();
        if tests.is_empty() {
            return;
        }
        let platforms = self.ordered_platforms();
        let _ = writeln!(out, "## Cross-Platform Execution Time Matrix\n");

        for test_name in &tests {
            let _ = writeln!(
                out,
                "### Test: `{test_name}` — Execution Wall Time (`mean ± σ`)\n"
            );
            write_platform_pivot_header(out, &platforms, &["Compiler", "Language"]);

            let compilers = self.compilers_in_test(test_name);
            for (compiler_id, meta) in &compilers {
                let _ = write!(
                    out,
                    "| `{compiler_id}` ({}) | `{}` |",
                    escape_pipes(&meta.name),
                    meta.language
                );
                for report in &self.platforms {
                    let cell = find_record(report, test_name, compiler_id)
                        .map_or_else(|| "—".to_string(), format_exec_pivot_cell);
                    let _ = write!(out, " {cell} |");
                }
                let _ = writeln!(out);
            }
            let _ = writeln!(out);
        }
    }

    /// Appends the **Cross-Platform Compile Time & Binary Size Matrix** for AOT and Bytecode VM compilers.
    ///
    /// # Arguments
    ///
    /// * `out` - Destination Markdown buffer.
    fn append_compile_and_size_pivot_table(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "## Cross-Platform Compile Time & Artifact Size Matrix\n"
        );
        let aot_rows = self.collect_compile_or_size_keys();
        if aot_rows.is_empty() {
            let _ = writeln!(
                out,
                "_No ahead-of-time or bytecode compilation artifacts recorded in this run._\n"
            );
            return;
        }

        let platforms = self.ordered_platforms();
        write_platform_pivot_header(out, &platforms, &["Test", "Compiler", "Language"]);

        for ((test_name, compiler_id), meta) in &aot_rows {
            let _ = write!(
                out,
                "| `{test_name}` | `{compiler_id}` ({}) | `{}` |",
                escape_pipes(&meta.name),
                meta.language
            );
            for report in &self.platforms {
                let cell = find_record(report, test_name, compiler_id)
                    .map_or_else(|| "—".to_string(), format_compile_size_cell);
                let _ = write!(out, " {cell} |");
            }
            let _ = writeln!(out);
        }
        let _ = writeln!(out);
    }

    /// Appends detailed per-test **Full Multi-Platform Lifecycle Telemetry** Markdown tables.
    ///
    /// # Arguments
    ///
    /// * `out` - Destination Markdown buffer.
    fn append_full_telemetry_tables(&self, out: &mut String) {
        let tests = self.all_test_names();
        if tests.is_empty() {
            return;
        }
        let _ = writeln!(out, "## Full Multi-Platform Lifecycle Telemetry\n");

        for test_name in &tests {
            let _ = writeln!(
                out,
                "### Test: `{test_name}` — Detailed Telemetry Across All Runners\n"
            );
            let _ = writeln!(
                out,
                "| OS / Arch | Compiler | Lang | Origin | Verified | Compile (`mean ± σ`) | Artifact Size | Exec (`mean ± σ`) | Exec Median (`IQR`) | Min .. Max | Peak RSS | Outliers | Rel (Lang) | Rel (Overall) |"
            );
            let _ = writeln!(
                out,
                "| :--- | :--- | :--- | :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
            );
            for report in &self.platforms {
                let plat_label = PlatformInfo::from_os_and_arch(
                    &report.environment.os,
                    &report.environment.arch,
                )
                .os_arch_label();
                if let Some(group) = report.tests.iter().find(|g| &g.test_name == test_name) {
                    for rec in &group.records {
                        append_full_telemetry_row(out, &plat_label, rec);
                    }
                }
            }
            let _ = writeln!(out);
        }
    }

    /// Appends the **Cross-Platform Compiler Availability & Provenance Matrix** across all runners.
    ///
    /// # Arguments
    ///
    /// * `out` - Destination Markdown buffer.
    fn append_compiler_availability_matrix(&self, out: &mut String) {
        let all_compilers = self.all_known_compilers();
        if all_compilers.is_empty() {
            return;
        }
        let platforms = self.ordered_platforms();
        let _ = writeln!(
            out,
            "## Cross-Platform Compiler Availability & Provenance\n"
        );
        let _ = write!(out, "| Compiler ID | Name | Language |");
        for plat in &platforms {
            let _ = write!(out, " `{}` |", plat.os_arch_label());
        }
        let _ = writeln!(out);
        let _ = write!(out, "| :--- | :--- | :--- |");
        for _ in &platforms {
            let _ = write!(out, " :--- |");
        }
        let _ = writeln!(out);

        for (comp_id, meta) in &all_compilers {
            let _ = write!(
                out,
                "| `{comp_id}` | {} | `{}` |",
                escape_pipes(&meta.name),
                meta.language
            );
            for (report, plat) in self.platforms.iter().zip(&platforms) {
                let cell = self.describe_compiler_on_platform(comp_id, report, plat);
                let _ = write!(out, " {cell} |");
            }
            let _ = writeln!(out);
        }
        let _ = writeln!(out);
    }

    /// Appends the **Release Artifacts & SHA-256 Checksums** table when `self.assets` is non-empty.
    ///
    /// # Arguments
    ///
    /// * `out` - Destination Markdown buffer.
    fn append_release_assets_table(&self, out: &mut String) {
        if self.assets.is_empty() {
            return;
        }
        let _ = writeln!(out, "## Release Artifacts & SHA-256 Checksums\n");
        let _ = writeln!(out, "| Asset Filename | Size | SHA-256 Digest |");
        let _ = writeln!(out, "| :--- | ---: | :--- |");
        for asset in &self.assets {
            let _ = writeln!(
                out,
                "| `{}` | {} | `{}` |",
                asset.name,
                format_bytes(asset.size_bytes),
                asset.sha256
            );
        }
        let _ = writeln!(out);
    }

    /// Collects ordered `(CompilerId, AggregatedCompilerMeta)` entries participating in `test_name`.
    ///
    /// # Arguments
    ///
    /// * `test_name` - Benchmark test name to inspect across platforms.
    ///
    /// # Returns
    ///
    /// Returns a deterministic `BTreeMap` of compilers recorded under `test_name`.
    fn compilers_in_test(
        &self,
        test_name: &TestName,
    ) -> BTreeMap<CompilerId, AggregatedCompilerMeta> {
        let mut map = BTreeMap::new();
        for report in &self.platforms {
            if let Some(group) = report.tests.iter().find(|g| &g.test_name == test_name) {
                for rec in &group.records {
                    map.entry(rec.compiler_id.clone())
                        .or_insert_with(|| AggregatedCompilerMeta {
                            name: rec.compiler_name.as_str().to_string(),
                            language: rec.language.clone(),
                        });
                }
            }
        }
        map
    }

    /// Collects `(TestName, CompilerId)` pairs that recorded compilation stats or artifact sizes on at least one platform.
    ///
    /// # Returns
    ///
    /// Returns a sorted `BTreeMap` of AOT/Bytecode `(TestName, CompilerId)` keys and compiler metadata.
    fn collect_compile_or_size_keys(
        &self,
    ) -> BTreeMap<(TestName, CompilerId), AggregatedCompilerMeta> {
        let mut map = BTreeMap::new();
        for report in &self.platforms {
            for group in &report.tests {
                for rec in &group.records {
                    if rec.compile_stats.is_some() || rec.artifact_size_bytes.is_some() {
                        map.entry((group.test_name.clone(), rec.compiler_id.clone()))
                            .or_insert_with(|| AggregatedCompilerMeta {
                                name: rec.compiler_name.as_str().to_string(),
                                language: rec.language.clone(),
                            });
                    }
                }
            }
        }
        map
    }

    /// Collects all distinct compilers observed across `self.platforms` and `self.inventories`.
    ///
    /// # Returns
    ///
    /// Returns a `BTreeMap` mapping [`CompilerId`] to [`AggregatedCompilerMeta`].
    fn all_known_compilers(&self) -> BTreeMap<CompilerId, AggregatedCompilerMeta> {
        let mut map = BTreeMap::new();
        for report in &self.platforms {
            for comp in &report.compilers {
                map.entry(comp.id.clone())
                    .or_insert_with(|| AggregatedCompilerMeta {
                        name: comp.name.as_str().to_string(),
                        language: comp.language.clone(),
                    });
            }
        }
        for inv in &self.inventories {
            for entry in &inv.compilers {
                map.entry(entry.id.clone())
                    .or_insert_with(|| AggregatedCompilerMeta {
                        name: entry.name.clone(),
                        language: entry.language.clone(),
                    });
            }
        }
        map
    }

    /// Formats the availability/version cell for `comp_id` on `plat`.
    ///
    /// # Arguments
    ///
    /// * `comp_id` - Compiler identifier to look up.
    /// * `report` - Benchmark report for `plat`.
    /// * `plat` - Runner platform descriptor.
    ///
    /// # Returns
    ///
    /// Returns formatted Markdown cell text (`` "`<version>` [<origin>]" `` or `"—"`).
    fn describe_compiler_on_platform(
        &self,
        comp_id: &CompilerId,
        report: &BenchmarkReport,
        plat: &PlatformInfo,
    ) -> String {
        if let Some(installed) = report.compilers.iter().find(|c| &c.id == comp_id) {
            return format!(
                "`{}` [{}]",
                escape_pipes(installed.version.as_str()),
                escape_pipes(&installed.origin.summary_label())
            );
        }
        if let Some(inv) = self
            .inventories
            .iter()
            .find(|doc| doc.platform_info().os_arch_slug() == plat.os_arch_slug())
            && let Some(entry) = inv.compilers.iter().find(|e| &e.id == comp_id)
            && let ProbeOutcome::Installed {
                version, origin, ..
            } = &entry.outcome
        {
            return format!(
                "`{}` [{}]",
                escape_pipes(version.as_str()),
                escape_pipes(&origin.summary_label())
            );
        }
        "—".to_string()
    }
}

/// Scans regular files in `assets_dir` (excluding `SHA256SUMS.txt` and hidden files), computing sizes and SHA-256 digests.
///
/// # Arguments
///
/// * `fs` - Filesystem abstraction used to enumerate and read files in `assets_dir`.
/// * `assets_dir` - Directory containing per-platform and combined release files.
///
/// # Returns
///
/// Returns `(entries, sha256sums_text)` where `sha256sums_text` follows GNU `sha256sum` `<64-hex>  <filename>\n` format.
///
/// # Errors
///
/// Returns [`Error::Io`] on directory/file read failures or [`Error::InvalidIdentifier`] if a non-hidden file
/// has a filename rejected by [`ReleaseAssetName`].
pub fn build_sha256_manifest(
    fs: &dyn FileSystem,
    assets_dir: &Path,
) -> Result<(Vec<ReleaseAssetMetadata>, String)> {
    let dir_entries = fs.read_dir_entries(assets_dir)?;
    let mut assets = Vec::new();
    let mut manifest = String::new();

    for entry in dir_entries {
        if entry.is_dir
            || entry.file_name.starts_with('.')
            || entry.file_name == SHA256SUMS_FILENAME
        {
            continue;
        }
        let asset_name = ReleaseAssetName::try_new(&entry.file_name)?;
        let bytes = fs.read_bytes(&entry.path)?;
        let sha256 = compute_sha256(&bytes);
        let size_bytes = ByteSize::new(bytes.len() as u64);
        let _ = writeln!(manifest, "{sha256}  {asset_name}");
        assets.push(ReleaseAssetMetadata {
            name: asset_name,
            size_bytes,
            sha256,
        });
    }

    assets.sort();
    Ok((assets, manifest))
}

/// Writes a Markdown table header row with left-aligned `leading_headers` followed by right-aligned `<os>/<arch>` columns.
///
/// # Arguments
///
/// * `out` - Destination Markdown buffer.
/// * `platforms` - Ordered runner platform descriptors.
/// * `leading_headers` - Leading left-aligned column titles.
fn write_platform_pivot_header(
    out: &mut String,
    platforms: &[PlatformInfo],
    leading_headers: &[&str],
) {
    let _ = write!(out, "|");
    for hdr in leading_headers {
        let _ = write!(out, " {hdr} |");
    }
    for plat in platforms {
        let _ = write!(out, " `{}` |", plat.os_arch_label());
    }
    let _ = writeln!(out);

    let _ = write!(out, "|");
    for _ in leading_headers {
        let _ = write!(out, " :--- |");
    }
    for _ in platforms {
        let _ = write!(out, " ---: |");
    }
    let _ = writeln!(out);
}

/// Finds the [`CompilerBenchmarkRecord`] for `(test_name, compiler_id)` inside `report`.
///
/// # Arguments
///
/// * `report` - Single-platform benchmark report.
/// * `test_name` - Benchmark test identifier.
/// * `compiler_id` - Compiler identifier.
///
/// # Returns
///
/// Returns `Some(&CompilerBenchmarkRecord)` when present, or `None` otherwise.
fn find_record<'a>(
    report: &'a BenchmarkReport,
    test_name: &TestName,
    compiler_id: &CompilerId,
) -> Option<&'a CompilerBenchmarkRecord> {
    report
        .tests
        .iter()
        .find(|g| &g.test_name == test_name)
        .and_then(|g| g.records.iter().find(|r| &r.compiler_id == compiler_id))
}

/// Summarizes the fastest compiler (`1.00x` overall) per test in `report` for the overview table.
///
/// # Arguments
///
/// * `report` - Single-platform benchmark report.
///
/// # Returns
///
/// Returns comma-separated `"<test>: <compiler> (<mean>)"` highlights, or `"—"` when no timed records exist.
fn summarize_fastest_per_test(report: &BenchmarkReport) -> String {
    let mut parts = Vec::new();
    for group in &report.tests {
        let fastest = group
            .records
            .iter()
            .filter_map(|rec| {
                rec.execution_stats
                    .as_ref()
                    .map(|st| (rec, st.wall_time_s.mean))
            })
            .min_by(|(_, left_mean), (_, right_mean)| left_mean.total_cmp(right_mean));
        if let Some((winner, mean_s)) = fastest {
            let dur = format_seconds_lossless(mean_s);
            parts.push(format!(
                "`{}`: `{}` ({dur})",
                group.test_name, winner.compiler_id
            ));
        }
    }
    if parts.is_empty() {
        "—".to_string()
    } else {
        parts.join(", ")
    }
}

/// Formats an execution-time pivot cell (`mean ± σ (ratio)`), bolding overall `1.00x` winners.
///
/// # Arguments
///
/// * `rec` - Benchmark record for a single `(platform, test, compiler)` tuple.
///
/// # Returns
///
/// Returns formatted Markdown cell text, or `"verified"` when run in `VerifyOnly` mode.
fn format_exec_pivot_cell(rec: &CompilerBenchmarkRecord) -> String {
    let Some(exec) = &rec.execution_stats else {
        return if rec.verified {
            "verified".to_string()
        } else {
            "skipped".to_string()
        };
    };
    let timing = format_mean_stddev(&exec.wall_time_s);
    match &rec.relative_exec_overall {
        Some(rel) => {
            let is_fastest = (rel.ratio.get() - 1.0).abs() <= 1e-9;
            let ratio_text = format!("{:.2}x", rel.ratio.get());
            if is_fastest {
                format!("**{timing}** (`{ratio_text}`)")
            } else {
                format!("{timing} (`{ratio_text}`)")
            }
        }
        None => timing,
    }
}

/// Formats a compile-time and artifact-size pivot cell (`<compile_time> / <size>`).
///
/// # Arguments
///
/// * `rec` - Benchmark record for a single `(platform, test, compiler)` tuple.
///
/// # Returns
///
/// Returns `"<compile> / <size>"`, or `"—"` when neither compilation stats nor artifact size were recorded.
fn format_compile_size_cell(rec: &CompilerBenchmarkRecord) -> String {
    if rec.compile_stats.is_none() && rec.artifact_size_bytes.is_none() {
        return "—".to_string();
    }
    let comp = rec
        .compile_stats
        .as_ref()
        .map_or_else(|| "—".to_string(), |s| format_mean_stddev(&s.wall_time_s));
    let size = rec
        .artifact_size_bytes
        .map_or_else(|| "—".to_string(), format_bytes);
    format!("{comp} / {size}")
}

/// Appends one 14-column detailed telemetry row to `out`.
///
/// # Arguments
///
/// * `out` - Destination Markdown buffer.
/// * `plat_label` - Formatted `<os>/<arch>` runner label.
/// * `rec` - Compiler benchmark record to render.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn append_full_telemetry_row(out: &mut String, plat_label: &str, rec: &CompilerBenchmarkRecord) {
    let verified = if rec.verified { "yes" } else { "skipped" };
    let compile_cell = rec
        .compile_stats
        .as_ref()
        .map_or_else(|| "—".to_string(), |s| format_mean_stddev(&s.wall_time_s));
    let size_cell = rec
        .artifact_size_bytes
        .map_or_else(|| "—".to_string(), format_bytes);
    let exec_mean_cell = rec
        .execution_stats
        .as_ref()
        .map_or_else(|| "—".to_string(), |s| format_mean_stddev(&s.wall_time_s));
    let exec_med_iqr_cell = rec.execution_stats.as_ref().map_or_else(
        || "—".to_string(),
        |s| {
            format!(
                "{} ({})",
                format_seconds_lossless(s.wall_time_s.median),
                format_seconds_lossless(s.wall_time_s.iqr)
            )
        },
    );
    let min_max_cell = rec.execution_stats.as_ref().map_or_else(
        || "—".to_string(),
        |s| {
            format!(
                "{} .. {}",
                format_seconds_lossless(s.wall_time_s.min),
                format_seconds_lossless(s.wall_time_s.max)
            )
        },
    );
    let rss_cell = rec
        .execution_stats
        .as_ref()
        .and_then(|s| s.peak_rss_bytes.as_ref())
        .map_or_else(
            || "—".to_string(),
            |m| format_bytes(ByteSize::new(m.mean.round() as u64)),
        );
    let outliers_cell = rec.execution_stats.as_ref().map_or_else(
        || "—".to_string(),
        |s| s.wall_time_s.outlier_count.to_string(),
    );
    let rel_lang = rec
        .relative_exec_within_language
        .as_ref()
        .map_or_else(|| "—".to_string(), format_speedup);
    let rel_all = rec
        .relative_exec_overall
        .as_ref()
        .map_or_else(|| "—".to_string(), format_speedup);

    let _ = writeln!(
        out,
        "| `{plat_label}` | `{}` | `{}` | `{}` | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
        rec.compiler_id,
        rec.language,
        rec.compiler_origin,
        verified,
        compile_cell,
        size_cell,
        exec_mean_cell,
        exec_med_iqr_cell,
        min_max_cell,
        rss_cell,
        outliers_cell,
        rel_lang,
        rel_all
    );
}

/// Builds a flattened [`MultiPlatformCsvRow`] from a single [`CompilerBenchmarkRecord`].
///
/// # Arguments
///
/// * `suite` - Suite name slice.
/// * `release_tag` - Release tag slice (or `""`).
/// * `os` - Runner OS identifier.
/// * `arch` - Runner architecture identifier.
/// * `os_arch` - Runner `<os>-<arch>` slug.
/// * `test_name` - Benchmark test name slice.
/// * `rec` - Benchmark record to flatten.
///
/// # Returns
///
/// Returns the populated [`MultiPlatformCsvRow`].
fn build_multi_csv_row<'a>(
    suite: &'a str,
    release_tag: &'a str,
    os: &'a str,
    arch: &'a str,
    os_arch: &'a str,
    test_name: &'a str,
    rec: &'a CompilerBenchmarkRecord,
) -> MultiPlatformCsvRow<'a> {
    let backend = rec
        .execution_stats
        .as_ref()
        .or(rec.compile_stats.as_ref())
        .map_or("none", |s| s.backend_used.short_name());
    let c_stats = rec.compile_stats.as_ref();
    let e_stats = rec.execution_stats.as_ref();

    MultiPlatformCsvRow {
        suite,
        release_tag,
        os,
        arch,
        os_arch,
        test_name,
        language: rec.language.as_str(),
        compiler_id: rec.compiler_id.as_str(),
        compiler_name: rec.compiler_name.as_str(),
        compiler_version: rec.compiler_version.as_str(),
        compiler_origin: rec.compiler_origin.as_str(),
        profile: rec.profile.as_str(),
        backend,
        verified: rec.verified,
        artifact_size_bytes: rec.artifact_size_bytes.map(ByteSize::get),
        compile_mean_s: c_stats.map(|s| s.wall_time_s.mean),
        compile_stddev_s: c_stats.and_then(|s| s.wall_time_s.stddev),
        compile_median_s: c_stats.map(|s| s.wall_time_s.median),
        compile_peak_rss_bytes: c_stats.and_then(|s| s.peak_rss_bytes.map(|m| m.mean)),
        exec_mean_s: e_stats.map(|s| s.wall_time_s.mean),
        exec_stddev_s: e_stats.and_then(|s| s.wall_time_s.stddev),
        exec_median_s: e_stats.map(|s| s.wall_time_s.median),
        exec_min_s: e_stats.map(|s| s.wall_time_s.min),
        exec_max_s: e_stats.map(|s| s.wall_time_s.max),
        exec_user_s: e_stats.and_then(|s| s.user_time_s.map(|m| m.mean)),
        exec_system_s: e_stats.and_then(|s| s.system_time_s.map(|m| m.mean)),
        exec_peak_rss_bytes: e_stats.and_then(|s| s.peak_rss_bytes.map(|m| m.mean)),
        exec_cpu_cycles: e_stats.and_then(|s| s.cpu_cycles.map(|m| m.mean)),
        exec_instructions: e_stats.and_then(|s| s.instructions.map(|m| m.mean)),
        relative_exec_lang: rec.relative_exec_within_language.map(|r| r.ratio.get()),
        relative_exec_overall: rec.relative_exec_overall.map(|r| r.ratio.get()),
    }
}

/// Formats `mean ± stddev` (or `mean` when `stddev` is `None`) in human-readable duration units.
///
/// # Arguments
///
/// * `summary` - Wall-clock [`MetricSummary`] in seconds.
///
/// # Returns
///
/// Returns formatted duration summary text.
fn format_mean_stddev(summary: &MetricSummary) -> String {
    let mean_str = format_seconds_lossless(summary.mean);
    summary.stddev.map_or_else(
        || mean_str.clone(),
        |sd| format!("{mean_str} ± {}", format_seconds_lossless(sd)),
    )
}

/// Formats a non-negative `f64` duration in seconds via [`format_duration`].
///
/// # Arguments
///
/// * `seconds` - Duration value in seconds.
///
/// # Returns
///
/// Returns human-readable duration string (`ns`, `µs`, `ms`, `s`).
fn format_seconds_lossless(seconds: f64) -> String {
    format_duration(DurationSeconds::try_new(seconds).unwrap_or(DurationSeconds::ZERO))
}

/// Escapes Markdown table pipe characters (`|`) inside arbitrary labels or version strings.
///
/// # Arguments
///
/// * `text` - Raw cell text.
///
/// # Returns
///
/// Returns `text` with `|` replaced by `\|`.
fn escape_pipes(text: &str) -> String {
    text.replace('|', "\\|")
}
