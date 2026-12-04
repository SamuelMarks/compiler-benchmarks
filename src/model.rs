//! Core benchmark, compiler, execution-mode, template, and suite domain models.
//!
//! Models ahead-of-time native compilers, two-stage bytecode + virtual-machine compilers,
//! and direct interpreters/JITs across named cross-language benchmark suites.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::platform::{PlatformInfo, normalize_line_endings};
use crate::process::{CommandOutput, CommandSpec};
use crate::toolchain::{CompilerSourceOrigin, MaintainedSourceSpec};
use crate::types::{
    BackendFamily, BinaryName, CommandArg, CompilerDisplayName, CompilerFrontend, CompilerId,
    DetectedVersion, DurationSeconds, EnvVarName, EnvVarValue, ExitStatusCode, LanguageId,
    OptimizationProfile, OptimizerFamily, SuiteName, TestKind, TestName,
};

/// Context values bound during safe command-template argument expansion.
#[derive(Debug, Clone)]
pub struct TemplateContext<'a> {
    /// Path to the benchmark source file (`{input}`).
    pub input_path: &'a Path,
    /// Optional path to the compiled output artifact (`{output}`).
    pub output_path: Option<&'a Path>,
    /// Optional path to a generated intermediate source file (`{intermediate}`, e.g. `.int.c`).
    pub intermediate_path: Option<&'a Path>,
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
                "intermediate" => {
                    let mid_path =
                        ctx.intermediate_path
                            .ok_or_else(|| Error::TemplateInterpolation {
                                template: template.to_string(),
                                placeholder: "intermediate".to_string(),
                            })?;
                    out.push_str(&portable_path_token(mid_path));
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

/// Explicit `(Frontend, BackendFamily, OptimizerFamily)` classification of a compiler pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineTaxonomy {
    /// Frontend parser and semantic analyzer (`edg`, `clang`, `gcc`, `custom`).
    pub frontend: CompilerFrontend,
    /// Specific code-generation pipeline architecture (`llvm`, `gcc`, `transpiled-c-llvm`, etc.).
    pub backend_family: BackendFamily,
    /// Shared downstream optimizer family (`llvm`, `gcc`, `frontend-only`, `custom`).
    pub optimizer_family: OptimizerFamily,
}

impl PipelineTaxonomy {
    /// Constructs a [`PipelineTaxonomy`] inferring `optimizer_family` from `backend_family`.
    ///
    /// # Arguments
    ///
    /// * `frontend` - Parser and semantic-analysis frontend family.
    /// * `backend_family` - Code-generation backend architecture.
    ///
    /// # Returns
    ///
    /// Returns the configured [`PipelineTaxonomy`].
    #[must_use]
    pub const fn new(frontend: CompilerFrontend, backend_family: BackendFamily) -> Self {
        Self {
            frontend,
            backend_family,
            optimizer_family: backend_family.default_optimizer_family(),
        }
    }

    /// Overrides the [`OptimizerFamily`] on `self`.
    ///
    /// # Arguments
    ///
    /// * `optimizer_family` - Explicit downstream optimizer classification.
    ///
    /// # Returns
    ///
    /// Returns the updated [`PipelineTaxonomy`].
    #[must_use]
    pub const fn with_optimizer_family(mut self, optimizer_family: OptimizerFamily) -> Self {
        self.optimizer_family = optimizer_family;
        self
    }
}

/// Internal front-end vs. back-end timing split reported by `cpfe --timing` / `cpfe-cp --timing`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EdgPhaseBreakdown {
    /// Front-end CPU time in seconds (`"Front end time ... (CPU)"`).
    pub fe_cpu_s: DurationSeconds,
    /// Front-end elapsed wall time in seconds (`"Front end time ... (elapsed)"`).
    pub fe_wall_s: DurationSeconds,
    /// Back-end CPU time in seconds (`"Back end time ... (CPU)"`, absent under `--fe_only`).
    pub be_cpu_s: Option<DurationSeconds>,
    /// Back-end elapsed wall time in seconds (`"Back end time ... (elapsed)"`, absent under `--fe_only`).
    pub be_wall_s: Option<DurationSeconds>,
    /// Total compilation CPU time in seconds (`"Total compilation time ... (CPU)"`).
    pub total_cpu_s: Option<DurationSeconds>,
    /// Total compilation elapsed wall time in seconds (`"Total compilation time ... (elapsed)"`).
    pub total_wall_s: Option<DurationSeconds>,
}

/// Parses one `host_envir.c` `display_time_used` line (`"<label> <cpu> (CPU) <elapsed> (elapsed)"`).
///
/// # Arguments
///
/// * `line` - Single stderr line from `cpfe --timing`.
///
/// # Returns
///
/// Returns `Some((label, cpu_s, elapsed_s))` when `line` matches EDG's timer format, else `None`.
fn parse_edg_timing_line(line: &str) -> Option<(&str, DurationSeconds, DurationSeconds)> {
    let (left, right) = line.split_once("(CPU)")?;
    let (raw_label, raw_cpu) = left.trim_end().rsplit_once(char::is_whitespace)?;
    let label = raw_label.trim();
    if label.is_empty() {
        return None;
    }
    let cpu_val = raw_cpu.trim().parse::<f64>().ok()?;
    let cpu_s = DurationSeconds::try_new(cpu_val).ok()?;
    let raw_elapsed = right.trim().strip_suffix("(elapsed)")?;
    let elapsed_val = raw_elapsed.trim().parse::<f64>().ok()?;
    let elapsed_s = DurationSeconds::try_new(elapsed_val).ok()?;
    Some((label, cpu_s, elapsed_s))
}

/// Extracts [`EdgPhaseBreakdown`] from `cpfe --timing` or `cpfe-cp --timing` standard error text.
///
/// # Arguments
///
/// * `stderr` - Captured compiler `stderr` output.
///
/// # Returns
///
/// Returns `Some(EdgPhaseBreakdown)` when at least `"Front end time"` is present, or `None` otherwise.
#[must_use]
pub fn parse_edg_timing_stderr(stderr: &str) -> Option<EdgPhaseBreakdown> {
    let mut fe: Option<(DurationSeconds, DurationSeconds)> = None;
    let mut be: Option<(DurationSeconds, DurationSeconds)> = None;
    let mut total: Option<(DurationSeconds, DurationSeconds)> = None;

    for line in stderr.lines() {
        if let Some((label, cpu_s, wall_s)) = parse_edg_timing_line(line) {
            match label {
                "Front end time" => fe = Some((cpu_s, wall_s)),
                "Back end time" => be = Some((cpu_s, wall_s)),
                "Total compilation time" => total = Some((cpu_s, wall_s)),
                _ => {}
            }
        }
    }

    let (fe_cpu_s, fe_wall_s) = fe?;
    Some(EdgPhaseBreakdown {
        fe_cpu_s,
        fe_wall_s,
        be_cpu_s: be.map(|p| p.0),
        be_wall_s: be.map(|p| p.1),
        total_cpu_s: total.map(|p| p.0),
        total_wall_s: total.map(|p| p.1),
    })
}

/// Shell-free compilation plan constructed for a `(Compiler, BenchmarkTest)` pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompilePlan {
    /// Direct interpreter execution requiring no compilation step.
    NoCompile,
    /// Single compilation or syntax-check subprocess (`AheadOfTime`, `BytecodeVm`, or `FrontendOnly`).
    SingleStage(
        /// Prepared shell-free command specification.
        CommandSpec,
    ),
    /// Sequential two-stage transpilation (`Stage 1` -> `{intermediate}` -> `Stage 2` -> `{output}`).
    TwoStage {
        /// Stage-1 frontend transpiler command emitting `intermediate_path`.
        stage1: CommandSpec,
        /// Path to the generated `.int.c` or `.int.cpp` file in the scratch workspace.
        intermediate_path: PathBuf,
        /// Stage-2 host C/C++ compiler command consuming `intermediate_path`.
        stage2: CommandSpec,
    },
}

/// Describes how a compiler builds and runs source programs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Ahead-of-time native compilation producing an OS executable (`{output}`) executed directly.
    AheadOfTime {
        /// Argument templates passed to the compiler binary (e.g., `["{profile_flags}", "{input}", "-o", "{output}"]`).
        compile_template: Vec<String>,
        /// Optional argument templates producing a relocatable `.o` object file for [`TestKind::ObjectCompileOnly`].
        #[serde(default)]
        object_compile_template: Option<Vec<String>>,
        /// Argument templates passed to the compiled `{output}` binary (e.g., `["{program_args}"]`).
        run_template: Vec<String>,
    },
    /// Two-stage source-to-source transpilation (`cpfe --c-be` / `cpfe-cp`) followed by a host C/C++ compiler.
    TranspiledAheadOfTime {
        /// Stage-1 argument templates emitting `{intermediate}` from `{input}`.
        stage1_template: Vec<String>,
        /// File extension appended to `{intermediate}` (e.g., `"int.c"` or `"int.cpp"`).
        intermediate_extension: String,
        /// Ordered candidate downstream host compiler binaries (e.g., `["clang"]` or `["gcc-15", "gcc"]`).
        downstream_binaries: Vec<BinaryName>,
        /// Optional case-insensitive substring forbidden in downstream `--version` output (e.g., `"clang"` for GNU GCC).
        #[serde(default)]
        downstream_version_exclude: Option<String>,
        /// Stage-2 argument templates compiling `{intermediate}` into executable `{output}`.
        stage2_compile_template: Vec<String>,
        /// Optional Stage-2 argument templates compiling `{intermediate}` into relocatable object `{output}`.
        #[serde(default)]
        stage2_object_template: Option<Vec<String>>,
        /// Argument templates passed to the compiled `{output}` binary.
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
    /// Pure frontend syntax, semantic, and IL verification (`--fe_only` / `-fsyntax-only`) with zero codegen or execution.
    FrontendOnly {
        /// Argument templates running frontend analysis on `{input}` without producing machine code.
        check_template: Vec<String>,
    },
}

impl ExecutionMode {
    /// Checks whether `self` participates in benchmarks of the given [`TestKind`].
    ///
    /// # Arguments
    ///
    /// * `test_kind` - Target test lifecycle kind.
    ///
    /// # Returns
    ///
    /// Returns `true` when `self` supports `test_kind`.
    #[must_use]
    pub const fn supports_test_kind(&self, test_kind: TestKind) -> bool {
        match (test_kind, self) {
            (
                TestKind::Executable,
                Self::AheadOfTime { .. }
                | Self::TranspiledAheadOfTime { .. }
                | Self::BytecodeVm { .. }
                | Self::DirectInterpret { .. },
            )
            | (
                TestKind::ObjectCompileOnly,
                Self::AheadOfTime { .. }
                | Self::TranspiledAheadOfTime { .. }
                | Self::FrontendOnly { .. },
            )
            | (TestKind::FrontendSyntaxOnly, Self::FrontendOnly { .. }) => true,
            (TestKind::Executable, Self::FrontendOnly { .. })
            | (
                TestKind::ObjectCompileOnly,
                Self::BytecodeVm { .. } | Self::DirectInterpret { .. },
            )
            | (
                TestKind::FrontendSyntaxOnly,
                Self::AheadOfTime { .. }
                | Self::TranspiledAheadOfTime { .. }
                | Self::BytecodeVm { .. }
                | Self::DirectInterpret { .. },
            ) => false,
        }
    }

    /// Returns `true` if `self` is [`Self::FrontendOnly`].
    ///
    /// # Returns
    ///
    /// Returns `true` for syntax/semantic-only frontend pipelines.
    #[must_use]
    pub const fn is_frontend_only(&self) -> bool {
        matches!(self, Self::FrontendOnly { .. })
    }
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
    /// Optional case-insensitive substring forbidden in version output (e.g., rejecting `"clang"` on macOS `/usr/bin/gcc`).
    #[serde(default)]
    pub version_exclude: Option<String>,
    /// Strategy for interpreting `--version` output vs provenance metadata.
    #[serde(default)]
    pub version_strategy: VersionProbeStrategy,
    /// Optional two-tier (`../<dir>` `WiP` + GitHub Release binary) source coordinates.
    #[serde(default)]
    pub source: Option<MaintainedSourceSpec>,
    /// Optional `(Frontend, BackendFamily, OptimizerFamily)` pipeline taxonomy metadata.
    #[serde(default)]
    pub taxonomy: Option<PipelineTaxonomy>,
    /// Optional flag appended during preflight compilation to emit internal phase timings (e.g., `"--timing"` for `cpfe`).
    #[serde(default)]
    pub phase_timing_flag: Option<CommandArg>,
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
            version_exclude: None,
            version_strategy: VersionProbeStrategy::CliBanner,
            source: None,
            taxonomy: None,
            phase_timing_flag: None,
            mode: ExecutionMode::AheadOfTime {
                compile_template: vec![
                    "{profile_flags}".to_string(),
                    "{input}".to_string(),
                    "-o".to_string(),
                    "{output}".to_string(),
                ],
                object_compile_template: None,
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
            version_exclude: None,
            version_strategy: VersionProbeStrategy::CliBanner,
            source: None,
            taxonomy: None,
            phase_timing_flag: None,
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
            version_exclude: None,
            version_strategy: VersionProbeStrategy::CliBanner,
            source: None,
            taxonomy: None,
            phase_timing_flag: None,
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

    /// Sets an excluded case-insensitive substring rejected during `--version` probing.
    ///
    /// # Arguments
    ///
    /// * `excluded` - Substring that must not appear in `--version` output.
    ///
    /// # Returns
    ///
    /// Returns the updated [`CompilerSpec`].
    #[must_use]
    pub fn with_version_exclude(mut self, excluded: impl Into<String>) -> Self {
        self.version_exclude = Some(excluded.into());
        self
    }

    /// Attaches `(Frontend, BackendFamily, OptimizerFamily)` [`PipelineTaxonomy`] metadata to `self`.
    ///
    /// # Arguments
    ///
    /// * `taxonomy` - Pipeline classification metadata.
    ///
    /// # Returns
    ///
    /// Returns the updated [`CompilerSpec`].
    #[must_use]
    pub const fn with_taxonomy(mut self, taxonomy: PipelineTaxonomy) -> Self {
        self.taxonomy = Some(taxonomy);
        self
    }

    /// Configures an extra flag passed during preflight compilation to emit internal phase timings.
    ///
    /// # Arguments
    ///
    /// * `flag` - Phase-timing CLI flag (e.g., `--timing` for `cpfe`).
    ///
    /// # Returns
    ///
    /// Returns the updated [`CompilerSpec`].
    #[must_use]
    pub fn with_phase_timing_flag(mut self, flag: CommandArg) -> Self {
        self.phase_timing_flag = Some(flag);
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
    /// Resolved path to the Stage-2 downstream C/C++ compiler (populated for [`ExecutionMode::TranspiledAheadOfTime`]).
    pub downstream_executable: Option<PathBuf>,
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
            downstream_executable: None,
            version,
            origin: CompilerSourceOrigin::SystemPath,
            extra_compile_args: Vec::new(),
            extra_env: BTreeMap::new(),
        }
    }

    /// Attaches a resolved Stage-2 downstream compiler executable path for [`ExecutionMode::TranspiledAheadOfTime`].
    ///
    /// # Arguments
    ///
    /// * `downstream` - Resolved downstream C/C++ compiler path.
    ///
    /// # Returns
    ///
    /// Returns the updated [`DiscoveredCompiler`].
    #[must_use]
    pub fn with_downstream_executable(mut self, downstream: PathBuf) -> Self {
        self.downstream_executable = Some(downstream);
        self
    }

    /// Computes the output artifact filename inside a workspace directory for [`TestKind::Executable`].
    ///
    /// # Arguments
    ///
    /// * `test_name` - Canonical test name used as the artifact stem.
    /// * `platform` - Host platform governing `.exe` suffixes for native executables.
    ///
    /// # Returns
    ///
    /// Returns `Some(filename)` for AOT/`TranspiledAheadOfTime`/`BytecodeVm` modes or `None` for `DirectInterpret`/`FrontendOnly`.
    #[must_use]
    pub fn artifact_filename(
        &self,
        test_name: &TestName,
        platform: &PlatformInfo,
    ) -> Option<String> {
        self.artifact_filename_for_kind(test_name, TestKind::Executable, platform)
    }

    /// Computes the output artifact filename inside a workspace directory for `test_kind`.
    ///
    /// # Arguments
    ///
    /// * `test_name` - Canonical test name used as the artifact stem.
    /// * `test_kind` - Target test lifecycle kind (`Executable`, `ObjectCompileOnly`, `FrontendSyntaxOnly`).
    /// * `platform` - Host platform governing `.exe` suffixes for native executables.
    ///
    /// # Returns
    ///
    /// Returns `Some(filename)` when compilation emits a binary/object/bytecode file, or `None` otherwise.
    #[must_use]
    pub fn artifact_filename_for_kind(
        &self,
        test_name: &TestName,
        test_kind: TestKind,
        platform: &PlatformInfo,
    ) -> Option<String> {
        match (test_kind, &self.spec.mode) {
            (
                TestKind::Executable,
                ExecutionMode::AheadOfTime { .. } | ExecutionMode::TranspiledAheadOfTime { .. },
            ) => Some(platform.executable_filename(test_name)),
            (
                TestKind::ObjectCompileOnly,
                ExecutionMode::AheadOfTime { .. } | ExecutionMode::TranspiledAheadOfTime { .. },
            ) => Some(format!("{}.o", test_name.as_str())),
            (
                TestKind::Executable,
                ExecutionMode::BytecodeVm {
                    artifact_extension, ..
                },
            ) => Some(artifact_extension.as_ref().map_or_else(
                || format!("{}.bc", test_name.as_str()),
                |ext| format!("{}.{ext}", test_name.as_str()),
            )),
            (
                TestKind::FrontendSyntaxOnly,
                ExecutionMode::AheadOfTime { .. }
                | ExecutionMode::TranspiledAheadOfTime { .. }
                | ExecutionMode::BytecodeVm { .. }
                | ExecutionMode::DirectInterpret { .. }
                | ExecutionMode::FrontendOnly { .. },
            )
            | (
                TestKind::Executable | TestKind::ObjectCompileOnly,
                ExecutionMode::DirectInterpret { .. } | ExecutionMode::FrontendOnly { .. },
            )
            | (TestKind::ObjectCompileOnly, ExecutionMode::BytecodeVm { .. }) => None,
        }
    }

    /// Builds the compilation [`CommandSpec`] when the compiler uses a single-stage compile step.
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
    /// Returns `Ok(Some(CommandSpec))` for single-stage compile modes, or `Ok(None)` for `DirectInterpret`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TemplateInterpolation`] or [`Error::ConfigValidation`] if template expansion fails.
    pub fn build_compile_command(
        &self,
        profile: OptimizationProfile,
        extra_flags: &[CommandArg],
        input_source: &Path,
        output_artifact: &Path,
        working_dir: &Path,
    ) -> Result<Option<CommandSpec>> {
        let dummy_name = TestName::from_static("artifact");
        match self.build_compile_plan(
            profile,
            TestKind::Executable,
            &dummy_name,
            extra_flags,
            input_source,
            output_artifact,
            working_dir,
        )? {
            CompilePlan::NoCompile => Ok(None),
            CompilePlan::SingleStage(cmd) => Ok(Some(cmd)),
            CompilePlan::TwoStage { stage1, .. } => Ok(Some(stage1)),
        }
    }

    /// Builds the full [`CompilePlan`] (none, single-stage, or two-stage transpiler) for `test_kind`.
    ///
    /// # Arguments
    ///
    /// * `profile` - Active optimization profile.
    /// * `test_kind` - Target test lifecycle kind (`Executable`, `ObjectCompileOnly`, `FrontendSyntaxOnly`).
    /// * `test_name` - Canonical test name used to derive intermediate `.int.*` filenames.
    /// * `extra_flags` - Additional user-supplied compiler flags appended after profile flags.
    /// * `input_source` - Source file path (`{input}`).
    /// * `output_artifact` - Target artifact path (`{output}`).
    /// * `working_dir` - Isolated temporary workspace directory.
    ///
    /// # Returns
    ///
    /// Returns the resolved [`CompilePlan`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::TemplateInterpolation`] or [`Error::ConfigValidation`] on missing downstream binaries or invalid placeholders.
    #[allow(clippy::too_many_arguments)]
    pub fn build_compile_plan(
        &self,
        profile: OptimizationProfile,
        test_kind: TestKind,
        test_name: &TestName,
        extra_flags: &[CommandArg],
        input_source: &Path,
        output_artifact: &Path,
        working_dir: &Path,
    ) -> Result<CompilePlan> {
        let prof = self.spec.profile_config(profile);
        let mut primary_flags = prof.flags.clone();
        primary_flags.extend(self.extra_compile_args.iter().cloned());
        primary_flags.extend(extra_flags.iter().cloned());

        let mut combined_env = self.extra_env.clone();
        combined_env.extend(prof.env.clone());

        let default_obj_tpl = [
            "{profile_flags}".to_string(),
            "-c".to_string(),
            "{input}".to_string(),
            "-o".to_string(),
            "{output}".to_string(),
        ];

        match &self.spec.mode {
            ExecutionMode::DirectInterpret { .. } => Ok(CompilePlan::NoCompile),
            ExecutionMode::FrontendOnly { check_template } => {
                let ctx = TemplateContext {
                    input_path: input_source,
                    output_path: None,
                    intermediate_path: None,
                    profile_flags: &primary_flags,
                    program_args: &[],
                    opt_level: &prof.opt_level_token,
                };
                let args = expand_template_args(check_template, &ctx)?;
                Ok(CompilePlan::SingleStage(
                    CommandSpec::new(self.executable.clone())
                        .with_args(args)
                        .with_env(combined_env)
                        .with_cwd(working_dir.to_path_buf()),
                ))
            }
            ExecutionMode::AheadOfTime {
                compile_template,
                object_compile_template,
                ..
            } => {
                let active_tpl: &[String] = match test_kind {
                    TestKind::ObjectCompileOnly => object_compile_template
                        .as_deref()
                        .unwrap_or(&default_obj_tpl),
                    TestKind::Executable | TestKind::FrontendSyntaxOnly => compile_template,
                };
                let ctx = TemplateContext {
                    input_path: input_source,
                    output_path: Some(output_artifact),
                    intermediate_path: None,
                    profile_flags: &primary_flags,
                    program_args: &[],
                    opt_level: &prof.opt_level_token,
                };
                let args = expand_template_args(active_tpl, &ctx)?;
                Ok(CompilePlan::SingleStage(
                    CommandSpec::new(self.executable.clone())
                        .with_args(args)
                        .with_env(combined_env)
                        .with_cwd(working_dir.to_path_buf()),
                ))
            }
            ExecutionMode::BytecodeVm {
                compile_template, ..
            } => {
                let ctx = TemplateContext {
                    input_path: input_source,
                    output_path: Some(output_artifact),
                    intermediate_path: None,
                    profile_flags: &primary_flags,
                    program_args: &[],
                    opt_level: &prof.opt_level_token,
                };
                let args = expand_template_args(compile_template, &ctx)?;
                Ok(CompilePlan::SingleStage(
                    CommandSpec::new(self.executable.clone())
                        .with_args(args)
                        .with_env(combined_env)
                        .with_cwd(working_dir.to_path_buf()),
                ))
            }
            ExecutionMode::TranspiledAheadOfTime {
                stage1_template,
                intermediate_extension,
                stage2_compile_template,
                stage2_object_template,
                ..
            } => self.build_transpiled_compile_plan(
                &prof,
                &primary_flags,
                extra_flags,
                combined_env,
                test_kind,
                test_name,
                (input_source, output_artifact, working_dir),
                (
                    stage1_template,
                    intermediate_extension,
                    stage2_compile_template,
                    stage2_object_template.as_deref(),
                ),
            ),
        }
    }

    /// Builds a [`CompilePlan::TwoStage`] command pair for [`ExecutionMode::TranspiledAheadOfTime`].
    ///
    /// # Arguments
    ///
    /// * `prof` - Resolved optimization profile configuration.
    /// * `primary_flags` - Stage-1 flags combining profile, companion, and CLI flags.
    /// * `extra_flags` - Extra user compile flags forwarded to Stage 2.
    /// * `combined_env` - Combined companion and profile environment variables.
    /// * `test_kind` - Lifecycle kind (`Executable` vs `ObjectCompileOnly`).
    /// * `test_name` - Benchmark test name used for `<test>.<intermediate_extension>`.
    /// * `paths` - `(input_source, output_artifact, working_dir)` path tuple.
    /// * `templates` - `(stage1_template, intermediate_extension, stage2_compile_template, stage2_object_template)`.
    ///
    /// # Returns
    ///
    /// Returns [`CompilePlan::TwoStage`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::ConfigValidation`] if `downstream_executable` is unset or [`Error::TemplateInterpolation`] on bad placeholders.
    #[allow(clippy::too_many_arguments)]
    fn build_transpiled_compile_plan(
        &self,
        prof: &ProfileConfig,
        primary_flags: &[CommandArg],
        extra_flags: &[CommandArg],
        combined_env: BTreeMap<EnvVarName, EnvVarValue>,
        test_kind: TestKind,
        test_name: &TestName,
        paths: (&Path, &Path, &Path),
        templates: (&[String], &str, &[String], Option<&[String]>),
    ) -> Result<CompilePlan> {
        let (input_source, output_artifact, working_dir) = paths;
        let (stage1_template, intermediate_extension, stage2_compile_template, stage2_object_tpl) =
            templates;
        let downstream = self.downstream_executable.as_ref().ok_or_else(|| {
            Error::ConfigValidation {
                message: format!(
                    "TranspiledAheadOfTime compiler '{}' missing resolved downstream executable",
                    self.spec.id
                ),
            }
        })?;
        let intermediate_path =
            working_dir.join(format!("{}.{intermediate_extension}", test_name.as_str()));

        let mut stage2_flags = prof.flags.clone();
        stage2_flags.extend(extra_flags.iter().cloned());

        let stage1_ctx = TemplateContext {
            input_path: input_source,
            output_path: Some(output_artifact),
            intermediate_path: Some(&intermediate_path),
            profile_flags: primary_flags,
            program_args: &[],
            opt_level: &prof.opt_level_token,
        };
        let mut stage1_args = self.extra_compile_args.clone();
        stage1_args.extend(expand_template_args(stage1_template, &stage1_ctx)?);
        let stage1_cmd = CommandSpec::new(self.executable.clone())
            .with_args(stage1_args)
            .with_env(combined_env.clone())
            .with_cwd(working_dir.to_path_buf());

        let default_stage2_obj = [
            "{profile_flags}".to_string(),
            "-c".to_string(),
            "{intermediate}".to_string(),
            "-o".to_string(),
            "{output}".to_string(),
        ];
        let active_stage2: &[String] = match test_kind {
            TestKind::ObjectCompileOnly => stage2_object_tpl.unwrap_or(&default_stage2_obj),
            TestKind::Executable | TestKind::FrontendSyntaxOnly => stage2_compile_template,
        };
        let stage2_ctx = TemplateContext {
            input_path: input_source,
            output_path: Some(output_artifact),
            intermediate_path: Some(&intermediate_path),
            profile_flags: &stage2_flags,
            program_args: &[],
            opt_level: &prof.opt_level_token,
        };
        let stage2_args = expand_template_args(active_stage2, &stage2_ctx)?;
        let stage2_cmd = CommandSpec::new(downstream.clone())
            .with_args(stage2_args)
            .with_env(combined_env)
            .with_cwd(working_dir.to_path_buf());

        Ok(CompilePlan::TwoStage {
            stage1: stage1_cmd,
            intermediate_path,
            stage2: stage2_cmd,
        })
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
            intermediate_path: None,
            profile_flags: &prof.flags,
            program_args,
            opt_level: &prof.opt_level_token,
        };

        let (program, templates) = match &self.spec.mode {
            ExecutionMode::AheadOfTime { run_template, .. }
            | ExecutionMode::TranspiledAheadOfTime { run_template, .. } => {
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
            ExecutionMode::FrontendOnly { .. } => {
                return Err(Error::ConfigValidation {
                    message: format!(
                        "FrontendOnly compiler '{}' cannot produce a runtime execution command",
                        self.spec.id
                    ),
                });
            }
        };

        let args = expand_template_args(templates, &ctx)?;
        let mut combined_env = self.extra_env.clone();
        combined_env.extend(prof.env.clone());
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
    /// Lifecycle target kind (`Executable`, `ObjectCompileOnly`, or `FrontendSyntaxOnly`).
    pub kind: TestKind,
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
    /// Optional compiler IDs excluded from running this specific test (e.g., C transpilers on C++20 coroutines).
    pub skip_compilers: BTreeSet<CompilerId>,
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
            kind: TestKind::Executable,
            sources: BTreeMap::new(),
            program_args: Vec::new(),
            stdin_file: None,
            expectation: OutputExpectation {
                exit_code: ExitStatusCode::SUCCESS,
                stdout: StdoutMatcher::Any,
            },
            language_expectations: BTreeMap::new(),
            skip_compilers: BTreeSet::new(),
        }
    }

    /// Sets the [`TestKind`] (`Executable`, `ObjectCompileOnly`, or `FrontendSyntaxOnly`) on `self`.
    ///
    /// # Arguments
    ///
    /// * `kind` - Desired test lifecycle kind.
    ///
    /// # Returns
    ///
    /// Returns the updated [`BenchmarkTest`].
    #[must_use]
    pub const fn with_kind(mut self, kind: TestKind) -> Self {
        self.kind = kind;
        self
    }

    /// Excludes `compiler_id` from running this benchmark test.
    ///
    /// # Arguments
    ///
    /// * `compiler_id` - Compiler identifier to skip on this test.
    ///
    /// # Returns
    ///
    /// Returns the updated [`BenchmarkTest`].
    #[must_use]
    pub fn with_skipped_compiler(mut self, compiler_id: CompilerId) -> Self {
        self.skip_compilers.insert(compiler_id);
        self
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
