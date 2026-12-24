//! Latency benchmark. `bench loopback` runs the whole video pipeline on one machine.

mod args;
mod error;
mod handoff;
mod loopback;
mod motion;
mod report;
mod stats;
mod window;

use args::Command;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let options = match args::parse(&arguments) {
        Ok(Command::Help) => {
            println!("{}", args::HELP);
            return ExitCode::SUCCESS;
        }
        Ok(Command::Loopback(options)) => options,
        Err(message) => {
            eprintln!("error: {message}\nRun `bench --help` for the options.");
            return ExitCode::from(2);
        }
    };
    match loopback::run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
