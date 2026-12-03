//! Comprehensive unit tests for [`compiler_benchmarks::catalog`] and
//! [`compiler_benchmarks::config`] maintaining 100% doc, region, function, line, and branch coverage.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use compiler_benchmarks::catalog::{CompilerCatalog, ExtensionRegistry, ProbeOutcome};
use compiler_benchmarks::config::{
    ManifestDocument, SuiteManifestSection, TestManifestEntry, discover_benchmarks_dir, load_config,
};
use compiler_benchmarks::io::{FileSystem, InMemoryFileSystem};
use compiler_benchmarks::model::{CompilerSpec, StdoutMatcher, VersionProbeStrategy};
use compiler_benchmarks::platform::PlatformInfo;
use compiler_benchmarks::process::MockSystemProbe;
use compiler_benchmarks::toolchain::{CompanionLayout, MaintainedSourceSpec};
use compiler_benchmarks::types::{
    BinaryName, ChecksumPolicy, CompilerDisplayName, CompilerId, ExitStatusCode, GithubRepoSlug,
    LanguageId, NetworkPolicy, OptimizationProfile, ResolutionPolicy, SiblingDirName,
};
use compiler_benchmarks::{Error, Result};

/// Asserts `cond` without macro panic branches.
///
/// # Arguments
///
/// * `cond` - Boolean condition expected to hold.
/// * `msg` - Diagnostic failure message.
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] when `cond` is `false`.
fn check(cond: bool, msg: &str) -> Result<()> {
    if cond {
        Ok(())
    } else {
        Err(Error::ConfigValidation {
            message: msg.to_string(),
        })
    }
}

/// Verifies that the built-in catalog contains ONLY R, OCaml, and COBOL, and tests extension mapping.
#[test]
fn builtin_catalog_languages_and_extension_registry() -> Result<()> {
    let ext_reg = ExtensionRegistry::default();
    check(
        ext_reg.language_for_path(Path::new("fib.R")) == Some(LanguageId::r()),
        ".R -> r",
    )?;
    check(
        ext_reg.language_for_path(Path::new("fib.ml")) == Some(LanguageId::ocaml()),
        ".ml -> ocaml",
    )?;
    check(
        ext_reg.language_for_path(Path::new("fib.cob")) == Some(LanguageId::cobol()),
        ".cob -> cobol",
    )?;
    check(
        ext_reg.language_for_path(Path::new("README")).is_none(),
        "no extension -> None",
    )?;
    check(
        ext_reg
            .language_for_path(Path::new("fib.unknown"))
            .is_none(),
        "unknown extension -> None",
    )?;

    let mut custom_ext = ext_reg;
    custom_ext.register_extension(" .C ", LanguageId::try_new("c")?);
    custom_ext.register_extension(" . ", LanguageId::try_new("c")?);
    check(
        custom_ext.language_for_path(Path::new("main.c")) == Some(LanguageId::try_new("c")?),
        "registered .c",
    )?;
    check(
        custom_ext.known_language_by_name("OCaml") == Some(LanguageId::ocaml()),
        "known_language_by_name hit",
    )?;
    check(
        custom_ext.known_language_by_name("fortran").is_none(),
        "known_language_by_name miss",
    )?;

    let catalog = CompilerCatalog::default();
    let specs: Vec<_> = catalog.specs().collect();
    check(specs.len() == 15, "15 built-in compilers")?;

    let languages: BTreeSet<_> = specs.iter().map(|s| s.language.clone()).collect();
    let expected_langs: BTreeSet<_> = [LanguageId::r(), LanguageId::ocaml(), LanguageId::cobol()]
        .into_iter()
        .collect();
    check(
        languages == expected_langs,
        "built-in catalog strictly contains R, OCaml, and COBOL",
    )?;

    // Also test custom_bytecode_vm registration & profiles
    let mut custom_cat = CompilerCatalog::empty();
    let custom_vm = CompilerSpec::custom_bytecode_vm(
        CompilerId::try_new("my-ocaml-vm")?,
        CompilerDisplayName::try_new("My OCaml Bytecode")?,
        LanguageId::ocaml(),
        BinaryName::try_new("my-ocamlc")?,
        BinaryName::try_new("my-ocamlrun")?,
    );
    custom_cat.register(custom_vm);
    check(custom_cat.specs().count() == 1, "custom catalog size")?;

    for spec in specs {
        for profile in OptimizationProfile::ALL {
            let _ = spec.profile_config(profile);
        }
    }

    Ok(())
}

/// Tests [`CompilerCatalog::probe_all`] and [`CompilerCatalog::discover_installed`] across all failure & disambiguation branches.
#[test]
fn compiler_catalog_probing_and_rscript_disambiguation() -> Result<()> {
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");
    let catalog = CompilerCatalog::with_builtins();

    // Case 1: GNU R installed (`gnu-r` + `gnu-r-bytecode` match, `fastr` + `pqr` reject `Rscript` via version_match!)
    let mut probe = MockSystemProbe::new();
    probe.register_binary(
        "Rscript",
        PathBuf::from("/usr/bin/Rscript"),
        "R scripting front-end version 4.5.1 (2026-06-10)",
    );
    probe.register_binary(
        "ocamlopt",
        PathBuf::from("/usr/bin/ocamlopt"),
        "The OCaml native-code compiler, version 5.3.0",
    );
    // `ocamlc` found, but `ocamlrun` missing -> Missing VM runtime branch!
    probe.register_binary("ocamlc", PathBuf::from("/usr/bin/ocamlc"), "5.3.0");
    // `cobc` broken binary -> probe_version Err branch!
    probe.register_broken_binary("cobc", PathBuf::from("/usr/bin/cobc"), "exec format error");
    // `gcobol` empty version output -> DetectedVersion empty branch!
    probe.register_binary("gcobol", PathBuf::from("/usr/bin/gcobol"), "   \n  ");

    let reports = catalog.probe_all(&probe, &linux);
    check(reports.len() == 15, "15 reports")?;
    let installed = catalog.discover_installed(&probe, &linux);
    let installed_ids: Vec<_> = installed.iter().map(|c| c.spec.id.as_str()).collect();
    check(
        installed_ids == vec!["gnu-r", "gnu-r-bytecode", "ocamlopt"],
        "expected gnu-r, gnu-r-bytecode, ocamlopt installed",
    )?;

    // Case 2: `ocamlc` WITH `ocamlrun` installed + modern R 4.6 `Rscript (R)` banner!
    probe.register_binary(
        "Rscript",
        PathBuf::from("/usr/bin/Rscript"),
        "Rscript (R) version 4.6.2 (2026-10-29)",
    );
    probe.register_binary("ocamlrun", PathBuf::from("/usr/bin/ocamlrun"), "5.3.0");
    let installed_with_vm = catalog.discover_installed(&probe, &linux);
    check(
        installed_with_vm.len() == 4,
        "ocamlc and modern Rscript installed",
    )?;

    for rep in reports {
        if matches!(rep.outcome, ProbeOutcome::Missing { .. }) {
            check(rep.into_discovered().is_none(), "missing -> None")?;
        }
    }

    Ok(())
}

/// Tests test-centric and language-centric directory discovery plus duplicate conflict errors.
#[test]
fn directory_discovery_test_centric_and_language_centric() -> Result<()> {
    let fs = InMemoryFileSystem::new();
    let ext = ExtensionRegistry::with_builtins();

    // 1. Test-centric layout with hidden files, nested subdirs, input.txt, expected.txt, unknown ext, and empty test dir
    let root = PathBuf::from("/repo/benchmarks");
    fs.create_dir_all(&root.join(".git"))?;
    fs.create_dir_all(&root.join("empty_test"))?;
    fs.create_dir_all(&root.join("fibonacci").join("ignored_subdir"))?;
    fs.write_bytes(&root.join("top_ignored.txt"), b"ignore")?;
    fs.write_bytes(&root.join("fibonacci/.DS_Store"), b"ignore")?;
    fs.write_bytes(&root.join("fibonacci/notes.md"), b"ignore")?;
    fs.write_bytes(&root.join("fibonacci/main.R"), b"cat(55)\n")?;
    fs.write_bytes(&root.join("fibonacci/main.ml"), b"print_int 55\n")?;
    fs.write_bytes(&root.join("fibonacci/main.cob"), b"DISPLAY 55.\n")?;
    fs.write_bytes(&root.join("fibonacci/expected.txt"), b"55\n")?;
    fs.write_bytes(&root.join("fibonacci/input.txt"), b"10\n")?;

    // 2. Language-centric layout in the same or separate tree (`benchmarks/r/collatz.R`, `benchmarks/ocaml/collatz.ml`)
    fs.create_dir_all(&root.join("r/sub_ignored"))?;
    fs.write_bytes(&root.join("r/.hidden.R"), b"ignore")?;
    fs.write_bytes(&root.join("r/readme.txt"), b"ignore")?;
    fs.write_bytes(&root.join("r/wrong.ml"), b"wrong lang in r dir")?;
    fs.write_bytes(&root.join("r/collatz.R"), b"cat(19)\n")?;
    fs.write_bytes(&root.join("ocaml/collatz.ml"), b"print_int 19\n")?;

    let discovered = discover_benchmarks_dir(&fs, &root, &ext)?;
    check(discovered.len() == 2, "discovered fibonacci and collatz")?;
    let fib = discovered
        .get(&compiler_benchmarks::types::TestName::try_new("fibonacci")?)
        .ok_or_else(|| Error::ConfigValidation {
            message: "missing fibonacci".to_string(),
        })?;
    check(
        fib.sources.len() == 3 && fib.stdin_file.is_some(),
        "fib 3 langs + stdin",
    )?;
    check(
        fib.expectation.stdout == StdoutMatcher::NormalizedTrimmed("55\n".to_string()),
        "fib expected.txt loaded",
    )?;

    // Duplicate language source inside test-centric dir must fail with SuiteDiscovery
    fs.write_bytes(&root.join("fibonacci/duplicate.R"), b"cat(55)\n")?;
    check(
        discover_benchmarks_dir(&fs, &root, &ext).is_err(),
        "duplicate source conflict in test-centric dir",
    )?;

    // Error propagation checks on unreadable directories / expected.txt
    let empty_fs = InMemoryFileSystem::new();
    check(
        discover_benchmarks_dir(&empty_fs, Path::new("/missing"), &ext).is_err(),
        "missing bench_dir err",
    )?;

    Ok(())
}

/// Tests `load_config` manifest parsing, custom compilers, overrides, relative/absolute paths, and validation errors.
#[test]
fn load_config_manifest_merging_and_validation() -> Result<()> {
    let default_doc = ManifestDocument::default();
    let default_sec = SuiteManifestSection::default();
    let default_entry = TestManifestEntry::default();
    check(
        default_doc.suite.name == default_sec.name && default_entry.args.is_empty(),
        "manifest defaults",
    )?;

    let fs = InMemoryFileSystem::new();
    fs.write_bytes(Path::new("/proj/benchmarks/fib/main.R"), b"cat(55)\n")?;
    let toml_text = r#"
[suite]
name = "custom-suite"
benchmarks_dir = "benchmarks"
profile = "max-opt"
backend = "native"
warmup_runs = 1
min_runs = 5
max_runs = 8
min_time_seconds = 0.5
verification = "verify-output"
language_extensions = { "c" = "c" }

[[compilers]]
id = "nova-r"
name = "Nova R Compiler"
language = "r"
binaries = ["/opt/nova/bin/nova-r"]
version_args = ["--version"]
mode = { kind = "ahead_of_time", compile_template = ["{input}", "-o", "{output}"], run_template = [] }

[tests.fib]
args = ["10"]
stdin_file = "/abs/input.txt"
expected_exit_code = 0
expected_stdout = "55"
sources = { c = "extra/fib.c" }

[tests.explicit_only]
stdin_file = "rel_in.txt"
expectation = { exit_code = 2, stdout = { mode = "exact", value = "done\n" } }
sources = { ocaml = "/abs/explicit.ml" }
language_expectations = { ocaml = { exit_code = 2, stdout = { mode = "any" } } }
"#;
    fs.write_bytes(Path::new("/proj/bench.toml"), toml_text.as_bytes())?;

    let loaded = load_config(&fs, Path::new("/proj/bench.toml"))?;
    check(loaded.suite.name.as_str() == "custom-suite", "suite name")?;
    check(loaded.profile == OptimizationProfile::MaxOpt, "profile")?;
    check(
        loaded.suite.custom_compilers.len() == 1,
        "1 custom compiler",
    )?;
    check(loaded.suite.tests.len() == 2, "fib + explicit_only")?;
    check(
        loaded
            .extensions
            .language_for_path(Path::new("x.c"))
            .is_some(),
        "custom .c extension registered",
    )?;

    // Also test bare filename manifest path (`"bench.toml"`, parent == `""`) and absent benchmarks_dir
    fs.write_bytes(
        Path::new("bench.toml"),
        br#"[suite]
benchmarks_dir = "/nonexistent_bench_dir"
[tests.t1]
expected_exit_code = 0
[tests.t2]
args = ["1"]
"#,
    )?;
    let bare_loaded = load_config(&fs, Path::new("bench.toml"))?;
    check(
        bare_loaded
            .suite
            .tests
            .values()
            .next()
            .is_some_and(|t| t.expectation.exit_code == ExitStatusCode::SUCCESS),
        "bare bench.toml loaded",
    )?;

    // Validation error: max_runs < min_runs
    fs.write_bytes(
        Path::new("/proj/bad_runs.toml"),
        br"[suite]
min_runs = 10
max_runs = 3
",
    )?;
    check(
        load_config(&fs, Path::new("/proj/bad_runs.toml")).is_err(),
        "max_runs < min_runs err",
    )?;
    check(
        load_config(&fs, Path::new("/proj/missing.toml")).is_err(),
        "missing manifest err",
    )?;
    fs.write_bytes(Path::new("/proj/syntax_err.toml"), b"=bad")?;
    check(
        load_config(&fs, Path::new("/proj/syntax_err.toml")).is_err(),
        "invalid toml err",
    )?;

    Ok(())
}

/// Tests remaining error propagation paths in directory discovery (bad test names, unreadable subdirs/expected.txt, language-centric conflicts).
#[test]
fn directory_discovery_error_propagation_branches() -> Result<()> {
    let ext = ExtensionRegistry::with_builtins();

    // Language-centric duplicate conflict (e.g. `foo.cob` and `foo.cbl` in `benchmarks/cobol/`)
    let fs_dup = InMemoryFileSystem::new();
    fs_dup.write_bytes(Path::new("/b/cobol/dup.cob"), b"1")?;
    fs_dup.write_bytes(Path::new("/b/cobol/dup.cbl"), b"2")?;
    check(
        discover_benchmarks_dir(&fs_dup, Path::new("/b"), &ext).is_err(),
        "cob vs cbl stem conflict in cobol dir",
    )?;

    // Invalid slug directory name in test-centric layout (`"bad name"` has space)
    let fs_bad_dir = InMemoryFileSystem::new();
    fs_bad_dir.write_bytes(Path::new("/b/bad name/main.R"), b"1")?;
    check(
        discover_benchmarks_dir(&fs_bad_dir, Path::new("/b"), &ext).is_err(),
        "invalid test dir slug",
    )?;

    // Invalid slug stem in language-centric layout (`"bad name.R"`)
    let fs_bad_stem = InMemoryFileSystem::new();
    fs_bad_stem.write_bytes(Path::new("/b/r/bad name.R"), b"1")?;
    check(
        discover_benchmarks_dir(&fs_bad_stem, Path::new("/b"), &ext).is_err(),
        "invalid language-centric stem slug",
    )?;

    // Invalid UTF-8 in `expected.txt` inside test-centric dir
    let fs_bad_exp = InMemoryFileSystem::new();
    fs_bad_exp.write_bytes(Path::new("/b/fib/main.R"), b"1")?;
    fs_bad_exp.write_bytes(Path::new("/b/fib/expected.txt"), &[0xFF, 0xFE])?;
    check(
        discover_benchmarks_dir(&fs_bad_exp, Path::new("/b"), &ext).is_err(),
        "invalid utf8 in expected.txt",
    )?;

    // Propagate error from `load_config` when `discover_benchmarks_dir` fails
    fs_bad_exp.write_bytes(
        Path::new("/b/bench.toml"),
        br#"[suite]
benchmarks_dir = "/b"
"#,
    )?;
    check(
        load_config(&fs_bad_exp, Path::new("/b/bench.toml")).is_err(),
        "load_config propagates discovery err",
    )?;

    // Subdirectory `read_dir_entries` failure inside language-centric & test-centric scans
    let fs_lang_sub_err = InMemoryFileSystem::new();
    fs_lang_sub_err.write_bytes(Path::new("/b/r/fib.R"), b"1")?;
    fs_lang_sub_err.fail_after_operations(1, "subdir read failure");
    check(
        discover_benchmarks_dir(&fs_lang_sub_err, Path::new("/b"), &ext).is_err(),
        "lang-centric subdir read failure",
    )?;

    let fs_test_sub_err = InMemoryFileSystem::new();
    fs_test_sub_err.write_bytes(Path::new("/b/fib/main.R"), b"1")?;
    fs_test_sub_err.fail_after_operations(1, "subdir read failure");
    check(
        discover_benchmarks_dir(&fs_test_sub_err, Path::new("/b"), &ext).is_err(),
        "test-centric subdir read failure",
    )?;

    Ok(())
}

/// Tests manifest resolution policies (`sibling_root`, `cache_dir`, `resolution_policy`, `network_policy`, `checksum_policy`) and `Error::SourceCompilationForbidden`.
#[test]
fn manifest_resolution_policies_and_source_compilation_forbidden_guard() -> Result<()> {
    let fs = InMemoryFileSystem::new();
    fs.write_bytes(
        Path::new("/proj/res.toml"),
        br#"[suite]
benchmarks_dir = "/none"
profile = "debug"
sibling_root = "/custom/siblings"
cache_dir = "/custom/cache"
resolution_policy = "sibling-only"
network_policy = "offline"
checksum_policy = "require-sha256"

[[compilers]]
id = "my-rook"
name = "My Rook"
language = "r"
binaries = ["rook"]
version_args = ["--version"]
mode = { kind = "ahead_of_time", compile_template = ["build", "{input}", "-o", "{output}"], run_template = ["{program_args}"] }
version_strategy = "cli_banner_with_provenance_fallback"
source = { sibling_dir = "rook", github_repo = "SamuelMarks/rook", companion_layout = "standalone_binary" }

[tests.fib]
sources = { r = "/proj/fib.R" }
"#,
    )?;
    let loaded = load_config(&fs, Path::new("/proj/res.toml"))?;
    check(
        loaded.discovery.cache_dir == Some(PathBuf::from("/custom/cache"))
            && loaded.discovery.resolution_policy == ResolutionPolicy::SiblingOnly
            && loaded.discovery.network_policy == NetworkPolicy::OfflineCacheOnly
            && loaded.discovery.checksum_policy == ChecksumPolicy::RequireSha256
            && loaded
                .discovery
                .sibling_roots
                .contains(&PathBuf::from("/custom/siblings")),
        "loaded discovery fields match TOML",
    )?;
    check(
        loaded.suite.custom_compilers.first().is_some_and(|c| {
            c.version_strategy == VersionProbeStrategy::CliBannerWithProvenanceFallback
                && c.source.is_some()
        }),
        "custom compiler source & version_strategy parsed",
    )?;

    // CompilerSpec builders for source and version_strategy
    let spec = CompilerSpec::custom_interpreter(
        CompilerId::try_new("b")?,
        CompilerDisplayName::try_new("B")?,
        LanguageId::r(),
        BinaryName::try_new("b")?,
    )
    .with_maintained_source(MaintainedSourceSpec::new(
        SiblingDirName::try_new("rook")?,
        GithubRepoSlug::try_new("SamuelMarks/rook")?,
        CompanionLayout::StandaloneBinary,
    ))
    .with_version_strategy(VersionProbeStrategy::CliBannerWithProvenanceFallback);
    check(
        spec.source.is_some()
            && spec.version_strategy == VersionProbeStrategy::CliBannerWithProvenanceFallback,
        "CompilerSpec builders",
    )?;

    // Reject `suite.build_from_source = true`
    fs.write_bytes(
        Path::new("/proj/forbid_suite.toml"),
        br"[suite]
build_from_source = true
",
    )?;
    check(
        matches!(
            load_config(&fs, Path::new("/proj/forbid_suite.toml")),
            Err(Error::SourceCompilationForbidden { .. })
        ),
        "suite.build_from_source = true rejected",
    )?;

    // Reject `compilers.source` source-build / tarball fields
    for (idx, bad_source_line) in [
        r#"source = { sibling_dir = "rook", github_repo = "SamuelMarks/rook", build_from_source = true }"#,
        r#"source = { sibling_dir = "rook", github_repo = "SamuelMarks/rook", tarball_url = "https://example.com/src.tar.gz" }"#,
        r#"source = { sibling_dir = "rook", github_repo = "SamuelMarks/rook", zipball_url = "https://example.com/src.zip" }"#,
        r#"source = { sibling_dir = "rook", github_repo = "SamuelMarks/rook", build_command = ["cargo", "build"] }"#,
    ]
    .into_iter()
    .enumerate()
    {
        let p = PathBuf::from(format!("/proj/forbid_comp_{idx}.toml"));
        let doc_text = format!(
            "[suite]\nbenchmarks_dir = \"/none\"\n\n[[compilers]]\nid = \"bad-src\"\nname = \"Bad Src\"\nlanguage = \"r\"\nbinaries = [\"rook\"]\nversion_args = [\"--version\"]\nmode = {{ kind = \"direct_interpret\", run_template = [\"{{input}}\"] }}\n{bad_source_line}\n"
        );
        fs.write_bytes(&p, doc_text.as_bytes())?;
        check(
            matches!(load_config(&fs, &p), Err(Error::SourceCompilationForbidden { .. })),
            "source compilation fields rejected",
        )?;
    }

    Ok(())
}
