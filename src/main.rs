mod agent;
mod attachments;
mod auth;
mod backend;
mod base64;
mod bootstrap;
mod browser;
mod cancel;
mod cli;
mod clipboard;
mod collaboration;
mod config;
mod console;
mod context;
mod conversation;
mod copy;
mod disk;
mod effort;
mod events;
mod export;
mod file_change;
mod http;
mod identity;
mod inbox;
mod input;
mod install;
mod json;
mod manage;
mod mode;
mod native;
mod output;
mod path_filter;
mod process;
mod provider;
mod redact;
mod references;
mod scratch;
mod selection;
mod session;
mod sessions;
mod setup;
mod skills;
mod storage;
mod tools;
mod tui;
mod utf8;
mod web;

#[cfg(test)]
mod test_support;

use cli::{Action, Failure};
use std::process::ExitCode;

fn main() -> ExitCode {
    identity::capture();
    let invocation = match cli::parse(std::env::args_os().skip(1)) {
        Ok(invocation) => invocation,
        Err(usage) => {
            eprintln!("{}", usage.text());
            return ExitCode::from(2);
        }
    };
    if let Some(directory) = &invocation.directory
        && let Err(error) = std::env::set_current_dir(directory)
    {
        eprintln!("jecode: cannot use -C {}: {error}", directory.display());
        return ExitCode::from(2);
    }
    let result: Result<(), Failure> = match invocation.action {
        Action::Help(path) => write_stdout(&cli::help::text(&path)),
        Action::Version => write_stdout(&format!("{}\n", identity::version_line())),
        Action::Completions(shell) => write_stdout(&cli::completions::script(&shell)),
        Action::Setup => bootstrap::configure().map_err(Failure::from),
        Action::Run(run) => bootstrap::run(run),
        Action::Doctor { json } => manage::doctor::run(json),
        Action::Update { check, json } => install::update(check, json),
        Action::Uninstall { yes, json } => install::uninstall(yes, json),
        Action::Manage(command) => manage::run(command),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Usage(message)) => {
            eprintln!("jecode: {message}");
            ExitCode::from(2)
        }
        Err(Failure::Error(error)) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn write_stdout(text: &str) -> Result<(), Failure> {
    use std::io::Write;
    let mut output = std::io::stdout().lock();
    match output
        .write_all(text.as_bytes())
        .and_then(|()| output.flush())
    {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(Failure::Error(format!("Could not write output: {error}"))),
    }
}
