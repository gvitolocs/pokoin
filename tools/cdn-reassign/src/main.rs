//! The command line of cdn-reassign. Everything it does lives in the library.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    cdn_reassign::run_and_exit(&args)
}
