//! Cross-language starter benchmark suite scaffolding (`cbench init`).
//!
//! Generates a ready-to-run `bench.toml` manifest (with commented templates for custom
//! R, OCaml, and COBOL compilers) alongside two deterministic cross-language benchmark
//! suites (`fibonacci` and `collatz`) implemented identically in R, OCaml, and free-format COBOL.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::io::FileSystem;
use crate::types::OverwritePolicy;

/// Summary of files written by [`scaffold_suite`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaffoldReport {
    /// Root directory where the benchmark project was initialized.
    pub target_dir: PathBuf,
    /// Ordered list of file paths created or overwritten.
    pub created_files: Vec<PathBuf>,
}

/// Scaffolds `bench.toml` and starter R, OCaml, and COBOL benchmark programs inside `target_dir`.
///
/// # Arguments
///
/// * `fs` - Filesystem abstraction used to check existing paths and write scaffold files.
/// * `target_dir` - Destination project directory.
/// * `policy` - Controls whether existing `bench.toml` or `benchmarks/` paths may be overwritten.
///
/// # Returns
///
/// Returns [`ScaffoldReport`] listing all generated paths.
///
/// # Errors
///
/// Returns [`Error::ScaffoldTargetExists`] if `policy` is [`OverwritePolicy::ForbidOverwrite`] and
/// target artifacts already exist, or [`Error::Io`] on filesystem write failure.
pub fn scaffold_suite(
    fs: &dyn FileSystem,
    target_dir: &Path,
    policy: OverwritePolicy,
) -> Result<ScaffoldReport> {
    let manifest_path = target_dir.join("bench.toml");
    let bench_root = target_dir.join("benchmarks");

    if policy == OverwritePolicy::ForbidOverwrite {
        if fs.exists(&manifest_path) {
            return Err(Error::ScaffoldTargetExists {
                path: manifest_path,
            });
        }
        if fs.exists(&bench_root) {
            return Err(Error::ScaffoldTargetExists { path: bench_root });
        }
    }

    let fib_dir = bench_root.join("fibonacci");
    let collatz_dir = bench_root.join("collatz");
    fs.create_dir_all(&fib_dir)?;
    fs.create_dir_all(&collatz_dir)?;

    let files_to_write: Vec<(PathBuf, &str)> = vec![
        (manifest_path, STARTER_BENCH_TOML),
        (fib_dir.join("main.R"), FIBONACCI_R),
        (fib_dir.join("main.ml"), FIBONACCI_OCAML),
        (fib_dir.join("main.cob"), FIBONACCI_COBOL),
        (fib_dir.join("expected.txt"), "6765\n"),
        (collatz_dir.join("main.R"), COLLATZ_R),
        (collatz_dir.join("main.ml"), COLLATZ_OCAML),
        (collatz_dir.join("main.cob"), COLLATZ_COBOL),
        (collatz_dir.join("expected.txt"), "26143\n"),
    ];

    let mut created_files = Vec::with_capacity(files_to_write.len());
    for (path, body) in files_to_write {
        fs.write_bytes(&path, body.as_bytes())?;
        created_files.push(path);
    }

    Ok(ScaffoldReport {
        target_dir: target_dir.to_path_buf(),
        created_files,
    })
}

/// Starter `bench.toml` template documenting suite settings and custom compiler registration.
const STARTER_BENCH_TOML: &str = r#"[suite]
name = "compiler-shootout"
benchmarks_dir = "benchmarks"
profile = "release"
backend = "auto"
warmup_runs = 3
min_runs = 10
min_time_seconds = 3.0
verification = "verify-output"

# Built-in auto-discovery detects all 15 R, OCaml, and COBOL compilers
# (checking ../rook, ../coblang, ../olang WiP builds first, then PATH, then
# downloading pre-built GitHub Release binaries):
#   - R:     rook, rook-jit (../rook | SamuelMarks/rook), gnu-r, gnu-r-bytecode, fastr, pqr, renjin
#   - OCaml: olang (../olang | SamuelMarks/olang), ocamlopt, ocamlc
#   - COBOL: coblang (../coblang | SamuelMarks/coblang), gnucobol (cobc), gcobol, ibm-cobol (cob2), microfocus-cobol (cob)
#
# Uncomment and adapt [[compilers]] blocks below to benchmark your own compilers:
#
# [[compilers]]
# id = "my-r-compiler"
# name = "My New R Compiler"
# language = "r"
# binaries = ["./bin/my-rc"]
# version_args = ["--version"]
# mode = { kind = "ahead_of_time", compile_template = ["{profile_flags}", "{input}", "-o", "{output}"], run_template = ["{program_args}"] }
#
# [compilers.profiles.release]
# flags = ["-O2"]
# opt_level_token = "2"
"#;

/// Recursive Fibonacci(20) benchmark in R (`6765`).
const FIBONACCI_R: &str = r#"fib <- function(n) {
  if (n <= 1L) {
    return(n)
  }
  fib(n - 1L) + fib(n - 2L)
}

cat(fib(20L), "\n", sep = "")
"#;

/// Recursive Fibonacci(20) benchmark in OCaml (`6765`).
const FIBONACCI_OCAML: &str = r#"let rec fib n =
  if n <= 1 then n
  else fib (n - 1) + fib (n - 2)

let () = Printf.printf "%d\n" (fib 20)
"#;

/// Iterative Fibonacci(20) benchmark in ISO free-format COBOL (`6765`).
const FIBONACCI_COBOL: &str = r"       >>SOURCE FORMAT FREE
IDENTIFICATION DIVISION.
PROGRAM-ID. FIBONACCI.
DATA DIVISION.
WORKING-STORAGE SECTION.
01 N-IDX        PIC 9(4) COMP-5 VALUE 0.
01 FIB-PREV     PIC 9(9) COMP-5 VALUE 0.
01 FIB-CURR     PIC 9(9) COMP-5 VALUE 1.
01 FIB-NEXT     PIC 9(9) COMP-5 VALUE 0.
01 DISP-OUT     PIC Z(8)9.
PROCEDURE DIVISION.
    PERFORM VARYING N-IDX FROM 2 BY 1 UNTIL N-IDX > 20
        COMPUTE FIB-NEXT = FIB-PREV + FIB-CURR
        MOVE FIB-CURR TO FIB-PREV
        MOVE FIB-NEXT TO FIB-CURR
    END-PERFORM
    MOVE FIB-CURR TO DISP-OUT
    DISPLAY FUNCTION TRIM(DISP-OUT)
    STOP RUN.
";

/// Sum of Collatz stopping steps for `1..=500` in R (`26143`).
const COLLATZ_R: &str = r#"collatz_steps <- function(start) {
  x <- start
  steps <- 0L
  while (x > 1L) {
    if (x %% 2L == 0L) {
      x <- x %/% 2L
    } else {
      x <- 3L * x + 1L
    }
    steps <- steps + 1L
  }
  steps
}

total <- 0L
for (i in 1L:500L) {
  total <- total + collatz_steps(i)
}
cat(total, "\n", sep = "")
"#;

/// Sum of Collatz stopping steps for `1..=500` in OCaml (`26143`).
const COLLATZ_OCAML: &str = r#"let collatz_steps start =
  let x = ref start in
  let steps = ref 0 in
  while !x > 1 do
    if !x mod 2 = 0 then x := !x / 2
    else x := (3 * !x) + 1;
    incr steps
  done;
  !steps

let () =
  let total = ref 0 in
  for i = 1 to 500 do
    total := !total + collatz_steps i
  done;
  Printf.printf "%d\n" !total
"#;

/// Sum of Collatz stopping steps for `1..=500` in ISO free-format COBOL (`26143`).
const COLLATZ_COBOL: &str = r"       >>SOURCE FORMAT FREE
IDENTIFICATION DIVISION.
PROGRAM-ID. COLLATZ.
DATA DIVISION.
WORKING-STORAGE SECTION.
01 I-NUM        PIC 9(9) COMP-5 VALUE 0.
01 X-CUR        PIC 9(9) COMP-5 VALUE 0.
01 REM-VAL      PIC 9(9) COMP-5 VALUE 0.
01 QUOT-VAL     PIC 9(9) COMP-5 VALUE 0.
01 TOTAL-STEPS  PIC 9(9) COMP-5 VALUE 0.
01 DISP-OUT     PIC Z(8)9.
PROCEDURE DIVISION.
    PERFORM VARYING I-NUM FROM 1 BY 1 UNTIL I-NUM > 500
        MOVE I-NUM TO X-CUR
        PERFORM UNTIL X-CUR <= 1
            DIVIDE X-CUR BY 2 GIVING QUOT-VAL REMAINDER REM-VAL
            IF REM-VAL = 0
                MOVE QUOT-VAL TO X-CUR
            ELSE
                COMPUTE X-CUR = (3 * X-CUR) + 1
            END-IF
            ADD 1 TO TOTAL-STEPS
        END-PERFORM
    END-PERFORM
    MOVE TOTAL-STEPS TO DISP-OUT
    DISPLAY FUNCTION TRIM(DISP-OUT)
    STOP RUN.
";
