# Usage Guide — `compiler-benchmarks` (`cbench` & `compiler_benchmarks`)

This manual provides complete operational documentation for both the **`cbench`** command-line tool and the **`compiler_benchmarks`** Rust library.

For a high-level overview and quickstart, see **[`README.md`](./README.md)**. For internal design, Mermaid diagrams, and statistical formulas, see **[`ARCHITECTURE.md`](./ARCHITECTURE.md)**.

---

## Table of Contents

1. [Installation & Host Toolchain Setup](#1-installation--host-toolchain-setup)
2. [CLI Reference (`cbench`)](#2-cli-reference-cbench)
   - [`cbench init`](#21-cbench-init--scaffold-a-starter-suite)
   - [`cbench compilers`](#22-cbench-compilers--probe-host-toolchains)
   - [`cbench verify`](#23-cbench-verify--fast-correctness-pre-flight)
   - [`cbench run`](#24-cbench-run--statistical-benchmarking--export)
   - [`cbench check-tag`](#25-cbench-check-tag--validate-automated-release-tags)
   - [`cbench aggregate`](#26-cbench-aggregate--multi-platform-release-tables--sha-256)
3. [Suite Directory Conventions & Auto-Discovery](#3-suite-directory-conventions--auto-discovery)
   - [Test-Centric Layout](#31-convention-a-test-centric-layout-recommended)
   - [Language-Centric Layout](#32-convention-b-language-centric-layout)
   - [Hybrid Discovery & Conflict Rules](#33-hybrid-discovery--conflict-rules)
4. [`bench.toml` Manifest Reference](#4-benchtoml-manifest-reference)
   - [`[suite]` Section](#41-suite-table)
   - [`[[compilers]]` Array](#42-compilers-array-of-tables)
   - [`[tests.<name>]` Table](#43-testsname-tables)
5. [Custom Compilers & New Languages Cookbook](#5-custom-compilers--new-languages-cookbook)
   - [Template Placeholder Reference](#51-command-template-placeholders)
   - [Recipe 1: Ahead-of-Time Native R Compiler](#52-recipe-1-ahead-of-time-native-r-compiler)
   - [Recipe 2: Two-Stage Bytecode + Virtual Machine Compiler](#53-recipe-2-two-stage-bytecode--virtual-machine-compiler)
   - [Recipe 3: Custom Interpreter / JIT with Environment Tuning](#54-recipe-3-custom-interpreter--jit-with-environment-tuning)
   - [Recipe 4: Adding New Languages (`c`, `rust`, etc.)](#55-recipe-4-adding-new-languages-c-rust-etc)
   - [Recipe 5: Overriding Built-in Compiler Specs](#56-recipe-5-overriding-built-in-compiler-specs)
6. [Output Verification & Correctness Contracts](#6-output-verification--correctness-contracts)
7. [Measurement Backends, Profiles & Low-Noise Tuning](#7-measurement-backends-profiles--low-noise-tuning)
8. [Report Formats & Downstream Data Analysis](#8-report-formats--downstream-data-analysis)
   - [Markdown Reports](#81-github-flavored-markdown-reports)
   - [JSON Reports (`schema_version: 1`)](#82-json-reports-schema_version-1)
   - [CSV Reports & Data Science Snippets (R, Python, DuckDB)](#83-csv-reports--data-science-snippets)
9. [Programmatic Rust Library Guide (`compiler_benchmarks`)](#9-programmatic-rust-library-guide-compiler_benchmarks)
   - [Feature Flags & Cargo Setup](#91-feature-flags--cargo-setup)
   - [Loading `bench.toml` & Running on Host](#92-loading-benchtoml--running-on-host)
   - [Pure-Rust Suite & Compiler Construction](#93-pure-rust-suite--compiler-construction-zero-toml)
   - [Deterministic In-Memory Testing with Mock Traits](#94-deterministic-in-memory-testing-with-mock-traits)
   - [Streaming CSV, Unit Formatting & Shield Sync](#95-streaming-csv-unit-formatting--shield-sync)
   - [Structured Error Handling](#96-structured-error-handling)
10. [CI/CD Integration Recipes](#10-cicd-integration-recipes)
11. [Troubleshooting & Error Reference](#11-troubleshooting--error-reference)

---

## 1. Installation & Host Toolchain Setup

### 1.1 Building & Installing `cbench`

Requires **Rust `1.95` or newer** (Edition 2024):

```sh
# Install cbench into ~/.cargo/bin
cargo install --path .

# Verify installation
cbench --version
cbench --help
```

### 1.2 Optional `hyperfine` Installation

When `backend = "auto"` (the default), `cbench` automatically delegates timing loops to [`hyperfine`](https://github.com/sharkdp/hyperfine) (`1.x` or `2.x+`) if installed, and falls back to its built-in pure-Rust `NativeBackend` otherwise. Installing `hyperfine >= 2.0` additionally unlocks hardware PMU counters (`cpu_cycles`, `instructions`) on supported OS kernels:

```sh
# macOS (Homebrew)
brew install hyperfine

# Ubuntu / Debian / Any platform with Cargo
cargo install hyperfine

# Windows (winget)
winget install sharkdp.hyperfine
```

### 1.3 Installing Built-in Target Toolchains (R, OCaml, COBOL)

You only need to install the compilers relevant to your benchmarks; missing compilers are cleanly skipped during `cbench run` and reported as `missing` in `cbench compilers`.

- **macOS (`aarch64`):**
  ```sh
  brew install r ocaml gnu-cobol
  ```
- **Ubuntu / Debian (`x86_64` & `aarch64`):**
  ```sh
  sudo apt-get update && sudo apt-get install -y r-base-core ocaml-nox gnucobol
  ```
- **Windows (`x86_64` & `aarch64`):**
  `cbench` searches `PATH` first, then automatically probes standard Windows installation paths:
  - R: `C:\Program Files\R\bin`
  - OCaml: `C:\opam\default\bin`
  - GnuCOBOL: `C:\GnuCOBOL\bin`
  - MSYS2: `C:\msys64\ucrt64\bin` (`x86_64`) and `C:\msys64\clangarm64\bin` (`aarch64`)

---

## 2. CLI Reference (`cbench`)

**Exit Status Codes:**
- `0` (`ExitCode::SUCCESS`): Command completed cleanly, or `--help` / `--version` was requested.
- `1` (`ExitCode::FAILURE`): Invalid CLI arguments, configuration error, missing matching compilers/tests, compilation failure, output verification mismatch, or runtime execution error (diagnostic printed to `stderr` prefixed with `error: `).

---

### 2.1 `cbench init` — Scaffold a Starter Suite

Creates a starter `bench.toml` manifest and two deterministic cross-language benchmarks (`fibonacci` and `collatz`) in R, OCaml, and ISO free-format COBOL.

```text
Usage: cbench init [OPTIONS] [DIR]
```

| Argument / Flag | Default | Description |
| :--- | :--- | :--- |
| `[DIR]` | `.` | Target directory where `bench.toml` and `benchmarks/` will be generated. |
| `--force` | `false` | Allow overwriting an existing `bench.toml` or `benchmarks/` directory (`OverwritePolicy::AllowOverwrite`). Without `--force`, existing targets abort safely with `Error::ScaffoldTargetExists`. |

**Examples:**

```sh
# Initialize in a new directory
cbench init ./benchmarks-workspace

# Re-initialize an existing directory in place
cbench init ./benchmarks-workspace --force
```

---

### 2.2 `cbench compilers` — Probe Host Toolchains

Discovers installed and missing compilers across `PATH` and platform-specific fallback directories, verifying `--version` banners and VM runtimes.

```text
Usage: cbench compilers [OPTIONS]
```

| Flag | Short | Default | Description |
| :--- | :---: | :--- | :--- |
| `--config <FILE>` | `-c` | *(none)* | Optional `bench.toml` path; registers any `[[compilers]]` entries declared in the manifest before probing. |
| `--language <LIST>` | `-l` | *(all)* | Comma-separated language filter (e.g., `r`, `r,ocaml`, `cobol`). |
| `--format <FORMAT>` | `-f` | `markdown` | Output format: `markdown` (or `md`), `json`, or `csv`. |
| `--sibling-root <DIR>` | — | `..` | Parent directory searched for local WiP repositories (`../rook`, `../coblang`, `../olang`). |
| `--resolution <POLICY>` | — | `sibling-first` | Resolution strategy: `sibling-first`, `sibling-only`, `github-release-only`, or `system-path-only`. |
| `--offline` | — | `false` | Disable network access; use only local WiP, `PATH`, or already-cached GitHub Releases. |
| `--cache-refresh <POLICY>` | — | `check-latest` | Tier-2 cache refresh policy: `check-latest` (re-check `/releases/latest` with cached fallback on transient API errors), `use-cached`, or `force-refresh`. |
| `--refresh-releases` | — | `false` | Shorthand for `--cache-refresh force-refresh` (strictly re-query GitHub `/releases/latest`). |
| `--cache-dir <DIR>` | — | *(OS cache)* | Override directory storing cached GitHub Release binary toolchains. |

**Examples:**

```sh
# Show Markdown table of all 15 built-in R, OCaml, and COBOL compilers
cbench compilers

# Include custom [[compilers]] from bench.toml and filter to R compilers as JSON
cbench compilers --config bench.toml --language r --format json

# Export compiler inventory as CSV
cbench compilers --format csv > inventory.csv
```

---

### 2.3 `cbench verify` — Fast Correctness Pre-Flight

Compiles every matching `(test, compiler)` pair once in an isolated workspace and validates program exit status and `stdout` against expectations **without** running warmup or timed measurement loops. Ideal for rapid local development and pull-request CI gates.

```text
Usage: cbench verify [OPTIONS]
```

| Flag | Short | Default | Description |
| :--- | :---: | :--- | :--- |
| `--config <FILE>` | `-c` | `bench.toml` | Path to the suite manifest file. |
| `--profile <PROFILE>` | `-p` | *(from `bench.toml`)* | Optimization profile override: `default`, `debug`, `release`, or `max-opt`. |
| `--language <LIST>` | `-l` | *(all)* | Comma-separated language allow-list (e.g., `r,cobol`). |
| `--compiler <LIST>` | — | *(all)* | Comma-separated compiler ID allow-list (e.g., `ocamlopt,gnucobol`). |
| `--test <LIST>` | `-t` | *(all)* | Comma-separated benchmark test allow-list (e.g., `fibonacci,collatz`). |
| `--sibling-root <DIR>` | — | *(from `bench.toml` / `..`)* | Override parent directory searched for `../rook`, `../coblang`, `../olang`. |
| `--resolution <POLICY>` | — | *(from `bench.toml`)* | Override resolution strategy (`sibling-first`, `sibling-only`, `github-release-only`, `system-path-only`). |
| `--offline` | — | `false` | Disable GitHub network requests on Tier-2 cache misses. |
| `--cache-refresh <POLICY>` | — | *(from `bench.toml` / `check-latest`)* | Override Tier-2 cache refresh policy (`check-latest`, `use-cached`, `force-refresh`). |
| `--refresh-releases` | — | `false` | Shorthand for `--cache-refresh force-refresh`. |
| `--cache-dir <DIR>` | — | *(from `bench.toml` / OS cache)* | Override directory storing cached GitHub Release toolchains. |

**Examples:**

```sh
# Verify all discovered tests and installed compilers using bench.toml's profile
cbench verify

# Verify only debug builds for a custom compiler on one test
cbench verify --profile debug --compiler nova-r --test fibonacci
```

---

### 2.4 `cbench run` — Statistical Benchmarking & Export

Runs the full four-phase benchmark pipeline (Compilation & Preflight $\rightarrow$ Artifact Byte Size $\rightarrow$ Output Verification $\rightarrow$ Statistical Execution Timing & Relative Ranking) and renders structured reports.

```text
Usage: cbench run [OPTIONS]
```

| Flag | Short | Default | Description |
| :--- | :---: | :--- | :--- |
| `--config <FILE>` | `-c` | `bench.toml` | Path to `bench.toml`. |
| `--profile <PROFILE>` | `-p` | *(from `bench.toml`)* | Optimization profile override (`default`, `debug`, `release`, `max-opt`). |
| `--backend <BACKEND>` | `-b` | *(from `bench.toml`)* | Measurement backend override (`auto`, `hyperfine`, `native`). |
| `--warmup <N>` | `-w` | *(from `bench.toml`)* | Unmeasured warmup iteration count (`0` disables warmup). |
| `--min-runs <N>` | `-m` | *(from `bench.toml`)* | Minimum timed runs per measured command ($\ge 1$). |
| `--max-runs <N>` | `-M` | *(from `bench.toml`)* | Optional upper cap on timed runs ($\ge$ `--min-runs`). |
| `--min-time <SECS>` | — | *(from `bench.toml`)* | Minimum cumulative wall-time budget in seconds for adaptive runs ($\ge 0.0$). |
| `--skip-verify` | — | `false` | Skip pre-benchmark output correctness verification (`VerificationPolicy::SkipVerification`). |
| `--language <LIST>` | `-l` | *(all)* | Comma-separated language filter (`r,ocaml,cobol,...`). |
| `--compiler <LIST>` | — | *(all)* | Comma-separated compiler ID filter (`gnu-r,ocamlopt,...`). |
| `--test <LIST>` | `-t` | *(all)* | Comma-separated test name filter (`fibonacci,collatz,...`). |
| `--format <FORMAT>` | `-f` | `markdown` | Primary output format (`markdown`/`md`, `json`, `csv`). |
| `--output <FILE>` | `-o` | *(stdout)* | Write the primary `--format` report to `<FILE>` instead of `stdout` (creating parent directories automatically). |
| `--export-json <FILE>` | — | *(none)* | Simultaneously write a JSON report sidecar to `<FILE>`. |
| `--export-csv <FILE>` | — | *(none)* | Simultaneously write a CSV report sidecar to `<FILE>`. |
| `--export-markdown <FILE>` | — | *(none)* | Simultaneously write a Markdown report sidecar to `<FILE>`. |
| `--sibling-root <DIR>` | — | *(from `bench.toml` / `..`)* | Override parent directory searched for `../rook`, `../coblang`, `../olang`. |
| `--resolution <POLICY>` | — | *(from `bench.toml`)* | Override resolution strategy (`sibling-first`, `sibling-only`, `github-release-only`, `system-path-only`). |
| `--offline` | — | `false` | Disable GitHub network requests on Tier-2 cache misses. |
| `--cache-refresh <POLICY>` | — | *(from `bench.toml` / `check-latest`)* | Override Tier-2 cache refresh policy (`check-latest`, `use-cached`, `force-refresh`). |
| `--refresh-releases` | — | `false` | Shorthand for `--cache-refresh force-refresh`. |
| `--cache-dir <DIR>` | — | *(from `bench.toml` / OS cache)* | Override directory storing cached GitHub Release toolchains. |

> **Tip — Primary Output vs. Sidecar Exports:**
> Omitting `--output` prints the primary `--format` report (default `markdown`) directly to your terminal (`stdout`) while `--export-json`, `--export-csv`, and `--export-markdown` simultaneously persist machine-readable artifacts to disk from the exact same benchmark run.

**Examples:**

```sh
# Print Markdown table to terminal AND save JSON + CSV + Markdown to ./reports/
cbench run \
  --profile max-opt \
  --export-json reports/latest.json \
  --export-csv reports/latest.csv \
  --export-markdown reports/latest.md

# Force pure-Rust NativeBackend with 5 warmups, 20..50 runs, and a 5-second budget
cbench run \
  --backend native \
  --warmup 5 \
  --min-runs 20 \
  --max-runs 50 \
  --min-time 5.0

# Write only JSON to a file (suppressing stdout report output)
cbench run --format json --output artifacts/bench.json
```

---

### 2.5 `cbench check-tag` — Validate Automated Release Tags

Validates whether a Git tag or `refs/tags/<tag>` reference satisfies the automated GitHub Release policy:
- **`v*`**: lowercase `v` followed by a non-empty version slug (e.g., `v0.1.0`, `v1.2.0-rc.1`), or
- **`YYYY-MM-DD[_<number>]`**: valid Gregorian calendar date (leap-year aware) optionally suffixed with `_` and a non-negative integer sequence (e.g., `2026-10-10`, `2026-10-10_0`, `2026-10-10_1`).

```text
Usage: cbench check-tag [OPTIONS] <TAG>
```

| Argument / Flag | Default | Description |
| :--- | :--- | :--- |
| `<TAG>` | *(required)* | Candidate Git tag or `refs/tags/<tag>` reference. |
| `--format <FORMAT>` / `-f` | `markdown` | Output format (`markdown`, `json`, or `csv`). |

---

### 2.6 `cbench aggregate` — Multi-Platform Release Tables & SHA-256

Merges per-runner `benchmarks-<os>-<arch>.json` and optional `compilers-<os>-<arch>.json` artifacts into unified cross-platform `JSON`, tidy `CSV`, `SHA256SUMS.txt`, and wide comparative GitHub-Flavored Markdown tables for GitHub Releases.

```text
Usage: cbench aggregate [OPTIONS]
```

| Flag | Short | Default | Description |
| :--- | :---: | :--- | :--- |
| `--input-dir <DIR>` | — | *(none)* | Directory scanned for `benchmarks-*.json` (excluding `benchmarks-all-platforms.json`) and `compilers-*.json`. |
| `--report <FILE>` | — | `[]` | Explicit per-platform `BenchmarkReport` JSON file(s) (repeatable). |
| `--inventory <FILE>` | — | `[]` | Explicit per-platform `cbench compilers --format json` file(s) (repeatable). |
| `--tag <TAG>` | — | *(none)* | Optional release tag validated against `v*` or `YYYY-MM-DD[_<number>]`. |
| `--assets-dir <DIR>` | — | *(none)* | Directory of release files hashed to populate `SHA256SUMS.txt` and the Markdown asset checksum table. |
| `--format <FORMAT>` | `-f` | `markdown` | Primary output format (`markdown`/`md`, `json`, `csv`). |
| `--output <FILE>` | `-o` | *(stdout)* | Write primary formatted output (e.g., `RELEASE_NOTES.md`) to `<FILE>`. |
| `--export-json <FILE>` | — | *(none)* | Write combined `benchmarks-all-platforms.json` sidecar. |
| `--export-csv <FILE>` | — | *(none)* | Write combined 31-column `benchmarks-all-platforms.csv` sidecar. |
| `--export-markdown <FILE>` | — | *(none)* | Write combined `benchmarks-all-platforms.md` sidecar prior to `--assets-dir` hashing. |
| `--export-sha256 <FILE>` | — | *(none)* | Write GNU `sha256sum`-compatible `SHA256SUMS.txt` (requires `--assets-dir`). |

---

## 3. Suite Directory Conventions & Auto-Discovery

`cbench` automatically discovers benchmark tests inside `[suite].benchmarks_dir` (default `"benchmarks"`, resolved relative to `bench.toml`). Two directory conventions are supported out of the box—and can even coexist in the same directory tree.

### 3.1 Convention A: Test-Centric Layout (Recommended)

Each subdirectory under `benchmarks/` whose name is **not** a registered language identifier defines a single cross-language `BenchmarkTest`:

```text
benchmarks/
├── fibonacci/
│   ├── main.R            # R implementation (.R or .r)
│   ├── main.ml           # OCaml implementation (.ml)
│   ├── main.cob          # COBOL implementation (.cob, .cbl, or .cobol)
│   ├── input.txt         # Optional: automatically piped to child stdin
│   └── expected.txt      # Optional: sets NormalizedTrimmed stdout + exit code 0
└── spectral_norm/
    ├── spectral.R
    ├── spectral.ml
    └── expected.txt
```

- **Source Filenames:** Any non-hidden file with a registered language extension (e.g., `main.R`, `fib.R`, `program.cob`) is mapped to its corresponding `LanguageId`.
- **`expected.txt`:** Automatically configures `OutputExpectation { exit_code: ExitStatusCode(0), stdout: StdoutMatcher::NormalizedTrimmed(...) }`.
- **`input.txt`:** Automatically configures `BenchmarkTest::stdin_file`.

### 3.2 Convention B: Language-Centric Layout

Each subdirectory under `benchmarks/` whose name **matches** a registered `LanguageId` (`r`, `ocaml`, `cobol`, or any language added in `[suite.language_extensions]`) groups files by their filename stem (`<test_name>.<ext>`):

```text
benchmarks/
├── r/
│   ├── fibonacci.R       # Merged into test "fibonacci" (language "r")
│   └── sieve.R           # Merged into test "sieve" (language "r")
├── ocaml/
│   ├── fibonacci.ml      # Merged into test "fibonacci" (language "ocaml")
│   └── sieve.ml          # Merged into test "sieve" (language "ocaml")
└── cobol/
    ├── fibonacci.cob     # Merged into test "fibonacci" (language "cobol")
    └── sieve.cbl         # Merged into test "sieve" (language "cobol")
```

When using the language-centric layout, attach expected outputs, runtime arguments, or `stdin` files via `[tests.<name>]` in `bench.toml`.

### 3.3 Hybrid Discovery & Conflict Rules

- **Hidden Entries Ignored:** Any file or directory starting with `.` (such as `.DS_Store` or `.gitkeep`) is ignored during directory traversal.
- **Duplicate Source Protection:** Each `(test_name, language)` pair may have at most one discovered source file. Placing both `a.R` and `b.R` in `benchmarks/fibonacci/` fails fast with `Error::SuiteDiscovery` rather than silently picking one. Explicit `[tests.<name>.sources]` entries in `bench.toml` intentionally override discovered paths when needed.

---

## 4. `bench.toml` Manifest Reference

Below is a complete annotated `bench.toml` demonstrating every supported section and key:

```toml
# ============================================================================
# 1. Suite-Wide Defaults & Extension Mappings
# ============================================================================
[suite]
name = "compiler-shootout"
benchmarks_dir = "benchmarks"
profile = "release"                 # "default" | "debug" | "release" | "max-opt"
backend = "auto"                    # "auto" | "hyperfine" | "native"
warmup_runs = 3                     # >= 0
min_runs = 10                       # >= 1
max_runs = 100                      # Optional (>= min_runs)
min_time_seconds = 3.0              # >= 0.0
verification = "verify-output"      # "verify-output" | "skip-verification"

[suite.language_extensions]
c = "c"                             # Maps *.c -> LanguageId("c")

# ============================================================================
# 2. Custom Compiler Definitions (Optional — merges onto 35 built-ins)
# ============================================================================
[[compilers]]
id = "nova-r"
name = "Nova R Native Compiler"
language = "r"
binaries = ["./target/release/nova-rc", "nova-rc"]
version_args = ["--version"]
version_match = "Nova R"            # Optional case-insensitive banner substring
version_exclude = "clang"           # Optional forbidden banner substring
phase_timing_flag = "--timing"      # Optional preflight flag emitting FE/BE CPU split
taxonomy = { frontend = "custom", backend_family = "custom", optimizer_family = "custom" }

[compilers.mode]
kind = "ahead_of_time"              # "ahead_of_time" | "transpiled_ahead_of_time" | "bytecode_vm" | "direct_interpret" | "frontend_only"
compile_template = ["{profile_flags}", "{input}", "-o", "{output}"]
object_compile_template = ["{profile_flags}", "-c", "{input}", "-o", "{output}"]
run_template = ["{program_args}"]

[compilers.profiles.debug]
flags = ["-g", "-O0"]
opt_level_token = "0"

[compilers.profiles.release]
flags = ["-O2"]
opt_level_token = "2"
env = { NOVA_GC_THREADS = "1" }

[compilers.profiles.max-opt]
flags = ["-O3", "-flto"]
opt_level_token = "3"

# ============================================================================
# 3. Per-Test Overrides & Explicit Definitions (Optional)
# ============================================================================
[tests.fibonacci]
kind = "executable"                 # "executable" | "object_compile_only" | "frontend_syntax_only"
args = ["20"]
expected_exit_code = 0
expected_stdout = "6765"
skip_compilers = []                 # Optional compiler IDs excluded on this specific test

[tests.stream_sum]
stdin_file = "fixtures/numbers.txt"
expectation = { exit_code = 0, stdout = { mode = "exact", value = "500500\n" } }

[tests.stream_sum.sources]
c = "extra_sources/stream_sum.c"

[tests.stream_sum.language_expectations.r]
exit_code = 0
stdout = { mode = "contains", value = "500500" }
```

### 4.1 `[suite]` Table

| Key | Type | Default | Allowed Values / Notes |
| :--- | :--- | :--- | :--- |
| `name` | `SuiteName` (`String`) | `"compiler-benchmarks"` | Non-empty trimmed suite title. |
| `benchmarks_dir` | `PathBuf` | `"benchmarks"` | Relative paths resolve against `bench.toml`'s parent directory. Missing directories simply yield zero auto-discovered tests. |
| `profile` | `OptimizationProfile` | `"release"` | `"default"`, `"debug"`, `"release"`, `"max-opt"` (also accepts `"max_opt"`, `"maxopt"`). |
| `backend` | `BackendSelection` | `"auto"` | `"auto"`, `"hyperfine"`, `"native"`. |
| `warmup_runs` | `WarmupCount` (`u32`) | `3` | Number of untimed warmup iterations. |
| `min_runs` | `RunCount` (`u32`) | `10` | Must be $\ge 1$. |
| `max_runs` | `Option<RunCount>` | *(none)* | Optional upper iteration cap; must satisfy `max_runs >= min_runs`. |
| `min_time_seconds` | `DurationSeconds` (`f64`) | `3.0` | Finite non-negative adaptive wall-clock target in seconds. |
| `verification` | `VerificationPolicy` | `"verify-output"` | `"verify-output"` or `"skip-verification"`. |
| `sibling_root` | `Option<PathBuf>` | `None` (`..`) | Parent directory searched for `../rook`, `../coblang`, `../olang` local WiP builds. |
| `cache_dir` | `Option<PathBuf>` | `None` | Custom cache root for downloaded GitHub Release binary archives. |
| `resolution_policy` | `Option<ResolutionPolicy>` | `"sibling-first"` | `"sibling-first"`, `"sibling-only"`, `"github-release-only"`, or `"system-path-only"`. |
| `network_policy` | `Option<NetworkPolicy>` | `"allow-network"` | `"allow-network"` or `"offline"`. |
| `cache_refresh_policy` | `Option<CacheRefreshPolicy>` | `"check-latest"` | `"check-latest"`, `"use-cached"`, or `"force-refresh"`. |
| `checksum_policy` | `Option<ChecksumPolicy>` | `"verify-when-published"` | `"verify-when-published"`, `"require-sha256"`, or `"skip-checksum"`. |
| `language_extensions` | `Map<String, LanguageId>` | `{}` | Registers custom extensions (leading `.` optional, case-insensitive). |

### 4.2 `[[compilers]]` Array of Tables

| Key | Type | Required? | Description |
| :--- | :--- | :---: | :--- |
| `id` | `CompilerId` | Yes | Unique slug (`[a-z0-9._+-]+`). Matching a built-in ID replaces that built-in spec. |
| `name` | `CompilerDisplayName` | Yes | Human-readable compiler title displayed in reports. |
| `language` | `LanguageId` | Yes | Lowercase language slug (`"r"`, `"ocaml"`, `"cobol"`, `"c"`, etc.). |
| `binaries` | `Vec<BinaryName>` | Yes | Ordered candidate executable names or relative/absolute paths. |
| `version_args` | `Vec<CommandArg>` | Yes | Flags passed during version probing (e.g., `["--version"]` or `["-V"]`). |
| `version_match` | `Option<String>` | No | Case-insensitive substring required in version output. |
| `version_strategy` | `VersionProbeStrategy` | No | `"cli_banner"` (default) or `"cli_banner_or_provenance"`. |
| `source` | `Option<MaintainedSourceSpec>` | No | `{ sibling_dir = "rook", github_repo = "SamuelMarks/rook", companion_layout = "standalone_binary" }` (`build_from_source = true` is forbidden). |
| `mode` | `ExecutionMode` | Yes | Tagged by `kind`: `"ahead_of_time"`, `"bytecode_vm"`, or `"direct_interpret"`. |
| `profiles.<name>` | `ProfileConfig` | No | Per-profile `flags` (`Vec<CommandArg>`), `env` (`Map<EnvVarName, EnvVarValue>`), and `opt_level_token` (`CommandArg`, default `"0"`). |

### 4.3 `[tests.<name>]` Tables

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `args` | `Vec<CommandArg>` | `[]` | Runtime arguments spliced at `"{program_args}"`. |
| `stdin_file` | `Option<PathBuf>` | `None` | File redirected to child `stdin` (overrides discovered `input.txt`). |
| `expected_exit_code` | `Option<i32>` | `Some(0)` | Shorthand exit code override when `expectation` is omitted. |
| `expected_stdout` | `Option<String>` | `None` | Shorthand setting `StdoutMatcher::NormalizedTrimmed(value)`. |
| `expectation` | `Option<OutputExpectation>` | `None` | Full expectation object (`{ exit_code = 0, stdout = { mode = "...", value = "..." } }`). Takes precedence over `expected_exit_code` / `expected_stdout`. |
| `sources` | `Map<LanguageId, PathBuf>` | `{}` | Explicit per-language source files (resolved relative to `bench.toml`). |
| `language_expectations` | `Map<LanguageId, OutputExpectation>` | `{}` | Language-specific output expectations overriding the shared `expectation`. |

---

## 5. Custom Compilers & New Languages Cookbook

### 5.1 Command Template Placeholders

All `compile_template`, `run_template`, and `runtime_template` arrays are expanded **without a shell**:

| Placeholder | Placement | Expansion Behavior |
| :--- | :--- | :--- |
| `"{profile_flags}"` | Standalone array element | Splices 0..$N$ discrete flags from the active `ProfileConfig` (plus `RunConfig::extra_compile_flags` during compilation). |
| `"{program_args}"` | Standalone array element | Splices 0..$M$ discrete benchmark runtime arguments (`[tests.<name>].args`). |
| `"{input}"` | Standalone or inline | Source file path formatted with portable forward slashes (`/`). |
| `"{output}"` | Standalone or inline | Compiled artifact path inside the isolated `TempWorkspace` (`/` slashes). Valid only in `AheadOfTime` and `BytecodeVm` modes. |
| `"{opt_level}"` | Standalone or inline | Scalar `opt_level_token` from the active `ProfileConfig` (defaults to `"0"`). |
| `"{{"` / `"}}"` | Inline | Escapes literal `{` and `}` characters. |

---

### 5.2 Recipe 1: Ahead-of-Time Native R Compiler

Compare your own native R compiler directly against `gnu-r`, `gnu-r-bytecode`, and `fastr` on the exact same `.R` source files:

```toml
[[compilers]]
id = "warp-r"
name = "WarpR LLVM Compiler"
language = "r"
binaries = ["./build/bin/warp-rc"]
version_args = ["--version"]
mode = { kind = "ahead_of_time", compile_template = ["{profile_flags}", "{input}", "-o", "{output}"], run_template = ["{program_args}"] }

[compilers.profiles.debug]
flags = ["-O0", "-g"]
opt_level_token = "0"

[compilers.profiles.release]
flags = ["-O2"]
opt_level_token = "2"

[compilers.profiles.max-opt]
flags = ["-O3", "--fast-math"]
opt_level_token = "3"
```

---

### 5.3 Recipe 2: Two-Stage Bytecode + Virtual Machine Compiler

When your compiler emits a bytecode file (`.rbyte`, `.bc`, `.wasm`, etc.) executed by a separate VM binary, use `kind = "bytecode_vm"` so `cbench` measures **compile time**, **bytecode artifact size**, and **VM execution time** separately:

```toml
[[compilers]]
id = "pulse-r-vm"
name = "PulseR Bytecode Compiler + VM"
language = "r"
binaries = ["./bin/pulse-compile"]
version_args = ["--version"]

[compilers.mode]
kind = "bytecode_vm"
compile_template = ["{profile_flags}", "--emit-bc", "{output}", "{input}"]
runtime_binaries = ["./bin/pulse-vm"]
runtime_template = ["run", "{output}", "--", "{program_args}"]
artifact_extension = "pbc"

[compilers.profiles.release]
flags = ["--opt-bytecode=2"]
opt_level_token = "2"
```

---

### 5.4 Recipe 3: Custom Interpreter / JIT with Environment Tuning

```toml
[[compilers]]
id = "experimental-r-jit"
name = "Experimental R Tracing JIT"
language = "r"
binaries = ["/opt/exp-r/bin/Rscript"]
version_args = ["--version"]
version_match = "Experimental R"
mode = { kind = "direct_interpret", run_template = ["--vanilla", "{profile_flags}", "{input}", "{program_args}"] }

[compilers.profiles.debug]
env = { EXP_R_TRACE_JIT = "0" }

[compilers.profiles.release]
flags = ["--jit-threshold=50"]
env = { EXP_R_TRACE_JIT = "1" }
```

---

### 5.5 Recipe 4: Adding New Languages (`c`, `rust`, etc.)

Register custom file extensions in `[suite.language_extensions]` and add `[[compilers]]` targeting that language ID. Any `.c` or `.rs` files placed inside `benchmarks/<test>/` will be auto-discovered alongside `.R`, `.ml`, and `.cob` sources:

```toml
[suite]
name = "five-language-shootout"

[suite.language_extensions]
c = "c"
rs = "rust"

[[compilers]]
id = "clang"
name = "LLVM Clang"
language = "c"
binaries = ["clang"]
version_args = ["--version"]
mode = { kind = "ahead_of_time", compile_template = ["{profile_flags}", "{input}", "-o", "{output}"], run_template = ["{program_args}"] }

[compilers.profiles.release]
flags = ["-O2"]
[compilers.profiles.max-opt]
flags = ["-O3", "-march=native"]

[[compilers]]
id = "rustc"
name = "Rust Compiler (rustc)"
language = "rust"
binaries = ["rustc"]
version_args = ["--version"]
mode = { kind = "ahead_of_time", compile_template = ["{profile_flags}", "{input}", "-o", "{output}"], run_template = ["{program_args}"] }

[compilers.profiles.release]
flags = ["-C", "opt-level=2"]
[compilers.profiles.max-opt]
flags = ["-C", "opt-level=3", "-C", "lto=fat"]
```

---

### 5.6 Recipe 5: Overriding Built-in Compiler Specs

Because `CompilerCatalog::register` keys specifications by `CompilerId`, declaring a `[[compilers]]` entry with an existing built-in ID (such as `gnucobol` or `ocamlopt`) cleanly replaces the built-in specification—useful when pinning a custom-built compiler path or testing non-standard flags:

```toml
[[compilers]]
id = "ocamlopt"
name = "OCaml 5.3 Flambda2 Custom Build"
language = "ocaml"
binaries = ["/opt/ocaml-flambda2/bin/ocamlopt.opt"]
version_args = ["-version"]
mode = { kind = "ahead_of_time", compile_template = ["{profile_flags}", "{input}", "-o", "{output}"], run_template = ["{program_args}"] }

[compilers.profiles.max-opt]
flags = ["-O3", "-flambda2-inline-max-depth", "4"]
opt_level_token = "3"
```

---

## 6. Output Verification & Correctness Contracts

Before running timed benchmarks, `cbench` executes each compiled program or interpreter once and verifies its output (unless `--skip-verify` or `verification = "skip-verification"` is set). Line endings in both actual and expected text are normalized (`\r\n` $\rightarrow$ `\n`) so suites behave identically on Windows, Linux, and macOS.

### Supported `StdoutMatcher` Modes

1. **`any`** *(default when no `expected.txt` or `expected_stdout` is present)*:
   ```toml
   expectation = { exit_code = 0, stdout = { mode = "any" } }
   ```
2. **`normalized_trimmed`** *(used automatically by `expected.txt` and `expected_stdout`)*:
   Trims leading and trailing whitespace after CRLF normalization—ideal when COBOL `DISPLAY` or R `cat` trailing newlines vary slightly:
   ```toml
   expectation = { exit_code = 0, stdout = { mode = "normalized_trimmed", value = "6765" } }
   ```
3. **`exact`**:
   Requires byte-for-byte equality after `\r\n` $\rightarrow$ `\n` normalization (preserving leading/trailing newlines and spaces):
   ```toml
   expectation = { exit_code = 0, stdout = { mode = "exact", value = "Result: 42\n" } }
   ```
4. **`contains`**:
   Verifies that normalized `stdout` contains a required substring:
   ```toml
   expectation = { exit_code = 0, stdout = { mode = "contains", value = "CHECKSUM OK" } }
   ```

---

## 7. Measurement Backends, Profiles & Low-Noise Tuning

### 7.1 Backend Capabilities Matrix

| Telemetry Dimension | `HyperfineBackend` (`hyperfine 2.x+`) | `HyperfineBackend` (`hyperfine 1.x`) | `NativeBackend` (`Instant` + `wait4`) |
| :--- | :---: | :---: | :---: |
| Wall-clock time (`mean`, `stddev`, `median`, `min`, `max`, `iqr`, `outlier_count`) | Yes | Yes | Yes |
| User & System CPU time (`user_time_s`, `system_time_s`, `cpu_time_s`) | Yes | Mean (`count = 1`) | Yes (per-run distribution) |
| Peak Resident Memory (`peak_rss_bytes`) | Yes | — | Yes (per-run distribution) |
| Hardware PMU Counters (`cpu_cycles`, `instructions`) | Yes (OS/CPU permitting) | — | — |
| External Binary Required? | `hyperfine >= 2.0` | `hyperfine 1.x` | None (pure Rust) |

### 7.2 Built-in Optimization Profile Matrix

| Compiler ID | `debug` | `default` | `release` *(default)* | `max-opt` |
| :--- | :--- | :--- | :--- | :--- |
| `gnu-r` | `R_ENABLE_JIT=0` | `R_ENABLE_JIT=2` | `R_ENABLE_JIT=3` | `R_ENABLE_JIT=3` |
| `gnu-r-bytecode` | `optimize=0`, `R_ENABLE_JIT=0` | `optimize=2`, `R_ENABLE_JIT=2` | `optimize=3`, `R_ENABLE_JIT=3` | `optimize=3`, `R_ENABLE_JIT=3` |
| `fastr` | *(none)* | *(none)* | `--jvm` | `--jvm` |
| `pqr` | *(none)* | *(none)* | *(none)* | *(none)* |
| `renjin` | *(none)* | *(none)* | *(none)* | *(none)* |
| `ocamlopt` | `-g` | *(none)* | `-O2` | `-O3` |
| `ocamlc` | `-g` | *(none)* | *(none)* | `-compact` |
| `gnucobol` | `-x -g -debug` | `-x` | `-x -O2` | `-x -O3` |
| `gcobol` | `-g -O0` | *(none)* | `-O2` | `-O3` |
| `ibm-cobol` | `-g` | *(none)* | `-O2` | `-O3` |
| `microfocus-cobol` | `-x -g` | `-x` | `-x -C OPT(2)` | `-x -C OPT(4)` |

### 7.3 Best Practices for Low-Variance Benchmarks
1. **Warmup Iterations (`--warmup 3..5`):** Warms OS filesystem page caches, dynamic linker caches, and CPU branch predictors before recording timed samples.
2. **Minimum Run Count & Time Budget (`--min-runs 15 --min-time 3.0`):** Fast native binaries (< 2 ms) benefit from higher `--min-runs` (`30..100`) to amortize OS process-creation jitter, while slower JVM/R workloads can cap runtime with `--max-runs 20`.
3. **Inspect `outlier_count` in JSON Reports:** Every `MetricSummary` inside `--export-json` reports `iqr` and MAD `outlier_count` (Modified Z-score $> 3.5$). Elevated outlier counts indicate background CPU contention, thermal throttling, or frequency scaling on the host machine.

---

## 8. Report Formats & Downstream Data Analysis

### 8.1 GitHub-Flavored Markdown Reports

Markdown reports (`--format markdown` / `--export-markdown`) render:
1. Suite header with `os`, `arch`, `profile`, and `backend_selection`.
2. Installed **Compilers** table (`ID`, `Name`, `Language`, `Version`).
3. One comparison table per `TestName` with auto-scaled units (`ns`/`µs`/`ms`/`s` and `B`/`KiB`/`MiB`/`GiB`), showing both `Rel (Lang)` (speedup relative to the fastest compiler in the *same* language) and `Rel (Overall)` (speedup relative to the fastest compiler across *all* languages in that test).

### 8.2 JSON Reports (`schema_version: 1`)

JSON exports (`--format json` / `--export-json`) contain the complete lossless measurement hierarchy:

```json
{
  "schema_version": 1,
  "suite_name": "compiler-shootout",
  "environment": {
    "os": "linux",
    "arch": "x86_64",
    "profile": "release",
    "backend_selection": "auto",
    "scope": "full-benchmark"
  },
  "compilers": [
    {
      "id": "ocamlopt",
      "name": "OCaml Native Compiler (ocamlopt)",
      "language": "ocaml",
      "executable": "/usr/bin/ocamlopt.opt",
      "version": "5.2.0"
    }
  ],
  "tests": [
    {
      "test_name": "fibonacci",
      "records": [
        {
          "compiler_id": "ocamlopt",
          "compiler_name": "OCaml Native Compiler (ocamlopt)",
          "compiler_version": "5.2.0",
          "language": "ocaml",
          "profile": "release",
          "verified": true,
          "artifact_size_bytes": 421888,
          "compile_stats": {
            "wall_time_s": {
              "count": 12,
              "mean": 0.0625,
              "stddev": 0.00145,
              "median": 0.0622,
              "min": 0.0608,
              "max": 0.0659,
              "iqr": 0.0018,
              "outlier_count": 0
            },
            "cpu_time_s": null,
            "user_time_s": null,
            "system_time_s": null,
            "peak_rss_bytes": null,
            "cpu_cycles": null,
            "instructions": null,
            "backend_used": {
              "backend": "hyperfine",
              "version": "hyperfine 1.19.0"
            }
          },
          "execution_stats": {
            "wall_time_s": {
              "count": 50,
              "mean": 0.00145,
              "stddev": 0.00006,
              "median": 0.00144,
              "min": 0.00138,
              "max": 0.00168,
              "iqr": 0.00007,
              "outlier_count": 1
            },
            "cpu_time_s": null,
            "user_time_s": null,
            "system_time_s": null,
            "peak_rss_bytes": null,
            "cpu_cycles": null,
            "instructions": null,
            "backend_used": {
              "backend": "hyperfine",
              "version": "hyperfine 1.19.0"
            }
          },
          "relative_compile_within_language": { "ratio": 1.0, "uncertainty": 0.0328 },
          "relative_compile_overall": { "ratio": 1.0, "uncertainty": 0.0328 },
          "relative_exec_within_language": { "ratio": 1.0, "uncertainty": 0.0585 },
          "relative_exec_overall": { "ratio": 1.0, "uncertainty": 0.0585 }
        }
      ]
    }
  ]
}
```

**Useful `jq` Queries:**

```sh
# List any benchmark phases that experienced > 0 MAD statistical outliers
jq -r '.tests[] | .test_name as $t | .records[] | select(.execution_stats.wall_time_s.outlier_count > 0) | "\($t) / \(.compiler_id): \(.execution_stats.wall_time_s.outlier_count) outliers"' results.json
```

### 8.3 CSV Reports & Data Science Snippets

CSV exports (`--format csv` / `--export-csv`) emit one tidy row per `(test_name, language, compiler_id, profile)` with **26 base-unit columns**:

| # | Column Name | Unit / Type | Description |
| :-: | :--- | :--- | :--- |
| 1 | `suite` | `string` | Suite name |
| 2 | `test_name` | `string` | Canonical benchmark test name |
| 3 | `language` | `string` | Lowercase language identifier |
| 4 | `compiler_id` | `string` | Lowercase compiler identifier |
| 5 | `compiler_name` | `string` | Human-readable compiler display name |
| 6 | `compiler_version` | `string` | Probed single-line compiler version |
| 7 | `profile` | `string` | Optimization profile (`default`, `debug`, `release`, `max-opt`) |
| 8 | `backend` | `string` | `"hyperfine"`, `"native"`, or `"none"` (`VerifyOnly`) |
| 9 | `verified` | `bool` | `true` if output correctness was verified |
| 10 | `artifact_size_bytes` | `u64?` | Compiled artifact size in bytes (empty for interpreters) |
| 11 | `compile_mean_s` | `f64?` | Mean compile wall time in seconds |
| 12 | `compile_stddev_s` | `f64?` | Sample stddev of compile wall time in seconds |
| 13 | `compile_median_s` | `f64?` | Median compile wall time in seconds |
| 14 | `compile_peak_rss_bytes` | `f64?` | Mean peak RSS during compilation in bytes |
| 15 | `exec_mean_s` | `f64?` | Mean execution wall time in seconds |
| 16 | `exec_stddev_s` | `f64?` | Sample stddev of execution wall time in seconds |
| 17 | `exec_median_s` | `f64?` | Median execution wall time in seconds |
| 18 | `exec_min_s` | `f64?` | Minimum execution wall time in seconds |
| 19 | `exec_max_s` | `f64?` | Maximum execution wall time in seconds |
| 20 | `exec_user_s` | `f64?` | Mean user-space CPU time in seconds |
| 21 | `exec_system_s` | `f64?` | Mean kernel-space CPU time in seconds |
| 22 | `exec_peak_rss_bytes` | `f64?` | Mean peak RSS during execution in bytes |
| 23 | `exec_cpu_cycles` | `f64?` | Mean hardware CPU cycles (`hyperfine` v2) |
| 24 | `exec_instructions` | `f64?` | Mean retired CPU instructions (`hyperfine` v2) |
| 25 | `relative_exec_lang` | `f64?` | Execution ratio vs fastest compiler in the same language (`1.0` = fastest) |
| 26 | `relative_exec_overall` | `f64?` | Execution ratio vs fastest compiler across all languages (`1.0` = fastest) |

**Analyze in R:**

```r
df <- read.csv("results.csv")
df$exec_ms <- df$exec_mean_s * 1000
df$rss_mib <- df$exec_peak_rss_bytes / (1024^2)
subset(df, select = c(test_name, compiler_id, language, exec_ms, rss_mib, relative_exec_overall))
```

**Analyze with DuckDB CLI:**

```sh
duckdb -c "
  SELECT test_name, compiler_id, language,
         ROUND(exec_mean_s * 1000, 3) AS exec_ms,
         ROUND(artifact_size_bytes / 1024.0, 2) AS size_kib,
         ROUND(relative_exec_overall, 2) AS rel_x
  FROM read_csv_auto('results.csv')
  ORDER BY test_name, exec_mean_s ASC;
"
```

---

## 9. Programmatic Rust Library Guide (`compiler_benchmarks`)

> **Code Quality Note:** All examples below return `compiler_benchmarks::Result<T>` and use `?` propagation without `.unwrap()`, `.expect()`, or external error-boxing crates.

### 9.1 Feature Flags & Cargo Setup

| Feature | Default? | Dependencies Enabled | Description |
| :--- | :---: | :--- | :--- |
| `cli` | **Yes** | `dep:clap` | Enables `compiler_benchmarks::cli` (`entry`, `entry_with_deps`) and builds the `cbench` binary. |
| *(none)* | `default-features = false` | Core dependencies only | Lightweight library build without `clap`. |

```toml
[dependencies]
compiler-benchmarks = { path = "../compiler-benchmarks", default-features = false }
```

---

### 9.2 Loading `bench.toml` & Running on Host

Use `load_config` together with `StdFileSystem` and `BenchmarkHarness::run_on_host` to drive an existing declarative `bench.toml` workspace from Rust:

```rust,no_run
use std::path::Path;
use compiler_benchmarks::io::StdFileSystem;
use compiler_benchmarks::{
    BenchmarkHarness, CompilerCatalog, CompilerId, ReportFormat, Result, RunConfig, load_config,
};

pub fn execute_manifest_from_rust(manifest_path: &Path) -> Result<String> {
    let fs = StdFileSystem::new();
    let loaded = load_config(&fs, manifest_path)?;

    let mut run_cfg = RunConfig::default()
        .with_profile(loaded.profile)
        .with_backend(loaded.backend)
        .with_verification(loaded.verification);
    run_cfg.warmup_runs = loaded.warmup_runs;
    run_cfg.min_runs = loaded.min_runs;
    run_cfg.max_runs = loaded.max_runs;
    run_cfg.min_time = loaded.min_time;
    run_cfg.compiler_filter.insert(CompilerId::try_new("ocamlopt")?);

    let report = BenchmarkHarness::run_on_host(
        run_cfg,
        CompilerCatalog::with_builtins(),
        &loaded.suite,
    )?;
    report.render(ReportFormat::Json)
}
```

---

### 9.3 Pure-Rust Suite & Compiler Construction (Zero TOML)

Construct AOT, Bytecode-VM, and Interpreted compiler specifications and suites programmatically:

```rust,no_run
use std::path::PathBuf;
use compiler_benchmarks::{
    BackendSelection, BenchmarkHarness, BenchmarkSuite, BenchmarkTest, BinaryName,
    CommandArg, CompilerCatalog, CompilerDisplayName, CompilerId, CompilerSpec,
    EnvVarName, EnvVarValue, ExitStatusCode, LanguageId, OptimizationProfile,
    OutputExpectation, ProfileConfig, ReportFormat, Result, RunConfig, StdoutMatcher,
    SuiteName, TestName,
};

pub fn run_programmatic_suite() -> Result<String> {
    // 1. Register custom AOT, BytecodeVm, and Interpreter compilers
    let release_cfg = ProfileConfig::new(
        vec![CommandArg::try_new("-O2")?],
        CommandArg::try_new("2")?,
    )
    .with_env(
        EnvVarName::try_new("MY_RC_THREADS")?,
        EnvVarValue::try_new("1")?,
    );

    let my_aot = CompilerSpec::custom_aot(
        CompilerId::try_new("my-rc-aot")?,
        CompilerDisplayName::try_new("My R AOT Compiler")?,
        LanguageId::r(),
        BinaryName::try_new("./bin/my-rc")?,
    )
    .with_profile(OptimizationProfile::Release, release_cfg);

    let my_vm = CompilerSpec::custom_bytecode_vm(
        CompilerId::try_new("my-rc-vm")?,
        CompilerDisplayName::try_new("My R Bytecode VM")?,
        LanguageId::r(),
        BinaryName::try_new("./bin/my-rbc")?,
        BinaryName::try_new("./bin/my-rvm")?,
    );

    let mut catalog = CompilerCatalog::with_builtins();
    catalog.register(my_aot);
    catalog.register(my_vm);

    // 2. Define a benchmark test with runtime args and exact stdout matching
    let mut test = BenchmarkTest::new(TestName::try_new("collatz")?)
        .with_source(LanguageId::r(), PathBuf::from("benchmarks/collatz/main.R"))
        .with_expectation(OutputExpectation {
            exit_code: ExitStatusCode::SUCCESS,
            stdout: StdoutMatcher::NormalizedTrimmed("26143".to_string()),
        });
    test.program_args = vec![CommandArg::try_new("500")?];

    let suite = BenchmarkSuite::new(SuiteName::try_new("r-compiler-eval")?)
        .with_test(test);

    // 3. Execute and export CSV
    let config = RunConfig::default()
        .with_profile(OptimizationProfile::Release)
        .with_backend(BackendSelection::NativeOnly);

    let report = BenchmarkHarness::run_on_host(config, catalog, &suite)?;
    report.render(ReportFormat::Csv)
}
```

---

### 9.4 Deterministic In-Memory Testing with Mock Traits

Because `InMemoryFileSystem`, `MockProcessRunner`, and `MockSystemProbe` are public types in `compiler_benchmarks::{io, process}`, downstream crates embedding `BenchmarkHarness` can unit-test their own benchmarking pipelines in memory without spawning real compilers or touching disk:

```rust
use std::path::PathBuf;
use compiler_benchmarks::io::{FileSystem, InMemoryFileSystem};
use compiler_benchmarks::process::{CommandOutput, MockProcessRunner, MockSystemProbe, TimedRunSample};
use compiler_benchmarks::{
    ArchKind, BackendSelection, BenchmarkHarness, BenchmarkSuite, BenchmarkTest, ByteSize,
    CompilerCatalog, DurationSeconds, ExitStatusCode, LanguageId, OsKind, PlatformInfo,
    Result, RunConfig, RunCount, SuiteName, TestName, WarmupCount,
};

pub fn simulate_windows_arm64_run() -> Result<usize> {
    let fs = InMemoryFileSystem::new();
    fs.write_bytes(&PathBuf::from("/bench/fib.R"), b"cat(6765)\n")?;

    let mut probe = MockSystemProbe::new();
    probe.register_binary(
        "Rscript.exe",
        PathBuf::from(r"C:\Program Files\R\bin\Rscript.exe"),
        "R scripting front-end version 4.4.1",
    );

    let runner = MockProcessRunner::new();
    // 1. Pre-benchmark verification output
    runner.push_captured(Ok(CommandOutput {
        exit_code: Some(ExitStatusCode::SUCCESS),
        stdout: "6765\r\n".to_string(),
        stderr: String::new(),
    }));
    // 2. Single timed sample (warmup = 0, min_runs = 1, min_time = 0.0)
    runner.push_timed(Ok(TimedRunSample {
        exit_code: Some(ExitStatusCode::SUCCESS),
        wall_time: DurationSeconds::try_new(0.012)?,
        user_time: DurationSeconds::try_new(0.010)?,
        system_time: DurationSeconds::try_new(0.002)?,
        peak_rss: Some(ByteSize::new(32 * 1024 * 1024)),
    }));

    let mut cfg = RunConfig::default().with_backend(BackendSelection::NativeOnly);
    cfg.warmup_runs = WarmupCount::ZERO;
    cfg.min_runs = RunCount::try_new(1)?;
    cfg.min_time = DurationSeconds::ZERO;
    cfg.compiler_filter.insert(compiler_benchmarks::CompilerId::try_new("gnu-r")?);

    let suite = BenchmarkSuite::new(SuiteName::try_new("sim")?).with_test(
        BenchmarkTest::new(TestName::try_new("fib")?)
            .with_source(LanguageId::r(), PathBuf::from("/bench/fib.R")),
    );

    let platform = PlatformInfo::new(OsKind::Windows, ArchKind::Aarch64);
    let harness = BenchmarkHarness::with_dependencies(
        cfg,
        CompilerCatalog::with_builtins(),
        &fs,
        &runner,
        &probe,
        platform,
    );
    let report = harness.run(&suite)?;
    Ok(report.tests.len())
}
```

---

### 9.5 Streaming CSV, Unit Formatting & Shield Sync

- **Streaming CSV directly to a `Write` sink:**
  ```rust,no_run
  use std::fs::File;
  use compiler_benchmarks::report::csv_report::write_report_csv;
  use compiler_benchmarks::{BenchmarkReport, Result};

  pub fn save_csv_stream(report: &BenchmarkReport) -> Result<()> {
      let file = File::create("results.csv")?;
      write_report_csv(report, file)
  }
  ```
- **Formatting human-readable units:**
  ```rust
  use compiler_benchmarks::report::{format_bytes, format_duration};
  use compiler_benchmarks::{ByteSize, DurationSeconds, Result};

  pub fn format_summary() -> Result<(String, String)> {
      let dur = format_duration(DurationSeconds::try_new(0.004_25)?); // "4.25 ms"
      let mem = format_bytes(ByteSize::new(1_572_864));              // "1.50 MiB"
      Ok((dur, mem))
  }
  ```
- **Synchronizing coverage shields in Markdown:**
  ```rust,no_run
  use std::path::Path;
  use compiler_benchmarks::io::StdFileSystem;
  use compiler_benchmarks::{CoveragePercentage, CoverageShieldKind, Result, sync_readme_shield};

  pub fn update_badge(readme: &Path) -> Result<bool> {
      let fs = StdFileSystem::new();
      let pct = CoveragePercentage::from_counts(500, 500)?;
      sync_readme_shield(&fs, readme, CoverageShieldKind::DocCoverage, pct)
  }
  ```

---

### 9.6 Structured Error Handling

Match directly on `compiler_benchmarks::Error` to inspect compiler diagnostics or verification diffs:

```rust
use compiler_benchmarks::Error;

pub fn describe_failure(err: &Error) -> String {
    match err {
        Error::CompilationFailed {
            compiler_id,
            test_name,
            exit_code,
            stderr,
        } => format!("Compiler {compiler_id} failed on {test_name} ({exit_code:?}): {stderr}"),
        Error::OutputMismatch {
            compiler_id,
            test_name,
            expected,
            actual,
        } => format!("Divergent output in {compiler_id}/{test_name}: wanted {expected}, got {actual}"),
        other => other.to_string(),
    }
}
```

---

## 10. CI/CD Integration Recipes

### Fast Pull-Request Verification + Scheduled Performance Tracking

In pull requests (where cloud runners can have noisy CPU neighbors), run `cbench verify` to enforce cross-compiler build and output correctness in seconds. On dedicated benchmark hardware or nightly workflows, run `cbench run` and archive JSON/CSV/Markdown artifacts:

```yaml
# Example GitHub Actions job snippet
steps:
  - uses: actions/checkout@v4
  - name: Verify cross-compiler output correctness (PR Gate)
    run: cbench verify --config bench.toml --profile release

  - name: Run full benchmark & upload Job Summary
    run: |
      cbench run \
        --config bench.toml \
        --profile release \
        --export-json bench-results.json \
        --export-csv bench-results.csv \
        --export-markdown "$GITHUB_STEP_SUMMARY"
```

### Multi-OS + Arch GitHub Releases Workflow (`.github/workflows/benchmarks-release.yml`)

Pushing an eligible tag (`v*` such as `v0.1.0`, or `YYYY-MM-DD` optionally suffixed with `_<number>` such as `2026-10-10`, `2026-10-10_0`, `2026-10-10_1`) automatically executes benchmarks across all **5** GitHub-hosted `(OS, Arch)` runners (`linux-x86_64`, `linux-aarch64`, `macos-aarch64`, `windows-x86_64`, `windows-aarch64`), attaches OS+arch-specific files (`benchmarks-<os>-<arch>.{json,csv,md}`, `compilers-<os>-<arch>.{json,md}`, `cbench-<tag>-<target>.{tar.gz,zip}`, `benchmarks-all-platforms.{json,csv,md}`, and `SHA256SUMS.txt`) to the GitHub Release, and updates the GitHub Release Markdown body with six cross-platform comparative tables via `cbench aggregate`. Manual `workflow_dispatch` runs execute the full matrix and render the combined Markdown tables in the GitHub Actions Job Summary without creating a GitHub Release.

---

## 11. Troubleshooting & Error Reference

| Observed Error Message / Variant | Root Cause | Resolution |
| :--- | :--- | :--- |
| `scaffold target '...' already exists (pass --force to allow overwrite)` (`Error::ScaffoldTargetExists`) | `cbench init` found an existing `bench.toml` or `benchmarks/` directory. | Pass `--force` to overwrite starter files, or point `cbench init <DIR>` at a fresh directory. |
| `no installed compilers matched selection: ...` (`Error::NoCompilersMatched`) | None of the compilers supporting the suite's languages (or `--compiler`/`--language` filters) were found on `PATH` or fallback directories. | Run `cbench compilers --config bench.toml` to inspect detailed `missing` reasons (such as missing binaries, version banner mismatches, or missing `ocamlrun` VM runtimes). |
| `no benchmark tests matched selection: ...` (`Error::NoTestsMatched`) | `benchmarks_dir` had no matching source files, or `--test` / `--language` excluded all tests. | Verify file extensions match `.R`, `.r`, `.ml`, `.cob`, `.cbl`, `.cobol` (or register custom extensions under `[suite.language_extensions]`). |
| `suite discovery error at '...': duplicate '...' source for test '...'` (`Error::SuiteDiscovery`) | Two files for the same language were placed in the same test directory (e.g., `a.R` and `b.R` in `benchmarks/fib/`). | Keep one source file per language per test, or split separate variants into distinct test directories. |
| `unknown placeholder '...' in command template '...'` (`Error::TemplateInterpolation`) | A custom compiler template used an unrecognized `{...}` token or unescaped `{` / `}` braces. | Use `{input}`, `{output}`, `{profile_flags}`, `{program_args}`, or `{opt_level}`, and escape literal braces as `{{` and `}}`. |
| `compilation failed for test '...' with compiler '...'` (`Error::CompilationFailed`) | An AOT or `BytecodeVm` compiler returned a non-zero exit status during preflight compilation. | Inspect the captured compiler `stderr` printed in the error message and verify `[compilers.profiles.<profile>].flags`. |
| `output verification failed for test '...' with compiler '...'` (`Error::OutputMismatch`) | Exit code or `stdout` disagreed with `expected.txt` or `[tests.<name>].expectation`. | Compare the `expected` vs `actual` strings in the error message. If floating-point formatting differs intentionally across languages, configure `[tests.<name>.language_expectations.<lang>]` or use `--skip-verify`. |
| `hyperfine backend error: hyperfine binary was not found...` (`Error::Hyperfine`) | `--backend hyperfine` (or `backend = "hyperfine"`) was explicitly requested when `hyperfine` is not installed. | Install `hyperfine` on `PATH` or switch to `--backend auto` / `--backend native`. |
| `CLI error: --max-runs (...) must be >= --min-runs (...)` (`Error::CliArgument` / `Error::ConfigValidation`) | `max_runs` was set lower than `min_runs` (note that `min_runs` defaults to `10` if not overridden!). | Either increase `--max-runs` or pass a smaller `--min-runs` alongside `--max-runs` (e.g., `--min-runs 3 --max-runs 5`). |
| `transpilation stage '...' failed for test '...'` (`Error::TranspilationStageFailed`) | Stage 1 (`.int.c`/`.int.cpp` emission) or Stage 2 (downstream `clang`/`gcc`) of a `TranspiledAheadOfTime` pipeline returned non-zero. | Check `stage` (`stage1-frontend-emit` vs `stage2-downstream-compile`) and `stderr`; use `skip_compilers` on tests using dialect features unsupported by legacy C transpilers (such as C++20 `<coroutine>`). |
| `downstream compiler for two-stage pipeline '...' was not found` (`Error::DownstreamCompilerNotFound`) | Stage-1 transpiler was found, but no non-excluded downstream C/C++ compiler was installed. | Install `clang`/`clang++` or real GNU `gcc`/`g++` (on macOS, `brew install llvm gcc` installs real GNU GCC alongside `/usr/bin/gcc`'s Apple Clang shim). |

---

## 12. Benchmarking C & C++ `(Frontend × Backend)` Pipelines (`suites/edgcpp/`)

Because EDG (`cpfe` / `cpfe-cp`) is an ISO C/C++ front end that pairs with multiple code-generation backends (`llvm_gen_be`, `gcc_gen_be` via `libgccjit`, legacy `c_gen_be` `.int.c`, and legacy `cp_gen_be` `.int.cpp`), `cbench` models C and C++ toolchains along four controlled axes in `suites/edgcpp/bench.toml`:

1. **Same-Frontend (`CompilerFrontend::Edg`), Cross-Backend Speedups (`relative_*_within_frontend`):** Compares `edg-llvm` / `edgxx-llvm` and `edg-gcc` / `edgxx-gcc` directly against two-stage `edg-c-*` and `edgxx-cp-*` transpilers on identical EDG IL inputs.
2. **Same-Optimizer (`OptimizerFamily::Llvm` / `Gcc`), Cross-Frontend Speedups (`relative_*_within_optimizer`):** Pairs `edg-llvm` against matched `clang`, and `edg-gcc` against matched GNU `gcc`.
3. **Object-Only & Frontend-Only Tests (`kind = "object_compile_only"` / `"frontend_syntax_only"`):** Benchmarks library translation units without `main()` (`-c -o <test>.o`) and pure syntax/Sema throughput (`-fsyntax-only`).
4. **Internal EDG Phase Telemetry (`cpfe --timing`):** Automatically extracts `edg_fe_cpu_s` and `edg_be_cpu_s` from preflight `stderr` without adding measurement overhead to timed loops.

```sh
# Probe C/C++ pipelines from a local CMake build tree (falling back to SamuelMarks/edgcpp-compiler GitHub Releases)
cbench compilers --config suites/edgcpp/bench.toml --language c,cpp --sibling-root /Volumes/external_repos

# Verify all 9 C11/C++17/C++20 workloads and run full statistical benchmarks
cbench verify --config suites/edgcpp/bench.toml --sibling-root /Volumes/external_repos
cbench run --config suites/edgcpp/bench.toml --sibling-root /Volumes/external_repos --profile release
```
