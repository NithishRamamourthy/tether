//! Latency benchmark. `bench loopback` runs the whole video pipeline on one machine.

mod args;
mod error;
mod loopback;
mod motion;
mod report;
mod stats;
mod window;

use args::Command;
use std::process::ExitCode;
use std::time::{Duration, Instant};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match args::parse(&arguments) {
        Ok(Command::Help) => {
            println!("{}", args::HELP);
            ExitCode::SUCCESS
        }
        Ok(Command::Loopback(options)) => report(loopback::run(options)),
        Ok(Command::Motion(options)) => report(show_motion(&options)),
        Err(message) => {
            eprintln!("error: {message}\nRun `bench --help` for the options.");
            ExitCode::from(2)
        }
    }
}

fn show_motion(options: &args::Options) -> error::Result<()> {
    media::process::prepare()?;
    let end = Instant::now() + Duration::from_secs(options.seconds.into());
    motion::run(options.display, || {}, || Instant::now() >= end)?;
    Ok(())
}

fn report(result: error::Result<()>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
