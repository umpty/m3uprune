//! The command `clean`.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::list::{List, findings, is_old, read_list, store};
use super::{Clean, Failure, cause, count, failed, print};
use crate::console::Console;
use crate::doubles::Likeness;
use crate::playlist::Playlist;
use crate::report::{self, Finding};
use crate::store::{Results, write_whole};
use crate::text::foreign;
use crate::verdict::Kind;

pub(super) fn run(options: &Clean, console: &mut Console) -> Result<ExitCode, Failure> {
    let list = read_list(&options.list, console)?;
    let output = match options.output.as_deref() {
        _ if options.dry_run => Output::None,
        None => Output::None,
        Some(path) if path == Path::new("-") => Output::Stdout,
        Some(path) => Output::File(target(path, &options.list, options.force)?),
    };
    let results = last_check(&list)?;
    let all: Vec<usize> = (0..list.playlist.channels.len()).collect();
    let findings = findings(&list, &all, results.again_after, |channel| {
        let request = list.requests[channel].as_ref().ok()?;
        Some((results.get(&request.identity())?, None))
    });
    let removed: HashSet<usize> = all
        .into_iter()
        .filter(|index| is_removed(&findings[*index], options))
        .collect();
    let kept = without(&list, &removed)?;
    let mut rows = Vec::new();
    for finding in findings
        .iter()
        .enumerate()
        .filter(|(index, _)| removed.contains(index))
        .map(|(_, finding)| finding)
    {
        report::removed(&mut rows, &console.mask, finding)?;
    }
    match output {
        Output::File((path, permissions)) => {
            write_whole(&path, &kept, permissions).map_err(|error| {
                failed(format!(
                    "cannot write {}: {}",
                    foreign(&path.display().to_string()),
                    cause(&error)
                ))
            })?;
            if !options.quiet {
                print(&rows)?;
            }
        }
        Output::Stdout => {
            print(&kept)?;
            String::from_utf8_lossy(&rows)
                .lines()
                .for_each(|row| console.note(&row));
        }
        Output::None => print(&rows)?,
    }
    summarize(&findings, &removed, options, console);
    Ok(ExitCode::SUCCESS)
}

enum Output {
    File((PathBuf, Option<fs::Permissions>)),
    Stdout,
    None,
}

fn last_check(list: &List) -> Result<Results, Failure> {
    let results = store()?
        .load(&list.name)
        .map_err(|error| failed(format!("cannot use the last check: {}", cause(&error))))?;
    let Some(results) = results else {
        return Err(failed(
            "this list was not checked yet. Run m3uprune check first",
        ));
    };
    match results.finished {
        None => Err(failed(
            "the last check of this list was not finished. Run m3uprune check with --resume first",
        )),
        Some(finished) if is_old(finished) => Err(failed(
            "the last check of this list is more than a day old. Run m3uprune check first",
        )),
        Some(_) => Ok(results),
    }
}

fn is_removed(finding: &Finding<'_>, options: &Clean) -> bool {
    let is_double = finding
        .double
        .is_some_and(|double| double.likeness == Likeness::SameStream);
    finding.verdict.kind == Kind::Dead || (is_double && !options.keep_doubles)
}

/// The new list. It is read once more, so that no channel goes with another.
fn without(list: &List, removed: &HashSet<usize>) -> Result<Vec<u8>, Failure> {
    let channels = &list.playlist.channels;
    if removed.len() == channels.len() {
        return Err(failed(
            "every channel would be removed, so nothing was written",
        ));
    }
    let kept = list.playlist.without(removed);
    let expected = channels
        .iter()
        .enumerate()
        .filter(|(index, _)| !removed.contains(index))
        .map(|(_, channel)| channel);
    let is_whole = Playlist::parse(kept.clone()).is_ok_and(|new| {
        new.channels
            .iter()
            .map(|channel| (&channel.address, &channel.name))
            .eq(expected.map(|channel| (&channel.address, &channel.name)))
    });
    if is_whole {
        Ok(kept)
    } else {
        Err(failed(
            "the new list would lose other channels as well, so nothing was written",
        ))
    }
}

fn summarize(
    findings: &[Finding<'_>],
    removed: &HashSet<usize>,
    options: &Clean,
    console: &mut Console,
) {
    let dead = findings
        .iter()
        .filter(|finding| finding.verdict.kind == Kind::Dead)
        .count();
    let done = if options.dry_run {
        "would remove"
    } else {
        "removed"
    };
    let doubles = count(removed.len() - dead, "double");
    console.note(&format!(
        "{done} {dead} dead and {doubles} of {}",
        count(findings.len(), "channel")
    ));
    let staying = |kind: Kind| {
        let left = findings
            .iter()
            .enumerate()
            .filter(|(index, _)| !removed.contains(index));
        let number = left
            .filter(|(_, finding)| finding.verdict.kind == kind)
            .count();
        (number > 0).then(|| format!("{number} {}", kind.label()))
    };
    let staying: Vec<String> = [Kind::Refused, Kind::Unsure, Kind::Unchecked]
        .into_iter()
        .filter_map(staying)
        .collect();
    if !staying.is_empty() {
        console.note(&format!("kept {}", staying.join(", ")));
    }
}

/// Where the new list goes, and the permissions of the file that is there.
fn target(
    output: &Path,
    input: &Path,
    force: bool,
) -> Result<(PathBuf, Option<fs::Permissions>), Failure> {
    let shown = foreign(&output.display().to_string());
    let data = match fs::metadata(output) {
        Err(error)
            if error.kind() == io::ErrorKind::NotFound && fs::symlink_metadata(output).is_err() =>
        {
            return Ok((output.to_owned(), None));
        }
        data => data.map_err(|error| failed(format!("cannot write {shown}: {}", cause(&error))))?,
    };
    let path = fs::canonicalize(output)
        .map_err(|error| failed(format!("cannot write {shown}: {}", cause(&error))))?;
    if fs::canonicalize(input).is_ok_and(|input| input == path) {
        return Err(failed(
            "the new list cannot take the place of the old one. Give another name",
        ));
    }
    if !data.is_file() {
        return Err(failed(format!("{shown} is not a regular file")));
    }
    if !force {
        return Err(failed(format!("{shown} exists. --force replaces it")));
    }
    Ok((path, Some(data.permissions())))
}
