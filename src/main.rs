mod compile;
mod init;
mod jdk;
mod maven;
mod report;
mod run;
mod state;
mod test;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// The tool's name. Everything user-visible derives from it: the command, the `.jloop/` folder,
/// the markers in CLAUDE.md and AGENTS.md.
pub const NAME: &str = "jloop";

/// Exit codes, as documented in the README.
pub mod exit {
    pub const OK: u8 = 0;
    pub const TESTS_FAILED: u8 = 1;
    pub const COMPILE_FAILED: u8 = 2;
    pub const ERROR: u8 = 3;
}

#[derive(Parser)]
#[command(name = NAME, version, about = "Check Java changes in seconds: compile without Maven and run the affected tests")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Prepare the project and run every test once
    Init,
    /// Compile and run the affected tests
    Test {
        /// Run every test, without going through Maven
        #[arg(long)]
        all: bool,
    },
    /// Explain why a test was selected
    Why {
        /// Test class, simple or fully qualified name
        test: String,
    },
    /// Delete the .jloop/ folder
    Clean,
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            // clap exits with 2 on usage errors, which here means "does not compile".
            let code = if e.use_stderr() {
                exit::ERROR
            } else {
                exit::OK
            };
            let _ = e.print();
            return ExitCode::from(code);
        }
    };
    let root = match std::env::current_dir() {
        Ok(dir) => dir,
        Err(e) => return report::fatal(&anyhow::anyhow!("cannot read the current directory: {e}")),
    };
    let result = match cli.command {
        Command::Init => init::run(&root),
        Command::Test { all } => test::run(&root, all),
        Command::Why { .. } => Err(anyhow::anyhow!(
            "`{NAME} why` is not implemented yet: test selection arrives in phase 2"
        )),
        Command::Clean => state::clean(&root),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => report::fatal(&e),
    }
}
