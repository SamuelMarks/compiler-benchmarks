# Architecture of `compiler-benchmarks` (`cbench`)

This document describes the internal architecture, module boundaries, domain models, execution flows, statistical algorithms, OS isolation traits, error taxonomy, and verification guarantees of **`compiler-benchmarks`** (library crate `compiler_benchmarks` and CLI binary `cbench`).

For installation and quickstarts, see **[`README.md`](./README.md)**. For command-line flags, `bench.toml` syntax, custom compiler recipes, and Rust API guides, see **[`USAGE.md`](./USAGE.md)**.

---

## Table of Contents

1. [Architectural Vision & Engineering Principles](#1-architectural-vision--engineering-principles)
2. [High-Level Hexagonal System Architecture](#2-high-level-hexagonal-system-architecture)
3. [Module Dependency Graph & Responsibilities](#3-module-dependency-graph--responsibilities)
4. [Strong Domain Type System (`src/types.rs`)](#4-strong-domain-type-system-srctypesrs)
5. [Domain Model & Template Engine (`src/model.rs`)](#5-domain-model--template-engine-srcmodelrs)
6. [Configuration & Dual-Layout Suite Discovery (`src/config.rs`)](#6-configuration--dual-layout-suite-discovery-srcconfigrs)
7. [Compiler Catalog, Two-Tier Toolchain Resolution & Disambiguation (`src/catalog.rs`, `src/toolchain/`, `src/platform.rs`)](#7-compiler-catalog-two-tier-toolchain-resolution--disambiguation-srccatalogrs-srctoolchain-srcplatformrs)
8. [Full-Lifecycle Orchestration (`src/runner.rs`)](#8-full-lifecycle-orchestration-srcrunnerrs)
9. [Pluggable Backends & Statistical Engine (`src/backend/`, `src/stats.rs`)](#9-pluggable-backends--statistical-engine-srcbackend-srcstatsrs)
10. [Hexagonal OS Boundaries & Deterministic Test Doubles (`src/io.rs`, `src/process.rs`)](#10-hexagonal-os-boundaries--deterministic-test-doubles-srciors-srcprocessrs)
11. [Reporting Pipeline & Shield Synchronization (`src/report/`)](#11-reporting-pipeline--shield-synchronization-srcreport)
12. [Unified Algebraic Error Model (`src/error.rs`)](#12-unified-algebraic-error-model-srcerrorrs)
13. [Static Analysis, AST Audits & 100% Coverage Architecture](#13-static-analysis-ast-audits--100-coverage-architecture)

---

## 1. Architectural Vision & Engineering Principles

`compiler-benchmarks` is designed around six foundational invariants that govern every module in the crate:

### 1.1 Parse, Don't Validate (Strong Boundary Types)
Raw primitives (`String`, `&str`, `u32`, `f64`, `i32`, `bool`) never cross internal domain APIs unvalidated. Structural invariants—such as slug character sets, non-empty strings, NUL-free process tokens, non-zero run counts (`NonZeroU32`), finite non-negative durations, and explicit policy enums—are enforced once at construction boundaries (`try_new` / `TryFrom` / `serde(try_from = ...)`). Interior functions operate on total, validated value objects without defensive re-validation clutter or unreachable panic branches.

### 1.2 Hexagonal (Ports-and-Adapters) OS Isolation
All impure interactions with the host environment—filesystem I/O, temporary workspace management, child-process spawning, resource-usage reaping, `PATH` resolution, and standard output/error streams—sit behind narrow, object-safe traits (`FileSystem`, `ProcessRunner`, `SystemProbe`, `MeasurementBackend`, `std::io::Write`). Production entry points wire thin OS adapters (`StdFileSystem`, `OsProcessRunner`, `OsSystemProbe`), while unit tests inject deterministic, fault-injecting in-memory implementations (`InMemoryFileSystem`, `MockProcessRunner`, `MockSystemProbe`).

### 1.3 Data-Driven Cross-Platform Modeling
Instead of scattering `#[cfg(target_os = "...")]` conditional compilation blocks across discovery and command-building logic—which leaves non-host OS branches uncompiled and untested during local development—target platforms are modeled as plain runtime values (`PlatformInfo { os: OsKind, arch: ArchKind }`). Consequently, Windows (`x86_64` and `aarch64`), macOS (`aarch64`), and Linux (`x86_64` and `aarch64`) executable naming, `.exe`/`.cmd` probing, MSYS2/Homebrew/Framework search paths, and `\r\n` normalization are 100% executed and branch-covered on every single host OS.

### 1.4 Shell-Free Process Execution
`compiler-benchmarks` never invokes `/bin/sh -c` or `cmd.exe /C`. Direct process execution (`OsProcessRunner`) spawns `std::process::Command::new(&spec.program)` with discrete `CommandArg` vectors and inherited `CommandSpec::env` maps. Even when delegating timing to `hyperfine`, `HyperfineBackend` passes `-N` (`--shell=none`) and formats tokens specifically for `hyperfine`'s internal `shell-words` splitter. This eliminates shell startup overhead, cross-platform quoting vulnerabilities, and command-injection vectors.

### 1.5 Single Algebraic Error Hierarchy & Total Panic Freedom
The crate forbids `unsafe` (`unsafe_code = "forbid"`), forbids `.unwrap()`, `.expect()`, `panic!()`, slice indexing (`clippy::indexing_slicing`), `todo!()`, and `unreachable!()`, and prohibits `anyhow`, `thiserror`, `eyre`, `miette`, and `Box<dyn std::error::Error>`. Every fallible operation returns `compiler_benchmarks::Result<T>`, backed by a single flat `Error` enum in `src/error.rs` using `derive_more` (`Display`, `Error`, `From`).

### 1.6 Feature-Gated CLI Separation
The core library (`compiler_benchmarks`) has zero CLI parser dependencies when built with `--no-default-features`. Only the thin `src/cli.rs` module and `src/main.rs` binary (`cbench`) depend on `clap`, gated behind the default `cli` feature.

---

## 2. High-Level Hexagonal System Architecture

```mermaid
flowchart TD
    subgraph Entry["Entry Facades"]
        BIN["cbench Binary (src/main.rs)"]
        CLI["CLI Dispatcher (src/cli.rs) [feature = cli]"]
        LIB["Public Rust Library API (src/lib.rs)"]
    end

    subgraph ConfigLayer["Configuration & Workspace Initialization"]
        CFG["Manifest & Discovery (src/config.rs)"]
        SCAF["Starter Suite Scaffolder (src/scaffold.rs)"]
    end

    subgraph CoreDomain["Core Orchestration & Domain Layer"]
        RUN["BenchmarkHarness & RunConfig (src/runner.rs)"]
        CAT["CompilerCatalog & ExtensionRegistry (src/catalog.rs)"]
        MOD["BenchmarkSuite, CompilerSpec & Templates (src/model.rs)"]
    end

    subgraph MeasurementLayer["Measurement Backends & Statistical Engine"]
        BMOD["MeasurementBackend Resolver (src/backend/mod.rs)"]
        BHF["HyperfineBackend v1 & v2 (src/backend/hyperfine.rs)"]
        BNAT["NativeBackend Adaptive Loop (src/backend/native.rs)"]
        STAT["MetricSummary, MAD & Speedup (src/stats.rs)"]
    end

    subgraph ReportingLayer["Multi-Format Reporting & Badges"]
        RMOD["BenchmarkReport & Unit Formatters (src/report/mod.rs)"]
        RJSON["JSON Exporter (src/report/json.rs)"]
        RCSV["CSV Exporter (src/report/csv_report.rs)"]
        RMD["Markdown Exporter (src/report/markdown.rs)"]
        RSH["Shields.io & llvm-cov Sync (src/report/shields.rs)"]
    end

    subgraph Ports["Hexagonal OS Port Traits"]
        TFS["trait FileSystem (src/io.rs)"]
        TPR["trait ProcessRunner (src/process.rs)"]
        TSP["trait SystemProbe (src/process.rs)"]
    end

    subgraph Adapters["Production Adapters vs Test Doubles"]
        OSFS["StdFileSystem + tempfile"]
        MEMFS["InMemoryFileSystem (Fault Injection)"]
        OSPR["OsProcessRunner (Command + wait4)"]
        MOCKPR["MockProcessRunner (FIFO Queues)"]
        OSSP["OsSystemProbe (which)"]
        MOCKSP["MockSystemProbe (Table Driven)"]
    end

    subgraph Foundation["Pure Foundation Layer"]
        PLAT["PlatformInfo: OsKind & ArchKind (src/platform.rs)"]
        TYP["Validated Value Objects & Policy Enums (src/types.rs)"]
        ERR["Unified Error Enum & Result (src/error.rs)"]
    end

    BIN --> CLI
    CLI --> CFG
    CLI --> SCAF
    CLI --> CAT
    CLI --> RUN
    CLI --> RMOD
    LIB --> CFG
    LIB --> SCAF
    LIB --> CAT
    LIB --> RUN
    LIB --> RMOD
    LIB --> RSH

    CFG --> MOD
    CFG --> CAT
    CFG --> TFS
    SCAF --> TFS

    RUN --> CAT
    RUN --> MOD
    RUN --> BMOD
    RUN --> STAT
    RUN --> RMOD
    RUN --> TFS
    RUN --> TPR
    RUN --> TSP

    BMOD --> BHF
    BMOD --> BNAT
    BHF --> STAT
    BHF --> TFS
    BHF --> TPR
    BNAT --> STAT
    BNAT --> TPR

    RMOD --> RJSON
    RMOD --> RCSV
    RMOD --> RMD
    RSH --> TFS

    TFS -.-> OSFS
    TFS -.-> MEMFS
    TPR -.-> OSPR
    TPR -.-> MOCKPR
    TSP -.-> OSSP
    TSP -.-> MOCKSP

    CAT --> PLAT
    MOD --> PLAT
    CoreDomain --> TYP
    MeasurementLayer --> TYP
    Foundation --> ERR
```

---

## 3. Module Dependency Graph & Responsibilities

All crate-internal module dependencies form a strict Directed Acyclic Graph (DAG). Lower-level foundation modules (`error`, `types`, `platform`) never import higher-level orchestration or reporting modules.

```mermaid
flowchart LR
    main["main.rs"] --> cli["cli.rs"]
    cli --> runner["runner.rs"]
    cli --> config["config.rs"]
    cli --> scaffold["scaffold.rs"]
    cli --> report["report/*"]
    cli --> catalog["catalog.rs"]

    runner --> backend["backend/*"]
    runner --> catalog
    runner --> model["model.rs"]
    runner --> report
    runner --> stats["stats.rs"]

    config --> catalog
    config --> model
    config --> io["io.rs"]

    scaffold --> io

    report --> catalog
    report --> stats
    report --> platform["platform.rs"]
    report --> io

    backend --> stats
    backend --> process["process.rs"]
    backend --> io
    backend --> platform

    catalog --> model
    catalog --> process
    catalog --> platform

    model --> process
    model --> platform

    process --> platform
    process --> types["types.rs"]
    io --> types
    stats --> types
    platform --> types
    types --> error["error.rs"]
```

### Module Inventory

| Module Path | Layer | Key Public Types & Functions | Architectural Responsibility |
| :--- | :--- | :--- | :--- |
| [`src/error.rs`](./src/error.rs) | Foundation | `Error`, `Result<T>` | Unified 34-variant algebraic error enum (`derive_more::{Display, Error, From}`). |
| [`src/types.rs`](./src/types.rs) | Foundation | `SuiteName`, `TestName`, `LanguageId`, `CompilerId`, `GithubRepoSlug`, `ReleaseTag`, `ReleaseTagKind`, `Sha256Digest`, `ResolutionPolicy`, ... | Enforces identifier slug rules, GitHub/SHA-256/release-tag invariants (`v*` and `YYYY-MM-DD[_N]`), numeric domain bounds, and policy enums. |
| [`src/platform.rs`](./src/platform.rs) | Foundation | `PlatformInfo`, `OsKind`, `ArchKind`, `select_release_archive_asset`, `normalize_line_endings` | Runtime representation of OS & CPU architecture, `<os>-<arch>` slugs, canonical sort keys, target triples, and CRLF-to-LF normalization. |
| [`src/io.rs`](./src/io.rs) | OS Boundary | `FileSystem`, `StdFileSystem`, `InMemoryFileSystem`, `TempWorkspace`, `DirEntryInfo` | Abstracted file/byte I/O, sorted directory enumeration, RAII scratch workspaces, and countdown-based I/O fault injection for tests. |
| [`src/process.rs`](./src/process.rs) | OS Boundary | `CommandSpec`, `CommandOutput`, `TimedRunSample`, `ProcessRunner`, `OsProcessRunner`, `MockProcessRunner`, `SystemProbe`, `OsSystemProbe`, `MockSystemProbe` | Shell-free process spawning (`Command::new`), `wait4` CPU/RSS resource telemetry, `which`-based executable discovery, and deterministic mock queues. |
| [`src/toolchain/`](./src/toolchain/mod.rs) | OS & Release Layer | `DiscoveryConfig`, `ResolverContext`, `MaintainedSourceSpec`, `CompilerSourceOrigin`, `probe_sibling_wip`, `resolve_github_latest_release`, `compute_sha256` | Two-tier resolution (`../{rook,coblang,olang}` WiP $\rightarrow$ `PATH` $\rightarrow$ GitHub Release binary download, FIPS 180-4 SHA-256 verification, and `.cbench-toolchain.json` caching). |
| [`src/model.rs`](./src/model.rs) | Domain | `CompilerSpec`, `DiscoveredCompiler`, `ExecutionMode`, `VersionProbeStrategy`, `ProfileConfig`, `TemplateContext`, `expand_template_args`, `OutputExpectation`, `StdoutMatcher`, `BenchmarkTest`, `BenchmarkSuite` | Models compiler execution archetypes, safe argument template interpolation, output expectations, and cross-language benchmark suites. |
| [`src/catalog.rs`](./src/catalog.rs) | Domain | `CompilerCatalog`, `ExtensionRegistry`, `CompilerProbeReport`, `ProbeOutcome` | Defines the 15 built-in R (`rook`, `rook-jit`, `gnu-r`, ...), OCaml (`olang`, `ocamlopt`, `ocamlc`), and COBOL (`coblang`, `gnucobol`, ...) specs and executes two-tier host discovery. |
| [`src/config.rs`](./src/config.rs) | Config | `ManifestDocument`, `SuiteManifestSection`, `TestManifestEntry`, `LoadedConfig`, `load_config`, `discover_benchmarks_dir` | Parses `bench.toml` and merges dual-layout (`test-centric` and `language-centric`) benchmark directory discovery with manifest overrides. |
| [`src/stats.rs`](./src/stats.rs) | Statistics | `MetricSummary`, `RelativeComparison`, `PhaseStats`, `BackendUsed` | Pure statistical engine computing mean, unbiased stddev, linear quantiles, IQR, MAD Modified Z-score outliers, and uncertainty-propagated speedups. |
| [`src/backend/mod.rs`](./src/backend/mod.rs) | Backend | `MeasurementBackend`, `TimingConfig`, `resolve_backend` | Backend trait contract and policy-driven resolution (`Auto`, `HyperfineOnly`, `NativeOnly`). |
| [`src/backend/hyperfine.rs`](./src/backend/hyperfine.rs) | Backend | `HyperfineBackend`, `parse_hyperfine_json`, `format_shell_none_command`, `detect_major_v2_or_newer` | Subprocess driver for `hyperfine -N` with dual-schema JSON ingestion (`1.x` legacy and `2.x` `--metrics all`). |
| [`src/backend/native.rs`](./src/backend/native.rs) | Backend | `NativeBackend` | Pure-Rust warmup and adaptive time-budgeted measurement loop over `ProcessRunner::run_timed_once`. |
| [`src/runner.rs`](./src/runner.rs) | Orchestrator | `BenchmarkHarness`, `RunConfig` | Coordinates test/compiler filtering, workspace creation, preflight compilation, sizing, output verification, statistical runs, and relative rankings. |
| [`src/report/mod.rs`](./src/report/mod.rs) | Reporting | `BenchmarkReport`, `TestReportGroup`, `CompilerBenchmarkRecord`, `EnvironmentMetadata`, `InstalledCompilerSummary`, `format_duration`, `format_bytes`, `format_speedup` | Canonical report schema (`REPORT_SCHEMA_VERSION = 1`), unit auto-scaling formatters, and multi-format dispatch. |
| [`src/report/json.rs`](./src/report/json.rs) | Reporting | `render_report`, `render_inventory` | Pretty-printed versioned JSON serialization for benchmark runs and compiler inventories. |
| [`src/report/csv_report.rs`](./src/report/csv_report.rs) | Reporting | `write_report_csv`, `render_report`, `write_inventory_csv`, `render_inventory` | Tidy 26-column flat CSV serialization in base SI/byte units (`seconds`, `bytes`, `counts`). |
| [`src/report/markdown.rs`](./src/report/markdown.rs) | Reporting | `render_report`, `render_inventory` | GitHub-Flavored Markdown table renderer with pipe-escaped diagnostic cells. |
| [`src/report/shields.rs`](./src/report/shields.rs) | Reporting | `CoveragePercentage`, `CoverageShieldKind`, `render_shield_markdown`, `upsert_shield_in_markdown`, `sync_readme_shield`, `parse_llvm_cov_summary_percent` | Computes, formats, and idempotently updates `% doc coverage` and `% test coverage` Shields.io badges in `README.md`. |
| [`src/scaffold.rs`](./src/scaffold.rs) | Scaffolding | `ScaffoldReport`, `scaffold_suite` | Generates starter `bench.toml` and identical cross-language `fibonacci` and `collatz` suites in R, OCaml, and free-format COBOL. |
| [`src/cli.rs`](./src/cli.rs) | CLI (`cli`) | `entry`, `entry_with_deps` | `clap` v4 command parser (`init`, `compilers`, `verify`, `run`) over injected streams and OS traits. |
| [`src/lib.rs`](./src/lib.rs) | Facade | Public module tree & top-level re-exports | Crate root exposing ergonomic top-level imports for library consumers. |
| [`src/main.rs`](./src/main.rs) | Binary (`cli`) | `fn main() -> ExitCode` | Minimal 6-line process entry point forwarding OS args and stdio handles to `cli::entry`. |

---

## 4. Strong Domain Type System (`src/types.rs`)

To prevent unit confusion (such as mixing milliseconds with seconds, kilobytes with bytes, or compiler IDs with test names) and eliminate boolean flag arguments, `src/types.rs` defines three families of types. All serde-enabled domain types enforce their invariants automatically during TOML/JSON deserialization via `#[serde(try_from = "...", into = "...")]`.

### 4.1 Validated String & Identifier Value Objects

| Type | Validation Rule | Normalization | Rejects |
| :--- | :--- | :--- | :--- |
| `SuiteName` | Non-empty after trimming, no `'\0'` | Trims leading/trailing whitespace | `""`, `"   "`, strings containing `'\0'` |
| `TestName` | Slug `[A-Za-z0-9._+-]+`, not `"."` or `".."` | Preserves ASCII case, trims outer whitespace | Path separators (`/`, `\`), spaces, `"."`, `".."` |
| `LanguageId` | Slug `[A-Za-z0-9._+-]+`, not `"."` or `".."` | Normalized to ASCII lowercase (`"R"` $\rightarrow$ `"r"`) | Empty strings, spaces, path traversal tokens |
| `CompilerId` | Slug `[A-Za-z0-9._+-]+`, not `"."` or `".."` | Normalized to ASCII lowercase | Empty strings, spaces, illegal symbols |
| `CompilerDisplayName` | Non-empty after trimming, no `'\0'` | Trims leading/trailing whitespace | Blank titles, NUL bytes |
| `BinaryName` | Non-empty after trimming, no `'\0'` | Trims leading/trailing whitespace (allows paths like `./bin/rc`) | Blank strings, NUL bytes |
| `DetectedVersion` | At least one non-empty line, no `'\0'` | Extracts & trims the first non-empty line | Empty/whitespace-only probe output, NUL bytes |
| `EnvVarName` | Non-empty after trimming, no `'='` or `'\0'` | Trims leading/trailing whitespace | `""`, `"FOO=BAR"`, NUL bytes |
| `EnvVarValue` | Any UTF-8 string (may be empty), no `'\0'` | Preserves exact value | NUL bytes (`'\0'`) |
| `CommandArg` | Any UTF-8 string (may be empty), no `'\0'` | Preserves exact token | NUL bytes (`'\0'`) |

### 4.2 Numeric & Measurement Value Objects

| Type | Inner Representation | Domain Invariant | Purpose |
| :--- | :--- | :--- | :--- |
| `WarmupCount` | `u32` | $0 \le n \le \text{u32::MAX}$ (`DEFAULT = 3`) | Unmeasured warmup iterations prior to timed runs |
| `RunCount` | `NonZeroU32` | $n \ge 1$ (`DEFAULT_MIN = 10`) | Guaranteed positive timed iteration bound |
| `SampleCount` | `NonZeroUsize` | $n \ge 1$ | Guaranteed non-empty statistical sample length |
| `DurationSeconds` | `f64` | `is_finite() && seconds >= 0.0` | Monotonic wall-clock and CPU durations in seconds |
| `ByteSize` | `u64` | Exact unsigned byte count | Compiled binary/bytecode sizes and peak RSS |
| `HardwareCounter` | `u64` | Exact unsigned event count | PMU CPU cycles and retired instructions |
| `SpeedupRatio` | `f64` | `is_finite() && ratio > 0.0` (`UNIT = 1.0`) | Relative performance multiplier vs fastest baseline |
| `ExitStatusCode` | `i32` | Signed OS exit status (`SUCCESS = 0`) | Process exit status verification |
| `CoveragePercentage` | `f64` | `is_finite() && (0.0..=100.0)` | Audited doc and test coverage percentages (`shields.rs`) |

### 4.3 Behavioral Policy Enums (Zero Boolean Flags)

| Enum | Variants | Canonical Serialization | Replaces Ambiguous `bool` |
| :--- | :--- | :--- | :--- |
| `VerificationPolicy` | `VerifyOutput`, `SkipVerification` | `"verify-output"`, `"skip-verification"` | `verify: bool` |
| `OverwritePolicy` | `ForbidOverwrite`, `AllowOverwrite` | `"forbid-overwrite"`, `"allow-overwrite"` | `force: bool` |
| `RunScope` | `FullBenchmark`, `VerifyOnly` | `"full-benchmark"`, `"verify-only"` | `verify_only: bool` |
| `OptimizationProfile` | `Default`, `Debug`, `Release`, `MaxOpt` | `"default"`, `"debug"`, `"release"`, `"max-opt"` | Ad-hoc flag strings |
| `BackendSelection` | `Auto`, `HyperfineOnly`, `NativeOnly` | `"auto"`, `"hyperfine"`, `"native"` | `use_hyperfine: bool` |
| `ReportFormat` | `Json`, `Csv`, `Markdown` | `"json"`, `"csv"`, `"markdown"` (accepts `"md"`) | Format booleans |

---

## 5. Domain Model & Template Engine (`src/model.rs`)

### 5.1 Core Domain Class Relationships

```mermaid
classDiagram
    class BenchmarkSuite {
        +SuiteName name
        +BTreeMap~TestName, BenchmarkTest~ tests
        +Vec~CompilerSpec~ custom_compilers
        +new(name) BenchmarkSuite
        +with_test(test) BenchmarkSuite
        +with_compiler(compiler) BenchmarkSuite
    }

    class BenchmarkTest {
        +TestName name
        +BTreeMap~LanguageId, PathBuf~ sources
        +Vec~CommandArg~ program_args
        +Option~PathBuf~ stdin_file
        +OutputExpectation expectation
        +BTreeMap~LanguageId, OutputExpectation~ language_expectations
        +expectation_for(language) OutputExpectation
    }

    class OutputExpectation {
        +ExitStatusCode exit_code
        +StdoutMatcher stdout
        +verify(compiler_id, test_name, output) Result
    }

    class StdoutMatcher {
        <<enumeration>>
        Any
        Exact(String)
        NormalizedTrimmed(String)
        Contains(String)
    }

    class CompilerCatalog {
        -BTreeMap~CompilerId, CompilerSpec~ specs
        +empty() CompilerCatalog
        +with_builtins() CompilerCatalog
        +register(spec)
        +probe_all(probe, platform) Vec~CompilerProbeReport~
        +discover_installed(probe, platform) Vec~DiscoveredCompiler~
    }

    class CompilerSpec {
        +CompilerId id
        +CompilerDisplayName name
        +LanguageId language
        +Vec~BinaryName~ binaries
        +Vec~CommandArg~ version_args
        +Option~String~ version_match
        +ExecutionMode mode
        +BTreeMap~OptimizationProfile, ProfileConfig~ profiles
        +custom_aot(...) CompilerSpec
        +custom_bytecode_vm(...) CompilerSpec
        +custom_interpreter(...) CompilerSpec
    }

    class ExecutionMode {
        <<enumeration>>
        AheadOfTime
        TranspiledAheadOfTime
        BytecodeVm
        DirectInterpret
        FrontendOnly
    }

    class ProfileConfig {
        +Vec~CommandArg~ flags
        +BTreeMap~EnvVarName, EnvVarValue~ env
        +CommandArg opt_level_token
    }

    class DiscoveredCompiler {
        +CompilerSpec spec
        +PathBuf executable
        +Option~PathBuf~ runtime_executable
        +DetectedVersion version
        +artifact_filename(test_name, platform) Option~String~
        +build_compile_command(...) Result~CommandSpecOption~
        +build_run_command(...) Result~CommandSpec~
    }

    BenchmarkSuite "1" *-- "*" BenchmarkTest : contains
    BenchmarkSuite "1" *-- "*" CompilerSpec : custom_compilers
    BenchmarkTest "1" *-- "1..*" OutputExpectation : expects
    OutputExpectation "1" *-- "1" StdoutMatcher : matches
    CompilerCatalog "1" *-- "*" CompilerSpec : registers
    CompilerSpec "1" *-- "1" ExecutionMode : lifecycle
    CompilerSpec "1" *-- "*" ProfileConfig : profiles
    DiscoveredCompiler "1" *-- "1" CompilerSpec : resolves
```

### 5.2 Execution Lifecycle Archetypes (`ExecutionMode`)

`CompilerSpec::mode` captures the three fundamental ways programming language implementations compile and execute source code:

```mermaid
stateDiagram-v2
    [*] --> AheadOfTime
    [*] --> BytecodeVm
    [*] --> DirectInterpret

    state "AheadOfTime (e.g., ocamlopt, gnucobol)" as AheadOfTime {
        AOT_Src["Source File ({input})"] --> AOT_Comp["Compile via executable + compile_template"]
        AOT_Comp --> AOT_Bin["Native Executable ({output}[.exe])"]
        AOT_Bin --> AOT_Size["Record ByteSize"]
        AOT_Size --> AOT_Run["Execute {output} directly + run_template"]
    }

    state "BytecodeVm (e.g., ocamlc + ocamlrun, gnu-r-bytecode)" as BytecodeVm {
        BC_Src["Source File ({input})"] --> BC_Comp["Compile via executable + compile_template"]
        BC_Comp --> BC_Mod["Bytecode Artifact ({output}.bc / .Rc)"]
        BC_Mod --> BC_Size["Record ByteSize"]
        BC_Size --> BC_Run["Execute runtime_executable + runtime_template"]
    }

    state "DirectInterpret (e.g., gnu-r, fastr, pqr, renjin)" as DirectInterpret {
        INT_Src["Source File ({input})"] --> INT_Skip["No Separate Compile or Artifact Size"]
        INT_Skip --> INT_Run["Execute executable + run_template"]
    }
```

1. **`ExecutionMode::AheadOfTime`:** Invokes `DiscoveredCompiler::executable` with `compile_template` (or `object_compile_template` on `TestKind::ObjectCompileOnly`) to emit an OS-native executable or `.o` object, records its `ByteSize`, and spawns the executable directly with `run_template`.
2. **`ExecutionMode::TranspiledAheadOfTime`:** Models two-stage source-to-source transpilers (`cpfe --backend=c` emitting `.int.c` and `cpfe-cp` emitting `.int.cpp`) without shell invocation, measuring Stage 1 (`stage1_compile_stats`), intermediate source `ByteSize`, and Stage 2 (`downstream_executable` `stage2_compile_stats`) separately and combining total `compile_stats` via quadrature (`max(RSS_1, RSS_2)`).
3. **`ExecutionMode::BytecodeVm`:** Invokes `DiscoveredCompiler::executable` with `compile_template` to emit a portable module (`<test>.<artifact_extension>`, defaulting to `.bc`), records its `ByteSize`, and spawns `DiscoveredCompiler::runtime_executable` (`ocamlrun`, `Rscript`, etc.) with `runtime_template`.
4. **`ExecutionMode::DirectInterpret`:** Bypasses compilation and artifact sizing (`compile_stats = None`, `artifact_size_bytes = None`), invoking `DiscoveredCompiler::executable` directly against `{input}` using `run_template`.
5. **`ExecutionMode::FrontendOnly`:** Executes pure syntax, semantic, and IL verification (`-fsyntax-only` / `--fe_only`) via `check_template` on `TestKind::ObjectCompileOnly` and `TestKind::FrontendSyntaxOnly` tests without emitting machine code or skewing AOT compile speedup baselines.

### 5.3 Shell-Free Argument Template Expansion

`expand_template_args` transforms a `Vec<String>` template into discrete `Vec<CommandArg>` process tokens using two distinct mechanisms:

- **Whole-Token Splicing:**
  - `"{profile_flags}"`: Splices 0..$N$ discrete optimization flags (plus `RunConfig::extra_compile_flags` during compilation) directly into the argument vector. When a profile defines zero flags, no empty `""` token is emitted.
  - `"{program_args}"`: Splices 0..$M$ benchmark runtime arguments directly into the argument vector.
- **Inline Substring Interpolation:**
  - `"{input}"`: Interpolates the source file path with backslashes normalized to forward slashes (`/`), preventing embedded string literals—such as GNU R's `-e "invisible(compiler::cmpfile('{input}', '{output}', ...))"` on Windows—from misinterpreting `C:\temp\...` backslashes as escape sequences.
  - `"{output}"`: Interpolates the forward-slash-normalized target artifact path (errors with `Error::TemplateInterpolation` if referenced when `output_path` is `None`).
  - `"{opt_level}"`: Interpolates `ProfileConfig::opt_level_token` (e.g., `"0"`, `"2"`, `"3"`).
  - `"{{"` and `"}}"`: Escape literal `{` and `}` characters.
  - Any unclosed `{`, stray `}`, or unknown `{token}` fails deterministically with `Error::TemplateInterpolation`.

---

## 6. Configuration & Dual-Layout Suite Discovery (`src/config.rs`)

`config::load_config` unifies zero-boilerplate directory conventions with declarative TOML configuration (`bench.toml`).

```mermaid
flowchart TD
    Start(["load_config(fs, manifest_path)"]) --> ReadToml["Read & parse ManifestDocument (bench.toml)"]
    ReadToml --> ValRuns{"max_runs less than min_runs?"}
    ValRuns -- "Yes" --> ErrCfg["Return Error::ConfigValidation"]
    ValRuns -- "No" --> ExtReg["Build ExtensionRegistry (.r, .ml, .cob, .cbl, .cobol + suite.language_extensions)"]
    ExtReg --> CheckDir{"fs.is_dir(benchmarks_dir)?"}
    CheckDir -- "No" --> EmptyMap["Start with empty tests map"]
    CheckDir -- "Yes" --> ScanTop["Enumerate sorted non-hidden subdirectories of benchmarks_dir"]

    ScanTop --> SubLoop{"Dir name matches known LanguageId?"}
    SubLoop -- "Yes (Language-Centric)" --> LangScan["Scan benchmarks/{lang}/{test}.{ext}"]
    LangScan --> MatchExt{"File extension matches {lang}?"}
    MatchExt -- "Yes" --> UniqueCheck1["Group under TestName = file_stem; check duplicate language source"]
    MatchExt -- "No" --> SkipChild["Ignore non-matching file"]

    SubLoop -- "No (Test-Centric)" --> TestScan["Scan benchmarks/{test}/*"]
    TestScan --> SpecialCheck{"Filename?"}
    SpecialCheck -- "expected.txt" --> SetExp["Set NormalizedTrimmed stdout expectation + exit_code 0"]
    SpecialCheck -- "input.txt" --> SetStdin["Attach stdin_file path"]
    SpecialCheck -- "*.{ext}" --> UniqueCheck2["Map extension to LanguageId; check duplicate language source"]

    UniqueCheck1 --> Conflict{"Duplicate (test, lang)?"}
    UniqueCheck2 --> Conflict
    Conflict -- "Yes" --> ErrDisc["Return Error::SuiteDiscovery"]
    Conflict -- "No" --> MergeToml["Overlay [tests.{name}] explicit args, stdin, expectations & source paths"]
    EmptyMap --> MergeToml
    SetExp --> MergeToml
    SetStdin --> MergeToml
    SkipChild --> MergeToml
    MergeToml --> Done(["Return LoadedConfig"])
```

Key architectural properties of suite discovery:
- **Deterministic Ordering:** `FileSystem::read_dir_entries` sorts entries lexicographically by filename, and `BenchmarkSuite::tests` is a `BTreeMap<TestName, BenchmarkTest>`, guaranteeing identical execution and report ordering across filesystems (APFS, ext4, NTFS).
- **Conflict Prevention:** Placing both `main.R` and `alt.r` inside `benchmarks/fibonacci/`—or defining the same `(fibonacci, r)` pair in both `benchmarks/r/fibonacci.R` and `benchmarks/fibonacci/main.R`—is caught immediately via `insert_unique_source`, returning `Error::SuiteDiscovery`.
- **Clean Layering of Overrides:** Explicit `[tests.<name>]` entries in `bench.toml` merge cleanly onto directory-discovered tests, allowing users to keep simple programs zero-config while adding `args`, custom `stdin_file`, non-zero `expected_exit_code`, or per-language `language_expectations` only where needed.

---

## 7. Compiler Catalog, Two-Tier Toolchain Resolution & Disambiguation (`src/catalog.rs`, `src/toolchain/`, `src/platform.rs`)

### 7.1 Two-Tier Maintained Compiler Resolution (`src/toolchain/`)

Maintained compilers (`rook`, `rook-jit`, `coblang`, `olang`) carry a `MaintainedSourceSpec` resolved by `src/toolchain/{mod,sibling,github,http,sha256}.rs` without ever cloning or compiling fallback compilers from source:

```mermaid
flowchart TD
    Start(["resolve_maintained_toolchain(spec, ctx)"]) --> Pol{"ctx.discovery.resolution_policy"}
    Pol -- "SiblingFirstThenGithub | SiblingOnly" --> Sib["probe_sibling_wip (../rook, ../coblang, ../olang)\nCheck Cargo.toml + .git/HEAD + target/{release,debug} + companion libs"]
    Sib -- "Found" --> OutSib(["ResolvedToolchain (CompilerSourceOrigin::SiblingWip)"])
    Sib -- "Missed & SiblingOnly" --> ErrAll(["Err(tier diagnostic summary)"])
    Sib -- "Missed & SiblingFirst" --> SysPath

    Pol -- "SystemPathOnly" --> SysPath["Search PATH + standard_search_dirs via SystemProbe"]
    SysPath -- "Found" --> OutSys(["ResolvedToolchain (CompilerSourceOrigin::SystemPath)"])
    SysPath -- "Missed & SystemPathOnly" --> ErrAll
    SysPath -- "Missed & SiblingFirst" --> GhTier

    Pol -- "GithubReleaseOnly" --> GhTier{"OfflineCacheOnly OR\nCacheRefreshPolicy::UseCached?"}
    GhTier -- "Yes & Valid latest-{triple}.json" --> OutGhCache(["ResolvedToolchain (GithubRelease cached)"])
    GhTier -- "Miss & OfflineCacheOnly" --> ErrAll
    GhTier -- "CheckLatest / ForceRefresh / Cold UseCached" --> GhApi["GET /repos/SamuelMarks/{repo}/releases/latest (404 -> /releases?per_page=10)\nMemoized per URL; select binary archive for rust_target_triple (never source tarball)"]
    GhApi -- "Transient GithubApi Err & CheckLatest & Valid Cache" --> OutGhCache
    GhApi --> Verify["Reuse existing <tag>/<slot> (.cbench-toolchain.json / .cbench-archive.json), else:\nDownload archive + verify SHA-256 (.sha256 / SHA256SUMS.txt)\nValidate paths & unpack bin/ lib/ include/ share/\nWrite .cbench-archive.json + .cbench-toolchain.json + latest-{triple}.json"]
    Verify --> OutGhNew(["ResolvedToolchain (CompilerSourceOrigin::GithubRelease)"])
```

### 7.2 System `PATH` Probing & `Rscript` Disambiguation

Multiple distinct compilers frequently install an executable with the exact same binary name—most notably GNU R, GraalVM FastR, and pqR, all of which expose `Rscript`. `CompilerCatalog::probe_single_system_path` resolves these collisions deterministically without heuristics that could misattribute measurements:

```mermaid
flowchart TD
    ProbeStart(["probe_single(spec, probe, platform)"]) --> FallbackDirs["Compute platform.standard_search_dirs(spec.language)"]
    FallbackDirs --> NextBin{"Next candidate in spec.binaries"}
    NextBin -- "Exhausted" --> OutMissing(["ProbeOutcome::Missing { reason }"])
    NextBin -- "Candidate binary" --> FindExe["probe.find_executable (PATH then standard_search_dirs, with .exe/.cmd on Windows)"]
    FindExe -- "None" --> NextBin
    FindExe -- "Some(exe_path)" --> RunVer["probe.probe_version(exe_path, spec.version_args)"]
    RunVer -- "Err" --> RecordErr["Record probe failure reason"] --> NextBin
    RunVer -- "Ok(raw_banner)" --> CheckSub{"spec.version_match set?"}
    CheckSub -- "Mismatch" --> RecordMismatch["Record substring mismatch reason"] --> NextBin
    CheckSub -- "Match or None" --> ParseVer["DetectedVersion::try_from_probe_output(raw_banner)"]
    ParseVer -- "Empty/Invalid" --> NextBin
    ParseVer -- "Ok(version)" --> CheckMode{"spec.mode is BytecodeVm?"}
    CheckMode -- "No (AOT / DirectInterpret)" --> OutInstalled(["ProbeOutcome::Installed { executable, runtime_executable: None, version }"])
    CheckMode -- "Yes" --> FindRt["Search runtime_binaries via probe.find_executable"]
    FindRt -- "None" --> RecordRt["Record missing VM runtime reason"] --> NextBin
    FindRt -- "Some(rt_path)" --> OutInstalledRt(["ProbeOutcome::Installed { executable, runtime_executable: Some(rt_path), version }"])
```

- **Priority Candidate Lists:** OCaml specifications list native-compiled compiler binaries (`ocamlopt.opt`, `ocamlc.opt`) ahead of bytecode-hosted fallbacks (`ocamlopt`, `ocamlc`) so the fastest installed toolchain binary is automatically selected.
- **Diagnostic Transparency:** `probe_all` preserves the last failure `reason` inside `ProbeOutcome::Missing`, powering `cbench compilers` so users can immediately see *why* a compiler was skipped (e.g., missing binary vs mismatched `Rscript` banner vs missing `ocamlrun` VM).

---

## 8. Full-Lifecycle Orchestration (`src/runner.rs`)

`BenchmarkHarness::run` executes a strict, fail-fast pipeline for every selected `(BenchmarkTest, DiscoveredCompiler)` pair:

```mermaid
sequenceDiagram
    autonumber
    actor Caller as CLI or Library Caller
    participant H as BenchmarkHarness
    participant Cat as CompilerCatalog
    participant Probe as SystemProbe
    participant FS as FileSystem
    participant Comp as DiscoveredCompiler
    participant PR as ProcessRunner
    participant Back as MeasurementBackend

    Caller->>H: run(&suite)
    H->>H: select_tests(suite) -> Error::NoTestsMatched if empty
    H->>Cat: merge suite.custom_compilers & discover_installed(Probe, PlatformInfo)
    Cat->>Probe: find_executable + probe_version
    Probe-->>Cat: Installed compilers
    Cat-->>H: Active DiscoveredCompilers -> Error::NoCompilersMatched if empty

    alt RunScope::FullBenchmark
        H->>Probe: resolve_backend(Auto / HyperfineOnly / NativeOnly)
        Probe-->>H: Box<dyn MeasurementBackend>
    end

    loop For each BenchmarkTest
        loop For each DiscoveredCompiler matching a source language in test
            H->>FS: create_temp_dir() -> isolated TempWorkspace
            FS-->>H: workspace

            opt ExecutionMode is AheadOfTime or BytecodeVm
                H->>Comp: build_compile_command(profile, extra_flags, src, out, workspace)
                H->>PR: run_captured(compile_cmd) [Preflight Check]
                PR-->>H: CommandOutput (fail-fast Error::CompilationFailed if exit != 0)
                H->>FS: file_size(out_artifact)
                FS-->>H: ByteSize
                opt RunScope::FullBenchmark
                    H->>Back: measure(compile_cmd, timing)
                    Back-->>H: compile PhaseStats
                end
            end

            H->>Comp: build_run_command(profile, src, out, program_args, stdin, workspace)

            opt VerificationPolicy::VerifyOutput
                H->>PR: run_captured(run_cmd)
                PR-->>H: CommandOutput
                H->>H: expectation.verify(compiler_id, test_name, output) (fail-fast Error::OutputMismatch)
            end

            opt RunScope::FullBenchmark
                H->>Back: measure(run_cmd, timing)
                Back-->>H: execution PhaseStats
            end

            H->>FS: Drop TempWorkspace (RAII cleanup)
        end
        H->>H: populate_relative_rankings (within-language & overall compile + exec ratios)
    end

    H-->>Caller: BenchmarkReport (schema_version = 1)
```

### Design Highlights in `BenchmarkHarness`

1. **Preflight Compilation Before Timing:** For `AheadOfTime` and `BytecodeVm` compilers, `run_compile_phase` always runs a single `run_captured` preflight compile first. If compilation fails, `BenchmarkHarness` captures the compiler's exact `stderr` and exit code into `Error::CompilationFailed` immediately—rather than losing `stderr` inside discarded timing streams or `hyperfine` wrapper errors—and guarantees the output artifact exists on disk for `fs.file_size(out_path)`.
2. **Pre-Benchmark Output Verification:** When `VerificationPolicy::VerifyOutput` is active (the default), `BenchmarkHarness` runs the compiled artifact or interpreter once with captured `stdout`/`stderr` and validates both `ExitStatusCode` and `StdoutMatcher` (after normalizing `\r\n` to `\n`) *before* invoking `MeasurementBackend::measure`. Miscompiled or diverging implementations abort immediately with `Error::OutputMismatch`.
3. **Dual-Axis Relative Rankings:** After collecting all `CompilerBenchmarkRecord`s for a test, `populate_relative_rankings` identifies both the fastest compiler *within each `LanguageId`* and the fastest compiler *across all languages in the test*, populating:
   - `relative_compile_within_language` & `relative_compile_overall`
   - `relative_exec_within_language` & `relative_exec_overall`

---

## 9. Pluggable Backends & Statistical Engine (`src/backend/`, `src/stats.rs`)

```mermaid
flowchart LR
    subgraph Resolution["Backend Resolution"]
        Sel["BackendSelection (Auto | HyperfineOnly | NativeOnly)"] --> ProbeHF{"hyperfine found & --version ok?"}
        ProbeHF -- "Yes (Auto / HyperfineOnly)" --> HF["HyperfineBackend"]
        ProbeHF -- "No (Auto) or NativeOnly" --> NAT["NativeBackend"]
    end

    subgraph HyperfinePath["Hyperfine Subprocess Pipeline"]
        HF --> Quote["format_shell_none_command (-N --style=none)"]
        Quote --> V2Check{"Major version >= 2?"}
        V2Check -- "Yes" --> AddMetrics["Append --metrics all"]
        V2Check -- "No" --> RunHF["Spawn hyperfine --export-json {tmp}"]
        AddMetrics --> RunHF
        RunHF --> Schema{"JSON schema_version?"}
        Schema -- "None or 1" --> ParseV1["Extract v1 times, user, system"]
        Schema -- "2" --> ParseV2["Extract v2 wall, cpu, user, system, peak_rss, cycles, instructions"]
    end

    subgraph NativePath["Pure-Rust Native Pipeline"]
        NAT --> Warm["Run warmup_runs untimed (verify exit == 0)"]
        Warm --> Loop["Run timed iteration (Instant + wait4 rusage)"]
        Loop --> Budget{"runs >= max_runs OR (runs >= min_runs AND wall_sum >= min_time)?"}
        Budget -- "No" --> Loop
        Budget -- "Yes" --> Series["Collect wall, user, sys, cpu, peak_rss series"]
    end

    ParseV1 --> Summary["MetricSummary::from_samples"]
    ParseV2 --> Summary
    Series --> Summary
    Summary --> Phase["PhaseStats"]
    Phase --> Rel["RelativeComparison::compute (SpeedupRatio ± Uncertainty)"]
```

### 9.1 `HyperfineBackend` (`src/backend/hyperfine.rs`)
- **Version-Aware Telemetry:** `detect_major_v2_or_newer` inspects the first version token of `hyperfine --version`. When running against `hyperfine >= 2.0.0`, it automatically passes `--metrics all` and parses `schema_version: 2` per-iteration `measurements` (`time_wall_clock`, `time_cpu`, `time_user`, `time_system`, `memory_peak_resident`, `cpu_cycles`, `instructions`). When running against `hyperfine 1.x`, it omits `--metrics` and parses legacy `times`, `user`, and `system` fields. Future unknown schema versions fail explicitly with `Error::Hyperfine`.
- **Shell-None Quoting:** Because `hyperfine -N` splits its command string with POSIX `shell-words` rules rather than an OS shell, `format_shell_none_command` leaves safe tokens (`[A-Za-z0-9_./:-]+`) unquoted and wraps complex tokens (paths with spaces, R `-e` scripts) in `"..."` with `\` and `"` escaped. Environment variables from `ProfileConfig::env` are passed cleanly through `CommandSpec::env` inheritance rather than `VAR=val` shell prefixes (which would fail under `-N` and on Windows).

### 9.2 `NativeBackend` (`src/backend/native.rs`)
- **Zero External Tooling Required:** Executes `timing.warmup_runs` unrecorded warmup runs, verifying `ExitStatusCode::SUCCESS` on each run, followed by an adaptive measurement loop.
- **Adaptive Time Budgeting:** Runs at least `timing.min_runs` (`>= 1`) iterations and continues until cumulative wall-clock time reaches `timing.min_time` (default `3.0s`) or hits `timing.max_runs` (when configured).
- **Cross-Platform `wait4` Resource Reaping:** Each timed iteration redirects child `stdout` and `stderr` to `Stdio::null()`, measures monotonic wall time via `std::time::Instant`, and reaps the child via `wait4::Wait4` (`wait4` on Linux/macOS, `GetProcessTimes` + `GetProcessMemoryInfo` on Windows) to collect `utime`, `stime`, and `maxrss` normalized to bytes.

### 9.3 Statistical Formulations (`src/stats.rs`)
Given a validated sample slice $x_1, \dots, x_N$ ($N \ge 1$, all finite and $\ge 0.0$) sorted into ascending order $s_0 \le s_1 \le \dots \le s_{N-1}$ via total IEEE-754 ordering (`f64::total_cmp`):

1. **Sample Mean:**
   $$\bar{x} = \frac{1}{N} \sum_{i=0}^{N-1} s_i$$
2. **Unbiased Sample Standard Deviation ($N \ge 2$):**
   $$\sigma = \sqrt{\frac{1}{N - 1} \sum_{i=0}^{N-1} (s_i - \bar{x})^2}$$
   (When $N = 1$, `stddev` is `None` rather than `NaN` or `0.0`.)
3. **Linear-Interpolated Quantiles & IQR:**
   For quantile $q \in [0, 1]$, let $p = q \cdot (N - 1)$, $l = \lfloor p \rfloor$, $u = \lceil p \rceil$, and $f = p - l$:
   $$Q(q) = s_l + f \cdot (s_u - s_l)$$
   evaluated via fused multiply-add (`f64::mul_add`). This yields `median` $= Q(0.5)$ and `iqr` $= \max(0, Q(0.75) - Q(0.25))$.
4. **MAD Modified Z-Score Outlier Count (Iglewicz & Hoaglin):**
   For $N \ge 3$, let $\tilde{x} = Q(0.5)$ and $\text{MAD} = \text{median}(|s_i - \tilde{x}|)$. If $\text{MAD} \le \varepsilon$, `outlier_count = 0` (preventing division by zero on low-jitter or constant samples). Otherwise, samples satisfying:
   $$\frac{0.6745 \cdot |s_i - \tilde{x}|}{\text{MAD}} > 3.5$$
   are counted in `outlier_count`.
5. **Relative Speedup & Uncertainty Propagation:**
   Comparing candidate $c$ against fastest baseline $b$ ($\bar{x}_b \le \bar{x}_c$):
   $$r = \frac{\bar{x}_c}{\bar{x}_b}, \qquad \sigma_r = r \sqrt{\left(\frac{\sigma_c}{\bar{x}_c}\right)^2 + \left(\frac{\sigma_b}{\bar{x}_b}\right)^2}$$
   computed overflow-safely via `f64::hypot(sd_c / mean_c, sd_b / mean_b)`. Degenerate near-zero means ($\le \varepsilon$) clamp safely to `SpeedupRatio::UNIT` (`1.0x`) with `uncertainty: None`.

---

## 10. Hexagonal OS Boundaries & Deterministic Test Doubles (`src/io.rs`, `src/process.rs`)

```mermaid
classDiagram
    class FileSystem {
        <<interface>>
        +read_to_string(path) Result~String~
        +write_bytes(path, content) Result~unit~
        +create_dir_all(path) Result~unit~
        +file_size(path) Result~ByteSize~
        +exists(path) bool
        +is_dir(path) bool
        +read_dir_entries(path) Result~Vec~DirEntryInfo~~
        +create_temp_dir() Result~TempWorkspace~
    }

    class StdFileSystem {
        -PathBuf temp_parent
    }

    class InMemoryFileSystem {
        -Mutex~InMemoryState~ state
        +fail_next_operation(message)
        +fail_after_operations(ok_operations, message)
    }

    class ProcessRunner {
        <<interface>>
        +run_captured(spec) Result~CommandOutput~
        +run_timed_once(spec) Result~TimedRunSample~
    }

    class OsProcessRunner
    class MockProcessRunner {
        -Mutex~VecDeque~ captured_queue
        -Mutex~VecDeque~ timed_queue
        -Mutex~Vec~ recorded_specs
        +push_captured(response)
        +push_timed(response)
        +recorded_commands() Vec~CommandSpec~
    }

    class SystemProbe {
        <<interface>>
        +find_executable(binary, extra_dirs, platform) Option~PathBuf~
        +probe_version(executable, version_args) Result~String~
    }

    class OsSystemProbe
    class MockSystemProbe {
        -BTreeMap binaries
        -BTreeMap versions
        +register_binary(name, path, banner)
        +register_broken_binary(name, path, error_msg)
    }

    FileSystem <|.. StdFileSystem
    FileSystem <|.. InMemoryFileSystem
    ProcessRunner <|.. OsProcessRunner
    ProcessRunner <|.. MockProcessRunner
    SystemProbe <|.. OsSystemProbe
    SystemProbe <|.. MockSystemProbe
```

### Deterministic Fault Injection
Every `?` error-propagation branch in `config.rs`, `scaffold.rs`, `runner.rs`, `cli.rs`, `backend/`, and `report/shields.rs` can be triggered deterministically in unit tests without root permissions, read-only mounts, or race conditions:
- **`InMemoryFileSystem::fail_after_operations(k, msg)`:** Allows the first `k` filesystem calls to succeed in memory and forces call `k + 1` to fail with `Error::Io`, enabling surgical testing of mid-pipeline write or metadata failures (for example, failing on the third file written during `cbench init` or failing when exporting the second sidecar report).
- **`MockProcessRunner`:** Supplies separate FIFO response queues for `run_captured` and `run_timed_once` while recording every `CommandSpec` in invocation order for exact argument and environment assertions.
- **`MockSystemProbe`:** Simulates arbitrary cross-platform environments (e.g., Windows `aarch64` with MSYS2 `cobc.exe` + broken `Rscript.exe`) in microseconds on any host machine.

---

## 11. Reporting Pipeline & Shield Synchronization (`src/report/`)

### 11.1 Structured Report Hierarchy (`REPORT_SCHEMA_VERSION = 1`)
`BenchmarkHarness::run` produces an owned, serializable `BenchmarkReport` value containing:
- `schema_version`: `1` (`u32`), enabling forward-compatible JSON consumers.
- `suite_name`: `SuiteName`.
- `environment`: `EnvironmentMetadata` (`os`, `arch`, `profile`, `backend_selection`, `scope`).
- `compilers`: `Vec<InstalledCompilerSummary>` recording exact resolved executable paths and version banners.
- `tests`: `Vec<TestReportGroup>`, each holding `Vec<CompilerBenchmarkRecord>`.

From a single `BenchmarkReport`, callers can render any combination of:
1. **`ReportFormat::Json` (`src/report/json.rs`):** Full lossless tree including nested `MetricSummary` quantiles, IQRs, MAD outlier counts, and `BackendUsed` provenance.
2. **`ReportFormat::Csv` (`src/report/csv_report.rs`):** Denormalized 26-column flat table using strictly unscaled base units (`seconds` for durations, `bytes` for sizes/RSS, raw floats for ratios) so data frames in R, Python/`pandas`, or DuckDB never need unit-suffix string parsing.
3. **`ReportFormat::Markdown` (`src/report/markdown.rs`):** Human-friendly GFM report with automatic SI/IEC unit scaling (`format_duration`: `ns` / `µs` / `ms` / `s`; `format_bytes`: `B` / `KiB` / `MiB` / `GiB`; `format_speedup`: `1.00x` or `2.35x ± 0.10`) and escaped `|` characters inside version banners.

### 11.2 Self-Maintaining Coverage Shields (`src/report/shields.rs`)
`src/report/shields.rs` implements zero-regex, panic-free Markdown badge synchronization:
- `upsert_shield_in_markdown` locates an existing `![doc coverage](https://img.shields.io/badge/doc%20coverage-...` or `![test coverage](https://img.shields.io/badge/test%20coverage-...` span and updates it in place; if absent, `insert_missing_shield` places the badge cleanly beneath any top-level `# ...` heading (grouping adjacent badges together).
- `sync_readme_shield` compares the updated Markdown against existing file contents and performs a disk write *only* when the text actually changes (`Ok(false)` when already up to date), making pre-commit runs idempotent.
- `parse_llvm_cov_summary_percent` parses `cargo llvm-cov --json --summary-only` exports and computes the **minimum** coverage percentage across `lines`, `functions`, `regions`, and (when `branches.count > 0`) `branches`, ensuring the `% test coverage` shield never overstates partial coverage.

---

## 12. Unified Algebraic Error Model (`src/error.rs`)

All errors across library, backends, config discovery, scaffolding, and CLI argument validation belong to `compiler_benchmarks::Error`:

| Category | `Error` Variants | Automatic `From` Conversion? |
| :--- | :--- | :---: |
| **External I/O & Serialization** | `Io`, `Json`, `TomlDeserialize`, `TomlSerialize`, `Csv`, `Utf8`, `Which` | Yes (`#[derive(derive_more::From)]`) |
| **Strong-Type & Config Invariants** | `InvalidIdentifier`, `InvalidMetricValue`, `ConfigValidation`, `CliArgument` | Explicit (`#[from(ignore)]`) |
| **Discovery & Resolution** | `SuiteDiscovery`, `CompilerNotFound`, `NoCompilersMatched`, `NoTestsMatched`, `ScaffoldTargetExists`, `SiblingRepoInvalid`, `GithubApi`, `NoTaggedReleaseFound`, `ReleaseAssetNotFound`, `ReleaseDownloadFailed`, `ChecksumMismatch`, `ArchiveExtraction`, `ToolchainCache`, `SourceCompilationForbidden` | Explicit (`#[from(ignore)]`) |
| **Template & Subprocess Failures** | `TemplateInterpolation`, `CompilationFailed`, `TranspilationStageFailed`, `DownstreamCompilerNotFound`, `ExecutionFailed`, `OutputMismatch`, `Hyperfine`, `EmptyMeasurements` | Explicit (`#[from(ignore)]`) |

Why a single flat enum with `derive_more` instead of `anyhow` or per-module nested error enums?
- **Exhaustive Pattern Matching:** Library consumers can match programmatically on structured fields (such as `Error::OutputMismatch { compiler_id, test_name, expected, actual }` or `Error::CompilationFailed { exit_code, stderr, .. }`) without downcasting `dyn Error`.
- **Zero Heap Boxing Overhead:** Errors carry concrete stack values and preserve `std::error::Error::source()` chains for wrapped library errors (`std::io::Error`, `serde_json::Error`, `toml::de::Error`, `csv::Error`, `which::Error`).

---

## 13. Static Analysis, AST Audits & 100% Coverage Architecture

Quality enforcement is layered across compile-time lints, AST/source integration audits, pre-commit hooks, and multi-architecture CI:

```mermaid
flowchart LR
    Code["Rust Source & Tests (src/, tests/)"] --> Fmt["cargo fmt --check"]
    Fmt --> Clippy["Clippy: all + pedantic + nursery + cargo + no-unwrap/no-panic/no-slicing"]
    Clippy --> Rustdoc["rustdoc: missing_docs + broken_intra_doc_links (-D warnings)"]
    Rustdoc --> SynAudit["tests/doc_coverage_audit.rs (syn AST: //! + /// + # Arguments per param)"]
    SynAudit --> SafetyAudit["tests/safety_and_deps_audit.rs (Cargo.toml/Cargo.lock + zero unwrap/anyhow)"]
    SafetyAudit --> Matrix["5-Target CI Matrix (Linux x64/ARM64, Windows x64/ARM64, macOS ARM64)"]
    Matrix --> Cov["Nightly cargo llvm-cov --branch (100% Functions, Lines, Regions & Branches)"]
```

### How 100% Branch Coverage Is Maintained Without Contortions
Achieving 100.00% LLVM branch coverage in Rust requires deliberate architectural discipline:
1. **No Unreachable Wildcard Arms:** Matching exhaustively on strongly typed enums (`ExecutionMode`, `ReportFormat`, `BackendSelection`, `OptimizationProfile`, `StdoutMatcher`) avoids dead `_ =>` fallback branches.
2. **Non-Generic Core Dispatch Functions:** Public ergonomic generic entry points like `cli::entry_with_deps<I, T>` immediately collect into concrete slices and delegate to non-generic core functions (`entry_os_slice`), preventing monomorphization-induced duplicate branch counters across test instantiations.
3. **Poison-Free Synchronization in Fakes:** Test doubles (`InMemoryFileSystem`, `MockProcessRunner`) recover cleanly from mutex guards via `unwrap_or_else(PoisonError::into_inner)` rather than `.unwrap()`, introducing zero untestable panic branches.
4. **End-to-End Binary Execution:** [`tests/cli_and_harness.rs`](./tests/cli_and_harness.rs) invokes `CARGO_BIN_EXE_cbench` directly as an OS subprocess on both exit-`0` and exit-`1` paths so even `src/main.rs` achieves 100% function, line, region, and branch coverage.
5. **Shell-Free Two-Stage & Factorial C/C++ Modeling:** `ExecutionMode::TranspiledAheadOfTime` measures Stage 1 (`.int.c`/`.int.cpp` emission) and Stage 2 (downstream `clang`/`gcc` compilation) as discrete `CommandSpec` invocations combined via `PhaseStats::combine_sequential` (`mean = μ₁ + μ₂`, `stddev = hypot(σ₁, σ₂)`, `peak_rss = max(rss₁, rss₂)`), preserving zero-shell execution across `hyperfine -N` and `NativeBackend` while computing orthogonal `relative_*_within_frontend` and `relative_*_within_optimizer` speedups.
