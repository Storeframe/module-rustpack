mod analysis;
mod bundle;
mod carry;
mod cli;
mod cmd;
mod dedupe;
mod di;
mod error;
mod features;
mod graph;
mod jsfile;
mod layout;
mod lex;
mod pagebuilder;
mod par;
mod resolve;
mod rjsconfig;
mod scan;
mod shop;
mod sysconfig;
mod timing;
mod transform;
mod ui;
mod xml;

use clap::Parser;
use error::Error;
use std::io::Write;
use std::process::ExitCode;

/// The one place a status leaves the program.
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // a command line clap refused has its message printed already; only the status is left
            if !matches!(&e, Error::Usage(m) if m.is_empty()) {
                let _ = writeln!(std::io::stderr(), "rustpack: {e}");
            }
            ExitCode::from(e.exit_code())
        }
    }
}

fn run() -> Result<(), Error> {
    let cli = match cli::Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() { Err(Error::Usage(String::new())) } else { Ok(()) };
        }
    };
    let mut out = std::io::stdout();
    if cli.version {
        let _ = writeln!(out, "rustpack {} (manifest format {})", env!("CARGO_PKG_VERSION"), bundle::MANIFEST_FORMAT);
        return Ok(());
    }
    match &cli.command {
        None => Err(Error::Usage("a command is required (build, status, coverage)".into())),
        Some(cli::Command::Build { target, handles, previous, split, dev_symlinks }) => {
            cmd::build::run(target, handles, previous.as_deref(), split.as_deref(), *dev_symlinks, &mut out)
        }
        Some(cli::Command::Status { target }) => cmd::status::run(target, &mut out),
        Some(cli::Command::Coverage { target, references, mixtargets, screens, bar, all, explain }) => {
            cmd::coverage::run(target, &cmd::coverage::Report { references, mixtargets: mixtargets.as_deref(), screens, bar: *bar, all: *all, explain }, &mut out)
        }
    }
}
