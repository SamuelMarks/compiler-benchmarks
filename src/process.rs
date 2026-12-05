//! Child-process execution, OS resource telemetry (`wait4`), and binary discovery traits.
//!
//! Executes external compilers and benchmarked programs directly without an intermediate
//! shell (`Command::new`), avoiding shell-injection and cross-platform quoting hazards.

use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Instant;

use wait4::Wait4;

use crate::error::{Error, Result};
use crate::platform::PlatformInfo;
use crate::types::{
    BinaryName, ByteSize, CommandArg, DurationSeconds, EnvVarName, EnvVarValue, ExitStatusCode,
};

/// Complete, shell-free specification for spawning an external process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    /// Resolved executable path or name.
    pub program: PathBuf,
    /// Ordered discrete command-line arguments.
    pub args: Vec<CommandArg>,
    /// Environment variable overrides inherited by the child process.
    pub env: BTreeMap<EnvVarName, EnvVarValue>,
    /// Optional working directory for the child process.
    pub cwd: Option<PathBuf>,
    /// Optional file piped into the child process's standard input (`stdin`).
    pub stdin_file: Option<PathBuf>,
}

impl CommandSpec {
    /// Constructs a minimal [`CommandSpec`] with empty arguments and environment overrides.
    ///
    /// # Arguments
    ///
    /// * `program` - Executable path to invoke.
    ///
    /// # Returns
    ///
    /// Returns a new [`CommandSpec`].
    #[must_use]
    pub const fn new(program: PathBuf) -> Self {
        Self {
            program,
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: None,
            stdin_file: None,
        }
    }

    /// Replaces the argument list on `self`.
    ///
    /// # Arguments
    ///
    /// * `args` - Discrete command-line arguments.
    ///
    /// # Returns
    ///
    /// Returns the updated [`CommandSpec`].
    #[must_use]
    pub fn with_args(mut self, args: Vec<CommandArg>) -> Self {
        self.args = args;
        self
    }

    /// Replaces the environment override map on `self`.
    ///
    /// # Arguments
    ///
    /// * `env` - Validated environment variable key-value pairs.
    ///
    /// # Returns
    ///
    /// Returns the updated [`CommandSpec`].
    #[must_use]
    pub fn with_env(mut self, env: BTreeMap<EnvVarName, EnvVarValue>) -> Self {
        self.env = env;
        self
    }

    /// Sets the working directory on `self`.
    ///
    /// # Arguments
    ///
    /// * `cwd` - Working directory path for child execution.
    ///
    /// # Returns
    ///
    /// Returns the updated [`CommandSpec`].
    #[must_use]
    pub fn with_cwd(mut self, cwd: PathBuf) -> Self {
        self.cwd = Some(cwd);
        self
    }

    /// Sets an optional input file redirected to `stdin`.
    ///
    /// # Arguments
    ///
    /// * `stdin_file` - Optional path to feed into child `stdin`.
    ///
    /// # Returns
    ///
    /// Returns the updated [`CommandSpec`].
    #[must_use]
    pub fn with_stdin_file(mut self, stdin_file: Option<PathBuf>) -> Self {
        self.stdin_file = stdin_file;
        self
    }
}

/// Captured standard streams and exit status from a single-shot command execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    /// Exit status code (`None` only if terminated by a Unix signal without a code).
    pub exit_code: Option<ExitStatusCode>,
    /// Decoded standard output text.
    pub stdout: String,
    /// Decoded standard error text.
    pub stderr: String,
}

/// Timing and OS resource usage recorded for a single benchmarked child-process run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimedRunSample {
    /// Exit status code returned by the process.
    pub exit_code: Option<ExitStatusCode>,
    /// Monotonic wall-clock elapsed time in seconds.
    pub wall_time: DurationSeconds,
    /// User-mode CPU time in seconds reported by `wait4` / `GetProcessTimes`.
    pub user_time: DurationSeconds,
    /// Kernel-mode CPU time in seconds reported by `wait4` / `GetProcessTimes`.
    pub system_time: DurationSeconds,
    /// Peak resident set size (`RSS`) in bytes when reported (`> 0`) by the OS.
    pub peak_rss: Option<ByteSize>,
}

/// Trait abstracting child-process execution for verification and statistical benchmarking.
pub trait ProcessRunner: core::fmt::Debug + Send + Sync {
    /// Executes `spec` once, capturing `stdout`, `stderr`, and exit status.
    ///
    /// # Arguments
    ///
    /// * `spec` - Process command specification to run.
    ///
    /// # Returns
    ///
    /// Returns [`CommandOutput`] containing captured streams and exit code.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if opening `stdin_file` or spawning the process fails.
    fn run_captured(&self, spec: &CommandSpec) -> Result<CommandOutput>;

    /// Executes `spec` once with `stdout`/`stderr` discarded to `Stdio::null()`, measuring wall/CPU/RSS.
    ///
    /// # Arguments
    ///
    /// * `spec` - Process command specification to measure.
    ///
    /// # Returns
    ///
    /// Returns [`TimedRunSample`] containing wall time, user/system CPU time, and peak RSS.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] or [`Error::InvalidMetricValue`] if process launch or reaping fails.
    fn run_timed_once(&self, spec: &CommandSpec) -> Result<TimedRunSample>;
}

/// Production [`ProcessRunner`] backed by `std::process::Command` and `wait4::Wait4`.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsProcessRunner;

impl OsProcessRunner {
    /// Constructs a new [`OsProcessRunner`].
    ///
    /// # Returns
    ///
    /// Returns `OsProcessRunner`.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Configures a `std::process::Command` from `spec`, opening `stdin_file` if present.
    ///
    /// # Arguments
    ///
    /// * `spec` - Command specification describing binary, args, env, cwd, and stdin.
    ///
    /// # Returns
    ///
    /// Returns a ready-to-spawn [`Command`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if `spec.stdin_file` is set and cannot be opened.
    fn prepare_command(spec: &CommandSpec) -> Result<Command> {
        let mut cmd = Command::new(&spec.program);
        for arg in &spec.args {
            cmd.arg(arg.as_str());
        }
        for (key, val) in &spec.env {
            cmd.env(key.as_str(), val.as_str());
        }
        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }
        if let Some(stdin_path) = &spec.stdin_file {
            let file = File::open(stdin_path)?;
            cmd.stdin(Stdio::from(file));
        } else {
            cmd.stdin(Stdio::null());
        }
        Ok(cmd)
    }
}

impl ProcessRunner for OsProcessRunner {
    /// Spawns `spec` and captures `stdout`, `stderr`, and `exit_code`.
    ///
    /// # Arguments
    ///
    /// * `spec` - Process command specification.
    ///
    /// # Returns
    ///
    /// Returns [`CommandOutput`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if `stdin` opening or process spawning fails.
    fn run_captured(&self, spec: &CommandSpec) -> Result<CommandOutput> {
        let mut cmd = Self::prepare_command(spec)?;
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.output()
            .map(|output| CommandOutput {
                exit_code: output.status.code().map(ExitStatusCode::new),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            })
            .map_err(Error::from)
    }

    /// Spawns `spec` with null output streams, timing execution via `Instant` and `wait4`.
    ///
    /// # Arguments
    ///
    /// * `spec` - Process command specification.
    ///
    /// # Returns
    ///
    /// Returns [`TimedRunSample`] with wall-clock, CPU times, and peak RSS in bytes.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if process launch or `wait4` reaping fails.
    fn run_timed_once(&self, spec: &CommandSpec) -> Result<TimedRunSample> {
        let mut cmd = Self::prepare_command(spec)?;
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        let start = Instant::now();
        let child = cmd.spawn()?;
        child
            .wait4()
            .map(|res_use| {
                let wall_time = DurationSeconds::from_std_duration(start.elapsed());
                let user_time = DurationSeconds::from_std_duration(res_use.rusage.utime);
                let system_time = DurationSeconds::from_std_duration(res_use.rusage.stime);
                let peak_rss =
                    (res_use.rusage.maxrss > 0).then_some(ByteSize::new(res_use.rusage.maxrss));
                TimedRunSample {
                    exit_code: res_use.status.code().map(ExitStatusCode::new),
                    wall_time,
                    user_time,
                    system_time,
                    peak_rss,
                }
            })
            .map_err(Error::from)
    }
}

/// Trait abstracting executable discovery and compiler `--version` probing.
pub trait SystemProbe: core::fmt::Debug + Send + Sync {
    /// Searches `PATH` and `extra_dirs` for `binary` using platform executable conventions.
    ///
    /// # Arguments
    ///
    /// * `binary` - Logical binary name or path to locate.
    /// * `extra_dirs` - Additional fallback directories to search after `PATH`.
    /// * `platform` - Target platform descriptor governing `.exe`/`.cmd` candidate suffixes.
    ///
    /// # Returns
    ///
    /// Returns `Some(PathBuf)` when an executable is located, or `None` if absent.
    fn find_executable(
        &self,
        binary: &BinaryName,
        extra_dirs: &[PathBuf],
        platform: &PlatformInfo,
    ) -> Option<PathBuf>;

    /// Executes `executable` with `version_args` and returns raw version banner text.
    ///
    /// # Arguments
    ///
    /// * `executable` - Resolved path to the compiler binary.
    /// * `version_args` - Arguments requesting version output (e.g., `["--version"]`).
    ///
    /// # Returns
    ///
    /// Returns combined `stdout`/`stderr` text emitted by the probe command.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if invoking `executable` fails.
    fn probe_version(&self, executable: &Path, version_args: &[CommandArg]) -> Result<String>;
}

/// Production [`SystemProbe`] backed by `which` and [`OsProcessRunner`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OsSystemProbe;

impl OsSystemProbe {
    /// Constructs a new [`OsSystemProbe`].
    ///
    /// # Returns
    ///
    /// Returns `OsSystemProbe`.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl SystemProbe for OsSystemProbe {
    /// Searches `PATH` first via `which::which`, then checks `extra_dirs` via `which::which_in`.
    ///
    /// # Arguments
    ///
    /// * `binary` - Logical binary name or path to locate.
    /// * `extra_dirs` - Fallback installation directories to inspect if `PATH` lookup misses.
    /// * `platform` - Host platform descriptor governing candidate suffixes.
    ///
    /// # Returns
    ///
    /// Returns the resolved executable [`PathBuf`] if found.
    fn find_executable(
        &self,
        binary: &BinaryName,
        extra_dirs: &[PathBuf],
        platform: &PlatformInfo,
    ) -> Option<PathBuf> {
        let candidates = platform.binary_lookup_names(binary);
        for candidate in &candidates {
            if let Ok(found) = which::which(candidate) {
                return Some(found);
            }
        }
        let cwd = std::env::current_dir().unwrap_or_default();
        for dir in extra_dirs {
            for candidate in &candidates {
                if let Ok(found) = which::which_in(candidate, Some(dir.as_os_str()), &cwd) {
                    return Some(found);
                }
            }
        }
        None
    }

    /// Runs `executable` with `version_args` and concatenates `stdout` and `stderr`,
    /// rejecting signal-terminated or dynamic-linker-broken executables.
    ///
    /// # Arguments
    ///
    /// * `executable` - Resolved compiler executable path.
    /// * `version_args` - Version query flags.
    ///
    /// # Returns
    ///
    /// Returns combined version output text.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if spawning `executable` fails or the child fails dynamic linking / crashes.
    fn probe_version(&self, executable: &Path, version_args: &[CommandArg]) -> Result<String> {
        probe_version_with_runner(&OsProcessRunner, executable, version_args)
    }
}

/// Windows `NTSTATUS` `STATUS_DLL_NOT_FOUND` (`0xC0000135` as [`ExitStatusCode`]).
const WINDOWS_STATUS_DLL_NOT_FOUND: ExitStatusCode = ExitStatusCode::new(-1_073_741_515);

/// Windows `NTSTATUS` `STATUS_ENTRYPOINT_NOT_FOUND` (`0xC0000139` as [`ExitStatusCode`]).
const WINDOWS_STATUS_ENTRYPOINT_NOT_FOUND: ExitStatusCode = ExitStatusCode::new(-1_073_741_511);

/// Executes `executable` with `version_args` via `runner` and validates child startup health.
///
/// Rejects signal termination and OS dynamic-linker load failures (`dyld`, `ld.so`, `ntdll`).
///
/// # Arguments
///
/// * `runner` - Process runner implementation used to execute the probe command.
/// * `executable` - Resolved compiler executable path.
/// * `version_args` - Version or configuration query flags.
///
/// # Returns
///
/// Returns captured `stderr` when `stdout` is blank, or `"<stdout>\n<stderr>"` otherwise.
///
/// # Errors
///
/// Returns [`Error::Io`] if spawning fails, the process terminates via signal (`exit_code.is_none()`),
/// or the OS dynamic linker reports a missing shared library / DLL.
pub fn probe_version_with_runner(
    runner: &dyn ProcessRunner,
    executable: &Path,
    version_args: &[CommandArg],
) -> Result<String> {
    let spec = CommandSpec::new(executable.to_path_buf()).with_args(version_args.to_vec());
    let out = runner.run_captured(&spec)?;
    let combined = if out.stdout.trim().is_empty() {
        out.stderr
    } else {
        format!("{}\n{}", out.stdout, out.stderr)
    };
    let Some(code) = out.exit_code else {
        return Err(std::io::Error::other(format!(
            "version probe '{}' terminated by signal: {}",
            executable.display(),
            combined.trim()
        ))
        .into());
    };
    if is_dynamic_loader_failure(code, &combined) {
        return Err(std::io::Error::other(format!(
            "dynamic linker failed loading '{}' (exit {}): {}",
            executable.display(),
            code.get(),
            combined.trim()
        ))
        .into());
    }
    Ok(combined)
}

/// Checks whether `code` and `combined_output` indicate a fatal OS dynamic-linker startup error.
///
/// # Arguments
///
/// * `code` - Child process exit status code.
/// * `combined_output` - Combined `stdout`/`stderr` text emitted by the probe.
///
/// # Returns
///
/// Returns `true` for Windows `STATUS_DLL_NOT_FOUND` / `STATUS_ENTRYPOINT_NOT_FOUND`,
/// macOS `dyld` `"library not loaded:"`, or Linux `ld.so` `"error while loading shared libraries:"`.
fn is_dynamic_loader_failure(code: ExitStatusCode, combined_output: &str) -> bool {
    if code == WINDOWS_STATUS_DLL_NOT_FOUND || code == WINDOWS_STATUS_ENTRYPOINT_NOT_FOUND {
        return true;
    }
    let lower = combined_output.to_ascii_lowercase();
    lower.contains("library not loaded:") || lower.contains("error while loading shared libraries:")
}

/// Scripted FIFO mock [`ProcessRunner`] for deterministic unit testing of all lifecycle branches.
#[derive(Debug, Default)]
pub struct MockProcessRunner {
    /// Queued responses for [`ProcessRunner::run_captured`].
    captured_queue: Mutex<VecDeque<Result<CommandOutput>>>,
    /// Queued responses for [`ProcessRunner::run_timed_once`].
    timed_queue: Mutex<VecDeque<Result<TimedRunSample>>>,
    /// Recorded [`CommandSpec`] invocations in execution order.
    recorded_specs: Mutex<Vec<CommandSpec>>,
}

impl MockProcessRunner {
    /// Creates an empty [`MockProcessRunner`].
    ///
    /// # Returns
    ///
    /// Returns a new [`MockProcessRunner`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueues a scripted result for the next [`Self::run_captured`] call.
    ///
    /// # Arguments
    ///
    /// * `response` - Result to return when [`Self::run_captured`] is invoked.
    pub fn push_captured(&self, response: Result<CommandOutput>) {
        self.captured_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(response);
    }

    /// Enqueues a scripted result for the next [`Self::run_timed_once`] call.
    ///
    /// # Arguments
    ///
    /// * `response` - Result to return when [`Self::run_timed_once`] is invoked.
    pub fn push_timed(&self, response: Result<TimedRunSample>) {
        self.timed_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(response);
    }

    /// Returns a snapshot of all [`CommandSpec`]s executed so far.
    ///
    /// # Returns
    ///
    /// Returns cloned [`CommandSpec`] items in invocation order.
    #[must_use]
    pub fn recorded_commands(&self) -> Vec<CommandSpec> {
        self.recorded_specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl ProcessRunner for MockProcessRunner {
    /// Pops and returns the next scripted [`CommandOutput`] response.
    ///
    /// # Arguments
    ///
    /// * `spec` - Executed command specification recorded for inspection.
    ///
    /// # Returns
    ///
    /// Returns the scripted [`CommandOutput`].
    ///
    /// # Errors
    ///
    /// Returns the scripted error or [`Error::Io`] if the queue is exhausted.
    fn run_captured(&self, spec: &CommandSpec) -> Result<CommandOutput> {
        self.recorded_specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(spec.clone());
        self.captured_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
            .unwrap_or_else(|| {
                Err(Error::Io(std::io::Error::other(
                    "mock captured queue exhausted",
                )))
            })
    }

    /// Pops and returns the next scripted [`TimedRunSample`] response.
    ///
    /// # Arguments
    ///
    /// * `spec` - Executed command specification recorded for inspection.
    ///
    /// # Returns
    ///
    /// Returns the scripted [`TimedRunSample`].
    ///
    /// # Errors
    ///
    /// Returns the scripted error or [`Error::Io`] if the queue is exhausted.
    fn run_timed_once(&self, spec: &CommandSpec) -> Result<TimedRunSample> {
        self.recorded_specs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(spec.clone());
        self.timed_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
            .unwrap_or_else(|| {
                Err(Error::Io(std::io::Error::other(
                    "mock timed queue exhausted",
                )))
            })
    }
}

/// Deterministic table-driven [`SystemProbe`] for testing compiler discovery across platforms.
#[derive(Debug, Default)]
pub struct MockSystemProbe {
    /// Map from binary name string to resolved executable path.
    binaries: BTreeMap<String, PathBuf>,
    /// Map from executable path to default version probe result (`Ok(banner)` or `Err(msg)`).
    versions: BTreeMap<PathBuf, core::result::Result<String, String>>,
    /// Optional overrides keyed by `(executable_path, exact_probe_args)` (e.g., `--dump_configuration`).
    arg_versions: BTreeMap<(PathBuf, Vec<CommandArg>), core::result::Result<String, String>>,
}

impl MockSystemProbe {
    /// Constructs an empty [`MockSystemProbe`].
    ///
    /// # Returns
    ///
    /// Returns a new [`MockSystemProbe`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an executable and its `--version` banner in the mock probe table.
    ///
    /// # Arguments
    ///
    /// * `binary_name` - Binary name queried via `find_executable`.
    /// * `resolved_path` - Path returned for `binary_name`.
    /// * `version_banner` - Version text returned by `probe_version` for `resolved_path`.
    pub fn register_binary(
        &mut self,
        binary_name: impl Into<String>,
        resolved_path: PathBuf,
        version_banner: impl Into<String>,
    ) {
        self.binaries
            .insert(binary_name.into(), resolved_path.clone());
        self.versions
            .insert(resolved_path, Ok(version_banner.into()));
    }

    /// Registers an executable whose version probe fails with an I/O error.
    ///
    /// # Arguments
    ///
    /// * `binary_name` - Binary name queried via `find_executable`.
    /// * `resolved_path` - Path returned for `binary_name`.
    /// * `error_message` - Simulated I/O error description returned by `probe_version`.
    pub fn register_broken_binary(
        &mut self,
        binary_name: impl Into<String>,
        resolved_path: PathBuf,
        error_message: impl Into<String>,
    ) {
        self.binaries
            .insert(binary_name.into(), resolved_path.clone());
        self.versions
            .insert(resolved_path, Err(error_message.into()));
    }

    /// Registers an argument-specific probe output (such as `--dump_configuration` or `-E -x c++ - -v`)
    /// for `resolved_path`.
    ///
    /// # Arguments
    ///
    /// * `resolved_path` - Executable path queried via `probe_version`.
    /// * `probe_args` - Exact argument vector matching this override.
    /// * `outcome` - `Ok(output)` or `Err(error_message)` returned when `probe_args` match.
    pub fn register_probe_with_args(
        &mut self,
        resolved_path: PathBuf,
        probe_args: Vec<CommandArg>,
        outcome: core::result::Result<String, String>,
    ) {
        self.arg_versions
            .insert((resolved_path, probe_args), outcome);
    }
}

impl SystemProbe for MockSystemProbe {
    /// Looks up `binary` (using platform suffix expansion) in `self.binaries`.
    ///
    /// # Arguments
    ///
    /// * `binary` - Logical binary name.
    /// * `extra_dirs` - Unused fallback directory list in mock lookup.
    /// * `platform` - Platform governing candidate names.
    ///
    /// # Returns
    ///
    /// Returns `Some(PathBuf)` if registered.
    fn find_executable(
        &self,
        binary: &BinaryName,
        extra_dirs: &[PathBuf],
        platform: &PlatformInfo,
    ) -> Option<PathBuf> {
        let _ = extra_dirs;
        for candidate in platform.binary_lookup_names(binary) {
            if let Some(found) = self.binaries.get(&candidate) {
                return Some(found.clone());
            }
        }
        None
    }

    /// Returns the registered version banner or simulated I/O error for `executable`.
    ///
    /// # Arguments
    ///
    /// * `executable` - Executable path to query.
    /// * `version_args` - Version flags passed by the caller.
    ///
    /// # Returns
    ///
    /// Returns the mocked version banner string.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if `executable` was registered as broken or is unregistered.
    fn probe_version(&self, executable: &Path, version_args: &[CommandArg]) -> Result<String> {
        let specific_key = (executable.to_path_buf(), version_args.to_vec());
        if let Some(specific) = self.arg_versions.get(&specific_key) {
            return match specific {
                Ok(text) => Ok(text.clone()),
                Err(msg) => Err(Error::Io(std::io::Error::other(msg.clone()))),
            };
        }
        match self.versions.get(executable) {
            Some(Ok(banner)) => Ok(banner.clone()),
            Some(Err(msg)) => Err(Error::Io(std::io::Error::other(msg.clone()))),
            None => Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "unregistered executable in MockSystemProbe",
            ))),
        }
    }
}
