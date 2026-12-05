# compiler-benchmarks (`cbench`)

![test coverage](https://img.shields.io/badge/test%20coverage-100%25-brightgreen)
![doc coverage](https://img.shields.io/badge/doc%20coverage-100%25-brightgreen)
[![CI](https://github.com/SamuelMarks/compiler-benchmarks/actions/workflows/ci.yml/badge.svg)](https://github.com/SamuelMarks/compiler-benchmarks/actions/workflows/ci.yml)
[![Benchmarks & Release](https://github.com/SamuelMarks/compiler-benchmarks/actions/workflows/benchmarks-release.yml/badge.svg)](https://github.com/SamuelMarks/compiler-benchmarks/actions/workflows/benchmarks-release.yml)

**`compiler-benchmarks`** is a cross-platform compiler benchmarking Rust library (`compiler_benchmarks`) and command-line tool (`cbench`) engineered for rigorous, apples-to-apples evaluation of **R**, **OCaml**, **COBOL**, **C**, **C++** `(Frontend × Backend)` pipelines, and arbitrary user-defined compilers across shared multi-language test suites.

Whether you are building a brand-new ahead-of-time native compiler, tuning a bytecode virtual machine, comparing JIT optimization tiers, or auditing cross-language runtime performance, `cbench` automates the entire benchmarking lifecycle—from executable discovery and isolated compilation to artifact size inspection, deterministic output verification, adaptive statistical timing, outlier detection, and multi-format reporting.

---

## Table of Contents

- [Documentation Map](#documentation-map)
- [Why `compiler-benchmarks`?](#why-compiler-benchmarks)
- [Core Capabilities](#core-capabilities)
- [Built-in Compiler Catalog](#built-in-compiler-catalog)
- [Supported Platforms & Discovery Paths](#supported-platforms--discovery-paths)
- [Installation](#installation)
- [Quickstart: Command-Line Interface (`cbench`)](#quickstart-command-line-interface-cbench)
- [Quickstart: Rust Library (`compiler_benchmarks`)](#quickstart-rust-library-compiler_benchmarks)
- [Sample Benchmark Output](#sample-benchmark-output)
- [Repository Structure](#repository-structure)
- [Engineering & Quality Standards](#engineering--quality-standards)
- [Development & Verification Gates](#development--verification-gates)
- [License](#license)

---

## Documentation Map

This repository ships with three comprehensive root-level documentation guides:

| Document | Audience | Contents |
| :--- | :--- | :--- |
| **[`README.md`](./README.md)** | Everyone | Project overview, feature highlights, built-in compiler catalog, supported platforms, installation, quickstarts, and quality gates. |
| **[`USAGE.md`](./USAGE.md)** | CLI Users & Library Integrators | Exhaustive `cbench` subcommand/flag reference, `bench.toml` manifest schema, directory auto-discovery conventions, custom compiler cookbook, report schemas (JSON/CSV/Markdown), data analysis snippets, Rust API examples, and troubleshooting. |
| **[`ARCHITECTURE.md`](./ARCHITECTURE.md)** | Contributors & Compiler Engineers | System architecture, Mermaid diagrams (layered architecture, module graph, domain classes, discovery flow, execution sequence, statistical pipeline), strong type invariants, hexagonal OS traits, and 100% coverage design. |

---

## Why `compiler-benchmarks`?

General-purpose command-timers benchmark a single command string in isolation, leaving compiler authors to hand-roll shell scripts for the surrounding compiler lifecycle. Benchmarking compilers reliably across operating systems requires solving several domain-specific problems simultaneously:

1. **Multi-Stage Execution Archetypes:** Native ahead-of-time compilers (`ocamlopt`, `gnucobol`), two-stage bytecode + virtual-machine toolchains (`ocamlc` + `ocamlrun`, GNU R `cmpfile` + `loadcmp`), and direct AST/JIT interpreters (`Rscript`, `fastr`, `pqr`, `renjin`) have fundamentally different build and execution lifecycles.
2. **Correctness Before Timing:** Timing a miscompiled binary wastes compute cycles and pollutes reports. Every benchmarked compiler should pass exit-code and newline-normalized `stdout` verification before entering statistical loops.
3. **Full-Lifecycle Telemetry:** Runtime speed alone hides compilation regressions and binary bloat. Compiler evaluations require compile wall/CPU time, compiled artifact byte size, peak resident set size (`RSS`), hardware counters (CPU cycles and retired instructions when available), outlier counts, and uncertainty-propagated relative speedups.
4. **Shell-Free Cross-Platform Portability:** Intermediate shells (`sh -c`, `cmd.exe /C`) introduce startup jitter, quoting bugs, and injection hazards across Linux, macOS, and Windows. `compiler-benchmarks` spawns processes directly via OS APIs (`Command::new`) and normalizes paths and line endings deterministically.
5. **Embeddable Library + Standalone CLI:** Compiler test harnesses written in Rust can depend on `compiler_benchmarks` directly (`default-features = false`, zero `clap` overhead), while interactive workflows and CI pipelines can invoke the `cbench` binary.

---

## Core Capabilities

- **35 Built-in Compiler Pipelines Across R, OCaml, COBOL, C, and C++:** Out-of-the-box auto-discovery, version disambiguation (distinguishing GNU R, GraalVM FastR, and pqR behind `Rscript`, and rejecting macOS `/usr/bin/gcc` Apple-Clang wrappers when probing GNU `gcc`/`g++`), curated optimization profiles (`debug`, `default`, `release`, `max-opt`), and automatic two-tier resolution for **[`rook`](https://github.com/SamuelMarks/rook)** (`../rook`), **[`coblang`](https://github.com/SamuelMarks/coblang)** (`../coblang`), **[`olang`](https://github.com/SamuelMarks/olang)** (`../olang`), and **[`edgcpp-compiler`](https://github.com/SamuelMarks/edgcpp-compiler)** (`edgcpp-compiler-multibackend`) that probes local sibling WiP builds first and falls back to downloading SHA-256-verified pre-built GitHub Release binaries without ever compiling from source.
- **Factorial `(Frontend × Backend)` C & C++ Pipeline Modeling (`suites/edgcpp/`):** Rather than treating an AST/IL frontend (`edgcpp`) as a peer of full compilers (`clang`/`gcc`), `cbench` models C and C++ pipelines across `CompilerFrontend` (`edg`, `clang`, `gcc`), `BackendFamily` (`llvm`, `gcc`, `transpiled-c-*`, `transpiled-cpp-*`, `frontend-only`), and `OptimizerFamily` (`llvm`, `gcc`, `frontend-only`), supporting shell-free two-stage transpilation (`TranspiledAheadOfTime`), relocatable `.o` & `-fsyntax-only` benchmarks (`TestKind::ObjectCompileOnly` / `FrontendSyntaxOnly`), and `cpfe --timing` (`fe_cpu_s` / `be_cpu_s`) phase-split extraction.
- **Declarative & Programmatic Custom Compilers:** Register newly developed compilers for R, OCaml, COBOL—or introduce entirely new languages (such as C, Rust, Zig, or custom DSLs)—via `[[compilers]]` and `[suite.language_extensions]` in `bench.toml` or `CompilerSpec` builders in Rust.
- **Dual-Convention Suite Auto-Discovery:** Automatically discovers benchmarks organized either **test-centrically** (`benchmarks/<test>/{main.R, main.ml, main.cob, expected.txt, input.txt}`) or **language-centrically** (`benchmarks/<lang>/<test>.<ext>`), merging optional overrides from `bench.toml`.
- **Isolated Scratch Workspaces:** Every `(test, compiler)` pair compiles and executes inside a dedicated RAII temporary directory (`TempWorkspace`) so object files, `.Rc`/`.bc` modules, and native `.exe` artifacts never collide.
- **Pluggable Statistical Measurement Backends:**
  - **`HyperfineBackend`:** Invokes `hyperfine` (`-N` / `--shell=none`, `--style=none`) when installed, supporting both **`hyperfine` 1.x** and **`hyperfine` 2.x** (`schema_version: 2` with `--metrics all` for CPU cycles, retired instructions, CPU times, and peak RSS).
  - **`NativeBackend`:** Zero-external-dependency pure-Rust adaptive runner using monotonic `std::time::Instant` and `wait4` (`rusage` / `GetProcessTimes`) to capture wall time, user CPU time, system CPU time, and peak RSS across warmup and time-budgeted measurement loops.
- **Rigorous Statistical Analysis:** Computes sample count, mean, unbiased sample standard deviation ($N - 1$), linear-interpolated median and interquartile range (`IQR`), Iglewicz & Hoaglin Modified Z-score ($> 3.5$) Median Absolute Deviation (`MAD`) outlier counts, and quadrature-propagated speedup uncertainties (`2.45x ± 0.12`) both within each language and across all languages.
- **Simultaneous Multi-Format Exports:** Render primary output and sidecar files in **GitHub-Flavored Markdown**, versioned **JSON** (`schema_version: 1`), and tidy base-unit **CSV** in a single run.

---

## Built-in Compiler Catalog

`CompilerCatalog::with_builtins()` ships with **35 preconfigured compiler and runtime specifications** across R, OCaml, COBOL, C, and C++. For `rook`, `coblang`, `olang`, and `edgcpp-compiler`, discovery checks local sibling WiP builds (`../{rook,coblang,olang,edgcpp-compiler-multibackend,edgcpp-compiler}`) first, then `PATH`, and falls back (e.g., in CI) to downloading and caching the latest tagged pre-built binary release from GitHub Releases (never compiling from source):

| Compiler ID | Display Name | Language | Probed Binaries / Source | Execution Mode | Artifact | Profile Tuning (`debug` / `default` / `release` / `max-opt`) |
| :--- | :--- | :---: | :--- | :--- | :---: | :--- |
| `rook` | Rook Native AOT Compiler (`rook build`) | `r` | `../rook` $\rightarrow$ [`SamuelMarks/rook`](https://github.com/SamuelMarks/rook) | `AheadOfTime` | `<test>[.exe]` | `["-O0"]` / `["-O2"]` / `["-O2"]` / `["-O3"]` |
| `rook-jit` | Rook ORC JIT / Evaluator (`rook run`) | `r` | `../rook` $\rightarrow$ [`SamuelMarks/rook`](https://github.com/SamuelMarks/rook) | `DirectInterpret` | — | `["-O0"]` / `["-O2"]` / `["-O2"]` / `["-O3"]` |
| `gnu-r` | GNU R (`Rscript`) | `r` | `Rscript` (matches `"r scripting front-end"`) | `DirectInterpret` | — | `R_ENABLE_JIT` = `0` / `2` / `3` / `3` |
| `gnu-r-bytecode` | GNU R Bytecode Compiler (`cmpfile`) | `r` | `Rscript` + VM `Rscript` | `BytecodeVm` | `<test>.Rc` | `compiler::cmpfile(..., optimize = 0/2/3/3)` + `R_ENABLE_JIT` |
| `fastr` | GraalVM FastR | `r` | `fastr`, `Rscript` (matches `"fastr"`) | `DirectInterpret` | — | `[]` / `[]` / `["--jvm"]` / `["--jvm"]` |
| `pqr` | pqR (Pretty Quick R) | `r` | `pqRscript`, `Rscript` (matches `"pqr"`) | `DirectInterpret` | — | `--vanilla` execution |
| `renjin` | Renjin JVM R | `r` | `renjin` | `DirectInterpret` | — | `renjin -f {input}` |
| `olang` | Olang OCaml 5 MLIR/LLVM Compiler (`olang`) | `ocaml` | `../olang` $\rightarrow$ [`SamuelMarks/olang`](https://github.com/SamuelMarks/olang) | `AheadOfTime` | `<test>[.exe]` | `["-g","-O0"]` / `["-O1"]` / `["-O2"]` / `["-O3"]` |
| `ocamlopt` | OCaml Native Compiler (`ocamlopt`) | `ocaml` | `ocamlopt.opt`, `ocamlopt` | `AheadOfTime` | `<test>[.exe]` | `["-g"]` / `[]` / `["-O2"]` / `["-O3"]` |
| `ocamlc` | OCaml Bytecode Compiler (`ocamlc`) | `ocaml` | `ocamlc.opt`, `ocamlc` + VM `ocamlrun` | `BytecodeVm` | `<test>.bc` | `["-g"]` / `[]` / `[]` / `["-compact"]` |
| `coblang` | Coblang MLIR/LLVM COBOL Compiler (`coblang`) | `cobol` | `../coblang` $\rightarrow$ [`SamuelMarks/coblang`](https://github.com/SamuelMarks/coblang) | `AheadOfTime` | `<test>[.exe]` | `["-x","-g","-O0","-debug"]` / `["-x"]` / `["-x","-O2"]` / `["-x","-O3"]` |
| `gnucobol` | GnuCOBOL (`cobc`) | `cobol` | `cobc` | `AheadOfTime` | `<test>[.exe]` | `["-x","-g","-debug"]` / `["-x"]` / `["-x","-O2"]` / `["-x","-O3"]` |
| `gcobol` | GCC COBOL (`gcobol`) | `cobol` | `gcobol` | `AheadOfTime` | `<test>[.exe]` | `["-g","-O0"]` / `[]` / `["-O2"]` / `["-O3"]` |
| `ibm-cobol` | IBM COBOL (`cob2`) | `cobol` | `cob2` | `AheadOfTime` | `<test>[.exe]` | `["-g"]` / `[]` / `["-O2"]` / `["-O3"]` |
| `microfocus-cobol` | Micro Focus / Rocket COBOL (`cob`) | `cobol` | `cob` | `AheadOfTime` | `<test>[.exe]` | `["-x","-g"]` / `["-x"]` / `["-x","-C","OPT(2)"]` / `["-x","-C","OPT(4)"]` |
| `edg-llvm` / `edgxx-llvm` | EDG `cpfe`/`edg++` + Native LLVM Backend | `c` / `cpp` | `edgcpp-compiler-multibackend` $\rightarrow$ [`SamuelMarks/edgcpp-compiler`](https://github.com/SamuelMarks/edgcpp-compiler) | `AheadOfTime` | `<test>[.exe]` / `<test>.o` | `["-O0","-g"]` / `["-O0"]` / `["-O2"]` / `["-O3"]` |
| `edg-gcc` / `edgxx-gcc` | EDG `cpfe`/`edg++` + Native GCC (`libgccjit`) Backend | `c` / `cpp` | `edgcpp-compiler-multibackend` $\rightarrow$ [`SamuelMarks/edgcpp-compiler`](https://github.com/SamuelMarks/edgcpp-compiler) | `AheadOfTime` | `<test>[.exe]` / `<test>.o` | `["-O0","-g"]` / `["-O0"]` / `["-O2"]` / `["-O3"]` |
| `edg-c-clang` / `edg-c-gcc` | EDG Legacy `c_gen_be` (`.int.c`) + Clang / GCC | `c` (`+cpp`) | `cpfe --backend=c` + `clang` / GNU `gcc` | `TranspiledAheadOfTime` | `.int.c` $\rightarrow$ `<test>[.exe]` | Matched Stage-2 `-O0`..`-O3` |
| `edgxx-cp-clangxx` / `edgxx-cp-gxx` | EDG Legacy `cp_gen_be` (`.int.cpp`) + Clang++ / G++ | `cpp` | `cpfe-cp` + `clang++` / GNU `g++` | `TranspiledAheadOfTime` | `.int.cpp` $\rightarrow$ `<test>[.exe]` | Matched Stage-2 `-O0`..`-O3` |
| `clang` / `clangxx` | Clang / Clang++ Native C/C++ Compiler | `c` / `cpp` | `clang`, `clang++` (prefers Homebrew/matched LLVM) | `AheadOfTime` | `<test>[.exe]` / `<test>.o` | `["-O0","-g"]` / `["-O0"]` / `["-O2"]` / `["-O3"]` |
| `gcc` / `gxx` | GNU C / C++ Compiler (`gcc` / `g++`) | `c` / `cpp` | `gcc-16`..`gcc` / `g++-16`..`g++` (excludes `"clang"`) | `AheadOfTime` | `<test>[.exe]` / `<test>.o` | `["-O0","-g"]` / `["-O0"]` / `["-O2"]` / `["-O3"]` |
| `edg-fe-*` / `clang-fe-*` / `gcc-fe-*` | Pure C / C++ Front-End Syntax & Sema Checkers | `c` / `cpp` | `cpfe`, `clang`, GNU `gcc` (`-fsyntax-only`) | `FrontendOnly` | — | Syntax/IL analysis only |

Built-in source file extension mappings:
- **R (`r`):** `.R`, `.r`
- **OCaml (`ocaml`):** `.ml`
- **COBOL (`cobol`):** `.cob`, `.cbl`, `.cobol`
- **C (`c`):** `.c`
- **C++ (`cpp`):** `.cpp`, `.cc`, `.cxx`

To run the dedicated C/C++ `(Frontend × Backend)` multi-backend suite (`suites/edgcpp/bench.toml`) against a local checkout of `edgcpp-compiler-multibackend`:

```sh
cbench verify --config suites/edgcpp/bench.toml --sibling-root /Volumes/external_repos
cbench run    --config suites/edgcpp/bench.toml --sibling-root /Volumes/external_repos --profile release
```

### Two-Tier Resolution (`SiblingWip` $\rightarrow$ `GithubRelease` Binary Cache)

For maintained compilers (`rook`, `rook-jit`, `coblang`, `olang`)—and any custom compiler declaring `[compilers.source]` in `bench.toml`—`cbench` resolves binaries without **ever** cloning or compiling from source:

1. **Tier 1 — Sibling WiP Repository (`../rook`, `../coblang`, `../olang`):** Inspects `Cargo.toml`, `.git/HEAD` (recording untagged vs. tagged provenance), pre-built binaries under `target/[<triple>/]{release,debug}`, and companion runtimes (`libcoblang_rt.*` for `coblang`; `libolang_rt.a` + `stdlib/stdlib.ml` for `olang`).
2. **System `PATH`:** Falls back to `PATH` and OS-specific search directories when permitted by `ResolutionPolicy` (automatically injecting relocated `COB_CONFIG_DIR`, `COB_COPY_DIR`, `COB_LIBRARY_PATH`, and `<prefix>\bin` `PATH` entries for MSYS2 `GnuCOBOL` on Windows).
3. **Tier 2 — GitHub Latest Tagged Binary Release:** Queries `https://api.github.com/repos/SamuelMarks/<repo>/releases/latest` (falling back on HTTP 404 to `/releases?per_page=10` for tagged pre-releases, honoring `GITHUB_TOKEN` / `GH_TOKEN`, and memoizing per-URL metadata within each CLI run), selects the pre-built binary archive matching `PlatformInfo::rust_target_triple`, reuses an already-extracted `<tag>/<slot>/` cache directory (`.cbench-archive.json` + `.cbench-toolchain.json`) across multi-pipeline repositories without re-downloading archives, or verifies SHA-256 (`<asset>.sha256` / `SHA256SUMS.txt`), extracts `bin/`, `lib/`, `include/`, and `share/`, and updates `.cbench-toolchain.json` + `latest-<triple>.json`.

Control resolution via CLI flags (`cbench compilers`, `cbench verify`, `cbench run`) or `[suite]` / `[compilers.source]` in `bench.toml`:
- `--sibling-root <DIR>` / `suite.sibling_root`: Explicit parent directory searched for `rook/`, `coblang/`, `olang/`.
- `--resolution <sibling-first|sibling-only|github-release-only|system-path-only>` / `suite.resolution_policy`: Override tier precedence.
- `--offline` / `suite.network_policy = "offline"`: Restrict Tier 2 strictly to already-cached releases with zero network calls.
- `--cache-refresh <check-latest|use-cached|force-refresh>` / `suite.cache_refresh_policy`: Control whether Tier 2 re-checks `/releases/latest` when online (`check-latest`, default, with cached fallback on transient API errors), reuses cached pointers immediately (`use-cached`), or strictly enforces online refresh (`force-refresh`, also aliased as `--refresh-releases`).
- `--cache-dir <DIR>` / `suite.cache_dir`: Override local toolchain cache directory (also configurable via `CBENCH_CACHE_DIR`).

---

## Supported Platforms & Discovery Paths

`compiler-benchmarks` is continuously built, linted, documented, and tested across five primary target triples, while supporting any additional POSIX/Windows target via fallback descriptors:

| Operating System | Architecture | Rust Target Triple | Fallback Discovery Directories (searched after `PATH`) |
| :--- | :--- | :--- | :--- |
| **Linux** | `x86_64` | `x86_64-unknown-linux-gnu` | `/usr/local/bin`, `/usr/bin`, `/opt/ibm/cobol/1.2.0/bin` (COBOL) |
| **Linux** | `aarch64` | `aarch64-unknown-linux-gnu` | `/usr/local/bin`, `/usr/bin`, `/opt/ibm/cobol/1.2.0/bin` (COBOL) |
| **Windows** | `x86_64` | `x86_64-pc-windows-msvc` | `C:\Program Files\R\bin`, `C:\opam\default\bin`, `C:\GnuCOBOL\bin`, `C:\msys64\ucrt64\bin` |
| **Windows** | `aarch64` | `aarch64-pc-windows-msvc` | `C:\Program Files\R\bin`, `C:\opam\default\bin`, `C:\GnuCOBOL\bin`, `C:\msys64\clangarm64\bin` |
| **macOS** | `aarch64` | `aarch64-apple-darwin` | `/Library/Frameworks/R.framework/Resources/bin` (R), `/opt/homebrew/bin`, `/usr/local/bin` |

On Windows, executable lookups automatically probe `<name>.exe`, `<name>.cmd`, and bare `<name>` (unless an explicit `.exe`/`.cmd`/`.bat` extension is already present), and AOT output binaries automatically receive the `.exe` suffix.

---

## Installation

### Prerequisites

- **Rust Toolchain:** Rust **`1.95` or newer** (Rust Edition 2024).
- **Optional External Backend:** [`hyperfine`](https://github.com/sharkdp/hyperfine) (`1.x` or `2.x+`). When `hyperfine` is absent, `cbench` seamlessly uses its built-in pure-Rust `NativeBackend`.
- **Target Compilers:** Any subset of R, OCaml, COBOL, or custom compilers you wish to benchmark.

### Install the `cbench` CLI

From a local checkout of this repository:

```sh
cargo install --path .
cbench --version
```

Or build the optimized release binary directly into `./target/release/cbench`:

```sh
cargo build --release
```

### Add `compiler_benchmarks` as a Rust Library Dependency

To embed the benchmarking engine in your own Rust crate **without** pulling in CLI (`clap`) dependencies, disable default features:

```toml
[dependencies]
compiler-benchmarks = { path = "../compiler-benchmarks", default-features = false }
```

To also access the programmatic CLI entry points (`compiler_benchmarks::cli::{entry, entry_with_deps}`), keep default features enabled:

```toml
[dependencies]
compiler-benchmarks = { path = "../compiler-benchmarks" }
```

---

## Quickstart: Command-Line Interface (`cbench`)

### 1. Scaffold a Cross-Language Starter Suite

```sh
cbench init ./my-shootout
```

This creates `bench.toml` plus two deterministic cross-language benchmark suites (`fibonacci` and `collatz`) implemented identically in R, OCaml, and ISO free-format COBOL:

```text
my-shootout/
├── bench.toml
└── benchmarks/
    ├── collatz/
    │   ├── expected.txt      # 26143
    │   ├── main.R
    │   ├── main.cob
    │   └── main.ml
    └── fibonacci/
        ├── expected.txt      # 6765
        ├── main.R
        ├── main.cob
        └── main.ml
```

### 2. Inspect Installed & Missing Compilers

```sh
cbench compilers --config ./my-shootout/bench.toml
```

Export the host compiler inventory as JSON or CSV for CI diagnostics:

```sh
cbench compilers --language r,ocaml --format json
```

### 3. Verify Compilation & Output Correctness (Fast Pre-Flight)

Compile every matching test once and validate exit codes and `expected.txt` standard output without running statistical timing loops:

```sh
cbench verify --config ./my-shootout/bench.toml
```

### 4. Run Full Statistical Benchmarks & Export All Formats

```sh
cbench run \
  --config ./my-shootout/bench.toml \
  --profile release \
  --backend auto \
  --warmup 3 \
  --min-runs 10 \
  --export-json ./my-shootout/results.json \
  --export-csv ./my-shootout/results.csv \
  --export-markdown ./my-shootout/results.md
```

Filter to specific languages, compilers, or tests on the fly:

```sh
cbench run \
  --config ./my-shootout/bench.toml \
  --language r,ocaml \
  --compiler gnu-r,gnu-r-bytecode,ocamlopt \
  --test fibonacci \
  --profile max-opt
```

See **[`USAGE.md`](./USAGE.md)** for every CLI flag, `bench.toml` configuration option, custom compiler recipe, and report schema.

---

## Quickstart: Rust Library (`compiler_benchmarks`)

Every domain identifier and numeric configuration parameter uses validated strong types (`CompilerId`, `LanguageId`, `TestName`, `SuiteName`, `RunCount`, `DurationSeconds`), and every fallible operation returns `compiler_benchmarks::Result<T>` backed by a single unified `Error` enum:

```rust,no_run
use std::path::PathBuf;
use compiler_benchmarks::{
    BackendSelection, BenchmarkHarness, BenchmarkSuite, BenchmarkTest, BinaryName,
    CommandArg, CompilerCatalog, CompilerDisplayName, CompilerId, CompilerSpec,
    DurationSeconds, ExitStatusCode, LanguageId, OptimizationProfile, OutputExpectation,
    ProfileConfig, ReportFormat, Result, RunConfig, RunCount, StdoutMatcher, SuiteName,
    TestName, WarmupCount,
};

fn run_custom_shootout() -> Result<String> {
    // 1. Define a custom AOT compiler alongside the built-in R/OCaml/COBOL catalog
    let release_profile = ProfileConfig::new(
        vec![CommandArg::try_new("-O3")?],
        CommandArg::try_new("3")?,
    );
    let custom_r = CompilerSpec::custom_aot(
        CompilerId::try_new("nova-r")?,
        CompilerDisplayName::try_new("Nova R Native Compiler")?,
        LanguageId::r(),
        BinaryName::try_new("./bin/nova-rc")?,
    )
    .with_profile(OptimizationProfile::Release, release_profile);

    let mut catalog = CompilerCatalog::with_builtins();
    catalog.register(custom_r);

    // 2. Assemble a verified cross-language benchmark test
    let expectation = OutputExpectation {
        exit_code: ExitStatusCode::SUCCESS,
        stdout: StdoutMatcher::NormalizedTrimmed("6765".to_string()),
    };
    let fib = BenchmarkTest::new(TestName::try_new("fibonacci")?)
        .with_source(LanguageId::r(), PathBuf::from("benchmarks/fibonacci/main.R"))
        .with_source(LanguageId::ocaml(), PathBuf::from("benchmarks/fibonacci/main.ml"))
        .with_source(LanguageId::cobol(), PathBuf::from("benchmarks/fibonacci/main.cob"))
        .with_expectation(expectation);

    let suite = BenchmarkSuite::new(SuiteName::try_new("compiler-shootout")?)
        .with_test(fib);

    // 3. Configure optimization profile, backend policy, and statistical budget
    let mut config = RunConfig::default()
        .with_profile(OptimizationProfile::Release)
        .with_backend(BackendSelection::Auto);
    config.warmup_runs = WarmupCount::new(3);
    config.min_runs = RunCount::try_new(15)?;
    config.min_time = DurationSeconds::try_new(2.0)?;

    // 4. Execute on the host OS and render GitHub-Flavored Markdown
    let report = BenchmarkHarness::run_on_host(config, catalog, &suite)?;
    report.render(ReportFormat::Markdown)
}
```

---

## Sample Benchmark Output

Running `cbench run` produces a self-contained GitHub-Flavored Markdown report summarizing the host platform, exact probed compiler versions, compile times, artifact sizes, execution times, memory footprint, and uncertainty-propagated speedups:

```markdown
# Benchmark Suite: `compiler-shootout`

- **Platform:** `macos` (`aarch64`)
- **Profile:** `release`
- **Backend Selection:** `auto`

## Compilers

| ID | Name | Language | Origin | Version |
| :--- | :--- | :--- | :--- | :--- |
| `coblang` | Coblang MLIR/LLVM COBOL Compiler (coblang) | `cobol` | `sibling-wip (../coblang, release, untagged)` | `coblang 0.0.1` |
| `gnucobol` | GnuCOBOL (cobc) | `cobol` | `system-path` | `cobc (GnuCOBOL) 3.2.0` |
| `olang` | Olang OCaml 5 MLIR/LLVM Compiler (olang) | `ocaml` | `github-release (SamuelMarks/olang@v0.0.1)` | `olang 0.0.1` |
| `ocamlc` | OCaml Bytecode Compiler (ocamlc) | `ocaml` | `system-path` | `5.2.0` |
| `ocamlopt` | OCaml Native Compiler (ocamlopt) | `ocaml` | `system-path` | `5.2.0` |
| `rook` | Rook Native AOT Compiler (rook build) | `r` | `sibling-wip (../rook, release, untagged)` | `rook 0.1.0-wip+a1b2c3d (untagged, ../rook)` |
| `gnu-r` | GNU R (Rscript) | `r` | `system-path` | `R scripting front-end version 4.4.1` |
| `gnu-r-bytecode` | GNU R Bytecode Compiler (cmpfile) | `r` | `system-path` | `R scripting front-end version 4.4.1` |

## Test: `fibonacci`

| Compiler | Language | Verified | Compile Time | Artifact Size | Exec Time (mean ± σ) | Peak RSS | Rel (Lang) | Rel (Overall) |
| :--- | :--- | :---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `gnucobol` | `cobol` | yes | 84.20 ms ± 2.10 ms | 50.12 KiB | 1.85 ms ± 95.00 µs | 2.40 MiB | 1.00x | 1.28x ± 0.08 |
| `ocamlopt` | `ocaml` | yes | 62.50 ms ± 1.45 ms | 412.00 KiB | 1.45 ms ± 60.00 µs | 3.10 MiB | 1.00x | 1.00x ± 0.06 |
| `ocamlc` | `ocaml` | yes | 24.10 ms ± 810.00 µs | 18.40 KiB | 4.90 ms ± 140.00 µs | 4.25 MiB | 3.38x ± 0.17 | 3.38x ± 0.17 |
| `gnu-r-bytecode` | `r` | yes | 48.30 ms ± 1.90 ms | 1.62 KiB | 41.20 ms ± 1.10 ms | 58.40 MiB | 1.00x | 28.41x ± 1.40 |
| `gnu-r` | `r` | yes | — | — | 46.80 ms ± 1.35 ms | 58.10 MiB | 1.14x ± 0.04 | 32.28x ± 1.62 |
```

---

## Repository Structure

```text
compiler-benchmarks/
├── Cargo.toml                        # Package manifest, feature flags (`cli`), and strict lint policy
├── Cargo.lock                        # Deterministic dependency lockfile
├── README.md                         # Project overview, catalog summary, and quickstarts
├── ARCHITECTURE.md                   # System design, Mermaid diagrams, domain model, and invariants
├── USAGE.md                          # Complete CLI, bench.toml, custom compiler, and Rust API manual
├── .pre-commit-config.yaml           # Offline format, build, Clippy, rustdoc, test & shield hooks
├── bench.toml                        # Root benchmark suite manifest (`compiler-shootout`)
├── benchmarks/                       # Cross-language R, OCaml & COBOL benchmark suite
│   ├── collatz/                      # Collatz stopping-time benchmark (`1..=500`)
│   └── fibonacci/                    # Fibonacci(`20`) benchmark
├── .github/
│   └── workflows/
│       ├── ci.yml                    # 5-platform matrix CI + nightly 100% branch coverage gate
│       └── benchmarks-release.yml    # 5-platform OS+arch benchmark matrix & tag-gated GitHub Releases
├── src/
│   ├── lib.rs                        # Public library facade and crate-level re-exports
│   ├── main.rs                       # Minimal `cbench` binary entry point (`cli` feature)
│   ├── cli.rs                        # Stream- & trait-injected `clap` CLI (`init`, `compilers`, `verify`, `run`, `check-tag`, `aggregate`)
│   ├── error.rs                      # Unified `Error` enum (`derive_more`) and `Result<T>` alias
│   ├── types.rs                      # Validated identifier newtypes, numeric units, and policy enums
│   ├── platform.rs                   # Data-driven `PlatformInfo` (`OsKind`, `ArchKind`) & search paths
│   ├── io.rs                         # `FileSystem` trait, `StdFileSystem`, `InMemoryFileSystem`, `TempWorkspace`
│   ├── process.rs                    # `ProcessRunner` (`wait4`), `SystemProbe` (`which`), and mock doubles
│   ├── model.rs                      # `CompilerSpec`, `ExecutionMode`, templates, `BenchmarkSuite`
│   ├── catalog.rs                    # Built-in R/OCaml/COBOL `CompilerCatalog` & `ExtensionRegistry`
│   ├── config.rs                     # `bench.toml` parser and dual-layout benchmark directory discovery
│   ├── stats.rs                      # `MetricSummary`, quantiles, MAD outliers, and `RelativeComparison`
│   ├── runner.rs                     # Full-lifecycle `BenchmarkHarness` orchestrator and `RunConfig`
│   ├── scaffold.rs                   # Starter suite generator (`cbench init`)
│   ├── toolchain/
│   │   ├── mod.rs                    # Two-tier resolution orchestrator & companion runtime checks
│   │   ├── sibling.rs                # Tier-1 `../rook`, `../coblang`, `../olang` WiP workspace resolver
│   │   ├── github.rs                 # Tier-2 GitHub Release binary downloader & `.cbench-toolchain.json` cache
│   │   ├── http.rs                   # `EnvLookup`, `ReleaseHttpClient` (`curl`), and safe `ArchiveExtractor`
│   │   └── sha256.rs                 # Pure-Rust FIPS 180-4 SHA-256 & `SHA256SUMS.txt` parser
│   ├── backend/
│   │   ├── mod.rs                    # `MeasurementBackend` trait, `TimingConfig`, and `resolve_backend`
│   │   ├── hyperfine.rs              # `HyperfineBackend` supporting `hyperfine` v1 & v2 JSON schemas
│   │   └── native.rs                 # Pure-Rust adaptive `NativeBackend` (`Instant` + `wait4`)
│   └── report/
│       ├── mod.rs                    # `BenchmarkReport` types and human-readable unit formatters
│       ├── json.rs                   # Pretty-printed `schema_version: 1` JSON exporter
│       ├── csv_report.rs             # Tidy base-unit CSV exporter
│       ├── markdown.rs               # GitHub-Flavored Markdown report & inventory renderer
│       ├── release.rs                # Multi-platform release aggregator, pivot tables & `SHA256SUMS.txt`
│       └── shields.rs                # Shields.io badge renderer, `llvm-cov` parser & `README.md` sync
└── tests/
    ├── catalog_and_config_tests.rs   # Catalog probing, version disambiguation, and `bench.toml` discovery tests
    ├── cli_and_harness.rs            # End-to-end `cbench` binary & mock-toolchain integration tests
    ├── doc_coverage_audit.rs         # `syn` AST audit enforcing 100% file/type/fn/arg documentation
    ├── error_tests.rs                # Exhaustive `Display`, `Error::source`, and `From` variant tests
    ├── io_process_model_tests.rs     # Filesystem, process telemetry, template, and expectation tests
    ├── readme_shields_tests.rs       # Coverage percentage, badge upsert, and `llvm-cov` parser tests
    ├── release_aggregation_tests.rs  # Multi-platform pivot tables, `SHA256SUMS.txt`, and root suite parity tests
    ├── runner_and_report_tests.rs    # Lifecycle orchestration and JSON/CSV/Markdown rendering tests
    ├── safety_and_deps_audit.rs      # Dependency & source audit banning `unwrap`, `expect`, and `anyhow`
    ├── stats_and_backend_tests.rs    # Statistical edge cases, `hyperfine` v1/v2, and `NativeBackend` tests
    ├── toolchain_resolution_tests.rs # Sibling WiP, GitHub Release download/SHA-256/cache, and 15-compiler tests
    └── types_and_platform_tests.rs   # Strong-type validation and 5-platform `PlatformInfo` tests
```

---

## Engineering & Quality Standards

`compiler-benchmarks` is built and verified under uncompromising software engineering invariants:

1. **100% Documentation Coverage (AST-Audited):**
   - Enforced simultaneously by `missing_docs = "deny"`, `clippy::missing_docs_in_private_items = "deny"`, `clippy::missing_errors_doc = "deny"`, `clippy::missing_panics_doc = "deny"`, `rustdoc::missing_crate_level_docs = "deny"`, `rustdoc::broken_intra_doc_links = "deny"`, **and** [`tests/doc_coverage_audit.rs`](./tests/doc_coverage_audit.rs), which parses every `.rs` file in `src/` and `tests/` with `syn` to verify file-level `//!` docs, item/field/variant `///` docs, and `# Arguments` sections explicitly documenting every non-`self` parameter by exact name.
2. **100% Function, Line, Region, and Branch Test Coverage:**
   - Every OS side effect (`FileSystem`, `ProcessRunner`, `SystemProbe`) is trait-abstracted with deterministic fault-injecting fakes, and OS/CPU platform logic (`PlatformInfo`) is modeled as runtime data rather than `#[cfg]` blocks so Windows, Linux, and macOS code paths are 100% branch-tested on any host.
3. **Zero `unsafe`, Zero `unwrap`, Zero Panics:**
   - `unsafe_code = "forbid"` crate-wide.
   - `clippy::unwrap_used`, `clippy::expect_used`, `clippy::panic`, `clippy::unwrap_in_result`, `clippy::indexing_slicing`, `clippy::unreachable`, `clippy::todo`, `clippy::unimplemented`, and `clippy::dbg_macro` are all set to `"deny"` across library, binary, and test targets, backed by [`tests/safety_and_deps_audit.rs`](./tests/safety_and_deps_audit.rs).
4. **Single Unified Error Enum (`derive_more`):**
   - Prohibits `anyhow`, `thiserror`, `eyre`, `miette`, and `Box<dyn std::error::Error>`. All errors flow through [`compiler_benchmarks::Error`](./src/error.rs).
5. **Maximum Clippy Pedantry:**
   - `clippy::all`, `clippy::pedantic`, `clippy::nursery`, and `clippy::cargo` are all denied at compile time across both `--all-features` and `--no-default-features`.

---

## Development & Verification Gates

Run the complete local verification suite before committing changes:

```sh
# 1. Check formatting
cargo fmt --all -- --check

# 2. Run strict Clippy lints (both full CLI + library-only builds)
cargo clippy --all-targets --all-features -- -D warnings
cargo clippy --lib --tests --no-default-features -- -D warnings

# 3. Verify 100% Rustdoc & intra-doc links
RUSTDOCFLAGS="-D warnings -D rustdoc::missing_crate_level_docs -D rustdoc::broken_intra_doc_links" \
  cargo doc --no-deps --all-features

# 4. Run unit, integration, AST audit, safety audit, and documentation tests
cargo test --all-features
cargo test --no-default-features

# 5. Enforce 100% function, line, region, and branch coverage (requires cargo-llvm-cov + nightly)
cargo +nightly llvm-cov --branch --all-features \
  --fail-under-functions 100 \
  --fail-under-lines 100 \
  --fail-under-regions 100
```

### Pre-Commit Automation

This repository includes an offline [pre-commit](https://pre-commit.com/) pipeline (`.pre-commit-config.yaml`) that auto-formats Rust code, rechecks formatting, compiles all feature combinations, runs Clippy and `rustdoc`, executes all test suites, and automatically synchronizes the `% doc coverage` and `% test coverage` badges at the top of `README.md`:

```sh
pre-commit install
pre-commit run --all-files
```

---

## License

Licensed under either of:

- **Apache License, Version 2.0** (`Apache-2.0`)
- **MIT License** (`MIT`)

at your option.
