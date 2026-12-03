//! Exhaustive unit tests for [`compiler_benchmarks::io`], [`compiler_benchmarks::process`],
//! and [`compiler_benchmarks::model`] maintaining 100% function, line, and branch coverage.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use compiler_benchmarks::io::{FileSystem, InMemoryFileSystem, StdFileSystem, TempWorkspace};
use compiler_benchmarks::model::{
    BenchmarkSuite, BenchmarkTest, CompilerSpec, DiscoveredCompiler, ExecutionMode,
    OutputExpectation, ProfileConfig, StdoutMatcher, TemplateContext, expand_template_args,
};
use compiler_benchmarks::platform::PlatformInfo;
use compiler_benchmarks::process::{
    CommandOutput, CommandSpec, MockProcessRunner, MockSystemProbe, OsProcessRunner, OsSystemProbe,
    ProcessRunner, SystemProbe, TimedRunSample,
};
use compiler_benchmarks::types::{
    BinaryName, ByteSize, CommandArg, CompilerDisplayName, CompilerId, DetectedVersion,
    DurationSeconds, EnvVarName, EnvVarValue, ExitStatusCode, LanguageId, OptimizationProfile,
    SuiteName, TestName,
};
use compiler_benchmarks::{Error, Result};

/// Asserts `cond` without macro panic branches.
///
/// # Arguments
///
/// * `cond` - Expected truth value.
/// * `msg` - Failure reason when `cond` is `false`.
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

/// Tests [`StdFileSystem`] and [`TempWorkspace`] on both happy paths and OS error branches.
#[test]
fn std_filesystem_happy_and_error_paths() -> Result<()> {
    let std_fs = StdFileSystem::default();
    let workspace = std_fs.create_temp_dir()?;
    let root = workspace.path().to_path_buf();
    check(
        std_fs.exists(&root) && std_fs.is_dir(&root),
        "temp dir exists",
    )?;

    let nested = root.join("sub").join("dir");
    std_fs.create_dir_all(&nested)?;
    let file_path = nested.join("hello.txt");
    let second_file = nested.join("alpha.txt");
    std_fs.write_bytes(&file_path, b"hello world")?;
    std_fs.write_bytes(&second_file, b"second")?;

    check(
        std_fs.exists(&file_path) && !std_fs.is_dir(&file_path),
        "file exists not dir",
    )?;
    check(
        std_fs.read_bytes(&file_path)? == b"hello world",
        "read_bytes",
    )?;
    check(
        std_fs.read_to_string(&file_path)? == "hello world",
        "read_to_string",
    )?;
    check(
        std_fs.file_size(&file_path)? == ByteSize::new(11),
        "file_size",
    )?;

    let root_entries = std_fs.read_dir_entries(&root)?;
    check(
        root_entries.len() == 1 && root_entries.first().is_some_and(|e| e.is_dir),
        "root dir entry",
    )?;
    let nested_entries = std_fs.read_dir_entries(&nested)?;
    check(
        nested_entries.len() == 2
            && nested_entries
                .first()
                .is_some_and(|e| e.file_name == "alpha.txt"),
        "nested sorted file entries",
    )?;

    let missing = root.join("does_not_exist.txt");
    check(std_fs.read_bytes(&missing).is_err(), "missing read_bytes")?;
    check(std_fs.read_to_string(&missing).is_err(), "missing read")?;
    check(std_fs.file_size(&missing).is_err(), "missing size")?;
    check(
        std_fs.read_dir_entries(&missing).is_err(),
        "missing readdir",
    )?;
    check(
        std_fs.write_bytes(&nested, b"fail").is_err(),
        "write on dir",
    )?;
    check(
        std_fs.create_dir_all(&file_path.join("child")).is_err(),
        "mkdir under file",
    )?;

    let bad_fs = StdFileSystem::with_temp_parent(root.join("nonexistent_parent"));
    check(
        bad_fs.create_temp_dir().is_err(),
        "temp dir in missing parent",
    )?;
    check(
        TempWorkspace::new_in(&root.join("nonexistent_parent")).is_err(),
        "TempWorkspace::new_in err",
    )?;

    Ok(())
}

/// Tests [`InMemoryFileSystem`] including directory listing, UTF-8 errors, and injected failures.
#[test]
fn in_memory_filesystem_happy_and_injected_errors() -> Result<()> {
    let mem_fs = InMemoryFileSystem::new();
    let vtmp = mem_fs.create_temp_dir()?;
    check(mem_fs.is_dir(vtmp.path()), "vtmp dir")?;

    let base = PathBuf::from("suite/benchmarks");
    mem_fs.create_dir_all(&base)?;
    mem_fs.create_dir_all(Path::new(""))?;
    let fib_r = base.join("fib.R");
    let sub_dir = base.join("nested");
    mem_fs.create_dir_all(&sub_dir)?;
    mem_fs.write_bytes(&fib_r, b"cat(55)\n")?;
    mem_fs.write_bytes(Path::new("top_level.txt"), b"ok")?;

    check(mem_fs.exists(&fib_r) && mem_fs.exists(&sub_dir), "exists")?;
    check(!mem_fs.exists(Path::new("absent")), "not exists")?;
    check(mem_fs.read_to_string(&fib_r)? == "cat(55)\n", "mem read")?;
    check(mem_fs.file_size(&fib_r)? == ByteSize::new(8), "mem size")?;
    check(mem_fs.read_dir_entries(&base)?.len() == 2, "two entries")?;

    let bad_utf8 = PathBuf::from("binary.bin");
    mem_fs.write_bytes(&bad_utf8, &[0xFF, 0xFE])?;
    check(mem_fs.read_to_string(&bad_utf8).is_err(), "bad utf8")?;
    check(
        mem_fs.read_to_string(Path::new("missing")).is_err(),
        "missing file read",
    )?;
    check(
        mem_fs.file_size(Path::new("missing")).is_err(),
        "missing file size",
    )?;
    check(
        mem_fs.read_dir_entries(Path::new("missing_dir")).is_err(),
        "missing dir entries",
    )?;

    mem_fs.fail_next_operation("simulated write error");
    check(
        mem_fs.write_bytes(Path::new("x"), b"1").is_err(),
        "injected write error",
    )?;
    mem_fs.fail_next_operation("simulated read error");
    check(
        mem_fs.read_to_string(Path::new("x")).is_err(),
        "injected read error",
    )?;
    mem_fs.fail_next_operation("simulated mkdir error");
    check(
        mem_fs.create_dir_all(Path::new("d")).is_err(),
        "injected mkdir error",
    )?;
    mem_fs.fail_next_operation("simulated size error");
    check(
        mem_fs.file_size(Path::new("x")).is_err(),
        "injected size error",
    )?;
    mem_fs.fail_next_operation("simulated readdir error");
    check(
        mem_fs.read_dir_entries(&base).is_err(),
        "injected readdir error",
    )?;
    mem_fs.fail_next_operation("simulated tempdir error");
    check(mem_fs.create_temp_dir().is_err(), "injected tempdir error")?;
    mem_fs.write_bytes(Path::new("x"), b"1")?;

    Ok(())
}

/// Tests [`OsProcessRunner`] and [`OsSystemProbe`] against real portable binaries.
#[test]
fn os_process_runner_and_system_probe() -> Result<()> {
    let std_fs = StdFileSystem::new();
    let work = std_fs.create_temp_dir()?;
    let stdin_path = work.path().join("input.txt");
    std_fs.write_bytes(&stdin_path, b"sample input\n")?;

    let cbench_bin = which::which("cargo")?;
    let mut env_map = BTreeMap::new();
    env_map.insert(
        EnvVarName::try_new("CBENCH_TEST_VAR")?,
        EnvVarValue::try_new("1")?,
    );

    let ok_spec = CommandSpec::new(cbench_bin.clone())
        .with_args(vec![CommandArg::try_new("--version")?])
        .with_env(env_map)
        .with_cwd(work.path().to_path_buf())
        .with_stdin_file(Some(stdin_path));

    let runner = OsProcessRunner::new();
    let captured = runner.run_captured(&ok_spec)?;
    check(
        captured.exit_code == Some(ExitStatusCode::SUCCESS),
        "captured ok",
    )?;

    let timed = runner.run_timed_once(&ok_spec.with_stdin_file(None))?;
    check(
        timed.exit_code == Some(ExitStatusCode::SUCCESS) && timed.wall_time.get() >= 0.0,
        "timed ok",
    )?;

    let bad_stdin_spec = CommandSpec::new(cbench_bin.clone())
        .with_stdin_file(Some(work.path().join("missing_stdin.txt")));
    check(
        runner.run_captured(&bad_stdin_spec).is_err(),
        "missing stdin",
    )?;
    check(
        runner.run_timed_once(&bad_stdin_spec).is_err(),
        "missing stdin timed",
    )?;

    let missing_bin_spec = CommandSpec::new(work.path().join("no_such_executable_xyz"));
    check(runner.run_captured(&missing_bin_spec).is_err(), "spawn err")?;
    check(
        runner.run_timed_once(&missing_bin_spec).is_err(),
        "timed spawn err",
    )?;

    let probe = OsSystemProbe::new();
    let host = PlatformInfo::current();
    check(
        probe
            .find_executable(&BinaryName::try_new("cargo")?, &[], &host)
            .is_some(),
        "cargo on PATH",
    )?;

    let custom_name = host.executable_filename(&TestName::try_new("cbench_probe_copy")?);
    let copied_bin = work.path().join(&custom_name);
    std::fs::copy(&cbench_bin, &copied_bin)?;
    check(
        probe
            .find_executable(
                &BinaryName::try_new("cbench_probe_copy")?,
                &[work.path().to_path_buf()],
                &host,
            )
            .is_some(),
        "found via extra_dirs",
    )?;

    let missing_name = BinaryName::try_new("totally_missing_compiler_987654")?;
    check(
        probe.find_executable(&missing_name, &[], &host).is_none(),
        "miss empty extra",
    )?;
    check(
        probe
            .find_executable(&missing_name, &[work.path().to_path_buf()], &host)
            .is_none(),
        "miss non-empty extra",
    )?;

    let stdout_ver = probe.probe_version(&cbench_bin, &[CommandArg::try_new("--version")?])?;
    check(stdout_ver.contains("cargo"), "stdout probe")?;
    let stderr_ver =
        probe.probe_version(&cbench_bin, &[CommandArg::try_new("--invalid-flag-xyz")?])?;
    check(!stderr_ver.is_empty(), "stderr probe")?;
    check(
        probe
            .probe_version(&work.path().join("missing_bin"), &[])
            .is_err(),
        "probe missing bin",
    )?;

    Ok(())
}

/// Tests [`MockProcessRunner`] and [`MockSystemProbe`] scripted queues and error branches.
#[test]
fn mock_process_runner_and_mock_system_probe() -> Result<()> {
    let spec = CommandSpec::new(PathBuf::from("/bin/echo"));
    let mock_runner = MockProcessRunner::new();
    check(mock_runner.run_captured(&spec).is_err(), "empty cap queue")?;
    check(
        mock_runner.run_timed_once(&spec).is_err(),
        "empty timed queue",
    )?;
    mock_runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "42\n".to_string(),
        stderr: String::new(),
    }));
    mock_runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::SUCCESS),
        wall_time: DurationSeconds::try_new(0.01)?,
        user_time: DurationSeconds::ZERO,
        system_time: DurationSeconds::ZERO,
        peak_rss: Some(ByteSize::new(1024)),
    }));
    check(
        mock_runner.run_captured(&spec)?.stdout == "42\n",
        "mock cap",
    )?;
    check(
        mock_runner.run_timed_once(&spec)?.peak_rss == Some(ByteSize::new(1024)),
        "mock timed",
    )?;
    check(mock_runner.recorded_commands().len() == 4, "recorded count")?;

    let mut mock_probe = MockSystemProbe::new();
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");
    mock_probe.register_binary("cobc", PathBuf::from("/usr/bin/cobc"), "cobc 3.2");
    mock_probe.register_broken_binary("broken-cc", PathBuf::from("/usr/bin/broken-cc"), "perm");
    check(
        mock_probe
            .find_executable(&BinaryName::try_new("cobc")?, &[], &linux)
            .is_some(),
        "mock find hit",
    )?;
    check(
        mock_probe
            .find_executable(&BinaryName::try_new("absent")?, &[], &linux)
            .is_none(),
        "mock find miss",
    )?;
    check(
        mock_probe.probe_version(Path::new("/usr/bin/cobc"), &[])? == "cobc 3.2",
        "mock version ok",
    )?;
    check(
        mock_probe
            .probe_version(Path::new("/usr/bin/broken-cc"), &[])
            .is_err(),
        "mock version broken",
    )?;
    check(
        mock_probe
            .probe_version(Path::new("/usr/bin/unregistered"), &[])
            .is_err(),
        "mock version unregistered",
    )?;

    Ok(())
}

/// Tests template expansion on valid, escaped, and invalid placeholder inputs.
#[test]
fn template_expansion_happy_and_error_paths() -> Result<()> {
    let flags = vec![CommandArg::try_new("-O2")?];
    let prog_args = vec![CommandArg::try_new("35")?];
    let opt = CommandArg::try_new("2")?;
    let ctx_with_out = TemplateContext {
        input_path: Path::new(r"C:\bench\fib.R"),
        output_path: Some(Path::new(r"C:\tmp\fib.Rc")),
        profile_flags: &flags,
        program_args: &prog_args,
        opt_level: &opt,
    };
    let expanded = expand_template_args(
        &[
            "{profile_flags}".to_string(),
            "compiler::cmpfile('{input}', '{output}', optimize={{ {opt_level} }})".to_string(),
            "{program_args}".to_string(),
        ],
        &ctx_with_out,
    )?;
    check(
        expanded.get(1).is_some_and(|a| {
            a.as_str() == "compiler::cmpfile('C:/bench/fib.R', 'C:/tmp/fib.Rc', optimize={ 2 })"
        }),
        "inline template with escaped braces and forward slashes",
    )?;

    let ctx_no_out = TemplateContext {
        output_path: None,
        ..ctx_with_out
    };
    check(
        expand_template_args(&["{output}".to_string()], &ctx_no_out).is_err(),
        "missing output err",
    )?;
    check(
        expand_template_args(&["{unknown}".to_string()], &ctx_with_out).is_err(),
        "unknown placeholder err",
    )?;
    check(
        expand_template_args(&["{unclosed".to_string()], &ctx_with_out).is_err(),
        "unclosed brace err",
    )?;
    check(
        expand_template_args(&["stray}".to_string()], &ctx_with_out).is_err(),
        "stray closing brace err",
    )?;
    check(
        expand_template_args(&["bad\0token".to_string()], &ctx_with_out).is_err(),
        "nul token err",
    )?;

    Ok(())
}

/// Tests AOT compiler command generation and missing-artifact validation.
#[test]
fn aot_compiler_command_generation() -> Result<()> {
    let prog_args = vec![CommandArg::try_new("35")?];
    let aot_spec = CompilerSpec::custom_aot(
        CompilerId::try_new("my-cobc")?,
        CompilerDisplayName::try_new("My COBOL")?,
        LanguageId::cobol(),
        BinaryName::try_new("my-cobc")?,
    )
    .with_profile(
        OptimizationProfile::Release,
        ProfileConfig::new(vec![CommandArg::try_new("-O2")?], CommandArg::try_new("2")?).with_env(
            EnvVarName::try_new("COB_OPT")?,
            EnvVarValue::try_new("fast")?,
        ),
    );
    let aot_disc = DiscoveredCompiler::new(
        aot_spec,
        PathBuf::from("/bin/my-cobc"),
        None,
        DetectedVersion::try_from_probe_output("1.0")?,
    );
    let tname = TestName::try_new("fib")?;
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");
    check(
        aot_disc.artifact_filename(&tname, &linux).as_deref() == Some("fib"),
        "aot artifact",
    )?;
    check(
        aot_disc
            .build_compile_command(
                OptimizationProfile::Release,
                &[CommandArg::try_new("-Wall")?],
                Path::new("fib.cob"),
                Path::new("/tmp/fib"),
                Path::new("/tmp"),
            )?
            .is_some(),
        "aot compile cmd",
    )?;
    check(
        aot_disc
            .build_run_command(
                OptimizationProfile::Release,
                Path::new("fib.cob"),
                Some(Path::new("/tmp/fib")),
                &prog_args,
                None,
                Path::new("/tmp"),
            )?
            .program
            == Path::new("/tmp/fib"),
        "aot run binary",
    )?;
    check(
        aot_disc
            .build_run_command(
                OptimizationProfile::Default,
                Path::new("fib.cob"),
                None,
                &[],
                None,
                Path::new("/tmp"),
            )
            .is_err(),
        "aot missing artifact err",
    )?;

    // Also test bad template propagation inside build_compile_command and build_run_command
    let mut bad_tpl_disc = aot_disc;
    bad_tpl_disc.spec.mode = ExecutionMode::AheadOfTime {
        compile_template: vec!["{bad_compile}".to_string()],
        run_template: vec!["{bad_run}".to_string()],
    };
    check(
        bad_tpl_disc
            .build_compile_command(
                OptimizationProfile::Default,
                &[],
                Path::new("fib.cob"),
                Path::new("/tmp/fib"),
                Path::new("/tmp"),
            )
            .is_err(),
        "compile bad template propagation",
    )?;
    check(
        bad_tpl_disc
            .build_run_command(
                OptimizationProfile::Default,
                Path::new("fib.cob"),
                Some(Path::new("/tmp/fib")),
                &[],
                None,
                Path::new("/tmp"),
            )
            .is_err(),
        "run bad template propagation",
    )?;

    Ok(())
}

/// Tests `BytecodeVm` compiler command generation across explicit and default extensions.
#[test]
fn bytecode_vm_compiler_command_generation() -> Result<()> {
    let tname = TestName::try_new("fib")?;
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");

    for ext in [Some("Rc".to_string()), None] {
        let vm_spec = CompilerSpec {
            id: CompilerId::try_new("ocamlc")?,
            name: CompilerDisplayName::try_new("OCaml Bytecode")?,
            language: LanguageId::ocaml(),
            binaries: vec![BinaryName::try_new("ocamlc")?],
            version_args: vec![CommandArg::try_new("-version")?],
            version_match: None,
            version_strategy: compiler_benchmarks::VersionProbeStrategy::CliBanner,
            source: None,
            mode: ExecutionMode::BytecodeVm {
                compile_template: vec![
                    "{input}".to_string(),
                    "-o".to_string(),
                    "{output}".to_string(),
                ],
                runtime_binaries: vec![BinaryName::try_new("ocamlrun")?],
                runtime_template: vec!["{output}".to_string()],
                artifact_extension: ext.clone(),
            },
            profiles: BTreeMap::new(),
        };
        let vm_disc = DiscoveredCompiler::new(
            vm_spec,
            PathBuf::from("/bin/ocamlc"),
            Some(PathBuf::from("/bin/ocamlrun")),
            DetectedVersion::try_from_probe_output("5.2")?,
        );
        check(
            vm_disc.artifact_filename(&tname, &linux).is_some(),
            "vm artifact",
        )?;
        check(
            vm_disc
                .build_compile_command(
                    OptimizationProfile::Default,
                    &[],
                    Path::new("fib.ml"),
                    Path::new("/tmp/fib.bc"),
                    Path::new("/tmp"),
                )?
                .is_some(),
            "vm compile cmd",
        )?;
        check(
            vm_disc
                .build_run_command(
                    OptimizationProfile::Default,
                    Path::new("fib.ml"),
                    Some(Path::new("/tmp/fib.bc")),
                    &[],
                    None,
                    Path::new("/tmp"),
                )?
                .program
                == Path::new("/bin/ocamlrun"),
            "vm run cmd",
        )?;

        if ext.is_none() {
            let broken_vm = DiscoveredCompiler {
                runtime_executable: None,
                ..vm_disc
            };
            check(
                broken_vm
                    .build_run_command(
                        OptimizationProfile::Default,
                        Path::new("fib.ml"),
                        Some(Path::new("/tmp/fib.bc")),
                        &[],
                        None,
                        Path::new("/tmp"),
                    )
                    .is_err(),
                "vm missing runtime err",
            )?;
        }
    }

    Ok(())
}

/// Tests `DirectInterpret` command generation, output matchers, and suite builders.
#[test]
fn direct_interpreter_matchers_and_suite() -> Result<()> {
    let tname = TestName::try_new("fib")?;
    let linux = PlatformInfo::from_os_and_arch("linux", "x86_64");
    let interp_spec = CompilerSpec::custom_interpreter(
        CompilerId::try_new("gnu-r")?,
        CompilerDisplayName::try_new("GNU R")?,
        LanguageId::r(),
        BinaryName::try_new("Rscript")?,
    );
    let interp_disc = DiscoveredCompiler::new(
        interp_spec.clone(),
        PathBuf::from("/usr/bin/Rscript"),
        None,
        DetectedVersion::try_from_probe_output("R 4.5")?,
    );
    check(
        interp_disc.artifact_filename(&tname, &linux).is_none(),
        "interp no artifact",
    )?;
    check(
        interp_disc
            .build_compile_command(
                OptimizationProfile::Default,
                &[],
                Path::new("fib.R"),
                Path::new("/tmp/unused"),
                Path::new("/tmp"),
            )?
            .is_none(),
        "interp no compile cmd",
    )?;
    check(
        interp_disc
            .build_run_command(
                OptimizationProfile::Default,
                Path::new("fib.R"),
                None,
                &[],
                Some(Path::new("/tmp/in.txt")),
                Path::new("/tmp"),
            )?
            .program
            == Path::new("/usr/bin/Rscript"),
        "interp run cmd",
    )?;

    verify_all_output_matchers(&interp_spec.id, &tname)?;

    let mut btest = BenchmarkTest::new(tname)
        .with_source(LanguageId::r(), PathBuf::from("fib.R"))
        .with_expectation(OutputExpectation::default());
    let custom_exp = OutputExpectation {
        exit_code: ExitStatusCode::SUCCESS,
        stdout: StdoutMatcher::Contains("55".to_string()),
    };
    btest
        .language_expectations
        .insert(LanguageId::r(), custom_exp.clone());
    check(
        btest.expectation_for(&LanguageId::r()) == &custom_exp,
        "lang override expectation",
    )?;
    check(
        btest.expectation_for(&LanguageId::ocaml()) == &OutputExpectation::default(),
        "fallback expectation",
    )?;

    let suite = BenchmarkSuite::new(SuiteName::try_new("Demo")?)
        .with_test(btest)
        .with_compiler(interp_spec);
    check(
        suite.tests.len() == 1 && suite.custom_compilers.len() == 1,
        "suite populated",
    )?;

    Ok(())
}

/// Exercises every [`StdoutMatcher`] and exit-code mismatch branch in [`OutputExpectation::verify`].
///
/// # Arguments
///
/// * `cid` - Compiler identifier used in diagnostics.
/// * `tname` - Test name used in diagnostics.
///
/// # Errors
///
/// Returns an [`Error`] if any matcher behaves unexpectedly.
fn verify_all_output_matchers(cid: &CompilerId, tname: &TestName) -> Result<()> {
    let ok_out = CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "  result: 55\r\n".to_string(),
        stderr: String::new(),
    };
    let bad_exit_out = CommandOutput {
        exit_code: Some(ExitStatusCode::new(1)),
        stdout: "  result: 55\n".to_string(),
        stderr: "boom".to_string(),
    };

    check(
        OutputExpectation::default()
            .verify(cid, tname, &ok_out)
            .is_ok(),
        "any matcher ok",
    )?;
    check(
        OutputExpectation::default()
            .verify(cid, tname, &bad_exit_out)
            .is_err(),
        "exit mismatch err",
    )?;

    let exact_ok = OutputExpectation {
        exit_code: ExitStatusCode::SUCCESS,
        stdout: StdoutMatcher::Exact("  result: 55\n".to_string()),
    };
    let exact_bad = OutputExpectation {
        exit_code: ExitStatusCode::SUCCESS,
        stdout: StdoutMatcher::Exact("result: 55".to_string()),
    };
    check(exact_ok.verify(cid, tname, &ok_out).is_ok(), "exact ok")?;
    check(
        exact_bad.verify(cid, tname, &ok_out).is_err(),
        "exact mismatch",
    )?;

    let trim_ok = OutputExpectation {
        exit_code: ExitStatusCode::SUCCESS,
        stdout: StdoutMatcher::NormalizedTrimmed("result: 55\r\n".to_string()),
    };
    let trim_bad = OutputExpectation {
        exit_code: ExitStatusCode::SUCCESS,
        stdout: StdoutMatcher::NormalizedTrimmed("result: 56".to_string()),
    };
    check(trim_ok.verify(cid, tname, &ok_out).is_ok(), "trimmed ok")?;
    check(
        trim_bad.verify(cid, tname, &ok_out).is_err(),
        "trimmed mismatch",
    )?;

    let contains_ok = OutputExpectation {
        exit_code: ExitStatusCode::SUCCESS,
        stdout: StdoutMatcher::Contains("55".to_string()),
    };
    let contains_bad = OutputExpectation {
        exit_code: ExitStatusCode::SUCCESS,
        stdout: StdoutMatcher::Contains("999".to_string()),
    };
    check(
        contains_ok.verify(cid, tname, &ok_out).is_ok(),
        "contains ok",
    )?;
    check(
        contains_bad.verify(cid, tname, &ok_out).is_err(),
        "contains mismatch",
    )?;

    Ok(())
}
