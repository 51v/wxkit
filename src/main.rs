mod cli;
mod core;
mod domain;
mod http_api;
mod mcp;
mod platform;

use clap::Parser;

fn main() -> std::process::ExitCode {
    let cli = cli::Cli::parse();
    let json = cli.json;
    match cli.run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            if let Some(v) = cli::chat_error(&error).filter(|_| json) {
                eprintln!("{v}");
            } else {
                eprintln!("wxkit: {error:#}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}
