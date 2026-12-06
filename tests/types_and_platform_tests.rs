//! Comprehensive unit tests for [`compiler_benchmarks::types`] and
//! [`compiler_benchmarks::platform`] achieving 100% function, line, and branch coverage.

use std::num::NonZeroU32;
use std::path::Path;
use std::str::FromStr;

use compiler_benchmarks::platform::{
    ArchKind, OsKind, PlatformInfo, normalize_line_endings,
    select_flavored_release_archive_asset_by, select_release_archive_asset,
};
use compiler_benchmarks::types::{
    ArchiveFormat, BackendFamily, BackendSelection, BinaryName, ByteSize, CacheRefreshPolicy,
    ChecksumPolicy, CommandArg, CompilerDisplayName, CompilerFrontend, CompilerId,
    CompilerOriginKind, DetectedVersion, DownloadUrl, DurationSeconds, EnvVarName, EnvVarValue,
    ExitStatusCode, GitCommitShort, GitWorktreeState, GithubOwner, GithubRepoName, GithubRepoSlug,
    HardwareCounter, LanguageId, NetworkPolicy, OptimizationProfile, OptimizerFamily,
    OverwritePolicy, ReleaseAssetName, ReleaseAssetPrefix, ReleaseTag, ReportFormat,
    ResolutionPolicy, RunCount, RunScope, SampleCount, Sha256Digest, SiblingBuildSystem,
    SiblingDirName, SpeedupRatio, SuiteName, TargetBuildProfilePreference, TestKind, TestName,
    TranspileStage, VerificationPolicy, WarmupCount,
};
use compiler_benchmarks::{Error, Result};

/// Returns `Ok(())` when `cond` holds, or an [`Error::ConfigValidation`] otherwise.
///
/// # Arguments
///
/// * `cond` - Predicate expected to evaluate to `true`.
/// * `msg` - Failure explanation when `cond` is `false`.
///
/// # Errors
///
/// Returns [`Error::ConfigValidation`] if `cond` is `false`.
fn check(cond: bool, msg: &str) -> Result<()> {
    if cond {
        Ok(())
    } else {
        Err(Error::ConfigValidation {
            message: msg.to_string(),
        })
    }
}

/// Tests all string/identifier newtypes on valid, invalid, and `serde` round-trip paths.
#[test]
fn identifier_newtypes_validation_and_serde() -> Result<()> {
    let suite = SuiteName::try_new("  My Suite  ")?;
    check(suite.as_str() == "My Suite", "suite trimmed")?;
    let suite_json = serde_json::to_string(&suite)?;
    let suite_back: SuiteName = serde_json::from_str(&suite_json)?;
    check(suite_back == suite, "suite serde")?;
    check(SuiteName::try_new("   ").is_err(), "empty suite")?;
    check(SuiteName::try_new("a\0b").is_err(), "nul suite")?;

    let test = TestName::try_new("fibonacci_1")?;
    check(test.as_str() == "fibonacci_1", "test as_str")?;
    let test_back: TestName = serde_json::from_str(&serde_json::to_string(&test)?)?;
    check(test_back == test, "test serde")?;
    check(TestName::try_new("").is_err(), "empty test")?;
    check(TestName::try_new(".").is_err(), "dot test")?;
    check(TestName::try_new("..").is_err(), "dotdot test")?;
    check(TestName::try_new("bad/path").is_err(), "slash test")?;

    check(LanguageId::r().as_str() == "r", "r lang")?;
    check(LanguageId::ocaml().as_str() == "ocaml", "ocaml lang")?;
    check(LanguageId::cobol().as_str() == "cobol", "cobol lang")?;
    let custom_lang = LanguageId::try_new("C++")?;
    check(custom_lang.as_str() == "c++", "c++ lang")?;
    let lang_back: LanguageId = serde_json::from_str(&serde_json::to_string(&custom_lang)?)?;
    check(lang_back == custom_lang, "lang serde")?;
    check(LanguageId::try_new("").is_err(), "empty lang")?;

    let cid = CompilerId::try_new("Nova-R")?;
    check(cid.as_str() == "nova-r", "compiler id lower")?;
    let cid_back: CompilerId = serde_json::from_str(&serde_json::to_string(&cid)?)?;
    check(cid_back == cid, "cid serde")?;
    check(CompilerId::try_new("a b").is_err(), "space cid")?;

    let dname = CompilerDisplayName::try_new("Nova R Compiler")?;
    check(dname.as_str() == "Nova R Compiler", "dname")?;
    let dname_back: CompilerDisplayName = serde_json::from_str(&serde_json::to_string(&dname)?)?;
    check(dname_back == dname, "dname serde")?;
    check(CompilerDisplayName::try_new("").is_err(), "empty dname")?;

    let bin = BinaryName::try_new("ocamlopt.opt")?;
    check(bin.as_str() == "ocamlopt.opt", "bin")?;
    let bin_back: BinaryName = serde_json::from_str(&serde_json::to_string(&bin)?)?;
    check(bin_back == bin, "bin serde")?;
    check(BinaryName::try_new("").is_err(), "empty bin")?;

    let ver = DetectedVersion::try_from_probe_output("\n  GnuCOBOL 3.2.0 \nCopyright\n")?;
    check(ver.as_str() == "GnuCOBOL 3.2.0", "ver first line")?;
    let ver_back: DetectedVersion = serde_json::from_str(&serde_json::to_string(&ver)?)?;
    check(ver_back == ver, "ver serde")?;
    check(
        DetectedVersion::try_from_probe_output(" \n \t ").is_err(),
        "blank ver",
    )?;
    check(
        DetectedVersion::try_from_probe_output("v1\0").is_err(),
        "nul ver",
    )?;

    Ok(())
}

/// Tests environment variable, command argument, and numeric/measurement value types.
#[test]
fn env_arg_and_numeric_value_types() -> Result<()> {
    let ek = EnvVarName::try_new("R_ENABLE_JIT")?;
    check(ek.as_str() == "R_ENABLE_JIT", "env key")?;
    let env_key_roundtrip: EnvVarName = serde_json::from_str(&serde_json::to_string(&ek)?)?;
    check(env_key_roundtrip == ek, "ek serde")?;
    check(EnvVarName::try_new("A=B").is_err(), "eq env key")?;
    check(EnvVarName::try_new("").is_err(), "empty env key")?;

    let ev = EnvVarValue::try_new("")?;
    check(ev.as_str().is_empty(), "empty env val allowed")?;
    let env_val_roundtrip: EnvVarValue = serde_json::from_str(&serde_json::to_string(&ev)?)?;
    check(env_val_roundtrip == ev, "ev serde")?;
    check(EnvVarValue::try_new("x\0y").is_err(), "nul env val")?;

    let arg = CommandArg::try_new("-O3")?;
    check(arg.as_str() == "-O3", "cmd arg")?;
    let arg_back: CommandArg = serde_json::from_str(&serde_json::to_string(&arg)?)?;
    check(arg_back == arg, "arg serde")?;
    check(CommandArg::try_new("bad\0arg").is_err(), "nul arg")?;

    let warm = WarmupCount::new(5);
    check(warm.get() == 5 && WarmupCount::ZERO.get() == 0, "warmup")?;
    check(WarmupCount::DEFAULT.get() == 3, "default warmup")?;

    let nz = NonZeroU32::new(4).ok_or_else(|| Error::ConfigValidation {
        message: "nonzero".to_string(),
    })?;
    let rc_from_nz = RunCount::from_nonzero(nz);
    let rc = RunCount::try_new(10)?;
    check(rc.get() == 10 && rc_from_nz.get() == 4, "run count")?;
    let rc_back: RunCount = serde_json::from_str(&serde_json::to_string(&rc)?)?;
    check(rc_back == rc, "rc serde")?;
    check(RunCount::try_new(0).is_err(), "zero run count")?;
    check(serde_json::from_str::<RunCount>("0").is_err(), "zero rc de")?;

    let sc = SampleCount::try_new(8)?;
    check(sc.get() == 8, "sample count")?;
    let sample_roundtrip: SampleCount = serde_json::from_str(&serde_json::to_string(&sc)?)?;
    check(sample_roundtrip == sc, "sc serde")?;
    check(SampleCount::try_new(0).is_err(), "zero sample count")?;

    let dur = DurationSeconds::try_new(1.25)?;
    check(
        (dur.get() - 1.25).abs() < f64::EPSILON && DurationSeconds::ZERO.get() == 0.0,
        "duration",
    )?;
    let dur_back: DurationSeconds = serde_json::from_str(&serde_json::to_string(&dur)?)?;
    check(dur_back == dur, "dur serde")?;
    check(DurationSeconds::try_new(-0.1).is_err(), "neg dur")?;
    check(DurationSeconds::try_new(f64::NAN).is_err(), "nan dur")?;
    check(DurationSeconds::try_new(f64::INFINITY).is_err(), "inf dur")?;

    let bytes = ByteSize::new(4096);
    check(bytes.get() == 4096, "bytes")?;
    let hw = HardwareCounter::new(999);
    check(hw.get() == 999, "hw counter")?;

    let sp = SpeedupRatio::try_new(2.5)?;
    check(
        (sp.get() - 2.5).abs() < f64::EPSILON
            && (SpeedupRatio::UNIT.get() - 1.0).abs() < f64::EPSILON,
        "speedup",
    )?;
    let speedup_roundtrip: SpeedupRatio = serde_json::from_str(&serde_json::to_string(&sp)?)?;
    check(speedup_roundtrip == sp, "sp serde")?;
    check(SpeedupRatio::try_new(0.0).is_err(), "zero speedup")?;
    check(SpeedupRatio::try_new(-1.0).is_err(), "neg speedup")?;
    check(SpeedupRatio::try_new(f64::NAN).is_err(), "nan speedup")?;

    let code_ok = ExitStatusCode::SUCCESS;
    let code_err = ExitStatusCode::new(2);
    check(code_ok.get() == 0 && code_ok.is_success(), "exit ok")?;
    check(code_err.get() == 2 && !code_err.is_success(), "exit err")?;

    Ok(())
}

/// Tests policy, profile, backend, and report format enums on all variants and error branches.
#[test]
fn policy_profile_backend_and_format_enums() -> Result<()> {
    check(
        VerificationPolicy::VerifyOutput != VerificationPolicy::SkipVerification,
        "verification policy",
    )?;
    check(
        OverwritePolicy::ForbidOverwrite != OverwritePolicy::AllowOverwrite,
        "overwrite policy",
    )?;
    check(RunScope::FullBenchmark != RunScope::VerifyOnly, "run scope")?;

    for profile in OptimizationProfile::ALL {
        let rendered = profile.to_string();
        let parsed = OptimizationProfile::from_str(&rendered)?;
        let via_serde: OptimizationProfile =
            serde_json::from_str(&serde_json::to_string(&profile)?)?;
        check(
            parsed == profile && via_serde == profile,
            "profile roundtrip",
        )?;
    }
    check(
        OptimizationProfile::from_str("max_opt")? == OptimizationProfile::MaxOpt,
        "max_opt alias",
    )?;
    check(
        OptimizationProfile::from_str("maxopt")? == OptimizationProfile::MaxOpt,
        "maxopt alias",
    )?;
    check(
        OptimizationProfile::from_str("invalid").is_err(),
        "invalid profile",
    )?;

    for backend in [
        BackendSelection::Auto,
        BackendSelection::HyperfineOnly,
        BackendSelection::NativeOnly,
    ] {
        let s = backend.to_string();
        let parsed = BackendSelection::from_str(&s)?;
        let via_serde: BackendSelection = serde_json::from_str(&serde_json::to_string(&backend)?)?;
        check(
            parsed == backend && via_serde == backend,
            "backend roundtrip",
        )?;
    }
    check(
        BackendSelection::from_str("unknown").is_err(),
        "invalid backend",
    )?;

    for fmt in [
        ReportFormat::Json,
        ReportFormat::Csv,
        ReportFormat::Markdown,
    ] {
        let s = fmt.to_string();
        let parsed = ReportFormat::from_str(&s)?;
        let via_serde: ReportFormat = serde_json::from_str(&serde_json::to_string(&fmt)?)?;
        check(parsed == fmt && via_serde == fmt, "format roundtrip")?;
    }
    check(
        ReportFormat::from_str("md")? == ReportFormat::Markdown,
        "md alias",
    )?;
    check(ReportFormat::from_str("xml").is_err(), "invalid format")?;

    Ok(())
}

/// Tests [`PlatformInfo`] across all 5 required target platforms plus fallback OS/arch variants.
#[test]
fn platform_info_across_all_supported_targets() -> Result<()> {
    let host = PlatformInfo::current();
    check(!host.os.to_string().is_empty(), "host os")?;
    check(!host.arch.to_string().is_empty(), "host arch")?;

    let linux_x64 = PlatformInfo::from_os_and_arch("linux", "amd64");
    let linux_arm = PlatformInfo::from_os_and_arch("linux", "aarch64");
    let win_x64 = PlatformInfo::from_os_and_arch("windows", "x86_64");
    let win_arm = PlatformInfo::new(OsKind::Windows, ArchKind::Aarch64);
    let mac_arm = PlatformInfo::from_os_and_arch("darwin", "arm64");
    let other_plat = PlatformInfo::from_os_and_arch("freebsd", "riscv64");

    check(
        linux_x64.os == OsKind::Linux && linux_x64.arch == ArchKind::X86_64,
        "linux x64",
    )?;
    check(
        linux_arm.os == OsKind::Linux && linux_arm.arch == ArchKind::Aarch64,
        "linux arm",
    )?;
    check(
        mac_arm.os == OsKind::MacOs && mac_arm.arch == ArchKind::Aarch64,
        "mac arm",
    )?;
    check(
        linux_x64.os.as_str() == "linux"
            && win_x64.os.as_str() == "windows"
            && mac_arm.os.as_str() == "macos"
            && linux_x64.arch.as_str() == "x86_64"
            && mac_arm.arch.as_str() == "aarch64",
        "os/arch as_str arms",
    )?;
    check(
        other_plat.os.as_str() == "freebsd" && other_plat.arch.as_str() == "riscv64",
        "other os/arch",
    )?;

    let stem = TestName::try_new("fibonacci")?;
    check(
        win_x64.executable_filename(&stem) == "fibonacci.exe",
        "win exe",
    )?;
    check(
        linux_x64.executable_filename(&stem) == "fibonacci",
        "linux exe",
    )?;
    check(mac_arm.executable_filename(&stem) == "fibonacci", "mac exe")?;
    check(
        other_plat.executable_filename(&stem) == "fibonacci",
        "other exe",
    )?;

    let bare_bin = BinaryName::try_new("Rscript")?;
    let exe_bin = BinaryName::try_new("cobc.exe")?;
    let cmd_bin = BinaryName::try_new("wrapper.cmd")?;
    let bat_bin = BinaryName::try_new("legacy.bat")?;
    check(
        win_x64.binary_lookup_names(&bare_bin).len() == 3,
        "win bare lookup",
    )?;
    check(
        win_x64.binary_lookup_names(&exe_bin).len() == 1,
        "win exe lookup",
    )?;
    check(
        win_x64.binary_lookup_names(&cmd_bin).len() == 1,
        "win cmd lookup",
    )?;
    check(
        win_x64.binary_lookup_names(&bat_bin).len() == 1,
        "win bat lookup",
    )?;
    check(
        mac_arm.binary_lookup_names(&bare_bin).len() == 1,
        "mac bare lookup",
    )?;

    let custom_lang = LanguageId::try_new("zig")?;
    for lang in [
        LanguageId::r(),
        LanguageId::ocaml(),
        LanguageId::cobol(),
        custom_lang,
    ] {
        for plat in [
            &linux_x64,
            &linux_arm,
            &win_x64,
            &win_arm,
            &mac_arm,
            &other_plat,
        ] {
            check(
                !plat.standard_search_dirs(&lang).is_empty(),
                "non-empty search dirs",
            )?;
        }
    }

    check(
        normalize_line_endings("a\r\nb\nc\r\n") == "a\nb\nc\n",
        "crlf normalization",
    )?;

    Ok(())
}

/// Tests all GitHub, SHA-256, Git commit, archive, and two-tier resolution types and enums.
#[test]
fn github_sha256_and_resolution_types_and_policies() -> Result<()> {
    let owner = GithubOwner::try_new("Samuel-Marks")?;
    check(
        owner.as_str() == "Samuel-Marks" && owner.as_ref() == "Samuel-Marks",
        "owner as_str and as_ref",
    )?;
    let owner_back: GithubOwner = serde_json::from_str(&serde_json::to_string(&owner)?)?;
    check(owner_back == owner, "owner serde")?;
    for bad_owner in ["", "-lead", "trail-", "bad/owner", "bad_owner"] {
        check(GithubOwner::try_new(bad_owner).is_err(), "bad owner")?;
    }

    let rname = GithubRepoName::try_new("compiler-benchmarks")?;
    check(
        rname.as_str() == "compiler-benchmarks" && rname.as_ref() == "compiler-benchmarks",
        "repo name as_str and as_ref",
    )?;
    let rname_back: GithubRepoName = serde_json::from_str(&serde_json::to_string(&rname)?)?;
    check(rname_back == rname, "repo serde")?;
    check(GithubRepoName::try_new("").is_err(), "empty repo")?;

    let slug = GithubRepoSlug::from_str("https://github.com/SamuelMarks/rook.git/")?;
    check(slug.as_slug() == "SamuelMarks/rook", "slug from url")?;
    check(
        slug.web_url() == "https://github.com/SamuelMarks/rook",
        "web url",
    )?;
    check(
        slug.latest_release_api_url().as_str()
            == "https://api.github.com/repos/SamuelMarks/rook/releases/latest",
        "api url",
    )?;
    check(
        slug.releases_list_api_url().as_str()
            == "https://api.github.com/repos/SamuelMarks/rook/releases?per_page=10",
        "releases list api url",
    )?;
    check(slug.cache_dir_key() == "SamuelMarks-rook", "cache key")?;
    check(slug.to_string() == "SamuelMarks/rook", "slug display")?;
    let slug_back: GithubRepoSlug = serde_json::from_str(&serde_json::to_string(&slug)?)?;
    check(slug_back == slug, "slug serde")?;
    for bad_slug in ["noslash", "a/b/c", "-bad/rook", "SamuelMarks/.."] {
        check(GithubRepoSlug::try_new(bad_slug).is_err(), "bad slug")?;
    }

    let sib = SiblingDirName::try_new("../coblang")?;
    check(
        sib.as_str() == "coblang" && sib.as_ref() == "coblang",
        "sibling strip ../ and as_ref",
    )?;
    let sib_back: SiblingDirName = serde_json::from_str(&serde_json::to_string(&sib)?)?;
    check(sib_back == sib, "sibling serde")?;
    check(SiblingDirName::try_new("nested/dir").is_err(), "bad sib")?;

    let tag = ReleaseTag::try_new("v0.1.0-rc.1")?;
    check(
        tag.as_str() == "v0.1.0-rc.1" && tag.as_ref() == "v0.1.0-rc.1",
        "tag as_str and as_ref",
    )?;
    let tag_back: ReleaseTag = serde_json::from_str(&serde_json::to_string(&tag)?)?;
    check(tag_back == tag, "tag serde")?;
    check(ReleaseTag::try_new("v1/2").is_err(), "slash tag")?;

    let asset = ReleaseAssetName::try_new("olang-v0.0.1-linux-x86_64-unknown-linux-gnu.tar.gz")?;
    check(
        asset.as_str().ends_with(".tar.gz") && asset.as_ref().ends_with(".tar.gz"),
        "asset as_str and as_ref",
    )?;
    let asset_back: ReleaseAssetName = serde_json::from_str(&serde_json::to_string(&asset)?)?;
    check(asset_back == asset, "asset serde")?;
    check(
        ReleaseAssetName::try_new("../bad.tar.gz").is_err(),
        "bad asset",
    )?;

    let url =
        DownloadUrl::try_new("https://github.com/SamuelMarks/olang/releases/download/v1/a.tar.gz")?;
    check(
        url.as_str().starts_with("https://") && url.as_ref().starts_with("https://"),
        "url as_str and as_ref",
    )?;
    let url_back: DownloadUrl = serde_json::from_str(&serde_json::to_string(&url)?)?;
    check(url_back == url, "url serde")?;
    for bad_url in [
        "http://insecure.example/a",
        "https://",
        "https://bad space/a",
        "https://a\0b",
        "https://a\x07b",
    ] {
        check(DownloadUrl::try_new(bad_url).is_err(), "bad url")?;
    }

    let digest = Sha256Digest::from_bytes([0xAB; 32]);
    let digest_upper = Sha256Digest::try_new("AB".repeat(32))?;
    check(
        digest == digest_upper && digest.as_str().len() == 64 && digest.as_ref().len() == 64,
        "sha256",
    )?;
    let dig_back: Sha256Digest = serde_json::from_str(&serde_json::to_string(&digest)?)?;
    check(dig_back == digest, "sha256 serde")?;
    check(Sha256Digest::try_new("abcd").is_err(), "short sha256")?;
    check(
        Sha256Digest::try_new("zz".repeat(32)).is_err(),
        "non-hex sha256",
    )?;

    Ok(())
}

/// Tests `GitCommitShort`, `ArchiveFormat`, `GitWorktreeState`, and two-tier resolution policy enums.
#[test]
fn git_commit_archive_format_and_resolution_policy_enums() -> Result<()> {
    let tag = ReleaseTag::try_new("v0.1.0-rc.1")?;
    let commit = GitCommitShort::try_new("ABCDEF0123456789")?;
    check(
        commit.as_str() == "abcdef0" && commit.as_ref() == "abcdef0",
        "short 7 commit and as_ref",
    )?;
    let commit_back: GitCommitShort = serde_json::from_str(&serde_json::to_string(&commit)?)?;
    check(commit_back == commit, "commit serde")?;
    check(
        GitCommitShort::try_new("123456").is_err(),
        "too short commit",
    )?;
    check(
        GitCommitShort::try_new("a".repeat(41)).is_err(),
        "too long commit",
    )?;
    check(
        GitCommitShort::try_new("123456z").is_err(),
        "non-hex commit",
    )?;

    check(
        ArchiveFormat::from_filename("a.tar.gz") == Some(ArchiveFormat::TarGz),
        "tar.gz",
    )?;
    check(
        ArchiveFormat::from_filename("a.TGZ") == Some(ArchiveFormat::TarGz),
        "tgz",
    )?;
    check(
        ArchiveFormat::from_filename("a.ZIP") == Some(ArchiveFormat::Zip),
        "zip",
    )?;
    check(
        ArchiveFormat::from_filename("a.tar.gz.sha256").is_none(),
        "sha256 not archive",
    )?;
    check(
        ArchiveFormat::TarGz.as_str() == "tar.gz" && ArchiveFormat::Zip.as_str() == "zip",
        "archive as_str",
    )?;

    let wt_untagged = GitWorktreeState::UntaggedWip;
    let wt_tagged = GitWorktreeState::TaggedHead(tag);
    check(wt_untagged != wt_tagged, "worktree states")?;
    check(
        TargetBuildProfilePreference::for_optimization_profile(OptimizationProfile::Debug)
            == TargetBuildProfilePreference::DebugPreferred
            && TargetBuildProfilePreference::for_optimization_profile(OptimizationProfile::Release)
                == TargetBuildProfilePreference::ReleasePreferred,
        "profile pref",
    )?;
    check(
        CacheRefreshPolicy::default() == CacheRefreshPolicy::CheckLatest
            && CacheRefreshPolicy::UseCached != CacheRefreshPolicy::ForceRefresh,
        "cache refresh",
    )?;

    Ok(())
}

/// Tests `ResolutionPolicy`, `NetworkPolicy`, `ChecksumPolicy`, and `CompilerOriginKind` roundtrips.
#[test]
fn resolution_network_checksum_and_origin_policy_enums() -> Result<()> {
    for pol in ResolutionPolicy::ALL {
        let s = pol.to_string();
        let parsed = ResolutionPolicy::from_str(&s)?;
        let via_json: ResolutionPolicy = serde_json::from_str(&serde_json::to_string(&pol)?)?;
        check(
            parsed == pol && via_json == pol,
            "resolution policy roundtrip",
        )?;
    }
    check(
        ResolutionPolicy::from_str("auto")? == ResolutionPolicy::default(),
        "auto alias",
    )?;
    check(
        ResolutionPolicy::from_str("github-only")? == ResolutionPolicy::GithubReleaseOnly,
        "gh alias",
    )?;
    check(
        ResolutionPolicy::from_str("path-only")? == ResolutionPolicy::SystemPathOnly,
        "path alias",
    )?;
    check(
        ResolutionPolicy::from_str("invalid").is_err(),
        "bad resolution",
    )?;

    for net in [NetworkPolicy::AllowNetwork, NetworkPolicy::OfflineCacheOnly] {
        let s = net.to_string();
        let parsed = NetworkPolicy::from_str(&s)?;
        let via_json: NetworkPolicy = serde_json::from_str(&serde_json::to_string(&net)?)?;
        check(parsed == net && via_json == net, "network policy roundtrip")?;
    }
    check(
        NetworkPolicy::from_str("online")? == NetworkPolicy::default(),
        "online alias",
    )?;
    check(
        NetworkPolicy::from_str("offline-cache-only")? == NetworkPolicy::OfflineCacheOnly,
        "offline alias",
    )?;
    check(NetworkPolicy::from_str("invalid").is_err(), "bad net")?;

    for cs in [
        ChecksumPolicy::VerifyWhenPublished,
        ChecksumPolicy::RequireSha256,
        ChecksumPolicy::SkipChecksum,
    ] {
        let s = cs.to_string();
        let parsed = ChecksumPolicy::from_str(&s)?;
        let via_json: ChecksumPolicy = serde_json::from_str(&serde_json::to_string(&cs)?)?;
        check(parsed == cs && via_json == cs, "checksum policy roundtrip")?;
    }
    check(
        ChecksumPolicy::default() == ChecksumPolicy::VerifyWhenPublished,
        "default cs",
    )?;
    check(ChecksumPolicy::from_str("invalid").is_err(), "bad cs")?;

    for cr in CacheRefreshPolicy::ALL {
        let s = cr.to_string();
        let parsed = CacheRefreshPolicy::from_str(&s)?;
        let via_json: CacheRefreshPolicy = serde_json::from_str(&serde_json::to_string(&cr)?)?;
        check(
            parsed == cr && via_json == cr,
            "cache refresh policy roundtrip",
        )?;
    }
    check(
        CacheRefreshPolicy::from_str("auto")? == CacheRefreshPolicy::CheckLatest
            && CacheRefreshPolicy::from_str("cached")? == CacheRefreshPolicy::UseCached
            && CacheRefreshPolicy::from_str("always")? == CacheRefreshPolicy::ForceRefresh,
        "cache refresh aliases",
    )?;
    check(
        CacheRefreshPolicy::from_str("invalid").is_err()
            && serde_json::from_str::<CacheRefreshPolicy>("\"invalid\"").is_err(),
        "bad cache refresh",
    )?;

    for orig in [
        CompilerOriginKind::SystemPath,
        CompilerOriginKind::SiblingWip,
        CompilerOriginKind::GithubRelease,
    ] {
        check(!orig.to_string().is_empty(), "origin kind display")?;
    }
    check(
        CompilerOriginKind::default() == CompilerOriginKind::SystemPath,
        "default origin",
    )?;

    Ok(())
}

/// Tests [`PlatformInfo`] Rust target triples, library conventions, cache dirs, and release asset selection.
#[test]
fn platform_triples_cache_dirs_and_release_asset_matching() -> Result<()> {
    let linux_x64 = PlatformInfo::new(OsKind::Linux, ArchKind::X86_64);
    let linux_arm = PlatformInfo::new(OsKind::Linux, ArchKind::Aarch64);
    let win_x64 = PlatformInfo::new(OsKind::Windows, ArchKind::X86_64);
    let win_arm = PlatformInfo::new(OsKind::Windows, ArchKind::Aarch64);
    let mac_arm = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let mac_x64 = PlatformInfo::new(OsKind::MacOs, ArchKind::X86_64);
    let other_os = PlatformInfo::new(OsKind::Other("freebsd".to_string()), ArchKind::X86_64);
    let other_arch = PlatformInfo::new(OsKind::Linux, ArchKind::Other("riscv64".to_string()));

    check(
        linux_x64.rust_target_triple() == Some("x86_64-unknown-linux-gnu"),
        "triple linux x64",
    )?;
    check(
        linux_arm.rust_target_triple() == Some("aarch64-unknown-linux-gnu"),
        "triple linux arm",
    )?;
    check(
        win_x64.rust_target_triple() == Some("x86_64-pc-windows-msvc"),
        "triple win x64",
    )?;
    check(
        win_arm.rust_target_triple() == Some("aarch64-pc-windows-msvc"),
        "triple win arm",
    )?;
    check(
        mac_arm.rust_target_triple() == Some("aarch64-apple-darwin"),
        "triple mac arm",
    )?;
    check(
        mac_x64.rust_target_triple() == Some("x86_64-apple-darwin"),
        "triple mac x64",
    )?;
    check(
        other_os.rust_target_triple().is_none() && other_arch.rust_target_triple().is_none(),
        "other triple none",
    )?;

    check(
        win_x64.preferred_archive_formats().first() == Some(&ArchiveFormat::Zip),
        "win zip first",
    )?;
    check(
        linux_x64.preferred_archive_formats().first() == Some(&ArchiveFormat::TarGz),
        "unix targz first",
    )?;
    check(
        win_x64.shared_library_extensions().contains(&"dll"),
        "win dll",
    )?;
    check(
        mac_arm.shared_library_extensions().contains(&"dylib"),
        "mac dylib",
    )?;
    check(
        linux_x64.shared_library_extensions().contains(&"so"),
        "linux so",
    )?;
    check(
        win_x64.dynamic_library_env_var().as_str() == "PATH"
            && win_x64.path_list_separator() == ";",
        "win env",
    )?;
    check(
        mac_arm.dynamic_library_env_var().as_str() == "DYLD_LIBRARY_PATH"
            && mac_arm.path_list_separator() == ":",
        "mac env",
    )?;
    check(
        linux_x64.dynamic_library_env_var().as_str() == "LD_LIBRARY_PATH",
        "linux env",
    )?;
    check(
        win_x64.format_native_path(Path::new("C:/msys64/ucrt64/bin")) == r"C:\msys64\ucrt64\bin"
            && linux_x64.format_native_path(Path::new("/usr/local/lib")) == "/usr/local/lib"
            && mac_arm.format_native_path(Path::new("/opt/homebrew/lib")) == "/opt/homebrew/lib"
            && other_os.format_native_path(Path::new("/usr/pkg/lib")) == "/usr/pkg/lib",
        "format_native_path",
    )?;

    Ok(())
}

/// Tests [`PlatformInfo::resolve_default_cache_dir`] and [`select_release_archive_asset`].
#[test]
fn platform_cache_dirs_and_release_asset_matching() -> Result<()> {
    let linux_x64 = PlatformInfo::new(OsKind::Linux, ArchKind::X86_64);
    let win_x64 = PlatformInfo::new(OsKind::Windows, ArchKind::X86_64);
    let win_arm = PlatformInfo::new(OsKind::Windows, ArchKind::Aarch64);
    let mac_arm = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);

    let tmp = Path::new("/tmp");
    check(
        linux_x64.resolve_default_cache_dir(Some(" /custom "), Some("/xdg"), Some("/h"), None, tmp)
            == Path::new("/custom"),
        "explicit CBENCH_CACHE_DIR wins",
    )?;
    check(
        linux_x64.resolve_default_cache_dir(Some("  "), Some("/xdg"), Some("/h"), None, tmp)
            == Path::new("/xdg/compiler-benchmarks"),
        "linux xdg cache",
    )?;
    check(
        linux_x64.resolve_default_cache_dir(None, None, Some("/home/u"), None, tmp)
            == Path::new("/home/u/.cache/compiler-benchmarks"),
        "linux home cache",
    )?;
    check(
        linux_x64.resolve_default_cache_dir(None, None, None, None, tmp)
            == Path::new("/tmp/compiler-benchmarks-cache"),
        "linux tmp fallback",
    )?;
    check(
        mac_arm.resolve_default_cache_dir(None, None, Some("/Users/u"), None, tmp)
            == Path::new("/Users/u/Library/Caches/compiler-benchmarks"),
        "mac home cache",
    )?;
    check(
        mac_arm.resolve_default_cache_dir(None, None, None, None, tmp)
            == Path::new("/tmp/compiler-benchmarks-cache"),
        "mac tmp fallback",
    )?;
    check(
        win_x64.resolve_default_cache_dir(None, None, None, Some(r"C:\Users\u\AppData\Local"), tmp)
            == Path::new(r"C:\Users\u\AppData\Local")
                .join("compiler-benchmarks")
                .join("cache"),
        "win localappdata cache",
    )?;
    check(
        win_x64.resolve_default_cache_dir(None, None, None, None, tmp)
            == Path::new("/tmp/compiler-benchmarks-cache"),
        "win tmp fallback",
    )?;

    let assets = vec![
        ReleaseAssetName::try_new("SHA256SUMS.txt")?,
        ReleaseAssetName::try_new("olang-v0.0.1-source-aarch64-apple-darwin.tar.gz")?,
        ReleaseAssetName::try_new("olang-v0.0.1-src.tar.gz")?,
        ReleaseAssetName::try_new("olang-v0.0.1-macos-aarch64-aarch64-apple-darwin.tar.gz.sha256")?,
        ReleaseAssetName::try_new("olang-v0.0.1-macos-aarch64-aarch64-apple-darwin.tar.gz")?,
        ReleaseAssetName::try_new("rook-v0.1.0-x86_64-pc-windows-msvc.zip")?,
        ReleaseAssetName::try_new("rook-v0.1.0-x86_64-pc-windows-msvc.tar.gz")?,
    ];
    check(
        select_release_archive_asset(
            &assets,
            "aarch64-apple-darwin",
            mac_arm.preferred_archive_formats(),
        )
        .map(ReleaseAssetName::as_str)
            == Some("olang-v0.0.1-macos-aarch64-aarch64-apple-darwin.tar.gz"),
        "matches olang darwin asset while skipping source & sha256",
    )?;
    check(
        select_release_archive_asset(
            &assets,
            "x86_64-pc-windows-msvc",
            win_x64.preferred_archive_formats(),
        )
        .map(ReleaseAssetName::as_str)
            == Some("rook-v0.1.0-x86_64-pc-windows-msvc.zip"),
        "windows prefers .zip over .tar.gz",
    )?;
    check(
        select_release_archive_asset(
            &assets,
            "aarch64-pc-windows-msvc",
            win_arm.preferred_archive_formats(),
        )
        .is_none(),
        "no matching windows arm asset",
    )?;

    Ok(())
}

/// Tests valid [`ReleaseTag::try_from_git_ref`] and [`ReleaseTag::classify_release_tag`] inputs (`v*` and `YYYY-MM-DD[_N]`).
#[test]
fn release_tag_policy_valid_cases() -> Result<()> {
    use compiler_benchmarks::ReleaseTagKind;

    let v_tag = ReleaseTag::try_from_git_ref("refs/tags/v0.1.0")?;
    check(v_tag.as_str() == "v0.1.0", "strips refs/tags/")?;
    let v_kind = v_tag.require_publishable()?;
    check(
        v_kind
            == ReleaseTagKind::VersionPrefixed {
                version: "0.1.0".to_string(),
            }
            && v_kind.kind_label() == "version_prefixed"
            && v_kind.to_string() == "version_prefixed",
        "v0.1.0 classified as version_prefixed",
    )?;

    let date_plain = ReleaseTag::try_from_git_ref("2026-10-10")?;
    let date_kind = date_plain.require_publishable()?;
    check(
        date_kind
            == ReleaseTagKind::CalendarDate {
                year: 2026,
                month: 10,
                day: 10,
                sequence: None,
            }
            && date_kind.kind_label() == "calendar_date"
            && date_kind.to_string() == "calendar_date",
        "2026-10-10 classified as calendar_date",
    )?;

    let date_seq0 = ReleaseTag::try_new("2026-10-10_0")?;
    check(
        date_seq0.classify_release_tag()
            == Some(ReleaseTagKind::CalendarDate {
                year: 2026,
                month: 10,
                day: 10,
                sequence: Some(0),
            }),
        "2026-10-10_0 sequence 0",
    )?;
    let date_seq1 = ReleaseTag::try_new("2026-10-10_1")?;
    check(
        date_seq1.classify_release_tag()
            == Some(ReleaseTagKind::CalendarDate {
                year: 2026,
                month: 10,
                day: 10,
                sequence: Some(1),
            }),
        "2026-10-10_1 sequence 1",
    )?;

    for valid_calendar in ["2026-04-30", "2026-02-28", "2024-02-29", "2000-02-29"] {
        let tag = ReleaseTag::try_new(valid_calendar)?;
        check(
            tag.classify_release_tag().is_some(),
            "valid calendar date accepted",
        )?;
    }

    let json_kind = serde_json::to_string(&date_kind)?;
    let round_kind: ReleaseTagKind = serde_json::from_str(&json_kind)?;
    check(round_kind == date_kind, "ReleaseTagKind serde round-trip")?;
    Ok(())
}

/// Tests rejected [`ReleaseTag`] release patterns and [`PlatformInfo`] multi-platform sort/slug helpers.
#[test]
fn release_tag_policy_rejections_and_platform_sort() -> Result<()> {
    check(
        ReleaseTag::try_from_git_ref("refs/tags/").is_err(),
        "empty refs/tags/ fails",
    )?;

    let rejected_tags = [
        "v",
        "V0.1.0",
        "nightly",
        "2026-10",
        "2026-10-10-1",
        "26-10-10",
        "2026-1-10",
        "2026-10-1",
        "abcd-10-10",
        "2026-ab-10",
        "2026-10-ab",
        "2026-00-10",
        "2026-13-10",
        "2026-10-00",
        "2026-04-31",
        "2026-02-29",
        "1900-02-29",
        "2026-10-10_",
        "2026-10-10_abc",
        "2026-10-10_+1",
        "2026-10-10_99999999999",
    ];
    for raw in rejected_tags {
        let tag = ReleaseTag::try_new(raw)?;
        check(
            tag.classify_release_tag().is_none() && tag.require_publishable().is_err(),
            "ineligible release tag rejected",
        )?;
    }

    let linux_x64 = PlatformInfo::new(OsKind::Linux, ArchKind::X86_64);
    let mac_arm = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let win_arm = PlatformInfo::new(OsKind::Windows, ArchKind::Aarch64);
    let custom = PlatformInfo::from_os_and_arch("freebsd", "riscv64");
    check(
        linux_x64.os_arch_slug() == "linux-x86_64"
            && linux_x64.os_arch_label() == "linux/x86_64"
            && mac_arm.os_arch_slug() == "macos-aarch64"
            && win_arm.os_arch_label() == "windows/aarch64",
        "os_arch_slug and os_arch_label formatting",
    )?;
    check(
        linux_x64.canonical_sort_key() < mac_arm.canonical_sort_key()
            && mac_arm.canonical_sort_key() < win_arm.canonical_sort_key()
            && win_arm.canonical_sort_key() < custom.canonical_sort_key(),
        "canonical_sort_key ordering across all OS/Arch variants",
    )?;

    Ok(())
}

/// Tests C/C++ `(Frontend × Backend)` taxonomy enums, `ReleaseAssetPrefix`, and flavored release archive selection.
#[test]
fn taxonomy_enums_release_asset_prefix_and_flavored_archive_matching() -> Result<()> {
    check(
        LanguageId::c().as_str() == "c" && LanguageId::cpp().as_str() == "cpp",
        "LanguageId::c and LanguageId::cpp",
    )?;

    check(
        TranspileStage::Stage1FrontendEmit.as_str() == "stage1-frontend-emit"
            && TranspileStage::Stage2DownstreamCompile.to_string() == "stage2-downstream-compile",
        "TranspileStage labels",
    )?;
    let stage_rt: TranspileStage =
        serde_json::from_str(&serde_json::to_string(&TranspileStage::Stage1FrontendEmit)?)?;
    check(
        stage_rt == TranspileStage::Stage1FrontendEmit,
        "TranspileStage serde",
    )?;

    for fe in [
        CompilerFrontend::Edg,
        CompilerFrontend::Clang,
        CompilerFrontend::Gcc,
        CompilerFrontend::Custom,
    ] {
        let back: CompilerFrontend = serde_json::from_str(&serde_json::to_string(&fe)?)?;
        check(
            back == fe && !fe.as_str().is_empty() && fe.to_string() == fe.as_str(),
            "CompilerFrontend roundtrip",
        )?;
    }
    for opt in [
        OptimizerFamily::Llvm,
        OptimizerFamily::Gcc,
        OptimizerFamily::FrontendOnly,
        OptimizerFamily::Custom,
    ] {
        let back: OptimizerFamily = serde_json::from_str(&serde_json::to_string(&opt)?)?;
        check(
            back == opt && !opt.as_str().is_empty() && opt.to_string() == opt.as_str(),
            "OptimizerFamily roundtrip",
        )?;
    }
    for be in [
        BackendFamily::Llvm,
        BackendFamily::Gcc,
        BackendFamily::TranspiledCLlvm,
        BackendFamily::TranspiledCGcc,
        BackendFamily::TranspiledCppLlvm,
        BackendFamily::TranspiledCppGcc,
        BackendFamily::FrontendOnly,
        BackendFamily::Custom,
    ] {
        let back: BackendFamily = serde_json::from_str(&serde_json::to_string(&be)?)?;
        let def_opt = be.default_optimizer_family();
        check(
            back == be
                && !be.as_str().is_empty()
                && be.to_string() == be.as_str()
                && !def_opt.as_str().is_empty(),
            "BackendFamily roundtrip and default_optimizer_family",
        )?;
    }

    check(
        TestKind::default() == TestKind::Executable,
        "TestKind default",
    )?;
    for kind in [
        TestKind::Executable,
        TestKind::ObjectCompileOnly,
        TestKind::FrontendSyntaxOnly,
    ] {
        let back: TestKind = serde_json::from_str(&serde_json::to_string(&kind)?)?;
        check(
            back == kind && !kind.as_str().is_empty() && kind.to_string() == kind.as_str(),
            "TestKind roundtrip",
        )?;
    }

    check(
        SiblingBuildSystem::default() == SiblingBuildSystem::CargoWorkspace,
        "SiblingBuildSystem default",
    )?;
    for bs in [
        SiblingBuildSystem::CargoWorkspace,
        SiblingBuildSystem::EdgCmake,
    ] {
        let back: SiblingBuildSystem = serde_json::from_str(&serde_json::to_string(&bs)?)?;
        check(back == bs, "SiblingBuildSystem roundtrip")?;
    }
    Ok(())
}

/// Tests `ReleaseAssetPrefix` validation, conversions, macOS LLVM dirs, and `release_platform_tokens`.
#[test]
fn release_asset_prefix_and_platform_tokens() -> Result<()> {
    let pfx = ReleaseAssetPrefix::try_new("  EDGCPP+LLVM+GCC  ")?;
    let pfx_owned = ReleaseAssetPrefix::try_from("edgcpp+llvm".to_string())?;
    let pfx_json: ReleaseAssetPrefix = serde_json::from_str(&serde_json::to_string(&pfx)?)?;
    let pfx_str: String = pfx_owned.into();
    check(
        pfx.as_str() == "edgcpp+llvm+gcc"
            && pfx.to_string() == "edgcpp+llvm+gcc"
            && pfx_json == pfx
            && pfx_str == "edgcpp+llvm",
        "ReleaseAssetPrefix conversions and serde",
    )?;
    for bad_pfx in ["", "   ", "..", "bad/slash", "bad space"] {
        check(
            ReleaseAssetPrefix::try_new(bad_pfx).is_err(),
            "invalid ReleaseAssetPrefix rejected",
        )?;
    }

    let mac_arm = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let win_arm = PlatformInfo::new(OsKind::Windows, ArchKind::Aarch64);
    let win_x64 = PlatformInfo::new(OsKind::Windows, ArchKind::X86_64);
    let custom = PlatformInfo::from_os_and_arch("freebsd", "riscv64");
    check(
        mac_arm
            .standard_search_dirs(&LanguageId::c())
            .iter()
            .any(|p| p == Path::new("/opt/homebrew/opt/llvm/bin"))
            && mac_arm
                .standard_search_dirs(&LanguageId::cpp())
                .iter()
                .any(|p| p == Path::new("/usr/local/opt/llvm/bin")),
        "macOS C/C++ search dirs include Homebrew LLVM",
    )?;
    check(
        win_arm
            .release_platform_tokens()
            .iter()
            .any(|t| t == "windows-arm64")
            && !win_x64
                .release_platform_tokens()
                .iter()
                .any(|t| t == "windows-arm64")
            && custom.release_platform_tokens() == vec!["freebsd-riscv64".to_string()],
        "release_platform_tokens across Windows arm64/x86_64 and custom OS",
    )
}

/// Tests `select_flavored_release_archive_asset_by` across unified, fallback, unprefixed, and miss cases.
#[test]
fn flavored_archive_matching() -> Result<()> {
    let mac_arm = PlatformInfo::new(OsKind::MacOs, ArchKind::Aarch64);
    let pfx = ReleaseAssetPrefix::try_new("edgcpp+llvm+gcc")?;
    let pfx_owned = ReleaseAssetPrefix::try_new("edgcpp+llvm")?;

    let assets = vec![
        ReleaseAssetName::try_new("edgcpp+llvm+gcc-v1.0.0-src.tar.gz")?,
        ReleaseAssetName::try_new("edgcpp+llvm+gcc-source-macos-aarch64.tar.gz")?,
        ReleaseAssetName::try_new("edgcpp+llvm+gcc-v1.0.0-macos-aarch64.tar.gz.sha256")?,
        ReleaseAssetName::try_new("edgcpp+llvm-v1.0.0-linux-x86_64.tar.gz")?,
        ReleaseAssetName::try_new("edgcpp+llvm-v1.0.0-macos-aarch64.tar.gz")?,
        ReleaseAssetName::try_new("edgcpp+llvm+gcc-v1.0.0-macos-aarch64.tar.gz")?,
    ];
    let prefixes = vec![pfx, pfx_owned];
    let tokens = vec![String::new(), "macos-aarch64".to_string()];
    let hit_combo = select_flavored_release_archive_asset_by(
        &assets,
        |a| a,
        &tokens,
        &prefixes,
        mac_arm.preferred_archive_formats(),
    );
    check(
        hit_combo.map(|(a, f)| (a.as_str(), f))
            == Some((
                "edgcpp+llvm+gcc-v1.0.0-macos-aarch64.tar.gz",
                ArchiveFormat::TarGz,
            )),
        "select_flavored_release_archive_asset_by prefers unified edgcpp+llvm+gcc archive",
    )?;

    let linux_tokens = vec![String::new(), "linux-x86_64".to_string()];
    let hit_fallback = select_flavored_release_archive_asset_by(
        &assets,
        |a| a,
        &linux_tokens,
        &prefixes,
        mac_arm.preferred_archive_formats(),
    );
    check(
        hit_fallback.map(|(a, _)| a.as_str()) == Some("edgcpp+llvm-v1.0.0-linux-x86_64.tar.gz"),
        "select_flavored_release_archive_asset_by falls back to second flavor prefix",
    )?;

    let unprefixed_hit = select_flavored_release_archive_asset_by(
        &assets,
        |a| a,
        &tokens,
        &[],
        mac_arm.preferred_archive_formats(),
    );
    check(
        unprefixed_hit.map(|(a, _)| a.as_str()) == Some("edgcpp+llvm-v1.0.0-macos-aarch64.tar.gz"),
        "select_flavored_release_archive_asset_by empty prefixes branch",
    )?;

    let miss_tokens = vec![String::new(), "windows-arm64".to_string()];
    check(
        select_flavored_release_archive_asset_by(
            &assets,
            |a| a,
            &miss_tokens,
            &prefixes,
            mac_arm.preferred_archive_formats(),
        )
        .is_none()
            && select_flavored_release_archive_asset_by(
                &assets,
                |a| a,
                &miss_tokens,
                &[],
                mac_arm.preferred_archive_formats(),
            )
            .is_none(),
        "select_flavored_release_archive_asset_by returns None when no asset matches",
    )?;

    Ok(())
}
