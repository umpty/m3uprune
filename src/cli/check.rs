//! The command `check`.

use std::collections::{HashMap, HashSet};
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use signal_hook::consts::{SIGINT, SIGTERM};

use super::list::{List, findings, is_old, read_list, store};
use super::{Check, FOUND, Failure, KILLED_BY_SIGNAL, NOT_FINISHED, cause, count, failed};
use crate::account::Account;
use crate::check::{self, Event, Plan, Subject, now};
use crate::console::Console;
use crate::doubles::Likeness;
use crate::lane::{Round, Stop};
use crate::network::Settings;
use crate::playlist::Playlist;
use crate::report::{self, Finding};
use crate::store::{Results, Store};
use crate::text::foreign;
use crate::verdict::{History, Kind, Missing, in_words};

/// The results are written as a whole, so many of them are saved less often.
const SAVED_AT_MOST_EVERY: Duration = Duration::from_secs(5);
const RESULTS_SAVED_IN_A_SECOND: usize = 100;
/// What a channel that works takes, with the pause after it.
const TIME_FOR_A_CHANNEL: Duration = Duration::from_millis(1500);
const FULL_ACCOUNT_REST: Duration = Duration::from_secs(15);

pub(super) fn run(options: &Check, console: &mut Console) -> Result<ExitCode, Failure> {
    let list = read_list(&options.list, console)?;
    let selected = select(&list.playlist, &options.group)?;
    let store = store()?;
    let Some(_lock) = store.lock().map_err(|error| cannot_keep(&error))? else {
        return Err(failed(
            "another check is running. Two at once could use more connections than your account allows",
        ));
    };
    store.forget_old();
    let mut results = prepare(options, &store, &list.name)?;
    results.finished = None;
    let (subjects, of_channel) = subjects(&list, &selected);
    let signal = listen_to_signals()?;
    let mut log = Log::new(options, &list, &store, results, &subjects, &of_channel);
    log.save().map_err(|error| cannot_keep(&error))?;
    let known = log.histories.clone();
    let is_finished = check::check(subjects, plan(options), &known, |event| {
        if let Some(event) = event {
            log.write(event, console);
        }
        console.progress(|| log.progress.line());
        log.save_sometimes(console);
        signal.load(Ordering::Relaxed) == 0
    });
    console.clear();
    log.results.finished = is_finished.then(now);
    let saved = log.save();
    if !is_finished {
        saved.map_err(|error| cannot_keep(&error))?;
        let asked = log
            .histories
            .iter()
            .filter(|history| history.first.is_some())
            .count();
        let total = count(log.histories.len(), "channel");
        console.complain(&format!(
            "stopped after {asked} of {total}. --resume goes on from here"
        ));
        let number = u8::try_from(signal.load(Ordering::Relaxed)).unwrap_or_default();
        return Ok(ExitCode::from(KILLED_BY_SIGNAL + number));
    }
    let findings = findings(&list, &selected, options.again_after, |channel| {
        let subject = *of_channel.get(&channel)?;
        Some((log.histories[subject], log.missing.get(&subject).copied()))
    });
    let mut out = BufWriter::new(io::stdout().lock());
    if options.json {
        report::json(&mut out, &console.mask, &findings)?;
    } else {
        report::text(&mut out, &console.mask, &findings)?;
    }
    out.flush()?;
    saved.map_err(|error| cannot_keep(&error))?;
    let is_stopped = log
        .missing
        .values()
        .any(|missing| !matches!(missing, Missing::Stopped(Stop::Local)));
    Ok(ExitCode::from(judge(&findings, is_stopped)))
}

fn cannot_keep(error: &io::Error) -> Failure {
    failed(format!(
        "cannot keep the results: {}. With --resume, what was not kept is asked for again",
        cause(error)
    ))
}

fn plan(options: &Check) -> Plan {
    Plan {
        network: Settings {
            timeout: Duration::from_secs(options.timeout.into()),
            user_agent: options.user_agent.clone(),
            local: options.allow_local.clone(),
        },
        again_after: options.again_after,
        connections: options.connections.into(),
        full_account_rest: FULL_ACCOUNT_REST,
    }
}

fn listen_to_signals() -> Result<Arc<AtomicUsize>, Failure> {
    let signal = Arc::new(AtomicUsize::new(0));
    for (number, value) in [(SIGINT, 2), (SIGTERM, 15)] {
        signal_hook::flag::register_usize(number, Arc::clone(&signal), value)
            .map_err(|error| failed(format!("cannot listen to signals: {}", cause(&error))))?;
    }
    Ok(signal)
}

/// Everything that is learned during the check, in memory and on the disk.
struct Log<'a> {
    store: &'a Store,
    name: &'a str,
    results: Results,
    identities: Vec<String>,
    /// What to call each subject.
    lines: Vec<String>,
    histories: Vec<History>,
    missing: HashMap<usize, Missing>,
    progress: Progress,
    again_after: Duration,
    saved: Instant,
    is_changed: bool,
    has_complained: bool,
}

impl<'a> Log<'a> {
    fn new(
        options: &Check,
        list: &'a List,
        store: &'a Store,
        results: Results,
        subjects: &[Subject],
        of_channel: &HashMap<usize, usize>,
    ) -> Self {
        let identities: Vec<String> = subjects
            .iter()
            .map(|subject| subject.request.identity())
            .collect();
        let known = |identity: &String| {
            let history = results.get(identity).unwrap_or_default();
            start_again(history, options.again_after)
        };
        let histories: Vec<History> = identities.iter().map(known).collect();
        let new = histories
            .iter()
            .filter(|history| history.first.is_none())
            .count();
        Self {
            store,
            name: &list.name,
            results,
            lines: subject_lines(list, of_channel, subjects.len()),
            identities,
            histories,
            missing: HashMap::new(),
            progress: Progress::new(new),
            again_after: options.again_after,
            saved: Instant::now(),
            is_changed: false,
            has_complained: false,
        }
    }

    fn write(&mut self, event: Event, console: &mut Console) {
        tell(console, &event, &self.lines, self.again_after);
        self.progress.count(&event);
        match event {
            Event::Answer {
                subject,
                attempt,
                round,
            } => {
                self.histories[subject].record(attempt, round);
                self.keep(subject);
            }
            Event::Proven(subjects) => {
                for subject in subjects {
                    self.histories[subject].is_proven = true;
                    self.keep(subject);
                }
            }
            Event::Missing { subjects, why } => {
                self.missing
                    .extend(subjects.into_iter().map(|subject| (subject, why)));
            }
            Event::Account { .. } | Event::Again(_) | Event::Start { .. } => {}
        }
    }

    fn keep(&mut self, subject: usize) {
        self.is_changed = true;
        self.results
            .set(&self.identities[subject], self.histories[subject]);
    }

    fn save(&self) -> io::Result<()> {
        self.store.save(self.name, &self.results)
    }

    fn save_sometimes(&mut self, console: &mut Console) {
        let size =
            u64::try_from(self.results.len() / RESULTS_SAVED_IN_A_SECOND).unwrap_or(u64::MAX);
        let is_due = self.saved.elapsed() >= SAVED_AT_MOST_EVERY.max(Duration::from_secs(size));
        if !is_due || !self.is_changed {
            return;
        }
        self.is_changed = false;
        if let Err(error) = self.save()
            && !std::mem::replace(&mut self.has_complained, true)
        {
            console.complain(&format!(
                "cannot keep the results, the check goes on: {}",
                cause(&error)
            ));
        }
        self.saved = Instant::now();
    }
}

fn judge(findings: &[Finding<'_>], is_stopped: bool) -> u8 {
    let has = |kinds: &[Kind]| {
        findings
            .iter()
            .any(|finding| kinds.contains(&finding.verdict.kind))
    };
    let is_double = |finding: &Finding<'_>| {
        finding
            .double
            .is_some_and(|double| double.likeness == Likeness::SameStream)
    };
    if is_stopped {
        NOT_FINISHED
    } else if has(&[Kind::Dead, Kind::Refused]) || findings.iter().any(is_double) {
        FOUND
    } else if has(&[Kind::Unsure, Kind::Unchecked]) {
        NOT_FINISHED
    } else {
        0
    }
}

/// The channels in the groups that were asked for, or all.
fn select(playlist: &Playlist, groups: &[String]) -> Result<Vec<usize>, Failure> {
    for group in groups {
        if !playlist
            .channels
            .iter()
            .any(|channel| channel.groups.contains(group))
        {
            return Err(failed(format!(
                "no channel is in the group {}",
                foreign(group)
            )));
        }
    }
    let is_selected = |index: &usize| {
        groups.is_empty()
            || playlist.channels[*index]
                .groups
                .iter()
                .any(|group| groups.contains(group))
    };
    Ok((0..playlist.channels.len()).filter(is_selected).collect())
}

fn prepare(options: &Check, store: &Store, name: &str) -> Result<Results, Failure> {
    let new = || {
        Results::new(now(), options.again_after).map_err(|error| {
            failed(format!(
                "the system gives no random numbers: {}",
                cause(&error)
            ))
        })
    };
    if !options.resume {
        return new();
    }
    let known = store.load(name).map_err(|error| {
        failed(format!(
            "cannot go on with the last check: {}",
            cause(&error)
        ))
    })?;
    let Some(mut results) = known else {
        return Err(failed("there is no check of this list to go on with"));
    };
    if is_old(results.last_answer()) {
        return Err(failed(
            "the last answer of that check is more than a day old. Start again without --resume",
        ));
    }
    results.again_after = options.again_after;
    Ok(results)
}

/// Keeps what is certain, and the first of two times that a channel was gone.
fn start_again(history: History, again_after: Duration) -> History {
    let is_waiting = history.second.is_none()
        && history
            .first
            .is_some_and(|attempt| attempt.answer.is_gone());
    if history.is_settled(again_after) || is_waiting {
        history
    } else {
        History::default()
    }
}

/// One subject for all channels that ask for the same thing.
fn subjects(list: &List, selected: &[usize]) -> (Vec<Subject>, HashMap<usize, usize>) {
    let mut subjects: Vec<Subject> = Vec::new();
    let mut known: HashMap<String, usize> = HashMap::new();
    let mut of_channel = HashMap::new();
    for index in selected {
        let Ok(request) = &list.requests[*index] else {
            continue;
        };
        let subject = *known.entry(request.identity()).or_insert_with(|| {
            subjects.push(Subject {
                request: request.clone(),
                names: Vec::new(),
            });
            subjects.len() - 1
        });
        subjects[subject]
            .names
            .push(list.playlist.channels[*index].name.clone());
        of_channel.insert(*index, subject);
    }
    (subjects, of_channel)
}

fn subject_lines(list: &List, of_channel: &HashMap<usize, usize>, count: usize) -> Vec<String> {
    let mut lines = vec![String::new(); count];
    let mut channels: Vec<_> = of_channel.iter().collect();
    channels.sort_unstable_by(|one, other| other.cmp(one));
    for (channel, subject) in channels {
        let channel = &list.playlist.channels[*channel];
        lines[*subject] = format!("line {} {}", channel.line, foreign(&channel.name));
    }
    lines
}

fn tell(console: &mut Console, event: &Event, lines: &[String], again_after: Duration) {
    match event {
        Event::Answer {
            subject,
            attempt,
            round,
        } => {
            let again = if *round == Round::Second {
                " again"
            } else {
                ""
            };
            console.detail(&format!(
                "asked{again} {}: {}",
                lines[*subject], attempt.answer
            ));
        }
        Event::Account {
            host,
            account: Account::Open { most, in_use },
            width,
        } => {
            let allowed = if *most == 0 {
                "tells no limit".to_owned()
            } else {
                format!(
                    "allows {}, {in_use} in use",
                    count(*most as usize, "connection")
                )
            };
            let used = if *width == 1 {
                "one channel".to_owned()
            } else {
                format!("{width} channels")
            };
            console.note(&format!("{} {allowed}: {used} at a time", foreign(host)));
        }
        Event::Account {
            host,
            account: Account::Closed(why),
            ..
        } => console.complain(&format!("{}: {}", foreign(host), why.describe())),
        Event::Missing {
            subjects,
            why: why @ (Missing::Stopped(_) | Missing::InUse { .. }),
        } => {
            let first = subjects.first().map_or("", |subject| &lines[*subject]);
            console.complain(&format!("the provider of {first}: {why}"));
        }
        Event::Start { channels, longest } => {
            let time = TIME_FOR_A_CHANNEL * u32::try_from(*longest).unwrap_or(u32::MAX);
            console.note(&format!(
                "{} to ask for, at least {}. One that does not work takes longer",
                count(*channels, "channel"),
                in_words(time)
            ));
        }
        Event::Again(waiting) => {
            console.note(&format!(
                "{} did not work, asked for again {} after the first time",
                count(*waiting, "channel"),
                in_words(again_after)
            ));
        }
        Event::Missing { .. } | Event::Proven(_) => {}
    }
}

/// How far the check is, for the last line of a terminal.
struct Progress {
    asked: HashSet<usize>,
    total: usize,
    is_second: bool,
    started: Instant,
}

impl Progress {
    fn new(total: usize) -> Self {
        Self {
            asked: HashSet::new(),
            total,
            is_second: false,
            started: Instant::now(),
        }
    }

    fn count(&mut self, event: &Event) {
        match event {
            Event::Answer { subject, .. } => {
                self.asked.insert(*subject);
            }
            Event::Again(total) => {
                *self = Self {
                    is_second: true,
                    ..Self::new(*total)
                }
            }
            _ => {}
        }
    }

    fn line(&self) -> String {
        let asked = self.asked.len().min(self.total);
        let again = if self.is_second { " again" } else { "" };
        let left =
            self.started.elapsed().as_secs() * (self.total - asked) as u64 / (asked.max(1) as u64);
        let time = if asked < 5 || self.is_second {
            String::new()
        } else {
            format!(", about {} left", in_words(Duration::from_secs(left)))
        };
        format!("asked for {asked} of {} channels{again}{time}", self.total)
    }
}
