use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Of a tool that is broken. Never 1: that is a finding.
const BROKEN: u8 = 70;
/// The same as clap's own.
const USAGE: u8 = 2;

/// Finds the operations after which a ready virtax point does not restore.
#[derive(Parser)]
#[command(name = "drill", version, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Search for sequences that break a restore (not built yet)
    Hunt,
    /// Run one sequence of operations (not built yet)
    Replay,
    /// Check one point of your own (not built yet)
    Check,
}

fn run(cli: Cli) -> anyhow::Result<u8> {
    let name = match cli.command {
        Command::Hunt => "hunt",
        Command::Replay => "replay",
        Command::Check => "check",
    };
    eprintln!("drill: {name} is not built yet");
    Ok(USAGE)
}

fn main() -> ExitCode {
    // A panic would exit with 101, which no caller knows.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        report(panic);
        std::process::exit(i32::from(BROKEN));
    }));
    match run(Cli::parse()) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("drill: {error:#}");
            ExitCode::from(BROKEN)
        }
    }
}
