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
    ArchiveExtractor, CurlReleaseHttpClient, EnvLookup, MapEnvLookup, MemoizingReleaseHttpClient,
    MockArchiveExtractor, MockReleaseHttpClient, OsEnvLookup, ProcessArchiveExtractor,
    ReleaseHttpClient, validate_archive_entry_path,
};
use compiler_benchmarks::toolchain::sha256::{
    compute_sha256, parse_sha256_manifest, verify_file_sha256,
};
use compiler_benchmarks::toolchain::sibling::{
    SiblingProbeOutcome, inspect_single_sibling_repo, probe_sibling_wip,
};
use compiler_benchmarks::toolchain::{
    CompanionCheckContext, CompanionLayout, CompilerSourceOrigin, DiscoveryConfig,
    MaintainedSourceSpec, ResolverContext, resolve_companion_artifacts,
    resolve_maintained_toolchain, with_process_backed_resolver,
};
use compiler_benchmarks::types::{
    ArchiveFormat, BackendSelection, BinaryName, CacheRefreshPolicy, ChecksumPolicy, CommandArg,
    CompilerDisplayName, CompilerId, CompilerOriginKind, DownloadUrl, DurationSeconds,
    ExitStatusCode, GitWorktreeState, GithubRepoSlug, LanguageId, NetworkPolicy,
    OptimizationProfile, ReleaseAssetName, ReleaseAssetPrefix, ReleaseTag, ReportFormat,
    ResolutionPolicy, RunCount, RunScope, SiblingBuildSystem, SiblingDirName, SuiteName,
    TargetBuildProfilePreference, TestName, VerificationPolicy, WarmupCount,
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
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let fs = InMemoryFileSystem::new();
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let cctx_mac = CompanionCheckContext {
        fs: &fs,
        probe: &probe,
        env: &env,
        platform: &mac,
    };

    check(
        matches!(
            probe_sibling_wip(
                &rook_id,
                &rook_bins,
                &rook_src,
                &[],
                TargetBuildProfilePreference::ReleasePreferred,
                cctx_mac,
            ),
            SiblingProbeOutcome::Missed { .. }
        ) && matches!(
            {
                fs.write_bytes(Path::new("/r2/rook/Cargo.toml"), b"=invalid_toml")?;
                probe_sibling_wip(
                    &rook_id,
                    &rook_bins,
                    &rook_src,
                    &[PathBuf::from("/r1"), PathBuf::from("/r2")],
                    TargetBuildProfilePreference::ReleasePreferred,
                    cctx_mac,
                )
            },
            SiblingProbeOutcome::Missed { .. }
        ),
        "empty sibling_roots and malformed Cargo.toml miss",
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
            "rook",
            TargetBuildProfilePreference::ReleasePreferred,
            CompanionCheckContext {
                fs: &fail_read_fs,
                ..cctx_mac
            },
        )
        .is_err(),
        "unreadable Cargo.toml error",
    )?;
    Ok(())
}

/// Tests `Cargo.toml` missing `[package]`/`[workspace]` and directory-named binary rejection.
#[test]
fn tier1_sibling_wip_cargo_missing_pkg_and_dir_binary() -> Result<()> {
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let cctx_mac = CompanionCheckContext {
        fs: &fs,
        probe: &probe,
        env: &env,
        platform: &mac,
    };

    fs.write_bytes(
        Path::new("/r_nopkg/rook/Cargo.toml"),
        b"[profile.release]\nopt-level = 3\n",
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
            Path::new("/r_nopkg/rook"),
            "rook",
            TargetBuildProfilePreference::ReleasePreferred,
            cctx_mac,
        )
        .is_err()
            && inspect_single_sibling_repo(
                &rook_id,
                &rook_bins,
                &rook_src,
                Path::new("/r3/rook"),
                "rook",
                TargetBuildProfilePreference::ReleasePreferred,
                CompanionCheckContext {
                    platform: &custom_os,
                    ..cctx_mac
                },
            )
            .is_err(),
        "Cargo.toml without [package]/[workspace] and directory-named binary rejected",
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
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
        "rook",
        TargetBuildProfilePreference::DebugPreferred,
        CompanionCheckContext {
            fs: &fs,
            probe: &probe,
            env: &env,
            platform: &custom_os,
        },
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
        CompanionCheckContext {
            fs: &fs,
            probe: &probe,
            env: &env,
            platform: &mac,
        },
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let cctx = CompanionCheckContext {
        fs: &fs,
        probe: &probe,
        env: &env,
        platform: &mac,
    };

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
        "rook",
        TargetBuildProfilePreference::ReleasePreferred,
        cctx,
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
            "rook",
            TargetBuildProfilePreference::ReleasePreferred,
            cctx,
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
            "rook",
            TargetBuildProfilePreference::ReleasePreferred,
            cctx,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let cctx = CompanionCheckContext {
        fs: &fs,
        probe: &probe,
        env: &env,
        platform: &mac,
    };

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
                "rook",
                TargetBuildProfilePreference::ReleasePreferred,
                cctx,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let cctx_mac = CompanionCheckContext {
        fs: &fs,
        probe: &probe,
        env: &env,
        platform: &mac,
    };
    let cctx_win = CompanionCheckContext {
        fs: &fs,
        probe: &probe,
        env: &env,
        platform: &win,
    };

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
            "coblang",
            TargetBuildProfilePreference::ReleasePreferred,
            cctx_mac,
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
        cctx_win,
    ))?;
    check(
        cob_args.len() == 2 && cob_env.len() == 2,
        "coblang win companion",
    )?;
    Ok(())
}

/// Tests `OlangToolchainTree` companion `libolang_rt.a` and `stdlib` checks.
#[test]
fn tier1_sibling_olang_companion_layout() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let fs = InMemoryFileSystem::new();
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let cctx_mac = CompanionCheckContext {
        fs: &fs,
        probe: &probe,
        env: &env,
        platform: &mac,
    };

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
            cctx_mac,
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
            "olang",
            TargetBuildProfilePreference::ReleasePreferred,
            cctx_mac,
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
            "olang",
            TargetBuildProfilePreference::ReleasePreferred,
            cctx_mac,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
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
                probe: &probe,
                env: &env,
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
                probe: &probe,
                env: &env,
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
                probe: &probe,
                env: &env,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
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
                probe: &probe,
                env: &env,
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
                probe: &probe,
                env: &env,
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
                probe: &probe,
                env: &env,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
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
            probe: &probe,
            env: &env,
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
            probe: &probe,
            env: &env,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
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
                probe: &probe,
                env: &env,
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
        probe: &probe,
        env: &env,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let req = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &rook_src,
        cache_root: Path::new("/cache"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::UseCached,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        probe: &probe,
        env: &env,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let req = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &rook_src,
        cache_root: Path::new("/cache"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::UseCached,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        probe: &probe,
        env: &env,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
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
                probe: &probe,
                env: &env,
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
        ) == 35,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let cctx = CompanionCheckContext {
        fs: &fs,
        probe: &probe,
        env: &env,
        platform: &mac,
    };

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
        "rook",
        TargetBuildProfilePreference::ReleasePreferred,
        cctx,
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
        "rook",
        TargetBuildProfilePreference::ReleasePreferred,
        cctx,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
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
            probe: &probe,
            env: &env,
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

    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    for step in 0_usize..=10 {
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
            probe: &probe,
            env: &env,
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
                probe: &probe,
                env: &env,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let req_offline = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &rook_src,
        cache_root: Path::new("/cache"),
        network_policy: NetworkPolicy::OfflineCacheOnly,
        cache_refresh: CacheRefreshPolicy::ForceRefresh,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        probe: &probe,
        env: &env,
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
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();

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
            probe: &probe,
            env: &env,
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

/// Tests `SiblingBuildSystem::EdgCmake` across missing `CMakeLists.txt`, `src/version.h` variants,
/// `ReleasePreferred` vs `DebugPreferred` build-dir ordering, backend-macro filtering, and `sibling_dir_aliases`.
#[test]
fn edg_cmake_sibling_discovery_aliases_version_header_and_profile_order() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let edg_llvm_id = CompilerId::try_new("edg-llvm")?;
    let cpfe_bins = [BinaryName::try_new("cpfe")?];
    let edg_src = MaintainedSourceSpec::new(
        SiblingDirName::try_new("edgcpp-compiler")?,
        GithubRepoSlug::try_new("SamuelMarks/edgcpp-compiler")?,
        CompanionLayout::EdgLlvmBackend,
    )
    .with_sibling_alias(SiblingDirName::try_new("edgcpp-compiler-multibackend")?)
    .with_build_system(SiblingBuildSystem::EdgCmake);

    let fs = InMemoryFileSystem::new();
    let mut probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();

    // 1. Missing `CMakeLists.txt`
    let missing_cmake = inspect_single_sibling_repo(
        &edg_llvm_id,
        &cpfe_bins,
        &edg_src,
        Path::new("/sib/edgcpp-compiler"),
        "edgcpp-compiler",
        TargetBuildProfilePreference::ReleasePreferred,
        CompanionCheckContext {
            fs: &fs,
            probe: &probe,
            env: &env,
            platform: &mac,
        },
    );
    check(
        matches!(missing_cmake, Err(Error::SiblingRepoInvalid { reason, .. }) if reason.contains("CMakeLists.txt")),
        "missing CMakeLists.txt rejected",
    )?;

    // 2. `CMakeLists.txt` present, absent `src/version.h`, directory named `cpfe` skipped, no binaries -> default miss reason
    let alias_repo = Path::new("/sib/edgcpp-compiler-multibackend");
    fs.write_bytes(&alias_repo.join("CMakeLists.txt"), b"project(edgcpp)\n")?;
    fs.create_dir_all(&alias_repo.join("build/release/bin/cpfe"))?;
    let no_bin = inspect_single_sibling_repo(
        &edg_llvm_id,
        &cpfe_bins,
        &edg_src,
        alias_repo,
        "edgcpp-compiler-multibackend",
        TargetBuildProfilePreference::ReleasePreferred,
        CompanionCheckContext {
            fs: &fs,
            probe: &probe,
            env: &env,
            platform: &mac,
        },
    );
    check(
        matches!(no_bin, Err(Error::SiblingRepoInvalid { reason, .. }) if reason.contains("no pre-built binary")),
        "absent CMake binary yields descriptive miss",
    )?;

    // 3. `src/version.h` malformed/empty lines fallback to `0.0.0`, and build tree lacking LLVM macro surfaces companion error
    fs.write_bytes(
        &alias_repo.join("src/version.h"),
        concat!(
            "/* comment */\n",
            "#define OTHER_MACRO 1\n",
            "#define VERSION_NUMBER 67\n",
            "#define VERSION_NUMBER \"unclosed\n",
            "#define VERSION_NUMBER \"   \"\n",
        )
        .as_bytes(),
    )?;
    let gcc_only_cpfe = alias_repo.join("build/gcc-be-release/bin/cpfe");
    fs.write_bytes(&gcc_only_cpfe, b"elf")?;
    probe.register_probe_with_args(
        gcc_only_cpfe,
        vec![CommandArg::try_new("--dump_configuration")?],
        Ok("#define BACK_END_IS_GCC_GEN_BE 1\n".to_string()),
    );
    let wrong_macro = inspect_single_sibling_repo(
        &edg_llvm_id,
        &cpfe_bins,
        &edg_src,
        alias_repo,
        "edgcpp-compiler-multibackend",
        TargetBuildProfilePreference::ReleasePreferred,
        CompanionCheckContext {
            fs: &fs,
            probe: &probe,
            env: &env,
            platform: &mac,
        },
    );
    check(
        matches!(wrong_macro, Err(Error::SiblingRepoInvalid { reason, .. }) if reason.contains("BACK_END_IS_LLVM_GEN_BE")),
        "GCC-only build tree rejected for edg-llvm with macro diagnostic",
    )?;
    verify_edg_cmake_profile_order(
        &fs,
        &mut probe,
        &env,
        &mac,
        &edg_llvm_id,
        &cpfe_bins,
        &edg_src,
    )
}

/// Verifies `ReleasePreferred` vs `DebugPreferred` `CMake` build directory ordering and `sibling_dir_aliases`.
///
/// # Arguments
///
/// * `fs` - Virtual filesystem.
/// * `probe` - Mutable mock system probe.
/// * `env` - Mock environment lookup.
/// * `mac` - Target platform descriptor.
/// * `edg_llvm_id` - Compiler identifier.
/// * `cpfe_bins` - Candidate executable names.
/// * `edg_src` - Maintained source spec with alias and `EdgCmake`.
///
/// # Errors
///
/// Returns [`Error`] if probing or validation fails.
fn verify_edg_cmake_profile_order(
    fs: &InMemoryFileSystem,
    probe: &mut MockSystemProbe,
    env: &MapEnvLookup,
    mac: &PlatformInfo,
    edg_llvm_id: &CompilerId,
    cpfe_bins: &[BinaryName],
    edg_src: &MaintainedSourceSpec,
) -> Result<()> {
    let alias_repo = Path::new("/sib/edgcpp-compiler-multibackend");
    fs.write_bytes(
        &alias_repo.join("src/version.h"),
        b"#define VERSION_NUMBER \"6.7\"\n",
    )?;
    let rel_multi_cpfe = alias_repo.join("build/multibackend-release/bin/cpfe");
    let dbg_llvm_cpfe = alias_repo.join("build/llvm-debug/bin/cpfe");
    fs.write_bytes(&rel_multi_cpfe, b"elf")?;
    fs.write_bytes(&dbg_llvm_cpfe, b"elf")?;
    for bin_p in [&rel_multi_cpfe, &dbg_llvm_cpfe] {
        probe.register_probe_with_args(
            bin_p.clone(),
            vec![CommandArg::try_new("--dump_configuration")?],
            Ok("#define BACK_END_IS_LLVM_GEN_BE 1\n#define BACK_END_IS_GCC_GEN_BE 1\n".to_string()),
        );
    }

    let cctx = CompanionCheckContext {
        fs,
        probe,
        env,
        platform: mac,
    };
    let rel_hit = probe_sibling_wip(
        edg_llvm_id,
        cpfe_bins,
        edg_src,
        &[PathBuf::from("/sib")],
        TargetBuildProfilePreference::ReleasePreferred,
        cctx,
    );
    check(
        matches!(
            rel_hit,
            SiblingProbeOutcome::Found(ref r)
                if r.executable == rel_multi_cpfe
                    && r.provenance_version.as_str().contains("6.7-wip")
        ),
        "ReleasePreferred selects multibackend-release via sibling_dir_aliases",
    )?;

    let dbg_hit = probe_sibling_wip(
        edg_llvm_id,
        cpfe_bins,
        edg_src,
        &[PathBuf::from("/sib")],
        TargetBuildProfilePreference::DebugPreferred,
        cctx,
    );
    check(
        matches!(dbg_hit, SiblingProbeOutcome::Found(ref r) if r.executable == dbg_llvm_cpfe),
        "DebugPreferred selects llvm-debug ahead of release dirs",
    )
}

/// Tests `EdgLlvmBackend`, `EdgCBackend`, and `EdgGccBackend` (`--dump_configuration`, `libedg_gcc_eh_rt.a`,
/// `EDG_LIBGCCJIT_PATH`, OS `libgccjit` search, and `SystemPath` companion miss diagnostics).
#[test]
fn edg_llvm_c_and_gcc_companion_layouts_and_system_path_miss_detail() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let cid = CompilerId::try_new("edg-gcc")?;
    let fs = InMemoryFileSystem::new();
    let mut probe = MockSystemProbe::new();
    let empty_env = MapEnvLookup::new();

    let broken_cpfe = PathBuf::from("/cpfe");
    probe.register_binary("cpfe", broken_cpfe.clone(), "edg 6.7");
    probe.register_probe_with_args(
        broken_cpfe.clone(),
        vec![CommandArg::try_new("--dump_configuration")?],
        Err("dump failed".to_string()),
    );

    // SystemPathOnly with a PATH binary (`/cpfe`, shallow parent `/`) that fails companion verification
    let edg_llvm_src = MaintainedSourceSpec::new(
        SiblingDirName::try_new("edgcpp-compiler")?,
        GithubRepoSlug::try_new("SamuelMarks/edgcpp-compiler")?,
        CompanionLayout::EdgLlvmBackend,
    );
    let http = MockReleaseHttpClient::new(&fs);
    let ext = MockArchiveExtractor::new(&fs);
    let sys_only_disc = DiscoveryConfig {
        resolution_policy: ResolutionPolicy::SystemPathOnly,
        ..DiscoveryConfig::default()
    };
    let sys_err = resolve_maintained_toolchain(
        &CompilerId::try_new("edg-llvm")?,
        &LanguageId::c(),
        &[BinaryName::try_new("cpfe")?],
        &edg_llvm_src,
        &ResolverContext::new(&sys_only_disc, &fs, &probe, &http, &ext, &empty_env, &mac),
    );
    check(
        matches!(sys_err, Err(ref msg) if msg.contains("failed probing '--dump_configuration'")),
        "SystemPath companion failure recorded in diagnostic",
    )?;
    for bad_layout in [CompanionLayout::EdgCBackend, CompanionLayout::EdgGccBackend] {
        check(
            resolve_companion_artifacts(
                &cid,
                bad_layout,
                &broken_cpfe,
                Path::new("/sib/edg"),
                CompanionCheckContext {
                    fs: &fs,
                    probe: &probe,
                    env: &empty_env,
                    platform: &mac,
                },
            )
            .is_err(),
            "EdgCBackend and EdgGccBackend propagate --dump_configuration errors",
        )?;
    }

    // EdgCBackend macro pass
    let c_exe = PathBuf::from("/sib/edg/build/bin/cpfe");
    probe.register_probe_with_args(
        c_exe.clone(),
        vec![CommandArg::try_new("--dump_configuration")?],
        Ok("#define BACK_END_IS_C_GEN_BE 1\n".to_string()),
    );
    let c_ok = resolve_companion_artifacts(
        &CompilerId::try_new("edg-c-clang")?,
        CompanionLayout::EdgCBackend,
        &c_exe,
        Path::new("/sib/edg"),
        CompanionCheckContext {
            fs: &fs,
            probe: &probe,
            env: &empty_env,
            platform: &mac,
        },
    );
    check(c_ok.is_ok(), "EdgCBackend succeeds when macro present")?;
    Ok(())
}

/// Tests `EdgGccBackend` across `libedg_gcc_eh_rt.a`, `EDG_LIBGCCJIT_PATH`, and Homebrew `libgccjit` discovery.
#[test]
fn edg_gcc_companion_eh_runtime_and_libgccjit_discovery() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let cid = CompilerId::try_new("edg-gcc")?;
    let fs = InMemoryFileSystem::new();
    let mut probe = MockSystemProbe::new();
    let empty_env = MapEnvLookup::new();
    let c_exe = PathBuf::from("/sib/edg/build/bin/cpfe");

    // EdgGccBackend: exercise parentless (`""`), shallow (`"/cpfe"`), and nested (`"/sib/edg/build/bin/cpfe"`) paths
    for p in [Path::new(""), Path::new("/cpfe"), c_exe.as_path()] {
        probe.register_probe_with_args(
            p.to_path_buf(),
            vec![CommandArg::try_new("--dump_configuration")?],
            Ok("#define BACK_END_IS_GCC_GEN_BE 1\n".to_string()),
        );
    }
    check(
        resolve_companion_artifacts(
            &cid,
            CompanionLayout::EdgGccBackend,
            Path::new(""),
            Path::new("/sib/edg"),
            CompanionCheckContext {
                fs: &fs,
                probe: &probe,
                env: &empty_env,
                platform: &mac,
            },
        )
        .is_err()
            && resolve_companion_artifacts(
                &cid,
                CompanionLayout::EdgGccBackend,
                Path::new("/cpfe"),
                Path::new("/sib/edg"),
                CompanionCheckContext {
                    fs: &fs,
                    probe: &probe,
                    env: &empty_env,
                    platform: &mac,
                },
            )
            .is_err(),
        "EdgGccBackend fails cleanly when libedg_gcc_eh_rt.a is missing",
    )?;

    // Add `libedg_gcc_eh_rt.a` under `install_root/lib`, test missing `libgccjit` across empty/whitespace/nonexistent `EDG_LIBGCCJIT_PATH`
    fs.write_bytes(Path::new("/sib/edg/lib/libedg_gcc_eh_rt.a"), b"ar")?;
    for bad_env_val in ["   ", "/missing/libgccjit.0.dylib"] {
        let bad_env = MapEnvLookup::new().with_var("EDG_LIBGCCJIT_PATH", bad_env_val);
        check(
            matches!(
                resolve_companion_artifacts(
                    &cid,
                    CompanionLayout::EdgGccBackend,
                    Path::new(""),
                    Path::new("/sib/edg"),
                    CompanionCheckContext { fs: &fs, probe: &probe, env: &bad_env, platform: &mac },
                ),
                Err(ref msg) if msg.contains("libgccjit")
            ),
            "missing libgccjit rejected",
        )?;
    }

    fs.write_bytes(Path::new("/custom/libgccjit.0.dylib"), b"dylib")?;
    let explicit_env =
        MapEnvLookup::new().with_var("EDG_LIBGCCJIT_PATH", " /custom/libgccjit.0.dylib ");
    let (_, env_from_explicit) = lift(resolve_companion_artifacts(
        &cid,
        CompanionLayout::EdgGccBackend,
        &c_exe,
        Path::new("/sib/edg"),
        CompanionCheckContext {
            fs: &fs,
            probe: &probe,
            env: &explicit_env,
            platform: &mac,
        },
    ))?;
    fs.write_bytes(
        Path::new("/opt/homebrew/opt/libgccjit/lib/gcc/current/libgccjit.0.dylib"),
        b"dylib",
    )?;
    let (_, env_from_brew) = lift(resolve_companion_artifacts(
        &cid,
        CompanionLayout::EdgGccBackend,
        &c_exe,
        Path::new("/sib/edg"),
        CompanionCheckContext {
            fs: &fs,
            probe: &probe,
            env: &empty_env,
            platform: &mac,
        },
    ))?;
    check(
        env_from_explicit
            .values()
            .any(|v| v.as_str() == "/custom/libgccjit.0.dylib")
            && env_from_brew
                .values()
                .any(|v| v.as_str().contains("libgccjit.0.dylib")),
        "explicit and Homebrew libgccjit wired into extra_env",
    )
}

/// Tests that `CompanionLayout::EdgCpBackend` rejects `cpfe-cp` binaries lacking `BACK_END_IS_CP_GEN_BE`.
#[test]
fn edg_cp_backend_rejects_broken_dump_configuration() -> Result<()> {
    let cid = CompilerId::try_new("edgxx-cp-clangxx")?;
    let mac_arm = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let fs = InMemoryFileSystem::new();
    let env = MapEnvLookup::new();
    let empty_probe = MockSystemProbe::new();
    check(
        resolve_companion_artifacts(
            &cid,
            CompanionLayout::EdgCpBackend,
            Path::new("/sib/edg/build-rel/bin/cpfe-cp"),
            Path::new("/sib/edg"),
            CompanionCheckContext {
                fs: &fs,
                probe: &empty_probe,
                env: &env,
                platform: &mac_arm,
            },
        )
        .is_err(),
        "EdgCpBackend rejects broken or non-CP_GEN_BE cpfe-cp executable",
    )
}

/// Tests `CompanionLayout::EdgCpBackend` (`discover_edg_cp_sys_includes` and `parse_preprocessor_sys_includes`)
/// across macOS (`aarch64` & `x86_64`), Windows, Linux, `host_stl_predef.h`, and framework filtering.
#[test]
fn edg_cp_backend_sys_include_discovery_across_all_platforms() -> Result<()> {
    let cid = CompilerId::try_new("edgxx-cp-clangxx")?;
    let mac_arm = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let mac_x64 = PlatformInfo::new(OsKind::MacOs, ArchKind::X86_64);
    let win_x64 = PlatformInfo::new(OsKind::Windows, ArchKind::X86_64);
    let linux_x64 = PlatformInfo::new(OsKind::Linux, ArchKind::X86_64);

    let fs = InMemoryFileSystem::new();
    let env = MapEnvLookup::new();
    let mut empty_probe = MockSystemProbe::new();
    let cp_exe = PathBuf::from("/sib/edg/build-rel/bin/cpfe-cp");
    let root_dir = Path::new("/sib/edg");
    let dump_args = vec![CommandArg::try_new("--dump_configuration")?];
    for registered_cp in [PathBuf::new(), PathBuf::from("/cpfe-cp"), cp_exe.clone()] {
        empty_probe.register_probe_with_args(
            registered_cp,
            dump_args.clone(),
            Ok("#define BACK_END_IS_CP_GEN_BE 1\n".to_string()),
        );
    }

    // 1. No host C++ compiler on `probe`, exercising Mac (`clangxx` & `gxx`), Windows, and Linux
    let gxx_cid = CompilerId::try_new("edgxx-cp-gxx")?;
    for (active_cid, plat, exe_p, expected_flag) in [
        (&cid, &mac_arm, Path::new(""), "--target=macos_arm64"),
        (
            &cid,
            &mac_x64,
            Path::new("/cpfe-cp"),
            "--target=macos_x86_64",
        ),
        (&cid, &mac_arm, cp_exe.as_path(), "--clang"),
        (&gxx_cid, &mac_arm, cp_exe.as_path(), "--g++"),
        (&cid, &win_x64, cp_exe.as_path(), "--microsoft"),
        (&cid, &linux_x64, cp_exe.as_path(), "--g++"),
    ] {
        let (flags, _) = lift(resolve_companion_artifacts(
            active_cid,
            CompanionLayout::EdgCpBackend,
            exe_p,
            root_dir,
            CompanionCheckContext {
                fs: &fs,
                probe: &empty_probe,
                env: &env,
                platform: plat,
            },
        ))?;
        check(
            flags.iter().any(|f| f.as_str() == expected_flag),
            "platform dialect flag injected for cpfe-cp",
        )?;
    }

    // 2. Host `clang++` present, `-E -x c++ - -v` fails -> graceful fallback with both `host_stl_predef.h` locations present
    fs.write_bytes(
        Path::new("/sib/edg/build-rel/tests/gcc_be/host_stl_predef.h"),
        b"// predef 1\n",
    )?;
    fs.write_bytes(
        Path::new("/sib/edg/include_c++/host_stl_predef.h"),
        b"// predef 2\n",
    )?;
    let mut cxx_probe = MockSystemProbe::new();
    cxx_probe.register_probe_with_args(
        cp_exe.clone(),
        dump_args,
        Ok("#define BACK_END_IS_CP_GEN_BE 1\n".to_string()),
    );
    let clangxx_path = PathBuf::from("/usr/bin/clang++");
    cxx_probe.register_binary("clang++", clangxx_path.clone(), "clang version 19.1.0");
    let query_args = vec![
        CommandArg::try_new("-E")?,
        CommandArg::try_new("-x")?,
        CommandArg::try_new("c++")?,
        CommandArg::try_new("-")?,
        CommandArg::try_new("-v")?,
    ];
    cxx_probe.register_probe_with_args(
        clangxx_path,
        query_args,
        Err("preprocessor failed".to_string()),
    );
    let (predef_flags, _) = lift(resolve_companion_artifacts(
        &cid,
        CompanionLayout::EdgCpBackend,
        &cp_exe,
        root_dir,
        CompanionCheckContext {
            fs: &fs,
            probe: &cxx_probe,
            env: &env,
            platform: &mac_arm,
        },
    ))?;
    check(
        predef_flags
            .iter()
            .filter(|f| f.as_str().starts_with("--preinclude="))
            .count()
            == 2,
        "both build-tree and root host_stl_predef.h preincludes injected",
    )?;
    verify_edg_cp_preprocessor_parsing(&cid, &cp_exe, root_dir, &fs, &mut cxx_probe, &env, &mac_arm)
}

/// Verifies `parse_preprocessor_sys_includes` across closed and unclosed `#include <...>` blocks.
///
/// # Arguments
///
/// * `cid` - Compiler identifier.
/// * `cp_exe` - `cpfe-cp` binary path.
/// * `root_dir` - Sibling repository root.
/// * `fs` - Virtual filesystem.
/// * `cxx_probe` - Mutable mock system probe.
/// * `env` - Mock environment lookup.
/// * `mac_arm` - macOS arm64 platform descriptor.
///
/// # Errors
///
/// Returns [`Error`] if include-path extraction fails.
fn verify_edg_cp_preprocessor_parsing(
    cid: &CompilerId,
    cp_exe: &Path,
    root_dir: &Path,
    fs: &InMemoryFileSystem,
    cxx_probe: &mut MockSystemProbe,
    env: &MapEnvLookup,
    mac_arm: &PlatformInfo,
) -> Result<()> {
    let linux_x64 = PlatformInfo::new(OsKind::Linux, ArchKind::X86_64);
    let clangxx_path = PathBuf::from("/usr/bin/clang++");
    let query_args = vec![
        CommandArg::try_new("-E")?,
        CommandArg::try_new("-x")?,
        CommandArg::try_new("c++")?,
        CommandArg::try_new("-")?,
        CommandArg::try_new("-v")?,
    ];
    fs.create_dir_all(Path::new("/usr/include/c++/v1"))?;
    fs.create_dir_all(Path::new("/usr/local/include"))?;
    let verbose_with_end = concat!(
        "Apple clang version 17.0.0\n",
        "#include \"...\" search starts here:\n",
        "#include <...> search starts here:\n",
        "   \n",
        " /usr/include/c++/v1\n",
        " /System/Library/Frameworks (framework directory)\n",
        " /missing/include/dir\n",
        " /usr/local/include\n",
        "End of search list.\n",
        " /ignored/after/end\n",
    );
    cxx_probe.register_probe_with_args(
        clangxx_path.clone(),
        query_args.clone(),
        Ok(verbose_with_end.to_string()),
    );
    let (sys_flags, _) = lift(resolve_companion_artifacts(
        cid,
        CompanionLayout::EdgCpBackend,
        cp_exe,
        root_dir,
        CompanionCheckContext {
            fs,
            probe: cxx_probe,
            env,
            platform: mac_arm,
        },
    ))?;
    check(
        sys_flags
            .iter()
            .any(|f| f.as_str() == "/usr/include/c++/v1")
            && sys_flags.iter().any(|f| f.as_str() == "/usr/local/include")
            && !sys_flags
                .iter()
                .any(|f| f.as_str().contains("framework directory")),
        "existing sys_include dirs added and framework/missing dirs skipped",
    )?;

    cxx_probe.register_probe_with_args(
        clangxx_path,
        query_args,
        Ok("#include <...> search starts here:\n /usr/include/c++/v1\n".to_string()),
    );
    let (unclosed_flags, _) = lift(resolve_companion_artifacts(
        cid,
        CompanionLayout::EdgCpBackend,
        cp_exe,
        root_dir,
        CompanionCheckContext {
            fs,
            probe: cxx_probe,
            env,
            platform: &linux_x64,
        },
    ))?;
    check(
        unclosed_flags
            .iter()
            .any(|f| f.as_str() == "/usr/include/c++/v1"),
        "unclosed search block still collects existing include dirs",
    )
}

/// Tests multi-flavor Tier-2 GitHub Release caching (`<matched_prefix>-<triple>`, `.cbench-toolchain-<id>.json`,
/// and `latest-<id>-<triple>.json`) across `UseCached`, `OfflineCacheOnly`, `ForceRefresh`, and fallback prefixes.
#[test]
fn edg_flavored_github_release_cache_slots_and_refresh_policies() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let edg_c_id = CompilerId::try_new("edg-llvm")?;
    let edg_cxx_id = CompilerId::try_new("edgxx-llvm")?;
    let cpfe_bins = [BinaryName::try_new("cpfe")?];
    let edgxx_bins = [BinaryName::try_new("edg++")?];
    let prefixes = vec![
        ReleaseAssetPrefix::try_new("edgcpp+llvm+gcc")?,
        ReleaseAssetPrefix::try_new("edgcpp+llvm")?,
    ];
    let edg_src = MaintainedSourceSpec::new(
        SiblingDirName::try_new("edgcpp-compiler")?,
        GithubRepoSlug::try_new("SamuelMarks/edgcpp-compiler")?,
        CompanionLayout::EdgLlvmBackend,
    )
    .with_asset_prefixes(prefixes);

    let fs = InMemoryFileSystem::new();
    let mut probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let mut http = MockReleaseHttpClient::new(&fs);

    // 1. Unified `edgcpp+llvm+gcc` archive downloaded once, cached per-compiler under `edgcpp+llvm+gcc-aarch64-apple-darwin`
    let combo_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/edgcpp-compiler/releases/download/v6.7.0/edgcpp+llvm+gcc-v6.7.0-macos-aarch64.tar.gz",
    )?;
    http.register_text(
        edg_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v6.7.0","assets":[
            {"name":"edgcpp+llvm+gcc-v6.7.0-macos-aarch64.tar.gz","browser_download_url":"https://github.com/SamuelMarks/edgcpp-compiler/releases/download/v6.7.0/edgcpp+llvm+gcc-v6.7.0-macos-aarch64.tar.gz"}
        ]}"#,
    );
    http.register_binary(combo_url, b"edg_tar".to_vec());

    let slot_dir = PathBuf::from(
        "/cache_edg/toolchains/SamuelMarks-edgcpp-compiler/v6.7.0/edgcpp+llvm+gcc-aarch64-apple-darwin",
    );
    for rel_bin in ["bin/cpfe", "bin/edg++"] {
        probe.register_probe_with_args(
            slot_dir.join(rel_bin),
            vec![CommandArg::try_new("--dump_configuration")?],
            Ok("#define BACK_END_IS_LLVM_GEN_BE 1\n".to_string()),
        );
    }
    let extractor = MockArchiveExtractor::new(&fs)
        .with_file("bin/cpfe", b"cpfe_bin")
        .with_file("bin/edg++", b"edgxx_bin");

    let base_req = GithubReleaseRequest {
        compiler_id: &edg_c_id,
        binaries: &cpfe_bins,
        source: &edg_src,
        cache_root: Path::new("/cache_edg"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::UseCached,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        probe: &probe,
        env: &env,
        http: &http,
        extractor: &extractor,
        platform: &mac,
    };
    let hit1 = resolve_github_latest_release(&base_req)?;
    check(
        hit1.executable == slot_dir.join("bin/cpfe")
            && fs.exists(&slot_dir.join(".cbench-toolchain-edg-llvm.json"))
            && fs.exists(Path::new(
                "/cache_edg/toolchains/SamuelMarks-edgcpp-compiler/latest-edg-llvm-aarch64-apple-darwin.json",
            )),
        "edg-llvm unpacked into shared edgcpp+llvm+gcc slot with per-id receipt",
    )?;

    // Cached fast-path (`UseCached` and `OfflineCacheOnly`) + `ForceRefresh` tag-slot reuse + sibling `edgxx-llvm`
    let hit_cached = resolve_github_latest_release(&GithubReleaseRequest {
        network_policy: NetworkPolicy::OfflineCacheOnly,
        ..base_req
    })?;
    let hit_refresh = resolve_github_latest_release(&GithubReleaseRequest {
        cache_refresh: CacheRefreshPolicy::ForceRefresh,
        ..base_req
    })?;
    let hit_cxx = resolve_github_latest_release(&GithubReleaseRequest {
        compiler_id: &edg_cxx_id,
        binaries: &edgxx_bins,
        ..base_req
    })?;
    check(
        hit_cached.executable == hit1.executable
            && hit_refresh.executable == hit1.executable
            && hit_cxx.executable == slot_dir.join("bin/edg++")
            && fs.exists(&slot_dir.join(".cbench-toolchain-edgxx-llvm.json")),
        "per-id receipts coexist in shared flavor directory",
    )?;
    Ok(())
}

/// Tests fallback to the second `ReleaseAssetPrefix` (`edgcpp+llvm`) when unified `edgcpp+llvm+gcc` is absent.
#[test]
fn edg_flavored_github_release_second_prefix_fallback() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let edg_c_id = CompilerId::try_new("edg-llvm")?;
    let cpfe_bins = [BinaryName::try_new("cpfe")?];
    let edg_src = MaintainedSourceSpec::new(
        SiblingDirName::try_new("edgcpp-compiler")?,
        GithubRepoSlug::try_new("SamuelMarks/edgcpp-compiler")?,
        CompanionLayout::EdgLlvmBackend,
    )
    .with_asset_prefixes(vec![
        ReleaseAssetPrefix::try_new("edgcpp+llvm+gcc")?,
        ReleaseAssetPrefix::try_new("edgcpp+llvm")?,
    ]);
    let fs = InMemoryFileSystem::new();
    let mut probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    let extractor = MockArchiveExtractor::new(&fs).with_file("bin/cpfe", b"cpfe_bin");
    let single_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/edgcpp-compiler/releases/download/v6.7.1/edgcpp+llvm-v6.7.1-macos-aarch64.tar.gz",
    )?;
    http.register_text(
        edg_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v6.7.1","assets":[
            {"name":"edgcpp+llvm-v6.7.1-macos-aarch64.tar.gz","browser_download_url":"https://github.com/SamuelMarks/edgcpp-compiler/releases/download/v6.7.1/edgcpp+llvm-v6.7.1-macos-aarch64.tar.gz"}
        ]}"#,
    );
    http.register_binary(single_url, b"llvm_only_tar".to_vec());
    let single_slot = PathBuf::from(
        "/cache_edg2/toolchains/SamuelMarks-edgcpp-compiler/v6.7.1/edgcpp+llvm-aarch64-apple-darwin",
    );
    probe.register_probe_with_args(
        single_slot.join("bin/cpfe"),
        vec![CommandArg::try_new("--dump_configuration")?],
        Ok("#define BACK_END_IS_LLVM_GEN_BE 1\n".to_string()),
    );
    let hit_single = resolve_github_latest_release(&GithubReleaseRequest {
        compiler_id: &edg_c_id,
        binaries: &cpfe_bins,
        source: &edg_src,
        cache_root: Path::new("/cache_edg2"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::ForceRefresh,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        probe: &probe,
        env: &env,
        http: &http,
        extractor: &extractor,
        platform: &mac,
    })?;
    check(
        hit_single.executable == single_slot.join("bin/cpfe"),
        "second flavor prefix edgcpp+llvm resolves into matching slot directory",
    )?;

    Ok(())
}

/// Tests multi-flavor fallback when `edgcpp+llvm+gcc` fails companion checks on the host.
#[test]
fn edg_flavored_github_release_companion_failure_falls_back_to_secondary_flavor() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let edg_c_id = CompilerId::try_new("edg-llvm")?;
    let cpfe_bins = [BinaryName::try_new("cpfe")?];
    let edg_src = MaintainedSourceSpec::new(
        SiblingDirName::try_new("edgcpp-compiler")?,
        GithubRepoSlug::try_new("SamuelMarks/edgcpp-compiler")?,
        CompanionLayout::EdgLlvmBackend,
    )
    .with_asset_prefixes(vec![
        ReleaseAssetPrefix::try_new("edgcpp+llvm+gcc")?,
        ReleaseAssetPrefix::try_new("edgcpp+llvm")?,
    ]);

    let fs = InMemoryFileSystem::new();
    let mut probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let mut http = MockReleaseHttpClient::new(&fs);
    let extractor = MockArchiveExtractor::new(&fs).with_file("bin/cpfe", b"cpfe_bin");

    let combo_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/edgcpp-compiler/releases/download/v7.0.2/edgcpp+llvm+gcc-v7.0.2-macos-aarch64.tar.gz",
    )?;
    let llvm_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/edgcpp-compiler/releases/download/v7.0.2/edgcpp+llvm-v7.0.2-macos-aarch64.tar.gz",
    )?;
    http.register_text(
        edg_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v7.0.2","assets":[
            {"name":"edgcpp+llvm+gcc-v7.0.2-macos-aarch64.tar.gz","browser_download_url":"https://github.com/SamuelMarks/edgcpp-compiler/releases/download/v7.0.2/edgcpp+llvm+gcc-v7.0.2-macos-aarch64.tar.gz"},
            {"name":"edgcpp+llvm-v7.0.2-macos-aarch64.tar.gz","browser_download_url":"https://github.com/SamuelMarks/edgcpp-compiler/releases/download/v7.0.2/edgcpp+llvm-v7.0.2-macos-aarch64.tar.gz"}
        ]}"#,
    );
    http.register_binary(combo_url, b"combo_tar".to_vec());
    http.register_binary(llvm_url, b"llvm_tar".to_vec());

    let combo_slot = PathBuf::from(
        "/cache_edg_fb/toolchains/SamuelMarks-edgcpp-compiler/v7.0.2/edgcpp+llvm+gcc-aarch64-apple-darwin",
    );
    let llvm_slot = PathBuf::from(
        "/cache_edg_fb/toolchains/SamuelMarks-edgcpp-compiler/v7.0.2/edgcpp+llvm-aarch64-apple-darwin",
    );
    let dump_args = vec![CommandArg::try_new("--dump_configuration")?];

    // Subcase A: `edgcpp+llvm+gcc` fails dynamic link (`libgccjit`), `edgcpp+llvm` succeeds!
    probe.register_probe_with_args(
        combo_slot.join("bin/cpfe"),
        dump_args.clone(),
        Err("dyld: Library not loaded: libgccjit.0.dylib".to_string()),
    );
    probe.register_probe_with_args(
        llvm_slot.join("bin/cpfe"),
        dump_args.clone(),
        Ok("#define BACK_END_IS_LLVM_GEN_BE 1\n".to_string()),
    );

    let resolved = resolve_github_latest_release(&GithubReleaseRequest {
        compiler_id: &edg_c_id,
        binaries: &cpfe_bins,
        source: &edg_src,
        cache_root: Path::new("/cache_edg_fb"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::ForceRefresh,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        probe: &probe,
        env: &env,
        http: &http,
        extractor: &extractor,
        platform: &mac,
    })?;
    check(
        resolved.executable == llvm_slot.join("bin/cpfe"),
        "falls back from broken edgcpp+llvm+gcc to working edgcpp+llvm flavor",
    )?;

    // Subcase B: all matching candidate flavors fail companion verification -> returns Err
    let mut all_fail_probe = MockSystemProbe::new();
    let fail_cache_root = Path::new("/cache_edg_all_fail");
    for prefix in ["edgcpp+llvm+gcc", "edgcpp+llvm"] {
        let bin_p = fail_cache_root
            .join("toolchains/SamuelMarks-edgcpp-compiler/v7.0.2")
            .join(format!("{prefix}-aarch64-apple-darwin/bin/cpfe"));
        all_fail_probe.register_probe_with_args(
            bin_p,
            dump_args.clone(),
            Err("dynamic linker failure".to_string()),
        );
    }
    check(
        resolve_github_latest_release(&GithubReleaseRequest {
            compiler_id: &edg_c_id,
            binaries: &cpfe_bins,
            source: &edg_src,
            cache_root: fail_cache_root,
            network_policy: NetworkPolicy::AllowNetwork,
            cache_refresh: CacheRefreshPolicy::ForceRefresh,
            checksum_policy: ChecksumPolicy::SkipChecksum,
            fs: &fs,
            probe: &all_fail_probe,
            env: &env,
            http: &http,
            extractor: &extractor,
            platform: &mac,
        })
        .is_err(),
        "returns Err when every candidate flavor fails companion verification",
    )
}

/// Test [`ReleaseHttpClient`] returning a non-[`Error::GithubApi`] error from [`Self::get_text`].
#[derive(Debug)]
struct NonGithubErrorHttpClient;

impl ReleaseHttpClient for NonGithubErrorHttpClient {
    /// Returns [`Error::ConfigValidation`] to exercise non-API error passthrough in [`MemoizingReleaseHttpClient`].
    ///
    /// # Arguments
    ///
    /// * `_repo` - Unused repository slug.
    /// * `_url` - Unused request URL.
    ///
    /// # Returns
    ///
    /// Always returns `Err(Error::ConfigValidation)`.
    ///
    /// # Errors
    ///
    /// Always returns [`Error::ConfigValidation`].
    fn get_text(&self, _repo: &GithubRepoSlug, _url: &DownloadUrl) -> Result<String> {
        Err(Error::ConfigValidation {
            message: "synthetic non-github-api failure".to_string(),
        })
    }

    /// No-op binary download implementation for trait completeness.
    ///
    /// # Arguments
    ///
    /// * `_compiler_id` - Unused compiler identifier.
    /// * `_url` - Unused download URL.
    /// * `_dest_path` - Unused destination path.
    ///
    /// # Returns
    ///
    /// Always returns `Ok(())`.
    ///
    /// # Errors
    ///
    /// Never returns an error.
    fn download_to_path(
        &self,
        _compiler_id: &CompilerId,
        _url: &DownloadUrl,
        _dest_path: &Path,
    ) -> Result<()> {
        Ok(())
    }
}

/// Tests [`MemoizingReleaseHttpClient`] URL caching across `Ok`, `GithubApi`, non-API errors, and binary downloads.
#[test]
fn memoizing_release_http_client_caches_responses_and_errors() -> Result<()> {
    let rook_id = CompilerId::try_new("rook")?;
    let rook_repo = GithubRepoSlug::try_new("SamuelMarks/rook")?;
    let api_url = rook_repo.latest_release_api_url();
    let miss_url =
        DownloadUrl::try_new("https://api.github.com/repos/SamuelMarks/missing/releases/latest")?;
    let v1_bin_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.1.0/rook-v0.1.0-aarch64-apple-darwin.tar.gz",
    )?;

    let mem_fs = InMemoryFileSystem::new();
    let mut raw_http = MockReleaseHttpClient::new(&mem_fs);
    raw_http.register_text(api_url.clone(), r#"{"tag_name":"v0.1.0"}"#);
    raw_http.register_binary(v1_bin_url.clone(), b"archive_v1".to_vec());
    let memo = MemoizingReleaseHttpClient::new(&raw_http);
    check(
        memo.get_text(&rook_repo, &api_url)? == r#"{"tag_name":"v0.1.0"}"#
            && memo.get_text(&rook_repo, &api_url)? == r#"{"tag_name":"v0.1.0"}"#
            && raw_http.request_count() == 1,
        "MemoizingReleaseHttpClient caches Ok text response",
    )?;
    check(
        matches!(
            memo.get_text(&rook_repo, &miss_url),
            Err(Error::GithubApi {
                status_code: Some(404),
                ..
            })
        ) && matches!(
            memo.get_text(&rook_repo, &miss_url),
            Err(Error::GithubApi {
                status_code: Some(404),
                ..
            })
        ) && raw_http.request_count() == 2,
        "MemoizingReleaseHttpClient caches GithubApi error response",
    )?;
    memo.download_to_path(&rook_id, &v1_bin_url, Path::new("/dl/rook.tar.gz"))?;
    check(
        mem_fs.exists(Path::new("/dl/rook.tar.gz")) && raw_http.request_count() == 3,
        "MemoizingReleaseHttpClient delegates download_to_path",
    )?;
    let non_gh = NonGithubErrorHttpClient;
    non_gh.download_to_path(&rook_id, &v1_bin_url, Path::new("/dl/noop"))?;
    let memo_non_gh = MemoizingReleaseHttpClient::new(&non_gh);
    check(
        matches!(
            memo_non_gh.get_text(&rook_repo, &api_url),
            Err(Error::ConfigValidation { .. })
        ),
        "MemoizingReleaseHttpClient passes through non-GithubApi errors",
    )
}

/// Tests [`CacheRefreshPolicy::CheckLatest`] cold-cache install, same-tag slot reuse, and automatic upgrade on new tag.
#[test]
fn check_latest_auto_upgrades_and_reuses_same_tag_slot() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let api_url = rook_src.github_repo.latest_release_api_url();
    let v1_bin_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.1.0/rook-v0.1.0-aarch64-apple-darwin.tar.gz",
    )?;
    let v2_bin_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz",
    )?;

    let fs = InMemoryFileSystem::new();
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let extractor = MockArchiveExtractor::new(&fs).with_file("bin/rook", b"rook_exe");

    let mut v1_http = MockReleaseHttpClient::new(&fs);
    v1_http.register_text(
        api_url.clone(),
        r#"{"tag_name":"v0.1.0","assets":[{"name":"rook-v0.1.0-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.1.0/rook-v0.1.0-aarch64-apple-darwin.tar.gz"}]}"#,
    );
    v1_http.register_binary(v1_bin_url, b"tar_v1".to_vec());
    let base_req = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &rook_src,
        cache_root: Path::new("/cache"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::CheckLatest,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        probe: &probe,
        env: &env,
        http: &v1_http,
        extractor: &extractor,
        platform: &mac,
    };
    let v1_resolved = resolve_github_latest_release(&base_req)?;
    let v1_again = resolve_github_latest_release(&base_req)?;
    check(
        v1_resolved.origin.summary_label() == "github-release (SamuelMarks/rook@v0.1.0)"
            && v1_again == v1_resolved
            && v1_http.request_count() == 3,
        "CheckLatest installs v0.1.0 then reuses slot without re-downloading",
    )?;

    let mut v2_http = MockReleaseHttpClient::new(&fs);
    v2_http.register_text(
        api_url,
        r#"{"tag_name":"v0.2.0","assets":[{"name":"rook-v0.2.0-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz"}]}"#,
    );
    v2_http.register_binary(v2_bin_url, b"tar_v2".to_vec());
    let v2_resolved = resolve_github_latest_release(&GithubReleaseRequest {
        http: &v2_http,
        ..base_req
    })?;
    check(
        v2_resolved.origin.summary_label() == "github-release (SamuelMarks/rook@v0.2.0)",
        "CheckLatest automatically upgrades to v0.2.0",
    )
}

/// Tests [`CacheRefreshPolicy::CheckLatest`] fallback on transient `GithubApi` errors vs cold-cache, 404, `ForceRefresh`, and corrupt receipts.
#[test]
fn check_latest_falls_back_on_transient_api_errors() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let api_url = rook_src.github_repo.latest_release_api_url();
    let v2_bin_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz",
    )?;

    let fs = InMemoryFileSystem::new();
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let extractor = MockArchiveExtractor::new(&fs).with_file("bin/rook", b"rook_exe");

    let mut err_http = MockReleaseHttpClient::new(&fs);
    err_http.register_text_error(api_url.clone(), Some(503), "service unavailable");
    let base_req = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &rook_src,
        cache_root: Path::new("/cache"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::CheckLatest,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        probe: &probe,
        env: &env,
        http: &err_http,
        extractor: &extractor,
        platform: &mac,
    };
    check(
        matches!(
            resolve_github_latest_release(&base_req),
            Err(Error::GithubApi {
                status_code: Some(503),
                ..
            })
        ),
        "CheckLatest propagates GithubApi error on cold cache",
    )?;

    let mut v2_http = MockReleaseHttpClient::new(&fs);
    v2_http.register_text(
        api_url,
        r#"{"tag_name":"v0.2.0","assets":[{"name":"rook-v0.2.0-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.2.0/rook-v0.2.0-aarch64-apple-darwin.tar.gz"}]}"#,
    );
    v2_http.register_binary(v2_bin_url, b"tar_v2".to_vec());
    let v2_resolved = resolve_github_latest_release(&GithubReleaseRequest {
        http: &v2_http,
        ..base_req
    })?;
    check(
        resolve_github_latest_release(&base_req)? == v2_resolved,
        "CheckLatest falls back to cached v0.2.0 on transient GithubApi error",
    )?;
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                cache_refresh: CacheRefreshPolicy::ForceRefresh,
                ..base_req
            }),
            Err(Error::GithubApi { .. })
        ) && matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                http: &MockReleaseHttpClient::new(&fs),
                ..base_req
            }),
            Err(Error::NoTaggedReleaseFound { .. })
        ),
        "ForceRefresh surfaces GithubApi and CheckLatest does not mask 404",
    )?;

    fs.write_bytes(
        Path::new("/cache/toolchains/SamuelMarks-rook/latest-aarch64-apple-darwin.json"),
        b"{bad json",
    )?;
    check(
        matches!(
            resolve_github_latest_release(&base_req),
            Err(Error::ToolchainCache { .. })
        ),
        "CheckLatest surfaces corrupt latest receipt error during API fallback",
    )
}

/// Tests `/releases/latest` 404 fallback to `/releases?per_page=10` (draft skip, prerelease hit, empty list, bad JSON, and 502).
#[test]
fn tier2_github_releases_list_fallback_for_tagged_prereleases() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let rook_src = maintained_spec(
        "rook",
        "SamuelMarks/rook",
        CompanionLayout::StandaloneBinary,
    )?;
    let list_url = rook_src.github_repo.releases_list_api_url();
    let rc_bin_url = DownloadUrl::try_new(
        "https://github.com/SamuelMarks/rook/releases/download/v0.1.0-rc.1/rook-v0.1.0-rc.1-aarch64-apple-darwin.tar.gz",
    )?;

    let fs = InMemoryFileSystem::new();
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let extractor = MockArchiveExtractor::new(&fs).with_file("pkg/bin/rook", b"rook_exe");

    let mut http_502 = MockReleaseHttpClient::new(&fs);
    http_502.register_text_error(list_url.clone(), Some(502), "bad gateway on releases list");
    let base_req = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &rook_src,
        cache_root: Path::new("/slot_cache"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::ForceRefresh,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        probe: &probe,
        env: &env,
        http: &http_502,
        extractor: &extractor,
        platform: &mac,
    };
    check(
        matches!(
            resolve_github_latest_release(&base_req),
            Err(Error::GithubApi {
                status_code: Some(502),
                ..
            })
        ),
        "non-404 error on /releases?per_page=10 propagates",
    )?;

    let mut http_bad_json = MockReleaseHttpClient::new(&fs);
    http_bad_json.register_text(list_url.clone(), "{not_an_array");
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                http: &http_bad_json,
                ..base_req
            }),
            Err(Error::Json(_))
        ),
        "malformed JSON on /releases?per_page=10 returns Error::Json",
    )?;

    let mut http_drafts_only = MockReleaseHttpClient::new(&fs);
    http_drafts_only.register_text(list_url.clone(), r#"[{"tag_name":"v0.1.0","draft":true}]"#);
    check(
        matches!(
            resolve_github_latest_release(&GithubReleaseRequest {
                http: &http_drafts_only,
                ..base_req
            }),
            Err(Error::NoTaggedReleaseFound { .. })
        ),
        "draft-only /releases?per_page=10 returns NoTaggedReleaseFound",
    )?;

    let mut http_rc = MockReleaseHttpClient::new(&fs);
    http_rc.register_text(
        list_url,
        r#"[{"tag_name":"v0.1.0-draft","draft":true},{"tag_name":"v0.1.0-rc.1","prerelease":true,"draft":false,"assets":[{"name":"rook-v0.1.0-rc.1-aarch64-apple-darwin.tar.gz","browser_download_url":"https://github.com/SamuelMarks/rook/releases/download/v0.1.0-rc.1/rook-v0.1.0-rc.1-aarch64-apple-darwin.tar.gz"}]}]"#,
    );
    http_rc.register_binary(rc_bin_url, b"rc_tar".to_vec());
    let resolved_rc = resolve_github_latest_release(&GithubReleaseRequest {
        http: &http_rc,
        ..base_req
    })?;
    check(
        resolved_rc.origin.summary_label() == "github-release (SamuelMarks/rook@v0.1.0-rc.1)",
        "404 on /releases/latest falls back to newest non-draft tagged release",
    )
}

/// Tests shared `.cbench-archive.json` slot extraction reuse and invalidation across sibling compiler pipelines.
#[test]
fn tier2_github_shared_archive_slot_reuse_and_invalidation() -> Result<()> {
    let mac = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let rook_id = CompilerId::try_new("rook")?;
    let rook_jit_id = CompilerId::try_new("rook-jit")?;
    let rook_bins = [BinaryName::try_new("rook")?];
    let fs = InMemoryFileSystem::new();
    let probe = MockSystemProbe::new();
    let env = MapEnvLookup::new();
    let edg_src = MaintainedSourceSpec::new(
        SiblingDirName::try_new("edgcpp-compiler-multibackend")?,
        GithubRepoSlug::try_new("SamuelMarks/edgcpp-compiler")?,
        CompanionLayout::StandaloneBinary,
    )
    .with_asset_prefixes(vec![ReleaseAssetPrefix::try_new("edgcpp+llvm")?]);
    let mut edg_http = MockReleaseHttpClient::new(&fs);
    edg_http.register_text(
        edg_src.github_repo.latest_release_api_url(),
        r#"{"tag_name":"v7.0.2","assets":[{"name":"edgcpp+llvm-v7.0.2-macos-aarch64.tar.gz","browser_download_url":"https://github.com/SamuelMarks/edgcpp-compiler/releases/download/v7.0.2/edgcpp+llvm-v7.0.2-macos-aarch64.tar.gz"}]}"#,
    );
    edg_http.register_binary(
        DownloadUrl::try_new(
            "https://github.com/SamuelMarks/edgcpp-compiler/releases/download/v7.0.2/edgcpp+llvm-v7.0.2-macos-aarch64.tar.gz",
        )?,
        b"edg_tar".to_vec(),
    );
    let edg_ext = MockArchiveExtractor::new(&fs).with_file("pkg/bin/rook", b"edg_exe");
    let base_req = GithubReleaseRequest {
        compiler_id: &rook_id,
        binaries: &rook_bins,
        source: &edg_src,
        cache_root: Path::new("/slot_cache"),
        network_policy: NetworkPolicy::AllowNetwork,
        cache_refresh: CacheRefreshPolicy::ForceRefresh,
        checksum_policy: ChecksumPolicy::SkipChecksum,
        fs: &fs,
        probe: &probe,
        env: &env,
        http: &edg_http,
        extractor: &edg_ext,
        platform: &mac,
    };
    let first_edg = resolve_github_latest_release(&base_req)?;
    let reqs_after_first = edg_http.request_count();
    let second_edg = resolve_github_latest_release(&GithubReleaseRequest {
        compiler_id: &rook_jit_id,
        ..base_req
    })?;
    check(
        first_edg.executable == second_edg.executable
            && edg_http.request_count() == reqs_after_first + 1,
        "second pipeline reuses .cbench-archive.json without re-downloading archive",
    )?;

    let archive_rec_path = Path::new(
        "/slot_cache/toolchains/SamuelMarks-edgcpp-compiler/v7.0.2/edgcpp+llvm-aarch64-apple-darwin/.cbench-archive.json",
    );
    for (idx, bad_archive_json) in [
        "{corrupt".to_string(),
        r#"{"schema_version":99,"asset_name":"edgcpp+llvm-v7.0.2-macos-aarch64.tar.gz","target_triple":"aarch64-apple-darwin","sha256":null,"install_root":"/slot_cache"}"#.to_string(),
        r#"{"schema_version":1,"asset_name":"other.tar.gz","target_triple":"aarch64-apple-darwin","sha256":null,"install_root":"/slot_cache"}"#.to_string(),
        r#"{"schema_version":1,"asset_name":"edgcpp+llvm-v7.0.2-macos-aarch64.tar.gz","target_triple":"x86_64-unknown-linux-gnu","sha256":null,"install_root":"/slot_cache"}"#.to_string(),
        r#"{"schema_version":1,"asset_name":"edgcpp+llvm-v7.0.2-macos-aarch64.tar.gz","target_triple":"aarch64-apple-darwin","sha256":null,"install_root":"/nonexistent_dir"}"#.to_string(),
    ]
    .into_iter()
    .enumerate()
    {
        fs.write_bytes(archive_rec_path, bad_archive_json.as_bytes())?;
        let dyn_id = CompilerId::try_new(format!("edg-alt-{idx}"))?;
        let reinstalled = resolve_github_latest_release(&GithubReleaseRequest {
            compiler_id: &dyn_id,
            ..base_req
        })?;
        check(
            reinstalled.executable == first_edg.executable,
            "invalid .cbench-archive.json triggers clean archive re-extraction",
        )?;
    }
    Ok(())
}
