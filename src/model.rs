//! Core benchmark, compiler, execution-mode, template, and suite domain models.
//!
//! Models ahead-of-time native compilers, two-stage bytecode + virtual-machine compilers,
//! and direct interpreters/JITs across named cross-language benchmark suites.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::platform::{PlatformInfo, normalize_line_endings};
use crate::process::{CommandOutput, CommandSpec};
use crate::toolchain::{CompilerSourceOrigin, MaintainedSourceSpec};
use crate::types::{
    BinaryName, CommandArg, CompilerDisplayName, CompilerId, DetectedVersion, EnvVarName,
    EnvVarValue, ExitStatusCode, LanguageId, OptimizationProfile, SuiteName, TestName,
};

/// Context values bound during safe command-template argument expansion.
#[derive(Debug, Clone)]
pub struct TemplateContext<'a> {
    /// Path to the benchmark source file (`{input}`).
    pub input_path: &'a Path,
    /// Optional path to the compiled output artifact (`{output}`).
    pub output_path: Option<&'a Path>,
    /// Optimization flags active for the selected profile (`{profile_flags}`).
    pub profile_flags: &'a [CommandArg],
    /// Runtime benchmark arguments (`{program_args}`).
    pub program_args: &'a [CommandArg],
    /// Scalar optimization level token such as `"0"`, `"2"`, or `"3"` (`{opt_level}`).
    pub opt_level: &'a CommandArg,
}

/// Expands a slice of template strings into discrete [`CommandArg`] tokens without shell parsing.
///
/// Whole-token placeholders `"{profile_flags}"` and `"{program_args}"` splice zero or more
/// discrete arguments directly into the output vector. Inline placeholders `"{input}"`,
/// `"{output}"`, and `"{opt_level}"` interpolate safely inside individual tokens (such as R `-e`
/// expressions), while `"{{"` and `"}}"` escape literal braces.
///
/// # Arguments
///
/// * `templates` - Ordered raw template tokens declared by a compiler's execution mode.
/// * `ctx` - Bound source/output paths, profile flags, and runtime arguments.
///
/// # Returns
///
/// Returns the expanded `Vec<CommandArg>`.
///
/// # Errors
///
/// Returns [`Error::TemplateInterpolation`] if an unknown `{...}` placeholder is encountered or
/// if `{output}` is referenced when `ctx.output_path` is `None`.
pub fn expand_template_args(
    templates: &[String],
    ctx: &TemplateContext<'_>,
) -> Result<Vec<CommandArg>> {
    let mut expanded = Vec::new();
    for raw in templates {
        if raw == "{profile_flags}" {
            expanded.extend(ctx.profile_flags.iter().cloned());
        } else if raw == "{program_args}" {
            expanded.extend(ctx.program_args.iter().cloned());
        } else {
            let interpolated = interpolate_single_token(raw, ctx)?;
            expanded.push(CommandArg::try_new(interpolated)?);
        }
    }
    Ok(expanded)
}

/// Interpolates `{input}`, `{output}`, `{opt_level}`, and escaped `{{`/`}}` inside a single token.
///
/// # Arguments
///
/// * `template` - Single raw argument template string.
/// * `ctx` - Bound [`TemplateContext`] values.
///
/// # Returns
///
/// Returns the interpolated argument string.
///
/// # Errors
///
/// Returns [`Error::TemplateInterpolation`] on unclosed braces, unknown tokens, or missing `{output}`.
fn interpolate_single_token(template: &str, ctx: &TemplateContext<'_>) -> Result<String> {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '{' {
            if chars.peek() == Some(&'{') {
                let _ = chars.next();
                out.push('{');
                continue;
            }
            let mut token = String::new();
            let mut closed = false;
            for next_ch in chars.by_ref() {
                if next_ch == '}' {
                    closed = true;
                    break;
                }
                token.push(next_ch);
            }
            if !closed {
                return Err(Error::TemplateInterpolation {
                    template: template.to_string(),
                    placeholder: token,
                });
            }
            match token.as_str() {
                "input" => out.push_str(&portable_path_token(ctx.input_path)),
                "output" => {
                    let out_path = ctx
                        .output_path
                        .ok_or_else(|| Error::TemplateInterpolation {
                            template: template.to_string(),
                            placeholder: "output".to_string(),
                        })?;
                    out.push_str(&portable_path_token(out_path));
                }
                "opt_level" => out.push_str(ctx.opt_level.as_str()),
                _ => {
                    return Err(Error::TemplateInterpolation {
                        template: template.to_string(),
                        placeholder: token,
                    });
                }
            }
        } else if ch == '}' {
            if chars.peek() == Some(&'}') {
                let _ = chars.next();
                out.push('}');
            } else {
                return Err(Error::TemplateInterpolation {
                    template: template.to_string(),
                    placeholder: "}".to_string(),
                });
            }
        } else {
            out.push(ch);
        }
    }

    Ok(out)
}

/// Converts `path` to forward-slash UTF-8 form so embedded expressions (such as R string literals on Windows) never misinterpret `\` escapes.
///
/// # Arguments
///
/// * `path` - Filesystem path to format.
///
/// # Returns
///
/// Returns `path` formatted with `'/'` separators.
fn portable_path_token(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Compiler flags, environment variables, and scalar optimization level for one [`OptimizationProfile`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileConfig {
    /// Discrete compiler flags injected at `"{profile_flags}"`.
    #[serde(default)]
    pub flags: Vec<CommandArg>,
    /// Environment variable overrides active during compilation and execution.
    #[serde(default)]
    pub env: BTreeMap<EnvVarName, EnvVarValue>,
    /// Numeric/scalar optimization token injected at `"{opt_level}"` (defaults to `"0"`).
    #[serde(default = "CommandArg::default_opt_level")]
    pub opt_level_token: CommandArg,
}

impl Default for ProfileConfig {
    /// Constructs an empty [`ProfileConfig`] with `opt_level_token = "0"`.
    ///
    /// # Returns
    ///
    /// Returns the default [`ProfileConfig`].
    fn default() -> Self {
        Self {
            flags: Vec::new(),
            env: BTreeMap::new(),
            opt_level_token: CommandArg::default_opt_level(),
        }
    }
}

impl ProfileConfig {
    /// Constructs a [`ProfileConfig`] from explicit flags.
    ///
    /// # Arguments
    ///
    /// * `flags` - Compiler optimization flags.
    /// * `opt_level_token` - Scalar optimization token (`"0"`, `"2"`, `"3"`).
    ///
    /// # Returns
    ///
    /// Returns a configured [`ProfileConfig`].
    #[must_use]
    pub const fn new(flags: Vec<CommandArg>, opt_level_token: CommandArg) -> Self {
        Self {
            flags,
            env: BTreeMap::new(),
            opt_level_token,
        }
    }

    /// Inserts an environment variable override into `self`.
    ///
    /// # Arguments
    ///
    /// * `key` - Validated environment variable name.
    /// * `value` - Validated environment variable value.
    ///
    /// # Returns
    ///
    /// Returns the updated [`ProfileConfig`].
    #[must_use]
    pub fn with_env(mut self, key: EnvVarName, value: EnvVarValue) -> Self {
        self.env.insert(key, value);
        self
    }
}

/// Describes how a compiler builds and runs source programs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Ahead-of-time native compilation producing an OS executable (`{output}`) executed directly.
    AheadOfTime {
        /// Argument templates passed to the compiler binary (e.g., `["{profile_flags}", "{input}", "-o", "{output}"]`).
        compile_template: Vec<String>,
        /// Argument templates passed to the compiled `{output}` binary (e.g., `["{program_args}"]`).
        run_template: Vec<String>,
    },
    /// Two-stage compilation producing a bytecode/module artifact (`{output}`) executed by a VM runtime binary.
    BytecodeVm {
        /// Argument templates passed to the compiler binary.
        compile_template: Vec<String>,
        /// Candidate VM runtime executable names (e.g., `["ocamlrun"]` or `["Rscript"]`).
        runtime_binaries: Vec<BinaryName>,
        /// Argument templates passed to the VM runtime binary (e.g., `["{output}", "{program_args}"]`).
        runtime_template: Vec<String>,
        /// Optional file extension appended to `{output}` (e.g., `"bc"` or `"Rc"`).
        artifact_extension: Option<String>,
    },
    /// Single-stage interpreter or JIT execution running `{input}` directly without a separate compile step.
    DirectInterpret {
        /// Argument templates passed to the interpreter/JIT binary (e.g., `["--vanilla", "{input}", "{program_args}"]`).
        run_template: Vec<String>,
    },
}

/// Strategy for extracting or synthesizing a [`DetectedVersion`] when probing an executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VersionProbeStrategy {
    /// Require `version_args` output to yield a non-empty banner (and optional `version_match`).
    #[default]
    CliBanner,
    /// Prefer a clean CLI `--version` banner when supported, falling back to provenance metadata
    /// (e.g., sibling `Cargo.toml` + `.git/HEAD` or GitHub Release tag) when the binary rejects `--version`.
    #[serde(alias = "cli_banner_or_provenance")]
    CliBannerWithProvenanceFallback,
}

/// Declarative or programmatic specification of a built-in or user-defined compiler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompilerSpec {
    /// Unique lowercase identifier (e.g., `"gnu-r"`, `"rook"`, `"olang"`, `"coblang"`).
    pub id: CompilerId,
    /// Human-readable display title.
    pub name: CompilerDisplayName,
    /// Target programming language compiled or executed by this tool.
    pub language: LanguageId,
    /// Ordered candidate executable names or paths searched during discovery.
    pub binaries: Vec<BinaryName>,
    /// Arguments passed when querying the compiler's version banner.
    pub version_args: Vec<CommandArg>,
    /// Optional case-insensitive substring required in version output (disambiguates `Rscript` variants).
    pub version_match: Option<String>,
    /// Strategy for interpreting `--version` output vs provenance metadata.
    #[serde(default)]
    pub version_strategy: VersionProbeStrategy,
    /// Optional two-tier (`../<dir>` `WiP` + GitHub Release binary) source coordinates.
    #[serde(default)]
    pub source: Option<MaintainedSourceSpec>,
    /// Compilation and execution lifecycle model.
    pub mode: ExecutionMode,
    /// Per-profile optimization flags and environment variables.
    #[serde(default)]
    pub profiles: BTreeMap<OptimizationProfile, ProfileConfig>,
}

impl CompilerSpec {
    /// Convenience constructor for a standard ahead-of-time native compiler (`{profile_flags} {input} -o {output}`).
    ///
    /// # Arguments
    ///
    /// * `id` - Unique compiler identifier.
    /// * `name` - Human-readable compiler display name.
    /// * `language` - Language identifier compiled by this binary.
    /// * `binary` - Executable name or path.
    ///
    /// # Returns
    ///
    /// Returns a [`CompilerSpec`] preconfigured with `--version` and standard AOT templates.
    #[must_use]
    pub fn custom_aot(
        id: CompilerId,
        name: CompilerDisplayName,
        language: LanguageId,
        binary: BinaryName,
    ) -> Self {
        Self {
            id,
            name,
            language,
            binaries: vec![binary],
            version_args: vec![CommandArg::version_flag()],
            version_match: None,
            version_strategy: VersionProbeStrategy::CliBanner,
            source: None,
            mode: ExecutionMode::AheadOfTime {
                compile_template: vec![
                    "{profile_flags}".to_string(),
                    "{input}".to_string(),
                    "-o".to_string(),
                    "{output}".to_string(),
                ],
                run_template: vec!["{program_args}".to_string()],
            },
            profiles: BTreeMap::new(),
        }
    }

    /// Convenience constructor for a two-stage bytecode + VM compiler (`{profile_flags} {input} -o {output}`).
    ///
    /// # Arguments
    ///
    /// * `id` - Unique compiler identifier.
    /// * `name` - Human-readable compiler display name.
    /// * `language` - Language identifier compiled by this binary.
    /// * `compiler_binary` - Bytecode compiler executable name or path.
    /// * `runtime_binary` - Virtual-machine runtime executable name or path.
    ///
    /// # Returns
    ///
    /// Returns a [`CompilerSpec`] configured in [`ExecutionMode::BytecodeVm`] mode.
    #[must_use]
    pub fn custom_bytecode_vm(
        id: CompilerId,
        name: CompilerDisplayName,
        language: LanguageId,
        compiler_binary: BinaryName,
        runtime_binary: BinaryName,
    ) -> Self {
        Self {
            id,
            name,
            language,
            binaries: vec![compiler_binary],
            version_args: vec![CommandArg::version_flag()],
            version_match: None,
            version_strategy: VersionProbeStrategy::CliBanner,
            source: None,
            mode: ExecutionMode::BytecodeVm {
                compile_template: vec![
                    "{profile_flags}".to_string(),
                    "{input}".to_string(),
                    "-o".to_string(),
                    "{output}".to_string(),
                ],
                runtime_binaries: vec![runtime_binary],
                runtime_template: vec!["{output}".to_string(), "{program_args}".to_string()],
                artifact_extension: Some("bc".to_string()),
            },
            profiles: BTreeMap::new(),
        }
    }

    /// Convenience constructor for a single-stage interpreter or JIT (`{profile_flags} {input} {program_args}`).
    ///
    /// # Arguments
    ///
    /// * `id` - Unique compiler/interpreter identifier.
    /// * `name` - Human-readable display name.
    /// * `language` - Language identifier executed by this binary.
    /// * `binary` - Interpreter executable name or path.
    ///
    /// # Returns
    ///
    /// Returns a [`CompilerSpec`] configured in [`ExecutionMode::DirectInterpret`] mode.
    #[must_use]
    pub fn custom_interpreter(
        id: CompilerId,
        name: CompilerDisplayName,
        language: LanguageId,
        binary: BinaryName,
    ) -> Self {
        Self {
            id,
            name,
            language,
            binaries: vec![binary],
            version_args: vec![CommandArg::version_flag()],
            version_match: None,
            version_strategy: VersionProbeStrategy::CliBanner,
            source: None,
            mode: ExecutionMode::DirectInterpret {
                run_template: vec![
                    "{profile_flags}".to_string(),
                    "{input}".to_string(),
                    "{program_args}".to_string(),
                ],
            },
            profiles: BTreeMap::new(),
        }
    }

    /// Attaches two-tier maintained source coordinates (`../<dir>` `WiP` + GitHub Release fallback).
    ///
    /// # Arguments
    ///
    /// * `source` - Maintained sibling and GitHub repository specification.
    ///
    /// # Returns
    ///
    /// Returns the updated [`CompilerSpec`].
    #[must_use]
    pub fn with_maintained_source(mut self, source: MaintainedSourceSpec) -> Self {
        self.source = Some(source);
        self
    }

    /// Sets the [`VersionProbeStrategy`] on `self`.
    ///
    /// # Arguments
    ///
    /// * `strategy` - Version banner extraction strategy.
    ///
    /// # Returns
    ///
    /// Returns the updated [`CompilerSpec`].
    #[must_use]
    pub const fn with_version_strategy(mut self, strategy: VersionProbeStrategy) -> Self {
        self.version_strategy = strategy;
        self
    }

    /// Attaches or replaces the [`ProfileConfig`] for `profile`.
    ///
    /// # Arguments
    ///
    /// * `profile` - Target optimization profile.
    /// * `config` - Flags and environment variables for `profile`.
    ///
    /// # Returns
    ///
    /// Returns the updated [`CompilerSpec`].
    #[must_use]
    pub fn with_profile(mut self, profile: OptimizationProfile, config: ProfileConfig) -> Self {
        self.profiles.insert(profile, config);
        self
    }

    /// Resolves the [`ProfileConfig`] for `profile`, falling back to [`ProfileConfig::default`].
    ///
    /// # Arguments
    ///
    /// * `profile` - Requested optimization profile.
    ///
    /// # Returns
    ///
    /// Returns the configured or empty default [`ProfileConfig`].
    #[must_use]
    pub fn profile_config(&self, profile: OptimizationProfile) -> ProfileConfig {
        self.profiles.get(&profile).cloned().unwrap_or_default()
    }
}

/// Installed compiler whose binaries and version banner have been resolved on the host system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredCompiler {
    /// Underlying compiler specification.
    pub spec: CompilerSpec,
    /// Resolved path to the primary compiler or interpreter binary.
    pub executable: PathBuf,
    /// Resolved path to the VM runtime binary (populated for [`ExecutionMode::BytecodeVm`]).
    pub runtime_executable: Option<PathBuf>,
    /// Single-line version banner reported by the compiler or provenance metadata.
    pub version: DetectedVersion,
    /// Tier from which this compiler was resolved (`SystemPath`, `SiblingWip`, or `GithubRelease`).
    pub origin: CompilerSourceOrigin,
    /// Additional compile-time arguments injected by companion runtime discovery (e.g., `-L <rt_dir>`).
    pub extra_compile_args: Vec<CommandArg>,
    /// Additional environment variables injected during compilation and execution.
    pub extra_env: BTreeMap<EnvVarName, EnvVarValue>,
}

impl DiscoveredCompiler {
    /// Constructs a [`DiscoveredCompiler`] resolved from [`CompilerSourceOrigin::SystemPath`] without extra companion flags.
    ///
    /// # Arguments
    ///
    /// * `spec` - Underlying compiler specification.
    /// * `executable` - Resolved compiler binary path.
    /// * `runtime_executable` - Optional VM runtime binary path.
    /// * `version` - Detected version banner.
    ///
    /// # Returns
    ///
    /// Returns a new [`DiscoveredCompiler`].
    #[must_use]
    pub const fn new(
        spec: CompilerSpec,
        executable: PathBuf,
        runtime_executable: Option<PathBuf>,
        version: DetectedVersion,
    ) -> Self {
        Self {
            spec,
            executable,
            runtime_executable,
            version,
            origin: CompilerSourceOrigin::SystemPath,
            extra_compile_args: Vec::new(),
            extra_env: BTreeMap::new(),
        }
    }
    /// Computes the output artifact filename inside a workspace directory, or `None` for direct interpreters.
    ///
    /// # Arguments
    ///
    /// * `test_name` - Canonical test name used as the artifact stem.
    /// * `platform` - Host platform governing `.exe` suffixes for native executables.
    ///
    /// # Returns
    ///
    /// Returns `Some(filename)` for AOT/`BytecodeVm` modes or `None` for `DirectInterpret`.
    #[must_use]
    pub fn artifact_filename(
        &self,
        test_name: &TestName,
        platform: &PlatformInfo,
    ) -> Option<String> {
        match &self.spec.mode {
            ExecutionMode::AheadOfTime { .. } => Some(platform.executable_filename(test_name)),
            ExecutionMode::BytecodeVm {
                artifact_extension, ..
            } => Some(artifact_extension.as_ref().map_or_else(
                || format!("{}.bc", test_name.as_str()),
                |ext| format!("{}.{ext}", test_name.as_str()),
            )),
            ExecutionMode::DirectInterpret { .. } => None,
        }
    }

    /// Builds the compilation [`CommandSpec`] when the compiler uses a separate compile step.
    ///
    /// # Arguments
    ///
    /// * `profile` - Active optimization profile.
    /// * `extra_flags` - Additional user-supplied compiler flags appended after profile flags.
    /// * `input_source` - Source file path (`{input}`).
    /// * `output_artifact` - Target artifact path (`{output}`).
    /// * `working_dir` - Isolated temporary workspace directory.
    ///
    /// # Returns
    ///
    /// Returns `Ok(Some(CommandSpec))` for AOT/`BytecodeVm` compilers, or `Ok(None)` for `DirectInterpret`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TemplateInterpolation`] if template expansion fails.
    pub fn build_compile_command(
        &self,
        profile: OptimizationProfile,
        extra_flags: &[CommandArg],
        input_source: &Path,
        output_artifact: &Path,
        working_dir: &Path,
    ) -> Result<Option<CommandSpec>> {
        let templates = match &self.spec.mode {
            ExecutionMode::AheadOfTime {
                compile_template, ..
            }
            | ExecutionMode::BytecodeVm {
                compile_template, ..
            } => compile_template,
            ExecutionMode::DirectInterpret { .. } => return Ok(None),
        };

        let prof = self.spec.profile_config(profile);
        let mut combined_flags = prof.flags;
        combined_flags.extend(self.extra_compile_args.iter().cloned());
        combined_flags.extend(extra_flags.iter().cloned());

        let mut combined_env = self.extra_env.clone();
        combined_env.extend(prof.env);

        let ctx = TemplateContext {
            input_path: input_source,
            output_path: Some(output_artifact),
            profile_flags: &combined_flags,
            program_args: &[],
            opt_level: &prof.opt_level_token,
        };
        let args = expand_template_args(templates, &ctx)?;
        Ok(Some(
            CommandSpec::new(self.executable.clone())
                .with_args(args)
                .with_env(combined_env)
                .with_cwd(working_dir.to_path_buf()),
        ))
    }

    /// Builds the execution [`CommandSpec`] for running the compiled artifact, VM, or interpreter.
    ///
    /// # Arguments
    ///
    /// * `profile` - Active optimization profile.
    /// * `input_source` - Original source file path (`{input}`).
    /// * `compiled_artifact` - Compiled artifact path (`{output}`), required for AOT and `BytecodeVm` modes.
    /// * `program_args` - Runtime arguments passed to the benchmarked program (`{program_args}`).
    /// * `stdin_file` - Optional file piped to `stdin`.
    /// * `working_dir` - Working directory for execution.
    ///
    /// # Returns
    ///
    /// Returns the prepared [`CommandSpec`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::ConfigValidation`] or [`Error::TemplateInterpolation`] if required paths or templates are invalid.
    pub fn build_run_command(
        &self,
        profile: OptimizationProfile,
        input_source: &Path,
        compiled_artifact: Option<&Path>,
        program_args: &[CommandArg],
        stdin_file: Option<&Path>,
        working_dir: &Path,
    ) -> Result<CommandSpec> {
        let prof = self.spec.profile_config(profile);
        let ctx = TemplateContext {
            input_path: input_source,
            output_path: compiled_artifact,
            profile_flags: &prof.flags,
            program_args,
            opt_level: &prof.opt_level_token,
        };

        let (program, templates) = match &self.spec.mode {
            ExecutionMode::AheadOfTime { run_template, .. } => {
                let bin = compiled_artifact.ok_or_else(|| Error::ConfigValidation {
                    message: format!(
                        "AOT compiler '{}' requires a compiled artifact path to execute",
                        self.spec.id
                    ),
                })?;
                (bin.to_path_buf(), run_template)
            }
            ExecutionMode::BytecodeVm {
                runtime_template, ..
            } => {
                let rt =
                    self.runtime_executable
                        .as_ref()
                        .ok_or_else(|| Error::ConfigValidation {
                            message: format!(
                                "BytecodeVm compiler '{}' missing resolved runtime executable",
                                self.spec.id
                            ),
                        })?;
                (rt.clone(), runtime_template)
            }
            ExecutionMode::DirectInterpret { run_template } => {
                (self.executable.clone(), run_template)
            }
        };

        let args = expand_template_args(templates, &ctx)?;
        let mut combined_env = self.extra_env.clone();
        combined_env.extend(prof.env);
        Ok(CommandSpec::new(program)
            .with_args(args)
            .with_env(combined_env)
            .with_cwd(working_dir.to_path_buf())
            .with_stdin_file(stdin_file.map(Path::to_path_buf)))
    }
}

/// Rule for matching captured `stdout` during correctness verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "value", rename_all = "snake_case")]
pub enum StdoutMatcher {
    /// Accept any standard output text.
    Any,
    /// Require exact byte-for-byte equality (after `\r\n` -> `\n` newline normalization).
    Exact(
        /// Expected normalized output string.
        String,
    ),
    /// Require equality after `\r\n` -> `\n` normalization and leading/trailing whitespace trimming.
    NormalizedTrimmed(
        /// Expected trimmed output string.
        String,
    ),
    /// Require that normalized `stdout` contains the specified substring.
    Contains(
        /// Required substring.
        String,
    ),
}

/// Expected exit code and standard output contract for a benchmark test.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputExpectation {
    /// Expected process exit status code (defaults to `0`).
    pub exit_code: ExitStatusCode,
    /// Standard output matching policy.
    pub stdout: StdoutMatcher,
}

impl Default for OutputExpectation {
    /// Expects exit code `0` and [`StdoutMatcher::Any`].
    ///
    /// # Returns
    ///
    /// Returns the default [`OutputExpectation`].
    fn default() -> Self {
        Self {
            exit_code: ExitStatusCode::SUCCESS,
            stdout: StdoutMatcher::Any,
        }
    }
}

impl OutputExpectation {
    /// Validates `output` against `self.exit_code` and `self.stdout`.
    ///
    /// # Arguments
    ///
    /// * `compiler_id` - Compiler identifier reported on failure.
    /// * `test_name` - Logical test name reported on failure.
    /// * `output` - Captured process execution output to validate.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` when both exit status and `stdout` match expectations.
    ///
    /// # Errors
    ///
    /// Returns [`Error::OutputMismatch`] if either the exit code or `stdout` diverges.
    pub fn verify(
        &self,
        compiler_id: &CompilerId,
        test_name: &TestName,
        output: &CommandOutput,
    ) -> Result<()> {
        if output.exit_code != Some(self.exit_code) {
            return Err(Error::OutputMismatch {
                compiler_id: compiler_id.to_string(),
                test_name: test_name.to_string(),
                expected: format!("exit code {}", self.exit_code),
                actual: format!(
                    "exit code {:?} (stderr: {})",
                    output.exit_code,
                    output.stderr.trim()
                ),
            });
        }

        let normalized_actual = normalize_line_endings(&output.stdout);
        match &self.stdout {
            StdoutMatcher::Any => Ok(()),
            StdoutMatcher::Exact(exp) => {
                let normalized_exp = normalize_line_endings(exp);
                if normalized_actual == normalized_exp {
                    Ok(())
                } else {
                    Err(Error::OutputMismatch {
                        compiler_id: compiler_id.to_string(),
                        test_name: test_name.to_string(),
                        expected: format!("exact stdout {normalized_exp:?}"),
                        actual: format!("{normalized_actual:?}"),
                    })
                }
            }
            StdoutMatcher::NormalizedTrimmed(exp) => {
                let trimmed_exp = normalize_line_endings(exp);
                let trimmed_exp = trimmed_exp.trim();
                let trimmed_actual = normalized_actual.trim();
                if trimmed_actual == trimmed_exp {
                    Ok(())
                } else {
                    Err(Error::OutputMismatch {
                        compiler_id: compiler_id.to_string(),
                        test_name: test_name.to_string(),
                        expected: format!("trimmed stdout {trimmed_exp:?}"),
                        actual: format!("{trimmed_actual:?}"),
                    })
                }
            }
            StdoutMatcher::Contains(needle) => {
                let normalized_needle = normalize_line_endings(needle);
                if normalized_actual.contains(&normalized_needle) {
                    Ok(())
                } else {
                    Err(Error::OutputMismatch {
                        compiler_id: compiler_id.to_string(),
                        test_name: test_name.to_string(),
                        expected: format!("stdout containing {normalized_needle:?}"),
                        actual: format!("{normalized_actual:?}"),
                    })
                }
            }
        }
    }
}

/// Named cross-language benchmark test mapping each [`LanguageId`] to its source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkTest {
    /// Canonical benchmark test name shared across languages (e.g., `"fibonacci"`).
    pub name: TestName,
    /// Per-language source program paths implementing this benchmark.
    pub sources: BTreeMap<LanguageId, PathBuf>,
    /// Runtime command-line arguments passed to every implementation of this test.
    pub program_args: Vec<CommandArg>,
    /// Optional input file redirected into `stdin` during execution.
    pub stdin_file: Option<PathBuf>,
    /// Default output expectation shared across all languages for this test.
    pub expectation: OutputExpectation,
    /// Optional per-language output expectation overrides.
    pub language_expectations: BTreeMap<LanguageId, OutputExpectation>,
}

impl BenchmarkTest {
    /// Constructs a new [`BenchmarkTest`] with empty sources and default [`OutputExpectation`].
    ///
    /// # Arguments
    ///
    /// * `name` - Canonical test name.
    ///
    /// # Returns
    ///
    /// Returns an empty [`BenchmarkTest`].
    #[must_use]
    pub const fn new(name: TestName) -> Self {
        Self {
            name,
            sources: BTreeMap::new(),
            program_args: Vec::new(),
            stdin_file: None,
            expectation: OutputExpectation {
                exit_code: ExitStatusCode::SUCCESS,
                stdout: StdoutMatcher::Any,
            },
            language_expectations: BTreeMap::new(),
        }
    }

    /// Registers a source program path for `language`.
    ///
    /// # Arguments
    ///
    /// * `language` - Language of `source_path`.
    /// * `source_path` - Path to the source file implementing this benchmark.
    ///
    /// # Returns
    ///
    /// Returns the updated [`BenchmarkTest`].
    #[must_use]
    pub fn with_source(mut self, language: LanguageId, source_path: PathBuf) -> Self {
        self.sources.insert(language, source_path);
        self
    }

    /// Sets the shared [`OutputExpectation`] for this benchmark test.
    ///
    /// # Arguments
    ///
    /// * `expectation` - Expected exit code and stdout matcher.
    ///
    /// # Returns
    ///
    /// Returns the updated [`BenchmarkTest`].
    #[must_use]
    pub fn with_expectation(mut self, expectation: OutputExpectation) -> Self {
        self.expectation = expectation;
        self
    }

    /// Resolves the active [`OutputExpectation`] for `language` (preferring language-specific overrides).
    ///
    /// # Arguments
    ///
    /// * `language` - Language being verified.
    ///
    /// # Returns
    ///
    /// Returns the language override if configured, otherwise `&self.expectation`.
    #[must_use]
    pub fn expectation_for(&self, language: &LanguageId) -> &OutputExpectation {
        self.language_expectations
            .get(language)
            .unwrap_or(&self.expectation)
    }
}

/// Complete collection of cross-language benchmark tests and suite-local custom compilers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchmarkSuite {
    /// Human-readable benchmark suite name.
    pub name: SuiteName,
    /// Ordered map of logical tests keyed by [`TestName`].
    pub tests: BTreeMap<TestName, BenchmarkTest>,
    /// Custom compilers declared alongside the suite.
    pub custom_compilers: Vec<CompilerSpec>,
}

impl BenchmarkSuite {
    /// Constructs an empty [`BenchmarkSuite`] with `name`.
    ///
    /// # Arguments
    ///
    /// * `name` - Validated suite name.
    ///
    /// # Returns
    ///
    /// Returns a new [`BenchmarkSuite`].
    #[must_use]
    pub const fn new(name: SuiteName) -> Self {
        Self {
            name,
            tests: BTreeMap::new(),
            custom_compilers: Vec::new(),
        }
    }

    /// Inserts or replaces a [`BenchmarkTest`] in `self`.
    ///
    /// # Arguments
    ///
    /// * `test` - Benchmark test definition to add.
    ///
    /// # Returns
    ///
    /// Returns the updated [`BenchmarkSuite`].
    #[must_use]
    pub fn with_test(mut self, test: BenchmarkTest) -> Self {
        self.tests.insert(test.name.clone(), test);
        self
    }

    /// Appends a custom [`CompilerSpec`] to `self`.
    ///
    /// # Arguments
    ///
    /// * `compiler` - Custom compiler specification to register.
    ///
    /// # Returns
    ///
    /// Returns the updated [`BenchmarkSuite`].
    #[must_use]
    pub fn with_compiler(mut self, compiler: CompilerSpec) -> Self {
        self.custom_compilers.push(compiler);
        self
    }
}
