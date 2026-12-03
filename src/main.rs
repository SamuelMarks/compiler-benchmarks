//! Binary entry point for the `cbench` command-line tool.
//!
//! Delegates all argument handling and I/O to [`compiler_benchmarks::cli::entry`].

use std::process::ExitCode;

/// Process entry point forwarding OS arguments and standard streams to the CLI library module.
///
/// # Returns
///
/// Returns the process [`ExitCode`] produced by [`compiler_benchmarks::cli::entry`].
fn main() -> ExitCode {
    compiler_benchmarks::cli::entry(
        std::env::args_os(),
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    )
}
