//! `cargo tparse` reads `cargo test` JSON output from stdin and prints a
//! summary.
//!
//! - Cargo runs "cargo-tparse tparse [args]" for "cargo tparse [args]", so
//!   the first argument "tparse" is removed.
//! - Exit codes: 0 when all targets passed; 1 when a target failed, the
//!   input has no test events, or stdout closed early (for example
//!   "cargo tparse | head", so the results are not known); 2 for other
//!   errors.
//! - With no test events (usually a build error), the lines from cargo are
//!   printed as they are.
//! - Colors are on for a terminal and off for a pipe or file. NO_COLOR and
//!   CLICOLOR_FORCE change this.
//! - The total time shows only when stdin is a pipe: cargo and cargo tparse
//!   start at the same time, so it is a live run. Input from a file is saved
//!   output, and its total time means nothing.
//! - With --progress, a cargo status line is read before the parser reads
//!   the line, because while a test binary runs, a line like a status line
//!   is test output. A progress line prints when a target finishes, before
//!   the status line of the same input line.

mod ansi;
mod package;
mod parse;
mod render;

use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Write};
use std::process::ExitCode;
use std::time::Instant;

use anstream::{AutoStream, ColorChoice};
use clap::Parser as _;

use crate::parse::{Parser, Report};
use crate::render::{Format, Options, Rows, Sort};

const RUN: &str =
    "cargo +nightly test --no-fail-fast -- -Z unstable-options --format json 2>&1 | cargo tparse";

#[derive(Debug, clap::Parser)]
#[command(
    name = "cargo-tparse",
    bin_name = "cargo tparse",
    version,
    about = "Summarize cargo test output in tables",
    after_help = format!("Example:\n  {RUN}")
)]
struct Args {
    /// Output format
    #[arg(long, value_enum, default_value_t = Format::Table)]
    format: Format,

    /// Show one row for each test target or for each package
    #[arg(long, value_enum, default_value_t = Rows::Target)]
    by: Rows,

    /// Sort rows by name, or by elapsed time with the slowest first
    #[arg(long, value_enum, default_value_t = Sort::Name)]
    sort: Sort,

    /// Show the N slowest passed tests of each package. Test times need
    /// libtest's --report-time option
    #[arg(long, value_name = "N", default_value_t = 0)]
    slow: usize,

    /// Print cargo's build status, and one line for each target when it
    /// finishes
    #[arg(long)]
    progress: bool,
}

fn main() -> ExitCode {
    let mut args: Vec<OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|arg| arg == "tparse") {
        args.remove(1);
    }
    let args = Args::parse_from(args);
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => ExitCode::from(1),
        Err(err) => {
            eprintln!("cargo-tparse: {err}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &Args) -> io::Result<bool> {
    let start = Instant::now();
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Err(io::Error::other(format!(
            "no input; pipe test output to cargo tparse:\n  {RUN}"
        )));
    }
    let mut stdout = AutoStream::new(io::stdout(), ColorChoice::Auto);

    let report = read(stdin.lock(), args.progress, &mut stdout)?;
    if report.targets.is_empty() {
        for line in &report.other_lines {
            writeln!(stdout, "{line}")?;
        }
        eprintln!("cargo-tparse: no test events found. Run:\n  {RUN}");
        return Ok(false);
    }

    if args.progress && report.targets.iter().any(|t| !t.is_empty()) {
        writeln!(stdout)?;
    }
    let options = Options {
        format: args.format,
        rows: args.by,
        sort: args.sort,
        slow: args.slow,
        total: is_pipe(&stdin).then(|| start.elapsed().as_secs_f64()),
    };
    stdout.write_all(render::report(&report, options).as_bytes())?;
    Ok(!report.failed())
}

#[cfg(unix)]
fn is_pipe(stdin: &io::Stdin) -> bool {
    use std::os::fd::AsFd;
    use std::os::unix::fs::FileTypeExt;
    let file = stdin.as_fd().try_clone_to_owned().map(std::fs::File::from);
    file.and_then(|f| f.metadata())
        .is_ok_and(|m| m.file_type().is_fifo())
}

#[cfg(not(unix))]
fn is_pipe(_stdin: &io::Stdin) -> bool {
    false
}

fn read(mut input: impl BufRead, progress: bool, stdout: &mut impl Write) -> io::Result<Report> {
    let mut parser = Parser::new();
    let mut buf = Vec::new();
    while input.read_until(b'\n', &mut buf)? > 0 {
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end_matches(['\n', '\r']);
        let status = if progress {
            parser.cargo_status(line)
        } else {
            None
        };
        let finished = parser.line(line);
        if progress {
            print_progress(&mut parser, finished, stdout)?;
            if let Some(status) = status {
                writeln!(stdout, "{}", render::status_line(&status))?;
                stdout.flush()?;
            }
        }
        buf.clear();
    }
    let finished = parser.flush();
    if progress {
        print_progress(&mut parser, finished, stdout)?;
    }
    Ok(parser.finish())
}

fn print_progress(
    parser: &mut Parser,
    finished: Option<usize>,
    stdout: &mut impl Write,
) -> io::Result<()> {
    let Some(index) = finished else {
        return Ok(());
    };
    parser.name_packages();
    let target = &parser.report().targets[index];
    if !target.is_empty() {
        writeln!(stdout, "{}", render::progress_line(target))?;
        stdout.flush()?;
    }
    Ok(())
}
