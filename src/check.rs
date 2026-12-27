//! Checks a whole list: each provider on its own, many providers at once.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::account::{self, Account};
use crate::answer::Answer;
use crate::doubles::name_without_quality;
use crate::lane::{Lane, Patience, Provider, Round, Stop};
use crate::network::{Network, Settings};
use crate::probe::{Outcome, probe};
use crate::request::{Login, Request};
use crate::verdict::{Attempt, History, Missing};

const MOST_PROVIDERS_AT_ONCE: usize = 16;
/// How often a full account is asked again before it is left alone.
const LOOKS_AT_A_FULL_ACCOUNT: u32 = 8;
const STEP: Duration = Duration::from_millis(100);

/// What a lane asks once more.
#[derive(Default)]
struct Again {
    /// Channels that were gone, for which the second answer decides.
    missing: Vec<usize>,
    others: Vec<usize>,
}

impl Again {
    fn first(&self) -> Option<usize> {
        self.missing.first().or(self.others.first()).copied()
    }

    fn len(&self) -> usize {
        self.missing.len() + self.others.len()
    }
}

/// One thing to watch, however often it is in the list.
#[derive(Clone)]
pub struct Subject {
    pub request: Request,
    /// The names it has in the list.
    pub names: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub network: Settings,
    pub again_after: Duration,
    /// The most connections to one provider, if its account allows them.
    pub connections: usize,
    pub full_account_rest: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Answer {
        subject: usize,
        attempt: Attempt,
        round: Round,
    },
    Proven(Vec<usize>),
    Account {
        host: String,
        account: Account,
        width: usize,
    },
    /// These channels will not be asked anymore.
    Missing {
        subjects: Vec<usize>,
        why: Missing,
    },
    /// So many channels are asked for, at most so many of them in turn.
    Start {
        channels: usize,
        longest: usize,
    },
    /// The first round is over, and this many channels are asked once more.
    Again(usize),
}

struct Shared {
    subjects: Vec<Subject>,
    /// A number for the server of each subject.
    servers: Vec<usize>,
    plan: Plan,
    network: Network,
    is_stopped: Arc<AtomicBool>,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// Watches every subject that is not settled yet. Everything that is learned is
/// told as an event, at least once every `STEP`. Returns false when `tell` asked
/// to stop, and leaves the connections that are open then to the end of the
/// program.
pub fn check(
    subjects: Vec<Subject>,
    plan: Plan,
    known: &[History],
    mut tell: impl FnMut(Option<Event>) -> bool,
) -> bool {
    let is_stopped = Arc::new(AtomicBool::new(false));
    let network = Network::new(&plan.network);
    let shared = Arc::new(Shared {
        servers: servers(&subjects),
        subjects,
        plan,
        network,
        is_stopped: Arc::clone(&is_stopped),
    });
    let mut histories = known.to_vec();
    let again_after = shared.plan.again_after;
    let lanes = lanes(&shared.subjects, &shared.servers, &histories, again_after);
    let new = lanes.iter().map(|(lane, _)| lane.new.len());
    let channels: usize = new.clone().sum();
    let longest = new
        .max()
        .unwrap_or(0)
        .max(channels.div_ceil(MOST_PROVIDERS_AT_ONCE));
    if channels > 0 && !tell(Some(Event::Start { channels, longest })) {
        return false;
    }
    let first = start(&shared, lanes, Vec::new());
    let Some(lanes) = listen(&first, &mut histories, &mut tell) else {
        is_stopped.store(true, Ordering::Relaxed);
        return false;
    };
    let mut again: Vec<(Lane, Again)> = Vec::new();
    for lane in lanes {
        let is_waiting = |subject: &usize| {
            let history = &histories[*subject];
            history.first.is_some() && !history.is_settled(again_after)
        };
        let is_missing = |subject: &usize| {
            histories[*subject]
                .first
                .is_some_and(|attempt| attempt.answer.is_gone())
        };
        let mut waiting: Vec<usize> = lane.channels.iter().copied().filter(is_waiting).collect();
        waiting.sort_by_key(|subject| histories[*subject].first.map(|attempt| attempt.at));
        let (missing, others) = waiting.into_iter().partition(is_missing);
        let asked = Again { missing, others };
        if asked.len() > 0 {
            again.push((lane, asked));
        }
    }
    let first_asked = |again: &Again| histories[again.first()?].first.map(|attempt| attempt.at);
    again.sort_by_key(|(_, again)| first_asked(again));
    let count = again.iter().map(|(_, again)| again.len()).sum();
    if count == 0 {
        return true;
    }
    if !tell(Some(Event::Again(count))) {
        return false;
    }
    let due = histories
        .iter()
        .map(|history| history.first.map_or(0, |attempt| attempt.at))
        .collect();
    let is_finished = listen(&start(&shared, again, due), &mut histories, &mut tell).is_some();
    is_stopped.store(true, Ordering::Relaxed);
    is_finished
}

/// Passes on what the threads tell until the last one is done, and returns the
/// lanes that came to their end. Nothing is returned when `tell` asked to stop.
fn listen(
    receiver: &Receiver<Told>,
    histories: &mut [History],
    tell: &mut impl FnMut(Option<Event>) -> bool,
) -> Option<Vec<Lane>> {
    let mut finished = Vec::new();
    loop {
        let event = match receiver.recv_timeout(STEP) {
            Ok(Told::Event(event)) => Some(event),
            Ok(Told::Finished(lane)) => {
                finished.push(*lane);
                continue;
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Some(finished),
        };
        match &event {
            Some(Event::Answer {
                subject,
                attempt,
                round,
            }) => histories[*subject].record(*attempt, *round),
            Some(Event::Proven(subjects)) => {
                for subject in subjects {
                    histories[*subject].is_proven = true;
                }
            }
            _ => {}
        }
        if !tell(event) {
            return None;
        }
    }
}

enum Told {
    Event(Event),
    Finished(Box<Lane>),
}

/// Lets a number of threads work on the lanes. The first round has no times at
/// which channels were asked before.
fn start(shared: &Arc<Shared>, lanes: Vec<(Lane, Again)>, asked_at: Vec<u64>) -> Receiver<Told> {
    let (sender, receiver) = mpsc::channel();
    let threads = lanes.len().min(MOST_PROVIDERS_AT_ONCE);
    let lanes = Arc::new(Mutex::new(VecDeque::from(lanes)));
    let asked_at = Arc::new(asked_at);
    for _ in 0..threads {
        let (shared, lanes, sender, asked_at) = (
            Arc::clone(shared),
            Arc::clone(&lanes),
            sender.clone(),
            Arc::clone(&asked_at),
        );
        thread::spawn(move || {
            loop {
                let next = lanes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .pop_front();
                let Some((lane, again)) = next else { return };
                if shared.is_stopped.load(Ordering::Relaxed) {
                    return;
                }
                Worker {
                    shared: &shared,
                    sender: &sender,
                    asked_at: &asked_at,
                }
                .work(lane, &again);
            }
        });
    }
    receiver
}

struct Worker<'a> {
    shared: &'a Shared,
    sender: &'a Sender<Told>,
    asked_at: &'a [u64],
}

impl Worker<'_> {
    fn tell(&self, event: Event) {
        // Nobody listens anymore when the check was stopped.
        let _ = self.sender.send(Told::Event(event));
    }

    fn work(&mut self, mut lane: Lane, again: &Again) {
        let is_first = self.asked_at.is_empty();
        let result = if is_first {
            self.open_accounts(&mut lane)
                .and_then(|()| lane.first_round(self).map_err(Missing::Stopped))
        } else if let Some(first) = again.first() {
            let is_going_on = self.rest_until_due(first);
            let opened = if is_going_on {
                self.open_accounts(&mut lane)
            } else {
                Err(Missing::Stopped(Stop::Interrupted))
            };
            opened.and_then(|()| {
                lane.second_round(self, &again.missing, &again.others)
                    .map_err(Missing::Stopped)
            })
        } else {
            Ok(())
        };
        match result {
            Err(Missing::Stopped(Stop::Interrupted)) => {}
            Err(why) => self.tell(Event::Missing {
                subjects: lane.channels,
                why,
            }),
            Ok(()) => {
                let _ = self.sender.send(Told::Finished(Box::new(lane)));
            }
        }
    }

    /// Asks each account of a lane how much it allows, and waits a while for a
    /// connection when all of them are in use.
    fn open_accounts(&mut self, lane: &mut Lane) -> Result<(), Missing> {
        let mut widths = Vec::new();
        let mut allowed = Vec::new();
        let mut known: HashSet<(String, &Login)> = HashSet::new();
        let mut closed: Vec<(usize, Missing)> = Vec::new();
        let shared = self.shared;
        for subject in lane.channels.clone() {
            let request = &shared.subjects[subject].request;
            let Some(login) = &request.login else {
                continue;
            };
            if !known.insert((request.host(), login)) {
                continue;
            }
            let account = self.account(request)?;
            let width = match account {
                Some(Account::Closed(why)) => {
                    closed.push((subject, Missing::Closed(why)));
                    0
                }
                Some(account) => usize::try_from(account.free())
                    .unwrap_or(1)
                    .min(shared.plan.connections),
                None => 1,
            };
            // In the second round it was told already.
            if let Some(account) = account
                && self.asked_at.is_empty()
            {
                self.tell(Event::Account {
                    host: request.host(),
                    account,
                    width,
                });
            }
            widths.push(width);
            allowed.push(account.and_then(Account::allowed));
        }
        for (subject, why) in closed {
            let request = &shared.subjects[subject].request;
            let is_of_account = |subject: &usize| {
                let other = &shared.subjects[*subject].request;
                other.login == request.login && other.host() == request.host()
            };
            let subjects: Vec<usize> = lane
                .channels
                .iter()
                .copied()
                .filter(is_of_account)
                .collect();
            lane.channels.retain(|subject| !subjects.contains(subject));
            self.tell(Event::Missing { subjects, why });
        }
        // Several accounts at one provider are asked in turn, as one.
        lane.width = if let [width] = widths[..] {
            width.max(1)
        } else {
            1
        };
        lane.allowed = if let [allowed] = allowed[..] {
            allowed
        } else {
            None
        };
        Ok(())
    }

    fn account(&mut self, request: &Request) -> Result<Option<Account>, Missing> {
        let mut account = account::read(&self.shared.network, request);
        for _ in 0..LOOKS_AT_A_FULL_ACCOUNT {
            if !account.is_some_and(Account::is_full) {
                return Ok(account);
            }
            if !self.rest(self.shared.plan.full_account_rest) {
                return Err(Missing::Stopped(Stop::Interrupted));
            }
            account = account::read(&self.shared.network, request);
        }
        match account {
            Some(Account::Open { most, .. }) if account.is_some_and(Account::is_full) => {
                Err(Missing::InUse { most })
            }
            account => Ok(account),
        }
    }
}

impl Provider for Worker<'_> {
    fn ask(&mut self, channels: &[usize], patience: Patience) -> Vec<Outcome> {
        let shared = self.shared;
        let watch =
            |subject: usize| probe(&shared.network, &shared.subjects[subject].request, patience);
        if let [only] = channels {
            return vec![watch(*only)];
        }
        thread::scope(|scope| {
            let threads: Vec<_> = channels
                .iter()
                .map(|subject| scope.spawn(|| watch(*subject)))
                .collect();
            let outcomes = threads
                .into_iter()
                .map(|thread| thread.join().unwrap_or_else(|_| Answer::Protocol.into()));
            outcomes.collect()
        })
    }

    fn rest(&mut self, time: Duration) -> bool {
        let end = Instant::now() + time;
        loop {
            if self.shared.is_stopped.load(Ordering::Relaxed) {
                return false;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            thread::sleep(left.min(STEP));
        }
    }

    fn rest_until_due(&mut self, channel: usize) -> bool {
        let again_after = self.shared.plan.again_after;
        let Some(asked_at) = self.asked_at.get(channel) else {
            return true;
        };
        let due = asked_at.saturating_add(again_after.as_secs());
        // When the clock was set back, the whole time is waited once more.
        let left = Duration::from_secs(due.saturating_sub(now())).min(again_after);
        left.is_zero() || (self.rest(left) && self.rest_until_due(channel))
    }

    fn record(&mut self, channel: usize, answer: Answer, round: Round) {
        self.tell(Event::Answer {
            subject: channel,
            attempt: Attempt { answer, at: now() },
            round,
        });
    }

    fn prove(&mut self, channels: &[usize]) {
        self.tell(Event::Proven(channels.to_vec()));
    }

    fn server(&self, channel: usize) -> usize {
        self.shared.servers[channel]
    }

    fn is_same_channel(&self, one: usize, other: usize) -> bool {
        let (one, other) = (&self.shared.subjects[one], &self.shared.subjects[other]);
        let is_same_stream = one.request.stream.is_some()
            && one.request.stream == other.request.stream
            && one.request.login == other.request.login;
        let names = |subject: &Subject| -> HashSet<String> {
            subject
                .names
                .iter()
                .map(|name| name_without_quality(name))
                .filter(|name| !name.is_empty())
                .collect()
        };
        is_same_stream || !names(one).is_disjoint(&names(other))
    }
}

fn servers(subjects: &[Subject]) -> Vec<usize> {
    let mut known: HashMap<(String, Option<u16>), usize> = HashMap::new();
    let number = |subject: &Subject| {
        let next = known.len();
        let port = subject.request.url.port_or_known_default();
        *known.entry((subject.request.host(), port)).or_insert(next)
    };
    subjects.iter().map(number).collect()
}

/// Divides the subjects over providers. Servers with the same login are one
/// provider, and so are all logins at one server.
fn lanes(
    subjects: &[Subject],
    servers: &[usize],
    known: &[History],
    quiet: Duration,
) -> Vec<(Lane, Again)> {
    let mut parents: Vec<usize> = (0..subjects.len()).collect();
    let mut hosts: HashMap<String, usize> = HashMap::new();
    let mut logins: HashMap<&Login, usize> = HashMap::new();
    for (index, subject) in subjects.iter().enumerate() {
        let by_host = *hosts.entry(subject.request.host()).or_insert(index);
        join(&mut parents, index, by_host);
        if let Some(login) = &subject.request.login {
            let by_login = *logins.entry(login).or_insert(index);
            join(&mut parents, index, by_login);
        }
    }
    let mut places: HashMap<usize, usize> = HashMap::new();
    let mut lanes: Vec<Vec<usize>> = Vec::new();
    for index in 0..subjects.len() {
        let root = root(&mut parents, index);
        let place = *places.entry(root).or_insert_with(|| {
            lanes.push(Vec::new());
            lanes.len() - 1
        });
        lanes[place].push(index);
    }
    let lane = |members: Vec<usize>| {
        let new = members
            .iter()
            .copied()
            .filter(|index| known[*index].first.is_none())
            .collect();
        let working: Vec<(usize, usize)> = members
            .iter()
            .copied()
            .filter(|index| known[*index].works())
            .map(|index| (servers[index], index))
            .collect();
        (Lane::new(members, new, &working, quiet), Again::default())
    };
    lanes.into_iter().map(lane).collect()
}

fn root(parents: &mut [usize], mut index: usize) -> usize {
    while parents[index] != index {
        parents[index] = parents[parents[index]];
        index = parents[index];
    }
    index
}

fn join(parents: &mut [usize], one: usize, other: usize) {
    let (one, other) = (root(parents, one), root(parents, other));
    parents[one.max(other)] = one.min(other);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playlist::Channel;

    fn subject(address: &str) -> Subject {
        let channel = Channel {
            address: address.into(),
            ..Channel::default()
        };
        Subject {
            request: Request::new(&channel).ok().unwrap(),
            names: Vec::new(),
        }
    }

    #[test]
    fn one_provider_is_one_lane() {
        let subjects: Vec<Subject> = [
            "http://a/live/john/secret/1.ts",
            "http://b/live/jane/secret/1.ts",
            "http://c/1.ts",
            "http://b/live/john/secret/2.ts",
            "https://c:8443/2.ts",
        ]
        .map(subject)
        .into();
        let lanes: Vec<_> = lanes(
            &subjects,
            &servers(&subjects),
            &[History::default(); 5],
            Duration::ZERO,
        )
        .into_iter()
        .map(|(lane, _)| lane.channels)
        .collect();
        assert_eq!(lanes, [vec![0, 1, 3], vec![2, 4]]);
    }
}
