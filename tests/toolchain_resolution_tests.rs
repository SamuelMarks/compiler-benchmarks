//! Comprehensive unit and integration tests for [`compiler_benchmarks::toolchain`],
//! two-tier catalog resolution (`../<repo>` `WiP` -> `PATH` -> GitHub latest release),
//! and full 15-compiler R/OCaml/COBOL comparative benchmarking.

use std::path::{Path, PathBuf};

use compiler_benchmarks::catalog::{CompilerCatalog, ProbeOutcome};
use compiler_benchmarks::io::{FileSystem, InMemoryFileSystem, StdFileSystem};
use compiler_benchmarks::model::{
    BenchmarkSuite, BenchmarkTest, CompilerSpec, OutputExpectation, StdoutMatcher,
    VersionProbeStrategy,
};
use compiler_benchmarks::platform::{ArchKind, OsKind, PlatformInfo};
use compiler_benchmarks::process::{
    CommandOutput, CommandSpec, MockProcessRunner, MockSystemProbe, OsProcessRunner, ProcessRunner,
    TimedRunSample,
};
use compiler_benchmarks::report::render_compiler_inventory;
use compiler_benchmarks::runner::{BenchmarkHarness, RunConfig};
use compiler_benchmarks::toolchain::github::{
    CACHE_RECEIPT_SCHEMA_VERSION, GithubReleaseRequest, ReleaseStability, ToolchainCacheReceipt,
    resolve_github_latest_release,
};
use compiler_benchmarks::toolchain::http::{
    ArchiveExtractor, CurlReleaseHttpClient, EnvLookup, MapEnvLookup, MockArchiveExtractor,
    MockReleaseHttpClient, OsEnvLookup, ProcessArchiveExtractor, ReleaseHttpClient,
    validate_archive_entry_path,
};
use compiler_benchmarks::toolchain::sha256::{
    compute_sha256, parse_sha256_manifest, verify_file_sha256,
};
use compiler_benchmarks::toolchain::sibling::{
    SiblingProbeOutcome, inspect_single_sibling_repo, probe_sibling_wip,
};
use compiler_benchmarks::toolchain::{
    CompanionLayout, CompilerSourceOrigin, DiscoveryConfig, MaintainedSourceSpec, ResolverContext,
    resolve_companion_artifacts, resolve_maintained_toolchain, with_process_backed_resolver,
};
use compiler_benchmarks::types::{
    ArchiveFormat, BackendSelection, BinaryName, CacheRefreshPolicy, ChecksumPolicy, CommandArg,
    CompilerDisplayName, CompilerId, CompilerOriginKind, DownloadUrl, DurationSeconds,
    ExitStatusCode, GitWorktreeState, GithubRepoSlug, LanguageId, NetworkPolicy,
    OptimizationProfile, ReleaseAssetName, ReleaseTag, ReportFormat, ResolutionPolicy, RunCount,
    RunScope, SiblingDirName, SuiteName, TargetBuildProfilePreference, TestName,
    VerificationPolicy, WarmupCount,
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

/// Converts a `Result<T, String>` into `Result<T>`.
///
/// # Arguments
///
/// * `res` - Result carrying a human-readable `String` error.
///
/// # Returns
///
/// Returns `Ok(T)` when `res` is `Ok`.
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] wrapping the `String` message on `Err`.
fn lift<T>(res: std::result::Result<T, String>) -> Result<T> {
    res.map_err(|message| Error::ConfigValidation { message })
}

/// Constructs a sample [`MaintainedSourceSpec`] for testing.
///
/// # Arguments
///
/// * `dir` - Sibling directory name (e.g., `"rook"`).
/// * `slug` - GitHub `owner/repo` slug (e.g., `"SamuelMarks/rook"`).
/// * `layout` - Companion layout requirement.
///
/// # Returns
///
/// Returns a validated [`MaintainedSourceSpec`].
///
/// # Errors
///
/// Returns [`Error::InvalidIdentifier`] if `dir` or `slug` is malformed.
fn maintained_spec(dir: &str, slug: &str, layout: CompanionLayout) -> Result<MaintainedSourceSpec> {
    Ok(MaintainedSourceSpec::new(
        SiblingDirName::try_new(dir)?,
        GithubRepoSlug::try_new(slug)?,
        layout,
    ))
}

/// Registers all 15 built-in compilers across Tier-1 Sibling, Tier-2 GitHub, and System `PATH`.
///
/// # Arguments
///
/// * `fs` - Virtual filesystem to populate with sibling repos.
/// * `http` - Mock GitHub HTTP client to populate with `olang` release assets.
/// * `probe` - Mock system probe to populate with version banners and `PATH` binaries.
///
/// # Errors
///
/// Returns an [`Error`] if fixture setup fails.
fn populate_all_15_compilers(
    fs: &InMemoryFileSystem,
    http: &mut MockReleaseHttpClient<'_>,
    probe: &mut MockSystemProbe,
) -> Result<()> {
    fs.write_bytes(
        Path::new("/sib/rook/Cargo.toml"),
        b"[package]\nversion = \"0.1.0\"\n",
    )?;
    fs.write_bytes(Path::new("/sib/rook/target/release/rook"), b"rook_exe")?;
    fs.write_bytes(
        Path::new("/sib/coblang/Cargo.toml"),
        b"[package]\nversion = \"0.1.0\"\n",
    )?;
    fs.write_bytes(Path::new("/sib/coblang/target/release/coblang"), b"cob_exe")?;
    fs.write_bytes(
        Path::new("/sib/coblang/target/release/libcoblang_rt.a"),
        b"cob_rt",
    )?;

    let olang_slug = GithubRepoSlug::try_new("SamuelMarks/olang")?;
    http.register_text(
        olang_slug.latest_release_api_url(),
        r#"{"tag_name":"v0.1.0","assets":[{"name":"olang-v0.1.0-macos-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/olang/releases/download/v0.1.0/olang-v0.1.0-macos-aarch64-apple-darwin.tar.gz"}]}"#,
    );
    http.register_binary(
        DownloadUrl::try_new(
            "https://github.com/SamuelMarks/olang/releases/download/v0.1.0/olang-v0.1.0-macos-aarch64-apple-darwin.tar.gz",
        )?,
        b"olang_tar".to_vec(),
    );

    for (bin, path, ver) in [
        (
            "_sib_rook",
            "/sib/rook/target/release/rook",
            "unknown rook subcommand",
        ),
        (
            "_sib_cob",
            "/sib/coblang/target/release/coblang",
            "coblang 0.1.0",
        ),
        (
            "_gh_olang",
            "/cache/toolchains/SamuelMarks-olang/v0.1.0/aarch64-apple-darwin/olang-pkg/bin/olang",
            "olang 0.1.0",
        ),
        (
            "Rscript",
            "/usr/bin/Rscript",
            "R scripting front-end version 4.5.1",
        ),
        ("fastr", "/opt/graal/bin/fastr", "FastR version 24.1"),
        (
            "pqRscript",
            "/usr/local/bin/pqRscript",
            "pqR version 2.15.1",
        ),
        ("renjin", "/opt/renjin/bin/renjin", "Renjin R version 3.5"),
        ("ocamlopt.opt", "/usr/local/bin/ocamlopt.opt", "5.3.0"),
        ("ocamlc.opt", "/usr/local/bin/ocamlc.opt", "5.3.0"),
        ("ocamlrun", "/usr/local/bin/ocamlrun", "5.3.0"),
        ("cobc", "/usr/local/bin/cobc", "cobc (GnuCOBOL) 3.2.0"),
        ("gcobol", "/usr/local/bin/gcobol", "gcobol (GCC) 15.1.0"),
        ("cob2", "/opt/ibm/cobol/bin/cob2", "IBM COBOL 1.2.0"),
        ("cob", "/opt/microfocus/bin/cob", "Micro Focus COBOL 9.0"),
    ] {
        probe.register_binary(bin, PathBuf::from(path), ver);
    }
    Ok(())
}

/// Tests FIPS 180-4 SHA-256 test vectors, manifest parsing, and file digest verification.
#[test]
fn sha256_vectors_manifest_parsing_and_file_verification() -> Result<()> {
    let empty_digest = compute_sha256(b"");
    check(
        empty_digest.as_str() == "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "SHA-256 empty vector",
    )?;
    let abc_digest = compute_sha256(b"abc");
    check(
        abc_digest.as_str() == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "SHA-256 'abc' vector",
    )?;
    let two_block = compute_sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq");
    check(
        two_block.as_str() == "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        "SHA-256 448-bit two-block vector",
    )?;
    check(
        compute_sha256(&[b'a'; 130]).as_str().len() == 64,
        "SHA-256 multi-block digest length",
    )?;

    let target = ReleaseAssetName::try_new("rook-v0.1.0-aarch64-apple-darwin.tar.gz")?;
    let manifest_multi =
        format!("\n   \n# comment\n{empty_digest}  other.tar.gz\n{abc_digest} *./dist/{target}\n");
    check(
        parse_sha256_manifest(&manifest_multi, &target)? == Some(abc_digest.clone()),
        "parse_sha256_manifest subdir + binary prefix hit",
    )?;
    check(
        parse_sha256_manifest(&format!("{abc_digest}  {target}\n"), &target)?
            == Some(abc_digest.clone()),
        "parse_sha256_manifest bare filename hit",
    )?;
    check(
        parse_sha256_manifest(&format!("  {abc_digest}  \n"), &target)? == Some(abc_digest.clone()),
        "parse_sha256_manifest single-token sidecar",
    )?;
    check(
        parse_sha256_manifest(&format!("{empty_digest}  unrelated.zip\n"), &target)?.is_none(),
        "parse_sha256_manifest returns None when asset absent",
    )?;
    check(
        parse_sha256_manifest("not_hex", &target).is_err()
            && parse_sha256_manifest(&format!("not_hex  {target}"), &target).is_err(),
        "invalid hex rejected",
    )?;

    let fs = InMemoryFileSystem::new();
    let archive_path = Path::new("/tmp/rook.tar.gz");
    fs.write_bytes(archive_path, b"abc")?;
    verify_file_sha256(&fs, archive_path, &target, &abc_digest)?;
    check(
        matches!(
            verify_file_sha256(&fs, archive_path, &target, &empty_digest),
            Err(Error::ChecksumMismatch { .. })
        ),
        "verify_file_sha256 detects mismatch",
    )?;
    check(
        verify_file_sha256(&fs, Path::new("/missing.tar.gz"), &target, &abc_digest).is_err(),
        "verify_file_sha256 propagates missing file Io error",
    )?;
    Ok(())
}

/// Tests `EnvLookup` and `CurlReleaseHttpClient` across Unix/Windows, `GITHUB_TOKEN`/`GH_TOKEN`, HTTP status codes, and spawn errors.
#[test]
fn curl_http_client_and_env_lookup_branches() -> Result<()> {
    let _ = OsEnvLookup::new().get_env("CBENCH_NONEXISTENT_TEST_ENV_VAR_999");
    let map_env = MapEnvLookup::new().with_var("GH_TOKEN", "  ghs_tok  ");
    check(
        map_env.get_env("GH_TOKEN").is_some() && map_env.get_env("ABSENT").is_none(),
        "MapEnvLookup hit and miss",
    )?;

    let repo = GithubRepoSlug::try_new("SamuelMarks/rook")?;
    let api_url = repo.latest_release_api_url();
    let bin_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.1.0/rook.tar.gz",
    )?;
    let cid = CompilerId::try_new("rook")?;
    let runner = MockProcessRunner::new();
    let env_gh = MapEnvLookup::new().with_var("GITHUB_TOKEN", "tok123");
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let win = PlatformInfo::new(OsKind::Windows, ArchKind::X86_64);
    let curl_mac = CurlReleaseHttpClient::new(&runner, &env_gh, &mac);

    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "{\"tag_name\":\"v0.1.0\"}".to_string(),
        stderr: String::new(),
    }));
    check(
        curl_mac.get_text(&repo, &api_url)?.contains("v0.1.0"),
        "curl 200 OK",
    )?;

    for (stderr_msg, expect_404) in [("error: 404", true), ("error: 500", false)] {
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::new(22)),
            stdout: String::new(),
            stderr: stderr_msg.to_string(),
        }));
        let exp = if expect_404 { Some(404) } else { None };
        check(
            matches!(curl_mac.get_text(&repo, &api_url), Err(Error::GithubApi { status_code, .. }) if status_code == exp),
            "curl status mapping",
        )?;
    }

    runner.push_captured(Err(Error::ConfigValidation {
        message: "spawn err".to_string(),
    }));
    check(
        curl_mac.get_text(&repo, &api_url).is_err(),
        "get_text spawn err",
    )?;

    let env_blank = MapEnvLookup::new().with_var("GITHUB_TOKEN", "   ");
    let curl_win = CurlReleaseHttpClient::new(&runner, &env_blank, &win);
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: String::new(),
        stderr: String::new(),
    }));
    curl_win.download_to_path(&cid, &bin_url, Path::new("C:/tmp/rook.zip"))?;

    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::new(22)),
        stdout: String::new(),
        stderr: "failed".to_string(),
    }));
    check(
        curl_win
            .download_to_path(&cid, &bin_url, Path::new("C:/tmp/rook.zip"))
            .is_err(),
        "download HTTP err",
    )?;
    runner.push_captured(Err(Error::ConfigValidation {
        message: "spawn err".to_string(),
    }));
    check(
        curl_win
            .download_to_path(&cid, &bin_url, Path::new("C:/tmp/rook.zip"))
            .is_err(),
        "download spawn err",
    )?;

    let curl_gh_tok = CurlReleaseHttpClient::new(&runner, &map_env, &mac);
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "ok".to_string(),
        stderr: String::new(),
    }));
    check(
        curl_gh_tok.get_text(&repo, &api_url)? == "ok",
        "GH_TOKEN fallback",
    )?;
    Ok(())
}

/// Tests `MockReleaseHttpClient`, `validate_archive_entry_path`, and `MockArchiveExtractor`.
#[test]
fn mock_http_client_archive_entry_validation_and_mock_extractor() -> Result<()> {
    let repo = GithubRepoSlug::try_new("SamuelMarks/rook")?;
    let api_url = repo.latest_release_api_url();
    let bin_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.1.0/rook.tar.gz",
    )?;
    let cid = CompilerId::try_new("rook")?;
    let fs = InMemoryFileSystem::new();
    let mut mock_http = MockReleaseHttpClient::new(&fs);
    mock_http.register_text(api_url.clone(), "hello");
    mock_http.register_binary(bin_url.clone(), b"payload".to_vec());
    check(mock_http.get_text(&repo, &api_url)? == "hello", "mock text")?;
    mock_http.download_to_path(&cid, &bin_url, Path::new("/dl/a"))?;

    let other_url = DownloadUrl::try_new("https://github.com/SamuelMarks/rook/releases/latest")?;
    check(
        mock_http.get_text(&repo, &other_url).is_err()
            && mock_http
                .download_to_path(&cid, &other_url, Path::new("/dl/b"))
                .is_err(),
        "unregistered routes err",
    )?;
    mock_http.register_text_error(other_url.clone(), Some(403), "rate limited");
    mock_http.register_binary_error(other_url.clone(), "reset");
    check(
        mock_http.get_text(&repo, &other_url).is_err()
            && mock_http
                .download_to_path(&cid, &other_url, Path::new("/dl/b"))
                .is_err()
            && mock_http.request_count() == 6,
        "scripted errors + count",
    )?;

    let arc = Path::new("/tmp/a.tar.gz");
    for ok_entry in ["", "   ", "rook-v0.1.0/bin/rook", "dir/..hidden/f"] {
        validate_archive_entry_path(arc, ok_entry)?;
    }
    for bad_entry in [
        "/etc/passwd",
        r"\Windows\x",
        r"C:\evil.exe",
        "../up",
        "a/../../b",
    ] {
        check(
            validate_archive_entry_path(arc, bad_entry).is_err(),
            "unsafe entry",
        )?;
    }

    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    MockArchiveExtractor::new(&fs)
        .with_file("root_marker", b"1".to_vec())
        .with_file("nested/bin/rook", b"2".to_vec())
        .extract(arc, ArchiveFormat::TarGz, Path::new("/m_out"), &mac)?;
    check(
        MockArchiveExtractor::new(&fs)
            .with_error("corrupt")
            .extract(arc, ArchiveFormat::TarGz, Path::new("/m_err"), &mac)
            .is_err()
            && MockArchiveExtractor::new(&fs)
                .with_file("../bad", b"x".to_vec())
                .extract(arc, ArchiveFormat::TarGz, Path::new("/m_slip"), &mac)
                .is_err(),
        "MockArchiveExtractor error and traversal checks",
    )?;
    for fail_step in [0_usize, 1, 2] {
        let mfs = InMemoryFileSystem::new();
        mfs.fail_after_operations(fail_step, "injected mock extract io failure");
        check(
            MockArchiveExtractor::new(&mfs)
                .with_file("nested/bin/rook", b"2".to_vec())
                .extract(arc, ArchiveFormat::TarGz, Path::new("/m_io_err"), &mac)
                .is_err(),
            "MockArchiveExtractor propagates create_dir_all and write_bytes Io errors",
        )?;
    }
    Ok(())
}

/// Tests `ProcessArchiveExtractor` across OS command variants and failure paths.
#[test]
fn process_archive_extractor_mocked_os_and_error_paths() -> Result<()> {
    let arc = Path::new("/tmp/a.tar.gz");
    let fs = InMemoryFileSystem::new();
    let runner = MockProcessRunner::new();
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let win = PlatformInfo::new(OsKind::Windows, ArchKind::X86_64);
    let proc_ext = ProcessArchiveExtractor::new(&fs, &runner);

    for (plat, fmt) in [
        (&win, ArchiveFormat::Zip),
        (&mac, ArchiveFormat::TarGz),
        (&mac, ArchiveFormat::Zip),
    ] {
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: "pkg/\npkg/bin/rook\n".to_string(),
            stderr: String::new(),
        }));
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: String::new(),
            stderr: String::new(),
        }));
        proc_ext.extract(arc, fmt, Path::new("/unpacked"), plat)?;
    }

    runner.push_captured(Err(Error::ConfigValidation {
        message: "no tar".to_string(),
    }));
    check(
        proc_ext
            .extract(arc, ArchiveFormat::TarGz, Path::new("/u"), &mac)
            .is_err(),
        "list spawn",
    )?;

    for bad_list in [
        CommandOutput {
            exit_code: Some(ExitStatusCode::new(1)),
            stdout: String::new(),
            stderr: "corrupt".to_string(),
        },
        CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: "../escape\n".to_string(),
            stderr: String::new(),
        },
    ] {
        runner.push_captured(Ok(bad_list));
        check(
            proc_ext
                .extract(arc, ArchiveFormat::TarGz, Path::new("/u"), &mac)
                .is_err(),
            "list exit or slip",
        )?;
    }

    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "bin/rook\n".to_string(),
        stderr: String::new(),
    }));
    runner.push_captured(Err(Error::ConfigValidation {
        message: "unpack spawn".to_string(),
    }));
    check(
        proc_ext
            .extract(arc, ArchiveFormat::TarGz, Path::new("/u2"), &mac)
            .is_err(),
        "unpack spawn",
    )?;

    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "bin/rook\n".to_string(),
        stderr: String::new(),
    }));
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::new(2)),
        stdout: String::new(),
        stderr: "bad gzip".to_string(),
    }));
    check(
        proc_ext
            .extract(arc, ArchiveFormat::TarGz, Path::new("/u3"), &mac)
            .is_err(),
        "unpack exit",
    )?;

    let fail_fs = InMemoryFileSystem::new();
    fail_fs.fail_after_operations(0, "mkdir denied");
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "bin/rook\n".to_string(),
        stderr: String::new(),
    }));
    check(
        ProcessArchiveExtractor::new(&fail_fs, &runner)
            .extract(arc, ArchiveFormat::TarGz, Path::new("/u4"), &mac)
            .is_err(),
        "mkdir err",
    )?;
    Ok(())
}

/// Tests `ProcessArchiveExtractor` end-to-end against a real `.tar.gz` archive on disk.
#[test]
fn process_archive_extractor_real_tar_roundtrip() -> Result<()> {
    let std_fs = StdFileSystem::new();
    let os_runner = OsProcessRunner::new();
    let tmp = std_fs.create_temp_dir()?;
    let src_tree = tmp.path().join("src_pkg");
    std_fs.create_dir_all(&src_tree.join("bin"))?;
    std_fs.write_bytes(&src_tree.join("bin").join("rook"), b"#!/bin/sh\n")?;
    let real_tar = tmp.path().join("pkg.tar.gz");
    let create_tar = CommandSpec::new("tar".into()).with_args(vec![
        CommandArg::try_new("-czf")?,
        CommandArg::try_new(real_tar.to_string_lossy().as_ref())?,
        CommandArg::try_new("-C")?,
        CommandArg::try_new(src_tree.to_string_lossy().as_ref())?,
        CommandArg::try_new("bin")?,
    ]);
    check(
        os_runner.run_captured(&create_tar)?.exit_code == Some(ExitStatusCode::SUCCESS),
        "tar create ok",
    )?;
    let out_tree = tmp.path().join("out_pkg");
    ProcessArchiveExtractor::new(&std_fs, &os_runner).extract(
        &real_tar,
        ArchiveFormat::TarGz,
        &out_tree,
        &PlatformInfo::current(),
    )?;
    check(
        std_fs.exists(&out_tree.join("bin").join("rook")),
        "real tar extracted",
    )?;
    Ok(())
}

/// Tests Tier-1 sibling `WiP` Cargo metadata, `.git` loose refs, and build profile ordering.
#[test]
fn tier1_sibling_wip_cargo_and_git_provenance() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let custom_os = PlatformInfo::new(OsKind::Other("freebsd".to_string()), ArchKind::X86_64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();

    check(
        matches!(
            probe_sibling_wip(
                &rook_id,
                &rook_bins,
                &rook_src,
                &[],
                TargetBuildProfilePreference::ReleasePreferred,
                &fs,
                &mac,
            ),
            SiblingProbeOutcome::Missed { .. }
        ),
        "empty sibling_roots misses",
    )?;

    fs.write_bytes(Path::new("/r2/rook/Cargo.toml"), b"=invalid_toml")?;
    check(
        matches!(
            probe_sibling_wip(
                &rook_id,
                &rook_bins,
                &rook_src,
                &[PathBuf::from("/r1"), PathBuf::from("/r2")],
                TargetBuildProfilePreference::ReleasePreferred,
                &fs,
                &mac,
            ),
            SiblingProbeOutcome::Missed { .. }
        ),
        "missing/malformed Cargo.toml misses",
    )?;

    let fail_read_fs = InMemoryFileSystem::new();
    fail_read_fs.write_bytes(
        Path::new("/r/rook/Cargo.toml"),
        b"[package]\nversion = \"0.1.0\"\n",
    )?;
    fail_read_fs.fail_next_operation("io read err");
    check(
        inspect_single_sibling_repo(
            &rook_id,
            &rook_bins,
            &rook_src,
            Path::new("/r/rook"),
            TargetBuildProfilePreference::ReleasePreferred,
            &fail_read_fs,
            &mac,
        )
        .is_err(),
        "unreadable Cargo.toml error",
    )?;

    fs.write_bytes(
        Path::new("/r_nopkg/rook/Cargo.toml"),
        b"[profile.release]\nopt-level = 3\n",
    )?;
    check(
        inspect_single_sibling_repo(
            &rook_id,
            &rook_bins,
            &rook_src,
            Path::new("/r_nopkg/rook"),
            TargetBuildProfilePreference::ReleasePreferred,
            &fs,
            &mac,
        )
        .is_err(),
        "Cargo.toml without [package] or [workspace] rejected",
    )?;

    fs.write_bytes(
        Path::new("/r3/rook/Cargo.toml"),
        b"[workspace]\nmembers = []\n",
    )?;
    fs.create_dir_all(Path::new("/r3/rook/target/release/rook"))?;
    check(
        inspect_single_sibling_repo(
            &rook_id,
            &rook_bins,
            &rook_src,
            Path::new("/r3/rook"),
            TargetBuildProfilePreference::ReleasePreferred,
            &fs,
            &custom_os,
        )
        .is_err(),
        "dir named like binary skipped",
    )?;
    Ok(())
}

/// Tests Tier-1 sibling `WiP` untagged provenance without `.git`, loose refs, and `<triple>/release` build ordering.
#[test]
fn tier1_sibling_wip_loose_ref_and_profile_order() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let custom_os = PlatformInfo::new(OsKind::Other("freebsd".to_string()), ArchKind::X86_64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();
    fs.write_bytes(
        Path::new("/r3/rook/Cargo.toml"),
        b"[workspace]\nmembers = []\n",
    )?;

    fs.write_bytes(Path::new("/r3/rook/target/debug/rook"), b"bin")?;
    let hit_no_git = inspect_single_sibling_repo(
        &rook_id,
        &rook_bins,
        &rook_src,
        Path::new("/r3/rook"),
        TargetBuildProfilePreference::DebugPreferred,
        &fs,
        &custom_os,
    )?;
    check(
        hit_no_git
            .provenance_version
            .as_str()
            .contains("0.0.0-wip (untagged")
            && hit_no_git.origin.kind() == CompilerOriginKind::SiblingWip
            && hit_no_git.origin.summary_label().contains("untagged"),
        "UntaggedWip without .git",
    )?;

    fs.write_bytes(
        Path::new("/r4/rook/Cargo.toml"),
        b"[workspace.package]\nversion = \"0.2.1\"\n",
    )?;
    fs.write_bytes(Path::new("/r4/rook/.git/HEAD"), b"ref: refs/heads/master\n")?;
    fs.write_bytes(
        Path::new("/r4/rook/.git/refs/heads/master"),
        b"abcdef0123456789abcdef0123456789abcdef01\n",
    )?;
    fs.write_bytes(
        Path::new("/r4/rook/target/aarch64-apple-darwin/release/rook"),
        b"bin",
    )?;
    let SiblingProbeOutcome::Found(hit_loose) = probe_sibling_wip(
        &rook_id,
        &rook_bins,
        &rook_src,
        &[PathBuf::from("/r1"), PathBuf::from("/r4")],
        TargetBuildProfilePreference::ReleasePreferred,
        &fs,
        &mac,
    ) else {
        return Err(Error::ConfigValidation {
            message: "expected Found(hit_loose)".to_string(),
        });
    };
    check(
        hit_loose
            .provenance_version
            .as_str()
            .contains("0.2.1-wip+abcdef0")
            && matches!(
                &hit_loose.origin,
                CompilerSourceOrigin::SiblingWip {
                    worktree_state: GitWorktreeState::UntaggedWip,
                    ..
                }
            ),
        "loose ref + triple/release hit",
    )?;
    Ok(())
}

/// Tests Tier-1 `.git` worktree files, `packed-refs` (annotated & lightweight tags), and unusual `.git` states.
#[test]
fn tier1_sibling_git_tags_and_edge_cases() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();

    fs.write_bytes(
        Path::new("/r5/rook/Cargo.toml"),
        b"[package]\nversion = \"0.3.0\"\n",
    )?;
    fs.write_bytes(Path::new("/r5/rook/.git"), b"gitdir: ./../wt/rook\n")?;
    fs.write_bytes(
        Path::new("/r5/wt/rook/HEAD"),
        b"11223344556677889900aabbccddeeff00112233\n",
    )?;
    fs.write_bytes(
        Path::new("/r5/wt/rook/refs/tags/v0.3.0"),
        b"11223344556677889900aabbccddeeff00112233\n",
    )?;
    fs.write_bytes(Path::new("/r5/rook/target/release/rook"), b"bin")?;
    let hit_tagged = inspect_single_sibling_repo(
        &rook_id,
        &rook_bins,
        &rook_src,
        Path::new("/r5/rook"),
        TargetBuildProfilePreference::ReleasePreferred,
        &fs,
        &mac,
    )?;
    check(
        hit_tagged
            .provenance_version
            .as_str()
            .contains("v0.3.0 (1122334")
            && hit_tagged.origin.summary_label().contains("v0.3.0"),
        "relative gitdir + loose tag",
    )?;

    fs.write_bytes(
        Path::new("/r6/rook/Cargo.toml"),
        b"[package]\nversion = \"0.4.0\"\n",
    )?;
    fs.write_bytes(Path::new("/r6/rook/.git"), b"gitdir: /abs_git\n")?;
    fs.write_bytes(Path::new("/abs_git/HEAD"), b"ref: refs/heads/main\n")?;
    fs.write_bytes(Path::new("/abs_git/refs/heads/main"), b"   \n")?;
    fs.write_bytes(
        Path::new("/abs_git/packed-refs"),
        b"# packed\n\naabbccdd00112233445566778899aabbccddeeff refs/heads/main\n9999999999999999999999999999999999999999 refs/tags/v0.3.9\n^deadbeefdeadbeefdeadbeefdeadbeefdeadbeef\nffffffffffffffffffffffffffffffffffffffff refs/tags/v0.4.0\n^aabbccdd00112233445566778899aabbccddeeff\n",
    )?;
    fs.write_bytes(Path::new("/r6/rook/target/release/rook"), b"bin")?;
    check(
        inspect_single_sibling_repo(
            &rook_id,
            &rook_bins,
            &rook_src,
            Path::new("/r6/rook"),
            TargetBuildProfilePreference::ReleasePreferred,
            &fs,
            &mac,
        )?
        .provenance_version
        .as_str()
        .contains("v0.4.0"),
        "packed-refs annotated peeled tag",
    )?;

    fs.write_bytes(
        Path::new("/abs_git/packed-refs"),
        b"aabbccdd00112233445566778899aabbccddeeff refs/heads/main\naabbccdd00112233445566778899aabbccddeeff refs/tags/v0.4.1\n",
    )?;
    check(
        inspect_single_sibling_repo(
            &rook_id,
            &rook_bins,
            &rook_src,
            Path::new("/r6/rook"),
            TargetBuildProfilePreference::ReleasePreferred,
            &fs,
            &mac,
        )?
        .provenance_version
        .as_str()
        .contains("v0.4.1"),
        "packed-refs lightweight tag",
    )?;
    Ok(())
}

/// Tests graceful untagged fallback on unusual `.git` worktree states.
#[test]
fn tier1_sibling_git_unusual_worktree_fallbacks() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();

    for (idx, (git_txt, head_opt)) in [
        ("not_gitdir_file", None),
        ("gitdir: /g_no_head", None),
        ("gitdir: /g_bad_ref", Some("ref: refs/heads/missing")),
        ("gitdir: /g_bad_sha", Some("not_hex_at_all")),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = PathBuf::from(format!("/edge_{idx}/rook"));
        fs.write_bytes(&dir.join("Cargo.toml"), b"[package]\nversion = \"0.1.0\"\n")?;
        fs.write_bytes(&dir.join(".git"), git_txt.as_bytes())?;
        if let Some(hb) = head_opt
            && let Some(gd) = git_txt.strip_prefix("gitdir: ")
        {
            fs.write_bytes(&Path::new(gd).join("HEAD"), hb.as_bytes())?;
        }
        fs.write_bytes(&dir.join("target/release/rook"), b"bin")?;
        check(
            inspect_single_sibling_repo(
                &rook_id,
                &rook_bins,
                &rook_src,
                &dir,
                TargetBuildProfilePreference::ReleasePreferred,
                &fs,
                &mac,
            )?
            .provenance_version
            .as_str()
            .contains("untagged"),
            "graceful fallback on unusual .git state",
        )?;
    }
    Ok(())
}

/// Tests `CoblangRuntimeLib` and `OlangToolchainTree` companion runtime and `stdlib` checks.
#[test]
fn tier1_sibling_coblang_and_olang_companion_layouts() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let win = PlatformInfo::new(OsKind::Windows, ArchKind::X86_64);
    let fs = InMemoryFileSystem::new();

    let cob_id = CompilerId::try_new("coblang")?;
    let cob_bins = [BinaryName::try_new("coblang")?];
    let cob_src = maintained_spec(
        "coblang",
        "SamuelMarks/coblang",
        CompanionLayout::CoblangRuntimeLib,
    )?;
    fs.write_bytes(
        Path::new("/sib/coblang/Cargo.toml"),
        b"[package]\nversion = \"0.1.0\"\n",
    )?;
    fs.write_bytes(Path::new("/sib/coblang/target/release/coblang"), b"bin")?;
    check(
        inspect_single_sibling_repo(
            &cob_id,
            &cob_bins,
            &cob_src,
            Path::new("/sib/coblang"),
            TargetBuildProfilePreference::ReleasePreferred,
            &fs,
            &mac,
        )
        .is_err(),
        "coblang missing runtime errs",
    )?;
    fs.write_bytes(Path::new("/sib/coblang/lib/coblang_rt.dll"), b"dll")?;
    let (cob_args, cob_env) = lift(resolve_companion_artifacts(
        &cob_id,
        CompanionLayout::CoblangRuntimeLib,
        Path::new("/"),
        Path::new("/sib/coblang"),
        &fs,
        &win,
    ))?;
    check(
        cob_args.len() == 2 && cob_env.len() == 2,
        "coblang win companion",
    )?;

    let ol_id = CompilerId::try_new("olang")?;
    let ol_bins = [BinaryName::try_new("olang")?];
    let ol_src = maintained_spec(
        "olang",
        "SamuelMarks/olang",
        CompanionLayout::OlangToolchainTree,
    )?;
    fs.write_bytes(
        Path::new("/sib/olang/Cargo.toml"),
        b"[package]\nversion = \"0.1.0\"\n",
    )?;
    fs.write_bytes(Path::new("/sib/olang/target/release/olang"), b"bin")?;
    check(
        resolve_companion_artifacts(
            &ol_id,
            CompanionLayout::OlangToolchainTree,
            Path::new("/"),
            Path::new("/sib/olang"),
            &fs,
            &mac,
        )
        .is_err(),
        "olang missing rt errs",
    )?;
    fs.write_bytes(Path::new("/sib/olang/target/release/libolang_rt.a"), b"ar")?;
    check(
        inspect_single_sibling_repo(
            &ol_id,
            &ol_bins,
            &ol_src,
            Path::new("/sib/olang"),
            TargetBuildProfilePreference::ReleasePreferred,
            &fs,
            &mac,
        )
        .is_err(),
        "olang missing stdlib errs",
    )?;
    fs.write_bytes(Path::new("/sib/olang/share/olang/stdlib/stdlib.ml"), b"x")?;
    check(
        inspect_single_sibling_repo(
            &ol_id,
            &ol_bins,
            &ol_src,
            Path::new("/sib/olang"),
            TargetBuildProfilePreference::ReleasePreferred,
            &fs,
            &mac,
        )
        .is_ok(),
        "olang companion ok",
    )?;
    Ok(())
}

/// Tests Tier-2 GitHub Release unsupported platform, offline cache miss, and HTTP/JSON/asset error branches.
#[test]
fn tier2_github_release_http_errors_and_offline_mode() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let custom_os = PlatformInfo::new(OsKind::Other("plan9".to_string()), ArchKind::X86_64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let api_url = rook_src.github_repo.latest_release_api_url();
    let fs = InMemoryFileSystem::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    let extractor = MockArchiveExtractor::new(&fs).with_file("bin/rook", b"bin");

    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                compiler_id: &rook_id,
                binaries: &rook_bins,
                source: &rook_src,
                cache_root: Path::new("/cache"),
                network_policy: NetworkPolicy::AllowNetwork,
                cache_refresh: CacheRefreshPolicy::UseCached,
                checksum_policy: ChecksumPolicy::VerifyWhenPublished,
                fs: &fs,
                http: &http,
                extractor: &extractor,
                platform: &custom_os,
            }),
            Err(Error::ReleaseAssetNotFound { .. })
        ),
        "unsupported platform fails cleanly",
    )?;

    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                compiler_id: &rook_id,
                binaries: &rook_bins,
                source: &rook_src,
                cache_root: Path::new("/cache"),
                network_policy: NetworkPolicy::OfflineCacheOnly,
                cache_refresh: CacheRefreshPolicy::UseCached,
                checksum_policy: ChecksumPolicy::VerifyWhenPublished,
                fs: &fs,
                http: &http,
                extractor: &extractor,
                platform: &mac,
            }),
            Err(Error::ToolchainCache { .. })
        ) && http.request_count() == 0,
        "offline cache miss makes 0 HTTP calls",
    )?;

    http.register_text_error(api_url, Some(404), "Not Found");
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                compiler_id: &rook_id,
                binaries: &rook_bins,
                source: &rook_src,
                cache_root: Path::new("/cache"),
                network_policy: NetworkPolicy::AllowNetwork,
                cache_refresh: CacheRefreshPolicy::UseCached,
                checksum_policy: ChecksumPolicy::VerifyWhenPublished,
                fs: &fs,
                http: &http,
                extractor: &extractor,
                platform: &mac,
            }),
            Err(Error::NoTaggedReleaseFound { .. })
        ),
        "404 -> NoTaggedReleaseFound",
    )?;
    Ok(())
}

/// Tests Tier-2 GitHub Release HTTP 502, malformed JSON, and missing target asset diagnostics.
#[test]
fn tier2_github_release_502_json_and_missing_asset_errors() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let api_url = rook_src.github_repo.latest_release_api_url();
    let fs = InMemoryFileSystem::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    let extractor = MockArchiveExtractor::new(&fs).with_file("bin/rook", b"bin");

    http.register_text_error(api_url.clone(), Some(502), "Bad Gateway");
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                compiler_id: &rook_id,
                binaries: &rook_bins,
                source: &rook_src,
                cache_root: Path::new("/cache"),
                network_policy: NetworkPolicy::AllowNetwork,
                cache_refresh: CacheRefreshPolicy::UseCached,
                checksum_policy: ChecksumPolicy::VerifyWhenPublished,
                fs: &fs,
                http: &http,
                extractor: &extractor,
                platform: &mac,
            }),
            Err(Error::GithubApi { .. })
        ),
        "502 -> GithubApi",
    )?;

    http.register_text(api_url.clone(), "{corrupt_json");
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                compiler_id: &rook_id,
                binaries: &rook_bins,
                source: &rook_src,
                cache_root: Path::new("/cache"),
                network_policy: NetworkPolicy::AllowNetwork,
                cache_refresh: CacheRefreshPolicy::UseCached,
                checksum_policy: ChecksumPolicy::VerifyWhenPublished,
                fs: &fs,
                http: &http,
                extractor: &extractor,
                platform: &mac,
            }),
            Err(Error::Json(_))
        ),
        "bad json -> Error::Json",
    )?;

    http.register_text(
        api_url,
        r#"{"tag_name":"v0.2.0","assets":[{"name":"rook-v0.2.0-x86_64-pc-windows-msvc.zip","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.2.0/a.zip"}]}"#,
    );
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                compiler_id: &rook_id,
                binaries: &rook_bins,
                source: &rook_src,
                cache_root: Path::new("/cache"),
                network_policy: NetworkPolicy::AllowNetwork,
                cache_refresh: CacheRefreshPolicy::UseCached,
                checksum_policy: ChecksumPolicy::VerifyWhenPublished,
                fs: &fs,
                http: &http,
                extractor: &extractor,
                platform: &mac,
            }),
            Err(Error::ReleaseAssetNotFound { .. })
        ),
        "no matching darwin asset",
    )?;
    Ok(())
}

/// Tests Tier-2 SHA-256 checksum policies (`SkipChecksum`, `VerifyWhenPublished`, `RequireSha256`) and cache reuse/refresh.
#[test]
fn tier2_github_release_checksum_policies_and_cache_hits() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let api_url = rook_src.github_repo.latest_release_api_url();
    let fs = InMemoryFileSystem::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    let extractor = MockArchiveExtractor::new(&fs)
        .with_file("rook-v0.2.0-aarch64-apple-darwin/bin/rook", b"bin");

    let tar_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz",
    )?;
    let archive_bytes = b"simulated_rook_tarball_payload".to_vec();
    let expected_sha = compute_sha256(&archive_bytes);
    http.register_binary(tar_url, archive_bytes);

    http.register_text(
        api_url.clone(),
        r#"{"tag_name":"v0.2.0","assets":[{"name":"rook-v0.2.0-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz"}]}"#,
    );
    for (root, cs, expect_ok) in [
        ("/cache", ChecksumPolicy::RequireSha256, false),
        ("/c_skip", ChecksumPolicy::SkipChecksum, true),
        ("/c_opt", ChecksumPolicy::VerifyWhenPublished, true),
    ] {
        let res = resolve_github_latest_release(&GithubReleaseRequest {
            compiler_id: &rook_id,
            binaries: &rook_bins,
            source: &rook_src,
            cache_root: Path::new(root),
            network_policy: NetworkPolicy::AllowNetwork,
            cache_refresh: CacheRefreshPolicy::UseCached,
            checksum_policy: cs,
            fs: &fs,
            http: &http,
            extractor: &extractor,
            platform: &mac,
        });
        check(res.is_ok() == expect_ok, "no-sidecar checksum policy")?;
    }

    // SHA256SUMS.txt missing our asset: RequireSha256 errs, VerifyWhenPublished succeeds
    let sums_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.2.0/SHA256SUMS.txt",
    )?;
    http.register_text(
        api_url,
        r#"{"tag_name":"v0.2.0","assets":[
            {"name":"rook-v0.2.0-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz"},
            {"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.2.0/SHA256SUMS.txt"}
        ]}"#,
    );
    http.register_text(sums_url, format!("{expected_sha}  other.tar.gz\n"));
    for (root, cs, expect_ok) in [
        ("/cache", ChecksumPolicy::RequireSha256, false),
        ("/c_unlisted", ChecksumPolicy::VerifyWhenPublished, true),
    ] {
        let res = resolve_github_latest_release(&GithubReleaseRequest {
            compiler_id: &rook_id,
            binaries: &rook_bins,
            source: &rook_src,
            cache_root: Path::new(root),
            network_policy: NetworkPolicy::AllowNetwork,
            cache_refresh: CacheRefreshPolicy::UseCached,
            checksum_policy: cs,
            fs: &fs,
            http: &http,
            extractor: &extractor,
            platform: &mac,
        });
        check(res.is_ok() == expect_ok, "unlisted SHA256SUMS.txt policy")?;
    }
    Ok(())
}

/// Tests Tier-2 `.sha256` sidecar verification, `UseCached` fast path, and `ForceRefresh` reuse.
#[test]
fn tier2_github_release_sidecar_and_cache_reuse() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let api_url = rook_src.github_repo.latest_release_api_url();
    let fs = InMemoryFileSystem::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    let extractor = MockArchiveExtractor::new(&fs)
        .with_file("rook-v0.2.0-aarch64-apple-darwin/bin/rook", b"bin");
    let tar_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz",
    )?;
    let archive_bytes = b"simulated_rook_tarball_payload".to_vec();
    let expected_sha = compute_sha256(&archive_bytes);
    http.register_binary(tar_url, archive_bytes);

    // Sidecar `.sha256` mismatch -> ChecksumMismatch, then valid -> UseCached + ForceRefresh reuse
    let sidecar_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz.sha256",
    )?;
    http.register_text(
        api_url,
        r#"{"tag_name":"v0.2.0","assets":[
            {"name":"rook-v0.2.0-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz"},
            {"name":"rook-v0.2.0-aarch64-apple-darwin.tar.gz.sha256","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz.sha256"}
        ]}"#,
    );
    http.register_text(sidecar_url.clone(), format!("{}\n", "0".repeat(64)));
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                compiler_id: &rook_id,
                binaries: &rook_bins,
                source: &rook_src,
                cache_root: Path::new("/cache"),
                network_policy: NetworkPolicy::AllowNetwork,
                cache_refresh: CacheRefreshPolicy::UseCached,
                checksum_policy: ChecksumPolicy::RequireSha256,
                fs: &fs,
                http: &http,
                extractor: &extractor,
                platform: &mac,
            }),
            Err(Error::ChecksumMismatch { .. })
        ),
        "ChecksumMismatch caught",
    )?;

    http.register_text(sidecar_url, format!("{expected_sha}\n"));
    let req_ok = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &rook_src,
        cache_root: Path::new("/cache"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::UseCached,
        checksum_policy: ChecksumPolicy::RequireSha256,
        fs: &fs,
        http: &http,
        extractor: &extractor,
        platform: &mac,
    };
    let installed = resolve_github_latest_release(&req_ok)?;
    let n_reqs = http.request_count();
    check(
        resolve_github_latest_release(&req_ok)? == installed && http.request_count() == n_reqs,
        "UseCached hits receipt with 0 HTTP calls",
    )?;
    check(
        resolve_github_latest_release(&GithubReleaseRequest {
            network_policy: NetworkPolicy::OfflineCacheOnly,
            cache_refresh: CacheRefreshPolicy::ForceRefresh,
            ..req_ok
        })? == installed,
        "OfflineCacheOnly with ForceRefresh uses cache",
    )?;
    check(
        resolve_github_latest_release(&GithubReleaseRequest {
            cache_refresh: CacheRefreshPolicy::ForceRefresh,
            ..req_ok
        })? == installed
            && http.request_count() == n_reqs + 1,
        "ForceRefresh reuses existing tag slot",
    )?;
    Ok(())
}

/// Tests Tier-2 corrupt/stale `.cbench-toolchain.json` receipts and unpacked directory layouts.
#[test]
fn tier2_github_cache_receipt_validation_and_archive_layouts() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    http.register_text(
        rook_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v0.2.0","assets":[{"name":"rook-v0.2.0-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz"}]}"#,
    );
    http.register_binary(
        DownloadUrl::try_new(
            "https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz",
        )?,
        b"tar".to_vec(),
    );

    let ext_direct = MockArchiveExtractor::new(&fs).with_file("bin/rook", b"bin");
    let req = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &rook_src,
        cache_root: Path::new("/cache"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::UseCached,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        http: &http,
        extractor: &ext_direct,
        platform: &mac,
    };

    let latest_ptr =
        Path::new("/cache/toolchains/SamuelMarks-rook/latest-aarch64-apple-darwin.json");
    let stale = ToolchainCacheReceipt {
        schema_version: CACHE_RECEIPT_SCHEMA_VERSION + 1,
        compiler_id: rook_id.clone(),
        repo: rook_src.github_repo.clone(),
        tag: ReleaseTag::try_new("v0.2.0")?,
        target_triple: "aarch64-apple-darwin".to_string(),
        asset_name: ReleaseAssetName::try_new("rook-v0.2.0-aarch64-apple-darwin.tar.gz")?,
        sha256: None,
        install_root: PathBuf::from("/cache/stale"),
        executable_rel_path: PathBuf::from("rook"),
        runtime_lib_rel_dir: None,
        stability: ReleaseStability::Stable,
    };
    fs.write_bytes(latest_ptr, &serde_json::to_vec(&stale)?)?;
    check(
        resolve_github_latest_release(&req)?
            .executable
            .ends_with("bin/rook"),
        "stale receipt refreshed & direct bin/ unpacked",
    )?;

    fs.write_bytes(latest_ptr, b"{not_json")?;
    check(
        matches!(
            resolve_github_latest_release(&req),
            Err(Error::ToolchainCache { .. })
        ),
        "corrupt",
    )?;

    let fail_fs = InMemoryFileSystem::new();
    fail_fs.write_bytes(latest_ptr, b"{}")?;
    fail_fs.fail_next_operation("io err");
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                fs: &fail_fs,
                ..req
            }),
            Err(Error::ToolchainCache { .. })
        ),
        "unreadable receipt",
    )?;
    Ok(())
}

/// Tests Tier-2 unpacked archive layouts (`multi-subdir`, missing binary, and stale/missing companion runtime).
#[test]
fn tier2_github_archive_layouts_and_companion_checks() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    http.register_text(
        rook_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v0.2.0","assets":[{"name":"rook-v0.2.0-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz"}]}"#,
    );
    http.register_binary(
        DownloadUrl::try_new(
            "https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz",
        )?,
        b"tar".to_vec(),
    );
    let ext_direct = MockArchiveExtractor::new(&fs).with_file("bin/rook", b"bin");
    let req = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &rook_src,
        cache_root: Path::new("/cache"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::UseCached,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        http: &http,
        extractor: &ext_direct,
        platform: &mac,
    };

    let multi_ext = MockArchiveExtractor::new(&fs)
        .with_file("dir_a/x", b"a")
        .with_file("dir_b/y", b"b")
        .with_file("rook", b"bin");
    check(
        resolve_github_latest_release(&GithubReleaseRequest {
            cache_root: Path::new("/c_multi"),
            extractor: &multi_ext,
            ..req
        })?
        .executable
        .ends_with("rook"),
        "multi-subdir root binary layout",
    )?;

    let empty_ext = MockArchiveExtractor::new(&fs).with_file("README.md", b"docs");
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                cache_root: Path::new("/c_nobin"),
                extractor: &empty_ext,
                ..req
            }),
            Err(Error::ArchiveExtraction { .. })
        ),
        "archive missing binary errs",
    )?;
    Ok(())
}

/// Tests Tier-2 stale companion runtime cache invalidation and missing runtime library in archive.
#[test]
fn tier2_github_companion_runtime_validation() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let cob_id = CompilerId::try_new("coblang")?;
    let cob_bins = [BinaryName::try_new("coblang")?];
    let cob_src = maintained_spec(
        "coblang",
        "SamuelMarks/coblang",
        CompanionLayout::CoblangRuntimeLib,
    )?;
    let fs = InMemoryFileSystem::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    http.register_text(
        cob_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v0.1.0","assets":[{"name":"coblang-v0.1.0-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/coblang/releases/download/v0.1.0/coblang-v0.1.0-aarch64-apple-darwin.tar.gz"}]}"#,
    );
    http.register_binary(
        DownloadUrl::try_new(
            "https://github.com/SamuelMarks/coblang/releases/download/v0.1.0/coblang-v0.1.0-aarch64-apple-darwin.tar.gz",
        )?,
        b"cobtar".to_vec(),
    );
    fs.write_bytes(Path::new("/c_cob/slot/bin/coblang"), b"bin")?;
    let cob_stale = ToolchainCacheReceipt {
        schema_version: CACHE_RECEIPT_SCHEMA_VERSION,
        compiler_id: cob_id.clone(),
        repo: cob_src.github_repo.clone(),
        tag: ReleaseTag::try_new("v0.1.0")?,
        target_triple: "aarch64-apple-darwin".to_string(),
        asset_name: ReleaseAssetName::try_new("coblang-v0.1.0-aarch64-apple-darwin.tar.gz")?,
        sha256: None,
        install_root: PathBuf::from("/c_cob/slot"),
        executable_rel_path: PathBuf::from("bin/coblang"),
        runtime_lib_rel_dir: Some(PathBuf::from("lib")),
        stability: ReleaseStability::Stable,
    };
    fs.write_bytes(
        Path::new("/c_cob/toolchains/SamuelMarks-coblang/latest-aarch64-apple-darwin.json"),
        &serde_json::to_vec(&cob_stale)?,
    )?;
    let cob_no_rt_ext = MockArchiveExtractor::new(&fs).with_file("bin/coblang", b"bin");
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                compiler_id: &cob_id,
                binaries: &cob_bins,
                source: &cob_src,
                cache_root: Path::new("/c_cob"),
                network_policy: NetworkPolicy::AllowNetwork,
                cache_refresh: CacheRefreshPolicy::UseCached,
                checksum_policy: ChecksumPolicy::SkipChecksum,
                fs: &fs,
                http: &http,
                extractor: &cob_no_rt_ext,
                platform: &mac,
            }),
            Err(Error::ArchiveExtraction { .. })
        ),
        "stale coblang receipt invalidated and missing runtime rejected",
    )?;
    Ok(())
}

/// Tests `DiscoveryConfig` helpers and all 4 `ResolutionPolicy` modes in `resolve_maintained_toolchain`.
#[test]
fn discovery_config_and_orchestrator_resolution_policies() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    check(
        DiscoveryConfig::build_sibling_roots(None, None, None) == vec![PathBuf::from("..")],
        "empty build_sibling_roots fallback",
    )?;
    check(
        DiscoveryConfig::build_sibling_roots(
            Some(Path::new("/repos")),
            Some(Path::new("/repos/cb/bench.toml")),
            Some(Path::new("rel_proj")),
        ) == vec![PathBuf::from("/repos"), PathBuf::from("rel_proj/..")],
        "build_sibling_roots dedup",
    )?;
    check(
        DiscoveryConfig::build_sibling_roots(
            None,
            Some(Path::new("sub/bench.toml")),
            Some(Path::new("/repos/cb")),
        ) == vec![PathBuf::from("sub/.."), PathBuf::from("/repos")],
        "shallow manifest parent",
    )?;

    let env = MapEnvLookup::new().with_var("CBENCH_CACHE_DIR", "/env_cache");
    let mut cfg = DiscoveryConfig::default().with_optimization_profile(OptimizationProfile::Debug);
    check(
        cfg.effective_cache_dir(&env, &mac, Path::new("/tmp")) == Path::new("/env_cache"),
        "env cache dir",
    )?;
    cfg.cache_dir = Some(PathBuf::from("/exp_cache"));
    check(
        cfg.effective_cache_dir(&env, &mac, Path::new("/tmp")) == Path::new("/exp_cache"),
        "explicit cache dir",
    )?;

    let rook_id = CompilerId::try_new("rook")?;
    let r_lang = LanguageId::r();
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();
    let probe = MockSystemProbe::new();
    let http = MockReleaseHttpClient::new(&fs);
    let extractor = MockArchiveExtractor::new(&fs).with_file("bin/rook", b"gh_bin");

    for pol in ResolutionPolicy::ALL {
        let disc = DiscoveryConfig {
            sibling_roots: vec![PathBuf::from("/sib")],
            cache_dir: Some(PathBuf::from("/cache")),
            resolution_policy: pol,
            network_policy: NetworkPolicy::OfflineCacheOnly,
            ..DiscoveryConfig::default()
        };
        let ctx = ResolverContext::new(&disc, &fs, &probe, &http, &extractor, &env, &mac);
        check(
            resolve_maintained_toolchain(&rook_id, &r_lang, &rook_bins, &rook_src, &ctx).is_err(),
            "all-miss policy errs",
        )?;
    }
    Ok(())
}

/// Tests `resolve_maintained_toolchain` precedence across Tier-1 Sibling, System `PATH`, and Tier-2 GitHub Release.
#[test]
fn orchestrator_tier_precedence_across_policies() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let env = MapEnvLookup::new();
    let rook_id = CompilerId::try_new("rook")?;
    let r_lang = LanguageId::r();
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();
    let mut probe = MockSystemProbe::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    let extractor = MockArchiveExtractor::new(&fs).with_file("bin/rook", b"gh_bin");

    http.register_text(
        rook_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v0.1.0","assets":[{"name":"rook-v0.1.0-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.1.0/rook-v0.1.0-aarch64-apple-darwin.tar.gz"}]}"#,
    );
    http.register_binary(
        DownloadUrl::try_new(
            "https://github.com/SamuelMarks/rook/releases/download/v0.1.0/rook-v0.1.0-aarch64-apple-darwin.tar.gz",
        )?,
        b"tar".to_vec(),
    );
    let disc = DiscoveryConfig {
        sibling_roots: vec![PathBuf::from("/sib")],
        cache_dir: Some(PathBuf::from("/cache")),
        checksum_policy: ChecksumPolicy::SkipChecksum,
        ..DiscoveryConfig::default()
    };
    let resolve_with =
        |pol: ResolutionPolicy, pr: &MockSystemProbe| -> Result<CompilerSourceOrigin> {
            let d = DiscoveryConfig {
                resolution_policy: pol,
                ..disc.clone()
            };
            lift(resolve_maintained_toolchain(
                &rook_id,
                &r_lang,
                &rook_bins,
                &rook_src,
                &ResolverContext::new(&d, &fs, pr, &http, &extractor, &env, &mac),
            ))
            .map(|r| r.origin)
        };
    check(
        resolve_with(ResolutionPolicy::SiblingFirstThenGithub, &probe)?.kind()
            == CompilerOriginKind::GithubRelease,
        "Tier-2 fallback",
    )?;
    probe.register_binary(
        "rook",
        PathBuf::from("/usr/local/bin/rook"),
        "unknown subcommand",
    );
    check(
        resolve_with(ResolutionPolicy::SiblingFirstThenGithub, &probe)?.summary_label()
            == "system-path",
        "SystemPath precedes network",
    )?;
    check(
        resolve_with(ResolutionPolicy::GithubReleaseOnly, &probe)?.kind()
            == CompilerOriginKind::GithubRelease,
        "GithubReleaseOnly",
    )?;
    fs.write_bytes(
        Path::new("/sib/rook/Cargo.toml"),
        b"[package]\nversion = \"0.3.0\"\n",
    )?;
    fs.write_bytes(Path::new("/sib/rook/target/release/rook"), b"sib_bin")?;
    check(
        resolve_with(ResolutionPolicy::SiblingFirstThenGithub, &probe)?.kind()
            == CompilerOriginKind::SiblingWip,
        "SiblingWip wins",
    )?;
    check(
        resolve_with(ResolutionPolicy::SystemPathOnly, &probe)? == CompilerSourceOrigin::SystemPath,
        "SystemPathOnly",
    )?;
    Ok(())
}

/// Tests `CompilerCatalog::probe_all_with_resolver` version banner, broken binary, and VM runtime verification.
#[test]
fn catalog_maintained_version_and_vm_verification() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();
    fs.write_bytes(
        Path::new("/sib/rook/Cargo.toml"),
        b"[package]\nversion = \"0.3.0\"\n",
    )?;
    fs.write_bytes(Path::new("/sib/rook/target/release/rook"), b"sib_bin")?;
    fs.write_bytes(Path::new("/sib/rook/target/release/broken_bin"), b"bin")?;

    let mut probe = MockSystemProbe::new();
    probe.register_binary(
        "_sib_rook",
        PathBuf::from("/sib/rook/target/release/rook"),
        "rook 0.5.0",
    );
    probe.register_broken_binary(
        "_broken",
        PathBuf::from("/sib/rook/target/release/broken_bin"),
        "exec format error",
    );

    let mut custom_cat = CompilerCatalog::empty();
    let mut r_banner = CompilerSpec::custom_aot(
        CompilerId::try_new("rook-banner")?,
        CompilerDisplayName::try_new("Rook Banner")?,
        LanguageId::r(),
        BinaryName::try_new("rook")?,
    )
    .with_maintained_source(rook_src.clone())
    .with_version_strategy(VersionProbeStrategy::CliBannerWithProvenanceFallback);
    r_banner.version_match = Some("rook".to_string());
    custom_cat.register(r_banner);
    custom_cat.register(
        CompilerSpec::custom_bytecode_vm(
            CompilerId::try_new("rook-vm-no-rt")?,
            CompilerDisplayName::try_new("Rook VM")?,
            LanguageId::r(),
            BinaryName::try_new("rook")?,
            BinaryName::try_new("missing_vm_rt")?,
        )
        .with_maintained_source(rook_src.clone()),
    );
    custom_cat.register(
        CompilerSpec::custom_aot(
            CompilerId::try_new("broken-sib")?,
            CompilerDisplayName::try_new("Broken Sib")?,
            LanguageId::r(),
            BinaryName::try_new("broken_bin")?,
        )
        .with_maintained_source(rook_src),
    );

    let http = MockReleaseHttpClient::new(&fs);
    let extractor = MockArchiveExtractor::new(&fs);
    let env = MapEnvLookup::new();
    let disc = DiscoveryConfig {
        sibling_roots: vec![PathBuf::from("/sib")],
        resolution_policy: ResolutionPolicy::SiblingOnly,
        ..DiscoveryConfig::default()
    };
    let ctx = ResolverContext::new(&disc, &fs, &probe, &http, &extractor, &env, &mac);
    let reports = custom_cat.probe_all_with_resolver(&ctx);
    check(
        reports
            .first()
            .is_some_and(|r| matches!(r.outcome, ProbeOutcome::Missing { .. }))
            && matches!(&reports.get(1).map(|r| &r.outcome), Some(ProbeOutcome::Installed { version, .. }) if version.as_str() == "rook 0.5.0")
            && reports
                .get(2)
                .is_some_and(|r| matches!(r.outcome, ProbeOutcome::Missing { .. })),
        "catalog verify_resolved_toolchain branches",
    )?;
    Ok(())
}

/// Tests 15-compiler inventory rendering and comparative benchmark execution across all 3 origin tiers.
#[test]
fn full_15_compiler_comparative_benchmark_and_provenance_reports() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let fs = InMemoryFileSystem::new();
    fs.write_bytes(Path::new("/bench/fib.R"), b"cat(6765)\n")?;
    fs.write_bytes(Path::new("/bench/fib.ml"), b"let () = print_int 6765\n")?;
    fs.write_bytes(Path::new("/bench/fib.cob"), b"DISPLAY 6765.\n")?;

    let mut http = MockReleaseHttpClient::new(&fs);
    let mut probe = MockSystemProbe::new();
    populate_all_15_compilers(&fs, &mut http, &mut probe)?;
    let extractor = MockArchiveExtractor::new(&fs)
        .with_file("olang-pkg/bin/olang", b"olang_exe")
        .with_file("olang-pkg/lib/libolang_rt.a", b"olang_rt")
        .with_file("olang-pkg/stdlib/stdlib.ml", b"stdlib");
    let env = MapEnvLookup::new();
    let disc = DiscoveryConfig {
        sibling_roots: vec![PathBuf::from("/sib")],
        cache_dir: Some(PathBuf::from("/cache")),
        checksum_policy: ChecksumPolicy::SkipChecksum,
        ..DiscoveryConfig::default()
    };
    let catalog = CompilerCatalog::with_builtins();
    let inv_probes = catalog.probe_all_with_resolver(&ResolverContext::new(
        &disc, &fs, &probe, &http, &extractor, &env, &mac,
    ));
    check(
        render_compiler_inventory(&inv_probes, &mac, ReportFormat::Markdown)?
            .contains("sibling-wip")
            && render_compiler_inventory(&inv_probes, &mac, ReportFormat::Csv)?
                .contains("github-release")
            && render_compiler_inventory(&inv_probes, &mac, ReportFormat::Json)?
                .contains("system_path"),
        "inventory renders all 3 origins",
    )?;

    let runner = MockProcessRunner::new();
    check(
        with_process_backed_resolver(
            &DiscoveryConfig {
                resolution_policy: ResolutionPolicy::SiblingOnly,
                sibling_roots: vec![PathBuf::from("/sib")],
                ..DiscoveryConfig::default()
            },
            &fs,
            &runner,
            &probe,
            &mac,
            |pctx| catalog.probe_all_with_resolver(pctx).len(),
        ) == 15,
        "with_process_backed_resolver",
    )?;
    Ok(())
}

/// Tests full comparative benchmark execution across all 15 built-in R, OCaml, and COBOL compilers.
#[test]
fn full_15_compiler_comparative_benchmark_execution() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let fs = InMemoryFileSystem::new();
    fs.write_bytes(Path::new("/bench/fib.R"), b"cat(6765)\n")?;
    fs.write_bytes(Path::new("/bench/fib.ml"), b"let () = print_int 6765\n")?;
    fs.write_bytes(Path::new("/bench/fib.cob"), b"DISPLAY 6765.\n")?;
    let mut http = MockReleaseHttpClient::new(&fs);
    let mut probe = MockSystemProbe::new();
    populate_all_15_compilers(&fs, &mut http, &mut probe)?;
    let extractor = MockArchiveExtractor::new(&fs)
        .with_file("olang-pkg/bin/olang", b"olang_exe")
        .with_file("olang-pkg/lib/libolang_rt.a", b"olang_rt")
        .with_file("olang-pkg/stdlib/stdlib.ml", b"stdlib");
    let env = MapEnvLookup::new();
    let disc = DiscoveryConfig {
        sibling_roots: vec![PathBuf::from("/sib")],
        cache_dir: Some(PathBuf::from("/cache")),
        checksum_policy: ChecksumPolicy::SkipChecksum,
        ..DiscoveryConfig::default()
    };
    let catalog = CompilerCatalog::with_builtins();
    let runner = MockProcessRunner::new();

    for work_idx in 1..=20 {
        let base = format!("/virtual-tmp/work-{work_idx}");
        fs.write_bytes(&PathBuf::from(format!("{base}/fibonacci")), &[0_u8; 4096])?;
        fs.write_bytes(&PathBuf::from(format!("{base}/fibonacci.Rc")), &[0_u8; 512])?;
        fs.write_bytes(
            &PathBuf::from(format!("{base}/fibonacci.bc")),
            &[0_u8; 1024],
        )?;
    }
    for _ in 0..25 {
        runner.push_captured(Ok(CommandOutput {
            exit_code: Some(ExitStatusCode::SUCCESS),
            stdout: "6765\n".to_string(),
            stderr: String::new(),
        }));
    }
    for step in 1_u32..=25 {
        runner.push_timed(Ok(TimedRunSample {
            exit_code: Some(ExitStatusCode::SUCCESS),
            wall_time: DurationSeconds::try_new(f64::from(step) * 0.001)?,
            user_time: DurationSeconds::ZERO,
            system_time: DurationSeconds::ZERO,
            peak_rss: None,
        }));
    }

    let test = BenchmarkTest::new(TestName::try_new("fibonacci")?)
        .with_source(LanguageId::r(), PathBuf::from("/bench/fib.R"))
        .with_source(LanguageId::ocaml(), PathBuf::from("/bench/fib.ml"))
        .with_source(LanguageId::cobol(), PathBuf::from("/bench/fib.cob"))
        .with_expectation(OutputExpectation {
            exit_code: ExitStatusCode::SUCCESS,
            stdout: StdoutMatcher::NormalizedTrimmed("6765".to_string()),
        });
    let suite = BenchmarkSuite::new(SuiteName::try_new("all-15-suite")?).with_test(test);
    let mut run_cfg = RunConfig::default()
        .with_backend(BackendSelection::NativeOnly)
        .with_verification(VerificationPolicy::VerifyOutput)
        .with_scope(RunScope::FullBenchmark)
        .with_discovery(disc);
    run_cfg.warmup_runs = WarmupCount::new(0);
    run_cfg.min_runs = RunCount::try_new(1)?;
    run_cfg.max_runs = Some(RunCount::try_new(1)?);
    run_cfg.min_time = DurationSeconds::ZERO;

    let report = BenchmarkHarness::with_dependencies(run_cfg, catalog, &fs, &runner, &probe, mac)
        .with_resolver_overrides(&http, &extractor, &env)
        .run(&suite)?;
    check(
        report.compilers.len() == 15
            && report.tests.first().is_some_and(|g| g.records.len() == 15)
            && report
                .render(ReportFormat::Markdown)?
                .contains("| Origin |")
            && report
                .render(ReportFormat::Csv)?
                .contains("compiler_origin")
            && report
                .render(ReportFormat::Json)?
                .contains("\"origin_kind\""),
        "all 15 R, OCaml, and COBOL compilers benchmarked and rendered",
    )?;
    Ok(())
}

/// Tests exhaustive `.git` `packed-refs`, loose tag directory/encoding/validation edges, and `./` lexical normalization.
#[test]
fn tier1_sibling_git_packed_refs_and_tag_edge_branches() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();

    // Relative `./rook` triggers `Component::CurDir` in `normalize_lexical_path`.
    fs.write_bytes(
        Path::new("./rook/Cargo.toml"),
        b"[package]\nversion = \"0.1.0\"\n",
    )?;
    fs.write_bytes(Path::new("./rook/.git"), b"gitdir: ./subgit\n")?;
    fs.write_bytes(Path::new("rook/subgit/HEAD"), b"ref: refs/heads/target\n")?;
    fs.write_bytes(
        Path::new("rook/subgit/packed-refs"),
        b"# header\n^1111111111111111111111111111111111111111\nmalformed_line_without_space\n2222222222222222222222222222222222222222 refs/heads/other\n",
    )?;
    fs.write_bytes(Path::new("./rook/target/release/rook"), b"bin")?;
    let unborn_packed = inspect_single_sibling_repo(
        &rook_id,
        &rook_bins,
        &rook_src,
        Path::new("./rook"),
        TargetBuildProfilePreference::ReleasePreferred,
        &fs,
        &mac,
    )?;
    check(
        unborn_packed
            .provenance_version
            .as_str()
            .contains("0.1.0-wip (untagged"),
        "packed-refs missing target ref falls back to unborn",
    )?;

    // Now add `refs/heads/target` after non-matching packed-refs lines + exercise all loose/packed tag branches.
    fs.write_bytes(
        Path::new("rook/subgit/packed-refs"),
        concat!(
            "# header\n",
            "2222222222222222222222222222222222222222 refs/heads/other\n",
            "^3333333333333333333333333333333333333333\n",
            "malformed_no_space\n",
            "abcdef0123456789abcdef0123456789abcdef01 refs/heads/target\n",
            "4444444444444444444444444444444444444444 refs/tags/bad/annotated\n",
            "^abcdef0123456789abcdef0123456789abcdef01\n",
            "abcdef0123456789abcdef0123456789abcdef01 refs/tags/bad/lightweight\n",
            "5555555555555555555555555555555555555555 refs/tags/v9.9.9\n",
        )
        .as_bytes(),
    )?;
    fs.create_dir_all(Path::new("rook/subgit/refs/tags/nested_dir"))?;
    fs.write_bytes(Path::new("rook/subgit/refs/tags/bad_utf8"), &[0xFF, 0xFE])?;
    fs.write_bytes(
        Path::new("rook/subgit/refs/tags/other_tag"),
        b"9999999999999999999999999999999999999999\n",
    )?;
    fs.write_bytes(
        Path::new("rook/subgit/refs/tags/invalid tag"),
        b"abcdef0123456789abcdef0123456789abcdef01\n",
    )?;
    let untagged_after_edges = inspect_single_sibling_repo(
        &rook_id,
        &rook_bins,
        &rook_src,
        Path::new("./rook"),
        TargetBuildProfilePreference::ReleasePreferred,
        &fs,
        &mac,
    )?;
    check(
        untagged_after_edges
            .provenance_version
            .as_str()
            .contains("0.1.0-wip+abcdef0"),
        "all loose and packed-refs tag edge cases handled cleanly",
    )?;
    Ok(())
}

/// Tests `Usage:` CLI banner fallback in `CompilerCatalog::discover_filtered_with_resolver`.
#[test]
fn catalog_usage_banner_fallback_to_provenance_version() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let cat_fs = InMemoryFileSystem::new();
    cat_fs.write_bytes(
        Path::new("/sib/rook/Cargo.toml"),
        b"[package]\nversion = \"0.1.0\"\n",
    )?;
    cat_fs.write_bytes(Path::new("/sib/rook/target/release/rook"), b"bin")?;
    let mut probe = MockSystemProbe::new();
    probe.register_binary(
        "_rook_usage",
        PathBuf::from("/sib/rook/target/release/rook"),
        "Usage: rook <build|run|check|fmt|repl>",
    );
    let cat = CompilerCatalog::with_builtins();
    let http_empty = MockReleaseHttpClient::new(&cat_fs);
    let ext_empty = MockArchiveExtractor::new(&cat_fs);
    let env_empty = MapEnvLookup::new();
    let disc = DiscoveryConfig {
        sibling_roots: vec![PathBuf::from("/sib")],
        resolution_policy: ResolutionPolicy::SiblingOnly,
        ..DiscoveryConfig::default()
    };
    let found = cat.discover_filtered_with_resolver(
        &ResolverContext::new(
            &disc,
            &cat_fs,
            &probe,
            &http_empty,
            &ext_empty,
            &env_empty,
            &mac,
        ),
        |s| s.id == rook_id,
    );
    check(
        found
            .first()
            .is_some_and(|d| d.version.as_str().contains("0.1.0-wip")),
        "Usage: banner falls back to sibling provenance version",
    )?;
    Ok(())
}

/// Tests `ReleaseStability::Prerelease`, directory-named binary skipping, and stale cache triple/exe handling.
#[test]
fn tier2_github_prerelease_and_stale_cache_fields() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;

    let fs = InMemoryFileSystem::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    let tar_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz",
    )?;
    let sums_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/SHA256SUMS.txt",
    )?;
    http.register_text(
        rook_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v0.3.0-rc.1","prerelease":true,"assets":[
            {"name":"rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz"},
            {"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/SHA256SUMS.txt"}
        ]}"#,
    );
    let payload = b"rc_payload".to_vec();
    let digest = compute_sha256(&payload);
    http.register_binary(tar_url, payload);
    http.register_text(
        sums_url,
        format!("{digest}  rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz\n"),
    );

    let latest_ptr =
        Path::new("/cache/toolchains/SamuelMarks-rook/latest-aarch64-apple-darwin.json");
    for wrong_triple in ["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"] {
        let stale = ToolchainCacheReceipt {
            schema_version: CACHE_RECEIPT_SCHEMA_VERSION,
            compiler_id: rook_id.clone(),
            repo: rook_src.github_repo.clone(),
            tag: ReleaseTag::try_new("v0.3.0-rc.1")?,
            target_triple: wrong_triple.to_string(),
            asset_name: ReleaseAssetName::try_new("rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz")?,
            sha256: None,
            install_root: PathBuf::from("/cache/missing_root"),
            executable_rel_path: PathBuf::from("bin/rook"),
            runtime_lib_rel_dir: None,
            stability: ReleaseStability::Prerelease,
        };
        fs.write_bytes(latest_ptr, &serde_json::to_vec(&stale)?)?;
        let ext = MockArchiveExtractor::new(&fs)
            .with_file("bin/rook/not_a_file", b"dir_marker")
            .with_file("rook", b"real_exe");
        let resolved = resolve_github_latest_release(&GithubReleaseRequest {
            compiler_id: &rook_id,
            binaries: &rook_bins,
            source: &rook_src,
            cache_root: Path::new("/cache"),
            network_policy: NetworkPolicy::AllowNetwork,
            cache_refresh: CacheRefreshPolicy::UseCached,
            checksum_policy: ChecksumPolicy::RequireSha256,
            fs: &fs,
            http: &http,
            extractor: &ext,
            platform: &mac,
        })?;
        check(
            resolved.executable.ends_with("rook") && !resolved.executable.ends_with("bin/rook"),
            "skips directory named bin/rook and resolves root rook binary",
        )?;
        fs.write_bytes(
            Path::new("/cache/toolchains/SamuelMarks-rook/v0.3.0-rc.1/aarch64-apple-darwin/.cbench-toolchain.json"),
            &serde_json::to_vec(&ToolchainCacheReceipt {
                target_triple: "other".to_string(),
                ..stale
            })?,
        )?;
    }

    let saved_receipt: ToolchainCacheReceipt =
        serde_json::from_str(&fs.read_to_string(latest_ptr)?)?;
    check(
        saved_receipt.stability == ReleaseStability::Prerelease,
        "prerelease stability recorded in receipt",
    )?;
    Ok(())
}

/// Tests Tier-2 step-by-step filesystem fault injection during download, extraction, and tag-slot reuse.
#[test]
fn tier2_github_filesystem_fault_injection_steps() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;

    for step in 0_usize..=8 {
        let step_fs = InMemoryFileSystem::new();
        let mut step_http = MockReleaseHttpClient::new(&step_fs);
        step_http.register_text(
            rook_src.github_repo.latest_release_api_url(),
            r#"{"tag_name":"v0.3.0-rc.1","assets":[{"name":"rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz"}]}"#,
        );
        step_http.register_binary(
            DownloadUrl::try_new(
                "https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz",
            )?,
            b"rc".to_vec(),
        );
        let step_ext = MockArchiveExtractor::new(&step_fs).with_file("pkg/bin/rook", b"exe");
        step_fs.fail_after_operations(step, "injected step failure");
        let _ = resolve_github_latest_release(&GithubReleaseRequest {
            compiler_id: &rook_id,
            binaries: &rook_bins,
            source: &rook_src,
            cache_root: Path::new("/c_step"),
            network_policy: NetworkPolicy::AllowNetwork,
            cache_refresh: CacheRefreshPolicy::ForceRefresh,
            checksum_policy: ChecksumPolicy::SkipChecksum,
            fs: &step_fs,
            http: &step_http,
            extractor: &step_ext,
            platform: &mac,
        });
    }

    for reuse_fail in [1_usize, 2] {
        let rfs = InMemoryFileSystem::new();
        let mut rhttp = MockReleaseHttpClient::new(&rfs);
        rhttp.register_text(
            rook_src.github_repo.latest_release_api_url(),
            r#"{"tag_name":"v0.3.0-rc.1","assets":[{"name":"rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz"}]}"#,
        );
        let slot =
            PathBuf::from("/c_reuse/toolchains/SamuelMarks-rook/v0.3.0-rc.1/aarch64-apple-darwin");
        rfs.write_bytes(&slot.join("bin/rook"), b"exe")?;
        let valid_rec = ToolchainCacheReceipt {
            schema_version: CACHE_RECEIPT_SCHEMA_VERSION,
            compiler_id: rook_id.clone(),
            repo: rook_src.github_repo.clone(),
            tag: ReleaseTag::try_new("v0.3.0-rc.1")?,
            target_triple: "aarch64-apple-darwin".to_string(),
            asset_name: ReleaseAssetName::try_new("rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz")?,
            sha256: None,
            install_root: slot.clone(),
            executable_rel_path: PathBuf::from("bin/rook"),
            runtime_lib_rel_dir: None,
            stability: ReleaseStability::Stable,
        };
        rfs.write_bytes(
            &slot.join(".cbench-toolchain.json"),
            &serde_json::to_vec(&valid_rec)?,
        )?;
        rfs.fail_after_operations(reuse_fail, "tag reuse write err");
        let rext = MockArchiveExtractor::new(&rfs);
        check(
            resolve_github_latest_release(&GithubReleaseRequest {
                compiler_id: &rook_id,
                binaries: &rook_bins,
                source: &rook_src,
                cache_root: Path::new("/c_reuse"),
                network_policy: NetworkPolicy::AllowNetwork,
                cache_refresh: CacheRefreshPolicy::ForceRefresh,
                checksum_policy: ChecksumPolicy::SkipChecksum,
                fs: &rfs,
                http: &rhttp,
                extractor: &rext,
                platform: &mac,
            })
            .is_err(),
            "tag reuse I/O error propagated",
        )?;
    }
    Ok(())
}

/// Tests Tier-2 corrupt offline pointer receipts and corrupt per-tag `.cbench-toolchain.json` receipts.
#[test]
fn tier2_github_corrupt_offline_and_tag_receipts() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    http.register_text(
        rook_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v0.3.0-rc.1","assets":[{"name":"rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz"}]}"#,
    );

    let latest_ptr =
        Path::new("/cache/toolchains/SamuelMarks-rook/latest-aarch64-apple-darwin.json");
    fs.write_bytes(latest_ptr, b"{corrupt")?;
    let ext_ok = MockArchiveExtractor::new(&fs).with_file("bin/rook", b"exe");
    let req_offline = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &rook_src,
        cache_root: Path::new("/cache"),
        network_policy: NetworkPolicy::OfflineCacheOnly,
        cache_refresh: CacheRefreshPolicy::ForceRefresh,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        http: &http,
        extractor: &ext_ok,
        platform: &mac,
    };
    check(
        matches!(
            resolve_github_latest_release(&req_offline),
            Err(Error::ToolchainCache { .. })
        ),
        "OfflineCacheOnly + ForceRefresh surfaces corrupt receipt error",
    )?;

    fs.write_bytes(
        Path::new("/c_corrupt_tag/toolchains/SamuelMarks-rook/v0.3.0-rc.1/aarch64-apple-darwin/.cbench-toolchain.json"),
        b"{bad",
    )?;
    check(
        resolve_github_latest_release(&GithubReleaseRequest {
            cache_root: Path::new("/c_corrupt_tag"),
            network_policy: NetworkPolicy::AllowNetwork,
            ..req_offline
        })
        .is_err(),
        "corrupt tag",
    )?;
    Ok(())
}

/// Tests Tier-2 sidecar HTTP/parse errors, archive extractor errors, and download errors.
#[test]
fn tier2_github_sidecar_extractor_and_download_errors() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    let tar_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz",
    )?;
    let sums_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/SHA256SUMS.txt",
    )?;
    http.register_text(
        rook_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v0.3.0-rc.1","assets":[
            {"name":"rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz"},
            {"name":"SHA256SUMS.txt","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.3.0-rc.1/SHA256SUMS.txt"}
        ]}"#,
    );
    http.register_binary(tar_url.clone(), b"rc".to_vec());
    let ext_ok = MockArchiveExtractor::new(&fs).with_file("bin/rook", b"exe");

    let run = |root: &str,
               cs: ChecksumPolicy,
               h: &MockReleaseHttpClient<'_>,
               ex: &dyn ArchiveExtractor| {
        resolve_github_latest_release(&GithubReleaseRequest {
            compiler_id: &rook_id,
            binaries: &rook_bins,
            source: &rook_src,
            cache_root: Path::new(root),
            network_policy: NetworkPolicy::AllowNetwork,
            cache_refresh: CacheRefreshPolicy::ForceRefresh,
            checksum_policy: cs,
            fs: &fs,
            http: h,
            extractor: ex,
            platform: &mac,
        })
    };

    http.register_text_error(sums_url.clone(), Some(500), "sums 500");
    check(
        run("/c_sums_500", ChecksumPolicy::RequireSha256, &http, &ext_ok).is_err(),
        "sums 500",
    )?;
    http.register_text(
        sums_url,
        "zzzz  rook-v0.3.0-rc.1-aarch64-apple-darwin.tar.gz\n",
    );
    check(
        run(
            "/c_sums_badhex",
            ChecksumPolicy::RequireSha256,
            &http,
            &ext_ok,
        )
        .is_err(),
        "bad hex",
    )?;
    let ext_fail = MockArchiveExtractor::new(&fs).with_error("tar corrupt");
    check(
        run(
            "/c_ext_fail",
            ChecksumPolicy::SkipChecksum,
            &http,
            &ext_fail,
        )
        .is_err(),
        "ext fail",
    )?;
    http.register_binary_error(tar_url, "network drop");
    check(
        run("/c_dl_fail", ChecksumPolicy::SkipChecksum, &http, &ext_ok).is_err(),
        "dl fail",
    )?;
    Ok(())
}
