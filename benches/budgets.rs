//! Measures the budgets of `docs/brief.md` and fails when one is exceeded.
#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

const BINARY: &str = env!("CARGO_BIN_EXE_m3uprune");
const CHANNELS: usize = 50_000;
const STARTS: usize = 200;
const ROUNDS: usize = 5;
const MAX_START: Duration = Duration::from_millis(50);
const MAX_CLEAN: Duration = Duration::from_secs(1);
const MAX_RESIDENT_MIB: u64 = 150;

fn main() -> ExitCode {
    match measure() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) | Err(_) => ExitCode::FAILURE,
    }
}

/// Returns whether every budget is met.
fn measure() -> io::Result<bool> {
    let mut out = io::stdout().lock();
    let directory = tempfile::tempdir()?;
    let place = directory.path();
    let mut starts: Vec<Duration> = (0..STARTS).map(|_| time(place, &["--version"])).collect();
    starts.sort();
    let start = starts[STARTS * 99 / 100];
    writeln!(
        out,
        "start, 99th percentile: {start:?}, maximum: {:?}",
        starts[STARTS - 1]
    )?;

    fs::write(place.join("list.m3u"), list())?;
    let check = time(place, &["check", "list.m3u"]);
    writeln!(
        out,
        "check of {CHANNELS} channels that cannot be asked: {check:?}"
    )?;
    let cleaning = ["clean", "list.m3u", "-o", "new.m3u", "--force"];
    let clean = (0..ROUNDS)
        .map(|_| time(place, &cleaning))
        .min()
        .unwrap_or_default();
    writeln!(
        out,
        "clean of {CHANNELS} channels, best of {ROUNDS}: {clean:?}"
    )?;
    let resident = resident_mib(place, &cleaning);
    writeln!(out, "resident memory of clean: {resident:?} MiB")?;

    let is_within = start < MAX_START
        && clean < MAX_CLEAN
        && resident.is_some_and(|mib| mib < MAX_RESIDENT_MIB);
    writeln!(
        out,
        "{}",
        if is_within {
            "within budget"
        } else {
            "OVER BUDGET"
        }
    )?;
    Ok(is_within)
}

/// Channels at an address of the own network, which is not asked, so that only
/// the work on the list is measured. Every tenth one is a double.
fn list() -> String {
    let mut list = "#EXTM3U\n".to_owned();
    for number in 0..CHANNELS {
        let stream = if number % 10 == 9 { number - 9 } else { number };
        let _ = writeln!(
            list,
            "#EXTINF:-1 tvg-id=\"channel{number}.example\" tvg-logo=\"http://logo.example/{number}.png\" group-title=\"Group {}\",Channel {number} HD\nhttp://127.0.0.1/live/username/password/{stream}.ts",
            number / 100
        );
    }
    list
}

fn command(place: &Path, program: &str, arguments: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(place)
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for name in ["HOME", "XDG_STATE_HOME", "LOCALAPPDATA"] {
        command.env(name, place);
    }
    command
}

fn time(place: &Path, arguments: &[&str]) -> Duration {
    let start = Instant::now();
    let output = command(place, BINARY, arguments)
        .output()
        .expect("the program starts");
    assert!(
        output.status.code().is_some_and(|code| code != 2),
        "{arguments:?}"
    );
    start.elapsed()
}

/// Asks the `time` of the system, which reports bytes on macOS and KiB on Linux.
fn resident_mib(place: &Path, arguments: &[&str]) -> Option<u64> {
    let (option, label, unit) = if cfg!(target_os = "macos") {
        ("-l", "maximum resident set size", 1024 * 1024)
    } else {
        ("-v", "Maximum resident set size", 1024)
    };
    let all = [&[option, BINARY], arguments].concat();
    let output = command(place, "/usr/bin/time", &all).output().ok()?;
    let report = String::from_utf8(output.stderr).ok()?;
    let line = report.lines().find(|line| line.contains(label))?;
    let number = line
        .split_whitespace()
        .find_map(|word| word.parse::<u64>().ok())?;
    Some(number / unit)
}
