//! Reads the list that both commands work on.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

use super::{Failure, cause, failed};
use crate::check::now;
use crate::console::Console;
use crate::doubles::{self, Double};
use crate::playlist::Playlist;
use crate::report::Finding;
use crate::request::{Request, Skip, secrets};
use crate::store::Store;
use crate::text::{Mask, foreign};
use crate::verdict::{History, Kind, Missing, Reason, Verdict};

const LONGEST_LIST: u64 = 512 * 1024 * 1024;
/// A channel that was dead yesterday may be back.
const LONGEST_AGE: Duration = Duration::from_hours(24);

/// A list that was read, with what is known without asking anybody.
pub(super) struct List {
    pub(super) playlist: Playlist,
    pub(super) requests: Vec<Result<Request, Skip>>,
    pub(super) doubles: Vec<Option<Double>>,
    /// Where the results of its check are kept.
    pub(super) name: String,
}

pub(super) fn read_list(path: &Path, console: &mut Console) -> Result<List, Failure> {
    let is_stdin = path == Path::new("-");
    let shown = if is_stdin {
        "standard input".into()
    } else {
        foreign(&path.display().to_string())
    };
    let read = || -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        if is_stdin {
            io::stdin()
                .lock()
                .take(LONGEST_LIST + 1)
                .read_to_end(&mut bytes)?;
        } else {
            File::open(path)?
                .take(LONGEST_LIST + 1)
                .read_to_end(&mut bytes)?;
        }
        Ok(bytes)
    };
    let bytes =
        read().map_err(|error| failed(format!("cannot read {shown}: {}", cause(&error))))?;
    if bytes.len() as u64 > LONGEST_LIST {
        return Err(failed(format!("{shown} is larger than 512 MiB")));
    }
    let name = if is_stdin {
        Store::name(&bytes)
    } else {
        let path = fs::canonicalize(path)
            .map_err(|error| failed(format!("cannot read {shown}: {}", cause(&error))))?;
        Store::name(path.as_os_str().as_encoded_bytes())
    };
    let playlist = Playlist::parse(bytes).map_err(|reason| failed(format!("{shown} {reason}")))?;
    console.mask = Mask::new(secrets(&playlist.channels));
    let requests: Vec<_> = playlist.channels.iter().map(Request::new).collect();
    let known: Vec<Option<Request>> = requests
        .iter()
        .map(|request| request.as_ref().ok().cloned())
        .collect();
    let doubles = doubles::find(&playlist.channels, &known);
    Ok(List {
        playlist,
        requests,
        doubles,
        name,
    })
}

pub(super) fn store() -> Result<Store, Failure> {
    Store::of_user(|name| std::env::var_os(name))
        .ok_or_else(|| failed("there is no directory to keep results in, because HOME is not set"))
}

pub(super) fn is_old(time: u64) -> bool {
    now().abs_diff(time) > LONGEST_AGE.as_secs()
}

pub(super) fn findings<'a>(
    list: &'a List,
    selected: &[usize],
    again_after: Duration,
    history: impl Fn(usize) -> Option<(History, Option<Missing>)>,
) -> Vec<Finding<'a>> {
    let finding = |index: &usize| {
        let request = &list.requests[*index];
        let (history, missing) = history(*index).unwrap_or_default();
        let verdict = match request {
            Err(skip) => Verdict {
                kind: Kind::Unchecked,
                reason: Reason::Missing(Missing::Skipped(*skip)),
            },
            Ok(_) => history.verdict(again_after, missing.unwrap_or(Missing::NotReached)),
        };
        let double = list.doubles[*index];
        Finding {
            channel: &list.playlist.channels[*index],
            request: request.as_ref().ok(),
            verdict,
            history,
            double,
            double_line: double.map(|double| list.playlist.channels[double.of].line),
        }
    };
    selected.iter().map(finding).collect()
}
