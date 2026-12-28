//! The command line: arguments in, output and exit code out.

use std::fmt::Display;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};

use crate::console::{Console, Loudness};
use crate::text::{Mask, foreign};

mod check;
mod clean;
mod list;

const FOUND: u8 = 1;
const WRONG_USAGE: u8 = 2;
const NOT_FINISHED: u8 = 3;
const KILLED_BY_SIGNAL: u8 = 128;

const HELP: &str = "\
Examples:
  m3uprune check list.m3u
  m3uprune clean list.m3u -o new.m3u

Exit codes:
  0    check: every channel works and none is in the list twice
       clean: the new list was written, or shown with --dry-run
  1    check: a channel is dead or refused, or is in the list twice
  2    wrong usage
  3    not finished: something could not be read, written or asked, or no
       channel is dead, refused or double and some have no clear answer
  130  stopped by Ctrl-C
  143  stopped by a termination signal";

const CHECK_HELP: &str = "\
Every channel is watched for a moment, one at a time for each provider. When
the account of the provider tells that it allows more connections, up to
--connections are used, and one always stays free. Between two channels there is
a pause, which grows when the provider refuses. After ten bad answers in a row
the provider is left alone.

A channel that does not work is asked for again later:
  works        sound or pictures arrived
  dead         its own address says 404 or 410 twice, while other channels of
               the same server worked and no limit was in the way. Or a server
               name that does not exist, twice
  refused      401, 403 or 451 twice, while other channels worked
  unsure       anything else, such as no answer in time
  not checked  another protocol than HTTP, or the check stopped before it
A double is the same stream, the same address with other options, the same
stream in another format, or the same channel by its name.

With --json every line is one channel:
  line     the number of the line with its address
  name     its name, and groups the groups it is in
  server   host and port, or null when it has no HTTP address
  verdict  works, dead, refused, unsure or unchecked
  reason   the same in words, or null
  first    the last answer of the first round, and at in seconds since 1970
  second   likewise for the second round
  double   null, or kind (same_stream, other_options, other_format or
           same_channel) and the line of the first one
Logins are replaced by *** everywhere.

Example:
  m3uprune check --group News --group Sport list.m3u";

const CLEAN_HELP: &str = "\
Uses the last check of the same list and asks nobody. Two kinds of channels are
removed: dead ones, and those with the same address and the same options as an
earlier one. Names, logos, numbers, groups and guides may differ. Every other
line stays as it is, byte for byte.

The check may not be older than a day.

Example:
  m3uprune clean --dry-run list.m3u";

/// Finds dead and double channels in an IPTV playlist without breaking the limits of the provider
#[derive(Debug, Parser)]
#[command(name = "m3uprune", version, after_help = HELP)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Watch every channel for a moment and say which are dead or double
    #[command(after_help = CHECK_HELP)]
    Check(Check),
    /// Write a new list without the channels that the check found dead or double
    #[command(after_help = CLEAN_HELP)]
    Clean(Clean),
    /// Print the completion script for a shell
    Completions { shell: clap_complete::Shell },
    /// Print the manual page of the program or of one command
    Man { command: Option<Page> },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Page {
    Check,
    Clean,
}

#[derive(Debug, Args)]
struct Check {
    /// The playlist, or - for standard input
    #[arg(value_name = "LIST", value_parser = parse_list)]
    list: PathBuf,
    /// Check only the channels in this group. Can be given more than once
    #[arg(long, value_name = "NAME")]
    group: Vec<String>,
    /// Go on with the last check of this list, and ask again what was unsure.
    /// Works until a day after its last answer
    #[arg(long)]
    resume: bool,
    /// Write one JSON object per line
    #[arg(long)]
    json: bool,
    /// The time before a channel that does not work is asked for again, such as
    /// 90s, 10m or 1h. A shorter time makes dead less certain
    #[arg(long, value_name = "TIME", default_value = "10m", value_parser = parse_time)]
    again_after: Duration,
    /// The most connections to one provider, if its account allows them
    #[arg(long, value_name = "NUMBER", default_value = "4", value_parser = clap::value_parser!(u8).range(1..=16))]
    connections: u8,
    /// Seconds to wait for an answer
    #[arg(long, value_name = "SECONDS", default_value = "15", value_parser = clap::value_parser!(u8).range(1..=120))]
    timeout: u8,
    /// The name to give to servers. Some only answer to a player they know. A
    /// name in the list goes first
    #[arg(long, value_name = "NAME", default_value = concat!("m3uprune/", env!("CARGO_PKG_VERSION")), value_parser = parse_user_agent)]
    user_agent: String,
    /// A server in your own network that may be asked, by its name or address as
    /// it is in the list. Can be given more than once
    #[arg(long, value_name = "HOST")]
    allow_local: Vec<String>,
    #[command(flatten)]
    volume: Volume,
}

#[derive(Debug, Args)]
struct Volume {
    /// Write only results and errors
    #[arg(long, short)]
    quiet: bool,
    /// Tell about every answer on standard error
    #[arg(long, short, conflicts_with = "quiet")]
    verbose: bool,
}

#[derive(Debug, Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each of them is an option of its own"
)]
struct Clean {
    /// The playlist, or - for standard input
    #[arg(value_name = "LIST", value_parser = parse_list)]
    list: PathBuf,
    /// The new list, or - for standard output
    #[arg(long, short, value_name = "FILE", required_unless_present = "dry_run")]
    output: Option<PathBuf>,
    /// Replace the output file when it exists
    #[arg(long)]
    force: bool,
    /// Show what would be removed and write nothing
    #[arg(long)]
    dry_run: bool,
    /// Remove only dead channels
    #[arg(long)]
    keep_doubles: bool,
    /// Write only errors
    #[arg(long, short)]
    quiet: bool,
}

fn parse_list(value: &str) -> Result<PathBuf, String> {
    match value {
        "" => Err("a path cannot be empty".into()),
        _ if value.contains("://") => {
            Err("this is an address. Download the list first: on a command line other users can read your login".into())
        }
        _ => Ok(value.into()),
    }
}

fn parse_time(value: &str) -> Result<Duration, String> {
    let (number, unit) = value.split_at(
        value
            .trim_end_matches(|letter: char| letter.is_ascii_alphabetic())
            .len(),
    );
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        _ => return Err("write a number with s, m or h behind it, such as 10m".into()),
    };
    let time = number
        .parse::<u64>()
        .ok()
        .and_then(|number| number.checked_mul(seconds));
    match time {
        Some(seconds @ 1..=86400) => Ok(Duration::from_secs(seconds)),
        _ => Err("must be between 1s and 24h".into()),
    }
}

fn parse_user_agent(value: &str) -> Result<String, String> {
    if value.is_empty() || !value.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
        return Err("must be plain letters, digits and signs".into());
    }
    Ok(value.into())
}

enum Failure {
    Output(io::Error),
    Told(String),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}

/// The words of the system, which may hold a path.
fn cause(error: &impl Display) -> String {
    foreign(&error.to_string())
}

fn failed(message: impl Display) -> Failure {
    Failure::Told(message.to_string())
}

/// Runs the program with the arguments of the process.
pub fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return explain(&error),
    };
    let loudness = match &cli.command {
        Command::Check(check) if check.volume.verbose => Loudness::Verbose,
        Command::Check(Check {
            volume: Volume { quiet: true, .. },
            ..
        })
        | Command::Clean(Clean { quiet: true, .. }) => Loudness::Quiet,
        _ => Loudness::Normal,
    };
    let mut console = Console::new(loudness);
    let result = match cli.command {
        Command::Check(check) => check::run(&check, &mut console),
        Command::Clean(clean) => clean::run(&clean, &mut console),
        Command::Completions { shell } => print(&completions(shell)).map(|()| ExitCode::SUCCESS),
        Command::Man { command } => manual(command)
            .and_then(|page| print(&page))
            .map(|()| ExitCode::SUCCESS),
    };
    match result {
        Ok(code) => code,
        Err(Failure::Output(error)) if error.kind() == io::ErrorKind::BrokenPipe => {
            ExitCode::SUCCESS
        }
        Err(Failure::Output(error)) => {
            console.complain(&format!("cannot write the output: {}", cause(&error)));
            ExitCode::from(NOT_FINISHED)
        }
        Err(Failure::Told(message)) => {
            console.complain(&message);
            ExitCode::from(NOT_FINISHED)
        }
    }
}

/// Prints help and version to stdout, and wrong usage to stderr with the usage
/// line, which the parser leaves out for some errors.
fn explain(error: &clap::Error) -> ExitCode {
    if !error.use_stderr() {
        return match print(error.to_string().as_bytes()) {
            Err(Failure::Output(error)) if error.kind() != io::ErrorKind::BrokenPipe => {
                ExitCode::from(NOT_FINISHED)
            }
            _ => ExitCode::SUCCESS,
        };
    }
    let mask = Mask::default();
    let message = error.to_string();
    let shown: Vec<String> = message.lines().map(|line| mask.show(line)).collect();
    let mut stderr = io::stderr();
    let _ = writeln!(stderr, "{}", shown.join("\n"));
    if !message.contains("Usage: ") {
        let _ = writeln!(stderr, "\n{}", usage());
    }
    ExitCode::from(WRONG_USAGE)
}

/// The usage line of the command that was given, or of the program.
fn usage() -> clap::builder::StyledStr {
    let mut program = Cli::command();
    program.build();
    let name = std::env::args_os().nth(1).unwrap_or_default();
    match program.find_subcommand_mut(name) {
        Some(command) => command.render_usage(),
        None => program.render_usage(),
    }
}

fn print(content: &[u8]) -> Result<(), Failure> {
    let mut out = io::stdout().lock();
    out.write_all(content)?;
    out.flush()?;
    Ok(())
}

fn completions(shell: clap_complete::Shell) -> Vec<u8> {
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut Cli::command(), "m3uprune", &mut script);
    script
}

fn manual(page: Option<Page>) -> Result<Vec<u8>, Failure> {
    let mut program = Cli::command().disable_help_subcommand(true);
    program.build();
    let name = match page {
        None => None,
        Some(Page::Check) => Some("check"),
        Some(Page::Clean) => Some("clean"),
    };
    let command = match name.and_then(|name| program.find_subcommand(name)) {
        Some(command) => command.clone(),
        None => program,
    };
    let mut page = Vec::new();
    clap_mangen::Man::new(command).render(&mut page)?;
    Ok(page)
}

fn count(number: usize, thing: &str) -> String {
    format!("{number} {thing}{}", if number == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_times() {
        assert_eq!(parse_time("90s"), Ok(Duration::from_secs(90)));
        assert_eq!(parse_time("24h"), Ok(Duration::from_hours(24)));
        for wrong in [
            "",
            "10",
            "m",
            "0s",
            "25h",
            "1.5m",
            "10 m",
            "10d",
            "99999999999999999999h",
            "-1m",
        ] {
            assert!(parse_time(wrong).is_err(), "{wrong}");
        }
    }
}
