//! Asks one provider for its channels, at the speed that it turns out to bear.
//!
//! Everything that can go wrong because of the limit of an account shows as a
//! refusal of a channel that works. So no refusal is believed before a channel
//! that worked a moment ago has worked again.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::mem::discriminant;
use std::time::Duration;

use crate::answer::Answer;
use crate::probe::{Mark, Outcome};

const FIRST_PAUSE: Duration = Duration::from_secs(1);
/// Longer than any time that a closed connection is known to count.
const LONGEST_PAUSE: Duration = Duration::from_secs(300);
/// The rest before a second no, on top of what the provider was seen to need.
const QUIET: Duration = Duration::from_secs(60);
/// A provider that asks for more rest than this is left alone.
const LONGEST_RETRY_AFTER: Duration = Duration::from_secs(300);
/// Answers in a row that may point to a limit, after which it is over.
const MOST_MISSES: u32 = 10;
const ATTEMPTS_WITHOUT_PROOF: u32 = 3;
/// Equal refusals in a row that are believed on the proof of the first one.
const LONGEST_STREAK: u32 = 3;
/// Channels in a row that were gone, after which one that works is watched.
const GONE_BEFORE_PROOF: usize = 8;
/// Second answers that one proof is good for.
const DECIDED_AT_ONCE: usize = 20;
const GONE_WITHOUT_PROOF: usize = 50;
const MOST_PROOFS: usize = 3;
/// Channels in a row that have to work before a shorter pause is tried.
const WORKING_BEFORE_FASTER: u32 = 20;
/// Connections that an account may allow when it does not tell.
const ALLOWED_AT_MOST: usize = 5;
/// More are not needed to rule out a limit.
const MOST_ALLOWED: usize = 20;
/// When at least one in so many of the channels that were gone comes back, the
/// first no had another cause, and so may the second one.
const COMING_BACK: usize = 2;
/// Channels that took all the time in the second round, after which the others
/// get less.
const PATIENT: u32 = 20;

/// The world as a lane sees it.
pub trait Provider {
    /// Watches channels at the same time, each for a moment.
    fn ask(&mut self, channels: &[usize], patience: Patience) -> Vec<Outcome>;
    /// Does nothing for a while. Returns whether to go on after it.
    fn rest(&mut self, time: Duration) -> bool;
    /// Rests until it is time to ask this channel again.
    fn rest_until_due(&mut self, channel: usize) -> bool;
    fn record(&mut self, channel: usize, answer: Answer, round: Round);
    /// The last answer of these channels has no other cause than the channel.
    fn prove(&mut self, channels: &[usize]);
    /// Whether two channels may well be the same, so that equal streams are no
    /// sign of a notice.
    fn is_same_channel(&self, one: usize, other: usize) -> bool;
    /// A number for the server that has this channel.
    fn server(&self, channel: usize) -> usize;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Round {
    First,
    Second,
}

/// How long to wait for an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Patience {
    Short,
    Full,
}

/// Why a provider was not asked any further.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Interrupted,
    /// Ten answers in a row that may point to a limit. The last one is here.
    Misses(Answer),
    /// It asked for a long rest.
    RetryAfter(Duration),
    /// Nothing works, so that the account or the server is the problem.
    NothingWorks,
    /// A connection counts for longer than anybody wants to wait.
    LongHold,
    /// It was asked far more often than it has channels.
    Contradictions,
    /// The server is in the own network, and was not allowed.
    Local,
}

/// How well a pause is known to be long enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Certainty {
    Likely,
    Sure,
}

/// Whether a provider gives a channel that worked before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Health {
    Well,
    /// There is no such channel.
    Unknown,
}

pub struct Lane {
    pub channels: Vec<usize>,
    /// The ones that were not asked before.
    pub new: Vec<usize>,
    /// How many channels are watched at the same time.
    pub width: usize,
    /// The connections that the account allows, when it tells.
    pub allowed: Option<usize>,
    quiet: Duration,
    /// The time between the end of a stream and the start of the next one.
    pause: Duration,
    /// The time since the end of the last stream, or more.
    since_stream: Option<Duration>,
    extra_rest: Duration,
    last: Option<Answer>,
    /// The shortest time after a stream at which the next one was given.
    enough: Option<Duration>,
    /// It said of a channel that works that it is gone. So this answer says
    /// nothing about a channel here, and none is called dead.
    denies: bool,
    /// Whether the pause was looked for since then, which is done once.
    has_searched: bool,
    /// The most questions in both rounds together, whatever the answers are.
    pub most_questions: usize,
    /// Channels that worked, for each server, the last one first.
    proofs: BTreeMap<usize, VecDeque<usize>>,
    worked: HashSet<usize>,
    was_gone: HashSet<usize>,
    came_back: usize,
    asked: usize,
    misses: u32,
    streak: Option<(Answer, u32)>,
    gone: usize,
    without_answer: u32,
    working: u32,
    working_before_faster: u32,
    /// The pause that was enough before a shorter one was tried.
    slower: Option<Duration>,
    seen: HashMap<Mark, usize>,
    notices: HashSet<Mark>,
}

struct Run<'a, P> {
    lane: &'a mut Lane,
    provider: &'a mut P,
    round: Round,
    queue: VecDeque<usize>,
    attempts: HashMap<usize, u32>,
}

impl Lane {
    /// Of the channels, `new` have to be asked, and `working` worked in a check
    /// that this one goes on with. A shorter `quiet` makes a second no less
    /// certain.
    pub fn new(
        channels: Vec<usize>,
        new: Vec<usize>,
        working: &[(usize, usize)],
        quiet: Duration,
    ) -> Self {
        let mut proofs: BTreeMap<usize, VecDeque<usize>> = BTreeMap::new();
        for (server, channel) in working {
            let known = proofs.entry(*server).or_default();
            known.push_front(*channel);
            known.truncate(MOST_PROOFS);
        }
        Self {
            most_questions: 10 * channels.len() + 200,
            channels,
            new,
            width: 1,
            allowed: None,
            quiet: quiet.min(QUIET),
            pause: FIRST_PAUSE,
            since_stream: None,
            extra_rest: Duration::ZERO,
            last: None,
            enough: None,
            denies: false,
            has_searched: false,
            proofs,
            worked: working.iter().map(|(_, channel)| *channel).collect(),
            was_gone: HashSet::new(),
            came_back: 0,
            asked: 0,
            misses: 0,
            streak: None,
            gone: 0,
            without_answer: 0,
            working: 0,
            working_before_faster: WORKING_BEFORE_FASTER,
            slower: None,
            seen: HashMap::new(),
            notices: HashSet::new(),
        }
    }

    /// Asks for each channel once, and again where the answer may have come
    /// from a limit.
    pub fn first_round(&mut self, provider: &mut impl Provider) -> Result<(), Stop> {
        let channels: HashSet<usize> = self.channels.iter().copied().collect();
        let queue = self
            .new
            .iter()
            .copied()
            .filter(|channel| channels.contains(channel))
            .collect();
        Run::new(self, provider, Round::First, queue).go()
    }

    /// Asks later once more for the channels that did not work, first for those
    /// that were `missing`.
    pub fn second_round(
        &mut self,
        provider: &mut impl Provider,
        missing: &[usize],
        others: &[usize],
    ) -> Result<(), Stop> {
        (self.misses, self.streak, self.gone, self.without_answer) = (0, None, 0, 0);
        self.was_gone.extend(missing);
        if self.proofs.is_empty() {
            self.pause = FIRST_PAUSE;
        }
        let mut servers: Vec<(usize, Vec<usize>)> = Vec::new();
        for channel in missing {
            let server = provider.server(*channel);
            match servers.iter_mut().find(|(known, _)| *known == server) {
                Some((_, channels)) => channels.push(*channel),
                None => servers.push((server, vec![*channel])),
            }
        }
        let mut run = Run::new(self, provider, Round::Second, VecDeque::new());
        let mut believed = Vec::new();
        for (server, channels) in servers {
            run.decide(server, channels, &mut believed)?;
        }
        let is_limit = run.lane.came_back * COMING_BACK >= missing.len() && run.lane.came_back > 0;
        if !run.lane.denies && !is_limit {
            run.provider.prove(&believed);
        }
        run.queue.extend(others);
        run.go()
    }
}

fn longer(pause: Duration) -> Duration {
    (pause * 2).min(LONGEST_PAUSE)
}

impl<'a, P: Provider> Run<'a, P> {
    fn new(lane: &'a mut Lane, provider: &'a mut P, round: Round, queue: VecDeque<usize>) -> Self {
        Self {
            lane,
            provider,
            round,
            queue,
            attempts: HashMap::new(),
        }
    }

    fn go(&mut self) -> Result<(), Stop> {
        while !self.queue.is_empty() {
            let batch = self.next_batch();
            self.wait_until_due(&batch)?;
            let gap = self.lane.pause;
            let answers = self.attempt(&batch, gap)?;
            for (channel, answer) in batch.into_iter().zip(answers) {
                self.judge(channel, answer, gap)?;
            }
        }
        Ok(())
    }

    fn judge(&mut self, channel: usize, answer: Answer, gap: Duration) -> Result<(), Stop> {
        if answer.is_trouble() {
            self.settle(channel, answer)
        } else if answer.is_denial() {
            self.doubt(channel, answer, gap)
        } else {
            Ok(())
        }
    }

    fn wait_until_due(&mut self, channels: &[usize]) -> Result<(), Stop> {
        let is_first = self.round == Round::First;
        if is_first
            || channels
                .iter()
                .all(|channel| self.provider.rest_until_due(*channel))
        {
            Ok(())
        } else {
            Err(Stop::Interrupted)
        }
    }

    /// While nothing worked yet, channels are taken from all over the list: the
    /// first ones may all belong to a package that this account does not have.
    fn next_batch(&mut self) -> Vec<usize> {
        const STEP: usize = 7919;
        if self.lane.proofs.is_empty() {
            let at = (self.lane.asked * STEP) % self.queue.len();
            return self.queue.remove(at).into_iter().collect();
        }
        let width = self.lane.width.min(self.queue.len());
        self.queue.drain(..width).collect()
    }

    /// Asks when the last stream has ended at least `gap` ago. After an answer
    /// that may come from a limit the whole pause is waited once more.
    fn attempt(&mut self, channels: &[usize], gap: Duration) -> Result<Vec<Answer>, Stop> {
        if self.lane.asked >= self.lane.most_questions {
            return Err(Stop::Contradictions);
        }
        let rest = match self.lane.last {
            None => Duration::ZERO,
            Some(last) if last.is_trouble() => self.lane.pause,
            Some(_) => FIRST_PAUSE,
        };
        let since = self.lane.since_stream;
        let missing = since.map_or(Duration::ZERO, |since| gap.saturating_sub(since));
        let rest = rest
            .max(missing)
            .max(std::mem::take(&mut self.lane.extra_rest));
        if !self.provider.rest(rest) {
            return Err(Stop::Interrupted);
        }
        self.lane.since_stream = since.map(|since| since + rest);
        let patience = self.patience();
        let outcomes = self.provider.ask(channels, patience);
        self.lane.asked += channels.len();
        let mut answers = Vec::with_capacity(channels.len());
        for (channel, outcome) in channels.iter().zip(outcomes) {
            let retry_after = outcome.retry_after.unwrap_or_default();
            let answer = self.unmask_notice(*channel, outcome);
            self.note(*channel, answer);
            answers.push(answer);
            if answer == Answer::Local {
                return Err(Stop::Local);
            }
            if retry_after > LONGEST_RETRY_AFTER {
                return Err(Stop::RetryAfter(retry_after));
            }
            self.lane.extra_rest = self.lane.extra_rest.max(retry_after);
        }
        if answers.iter().any(|answer| answer.takes_a_connection()) {
            self.lane.since_stream = Some(Duration::ZERO);
        }
        self.lane.last = answers
            .iter()
            .copied()
            .max_by_key(|answer| answer.is_trouble());
        Ok(answers)
    }

    /// In the first round a channel that says nothing gets little time, because
    /// it is asked again. When most use up all of it then, it does not help.
    fn patience(&self) -> Patience {
        if self.round == Round::First || self.lane.without_answer >= PATIENT {
            Patience::Short
        } else {
            Patience::Full
        }
    }

    fn note(&mut self, channel: usize, answer: Answer) {
        self.provider.record(channel, answer, self.round);
        if answer == Answer::NoName && self.round == Round::Second {
            // This answer comes from the name servers, which know no limit.
            self.provider.prove(&[channel]);
        }
        let server = self.provider.server(channel);
        let lane = &mut *self.lane;
        if answer == Answer::Timeout {
            lane.without_answer += 1;
        }
        if answer != Answer::Works {
            if lane.worked.contains(&channel) {
                lane.enough = None;
                if answer.is_denial() {
                    (lane.denies, lane.width) = (true, 1);
                }
            } else if answer.is_denial() {
                lane.was_gone.insert(channel);
            }
            return;
        }
        if lane.was_gone.remove(&channel) {
            lane.came_back += 1;
        }
        if !lane.worked.contains(&channel) {
            lane.without_answer = 0;
        }
        (lane.misses, lane.streak, lane.gone) = (0, None, 0);
        if let Some(since) = lane.since_stream {
            lane.enough = Some(lane.enough.map_or(since, |enough| enough.min(since)));
        }
        lane.worked.insert(channel);
        let proofs = lane.proofs.entry(server).or_default();
        proofs.retain(|proof| *proof != channel);
        proofs.push_front(channel);
        proofs.truncate(MOST_PROOFS);
        lane.working += 1;
        let is_time_for_faster = self.round == Round::First
            && !lane.denies
            && lane.working >= lane.working_before_faster;
        if is_time_for_faster && lane.pause > FIRST_PAUSE {
            lane.slower = Some(lane.pause);
            lane.pause = (lane.pause / 2).max(FIRST_PAUSE);
            lane.working = 0;
        }
    }

    /// A film that says that there are too many connections looks like a channel
    /// that works. It is found out when another channel shows the same film.
    fn unmask_notice(&mut self, channel: usize, outcome: Outcome) -> Answer {
        let mut answer = outcome.answer;
        for mark in outcome.marks {
            if self.lane.notices.contains(&mark) {
                answer = Answer::SameAsOther;
                continue;
            }
            let other = *self.lane.seen.entry(mark).or_insert(channel);
            if other == channel || self.provider.is_same_channel(channel, other) {
                continue;
            }
            self.lane.notices.insert(mark);
            self.lane.worked.remove(&other);
            self.lane.proofs.retain(|_, proofs| {
                proofs.retain(|proof| *proof != other);
                !proofs.is_empty()
            });
            self.provider.record(other, Answer::SameAsOther, self.round);
            if !self.queue.contains(&other) {
                self.queue.push_back(other);
            }
            answer = Answer::SameAsOther;
        }
        answer
    }

    fn miss(&mut self, answer: Answer) -> Result<(), Stop> {
        self.lane.working = 0;
        self.lane.misses += 1;
        if self.lane.misses >= MOST_MISSES {
            Err(Stop::Misses(answer))
        } else {
            Ok(())
        }
    }

    /// Channels that worked, of this server or else of another one.
    fn proofs(&self, server: usize) -> Vec<usize> {
        let proofs = &self.lane.proofs;
        let others = || proofs.values().next();
        proofs
            .get(&server)
            .or_else(others)
            .map_or_else(Vec::new, |proofs| proofs.iter().copied().collect())
    }

    /// Lengthens the pause, or goes back to the one that was enough before.
    fn slow_down(&mut self) {
        self.lane.enough = None;
        self.lane.pause = match self.lane.slower.take() {
            Some(slower) => {
                self.lane.working_before_faster = self.lane.working_before_faster.saturating_mul(2);
                slower
            }
            None => longer(self.lane.pause),
        };
    }

    /// In the first round, a no that comes sooner after a stream than another
    /// stream was ever given may come from a limit. Then the pause is looked at
    /// first, and the channel is asked for again.
    fn doubt(&mut self, channel: usize, answer: Answer, gap: Duration) -> Result<(), Stop> {
        self.lane.gone += 1;
        let server = self.provider.server(channel);
        if self.proofs(server).is_empty() {
            let is_hopeless = self.round == Round::First && self.lane.gone >= GONE_WITHOUT_PROOF;
            return if is_hopeless {
                Err(Stop::NothingWorks)
            } else {
                Ok(())
            };
        }
        // From here on a no proves nothing, so no time is spent on proof. The
        // pause is looked for once, to find the channels that work.
        if self.lane.denies && self.lane.has_searched {
            return Ok(());
        }
        let is_clear = !self.lane.denies && self.lane.enough.is_some_and(|enough| enough <= gap);
        if is_clear && self.lane.gone < GONE_BEFORE_PROOF {
            return Ok(());
        }
        self.miss(answer)?;
        let (pause, denies) = (self.lane.pause, self.lane.denies);
        self.find_pause(server, Certainty::Likely)?;
        if (pause, denies) != (self.lane.pause, self.lane.denies) {
            self.ask_again(channel, 1);
        }
        Ok(())
    }

    fn ask_again(&mut self, channel: usize, most: u32) {
        let attempts = self.attempts.entry(channel).or_insert(0);
        *attempts += 1;
        if *attempts <= most {
            self.queue.push_back(channel);
        }
    }

    /// Finds a pause after which the provider gives stream after stream.
    fn find_pause(&mut self, server: usize, certainty: Certainty) -> Result<(), Stop> {
        let proofs = self.proofs(server);
        let (mut given, mut turn) = (0, 0);
        while !proofs.is_empty() {
            let gap = self.lane.pause;
            let answer = self.ask_one(proofs[turn % proofs.len()], gap)?;
            if answer == Answer::Works {
                given += 1;
                let allowed = self
                    .lane
                    .allowed
                    .unwrap_or(ALLOWED_AT_MOST)
                    .min(MOST_ALLOWED);
                if given > allowed {
                    break;
                }
                if given > 1 && certainty == Certainty::Likely && !self.lane.denies {
                    break;
                }
                continue;
            }
            (given, turn) = (0, turn + 1);
            if gap >= LONGEST_PAUSE {
                return Err(Stop::LongHold);
            }
            self.slow_down();
            self.miss(answer)?;
        }
        self.lane.has_searched = self.lane.denies;
        Ok(())
    }

    fn ask_one(&mut self, channel: usize, gap: Duration) -> Result<Answer, Stop> {
        Ok(self
            .attempt(&[channel], gap)?
            .pop()
            .unwrap_or(Answer::Protocol))
    }

    /// Watches a channel that worked before, with longer and longer pauses.
    fn look_after_provider(&mut self, server: usize) -> Result<Health, Stop> {
        let proofs = self.proofs(server);
        for proof in proofs.iter().cycle() {
            let answer = self.ask_one(*proof, self.lane.pause)?;
            if answer == Answer::Works {
                return Ok(Health::Well);
            }
            self.slow_down();
            self.miss(answer)?;
        }
        Ok(Health::Unknown)
    }

    /// Finds out whether a channel is refused by itself or because of a limit.
    fn settle(&mut self, channel: usize, answer: Answer) -> Result<(), Stop> {
        self.miss(answer)?;
        if let Some((known, length)) = &mut self.lane.streak
            && discriminant(known) == discriminant(&answer)
            && *length < LONGEST_STREAK
        {
            *length += 1;
            return Ok(());
        }
        let before = self.lane.pause;
        let had_slower = self.lane.slower.is_some();
        if had_slower {
            self.slow_down();
        }
        let server = self.provider.server(channel);
        if self.look_after_provider(server)? == Health::Unknown {
            self.slow_down();
            if self.round == Round::First {
                self.ask_again(channel, ATTEMPTS_WITHOUT_PROOF - 1);
            }
            return Ok(());
        }
        // A limit answers, so silence comes from the channel. The second round
        // asks for it once more.
        if answer == Answer::Timeout {
            self.lane.streak = Some((answer, 1));
            return Ok(());
        }
        let enough = self.lane.pause;
        if enough > before && !self.is_still_trouble(channel)? {
            return Ok(());
        }
        self.lane.pause = longer(enough);
        if self.is_still_trouble(channel)? {
            self.lane.pause = enough;
            self.lane.streak = Some((answer, 1));
        }
        Ok(())
    }

    fn is_still_trouble(&mut self, channel: usize) -> Result<bool, Stop> {
        let answer = self.ask_one(channel, self.lane.pause)?;
        if answer.is_trouble() {
            self.miss(answer)?;
            return Ok(true);
        }
        if answer == Answer::Works && self.lane.width > 1 {
            self.lane.width -= 1;
        }
        Ok(false)
    }

    /// Asks one server for the second time for channels that were gone. A no is
    /// only believed when a limit cannot be its cause:
    ///
    /// - First the server gives one stream more in a row than the account allows.
    ///   So with these pauses a connection of before is always free again.
    /// - Then each question comes later after a stream than those streams did.
    /// - Afterwards a channel that works still works at the first question.
    fn decide(
        &mut self,
        server: usize,
        channels: Vec<usize>,
        believed: &mut Vec<usize>,
    ) -> Result<(), Stop> {
        let mut waiting: VecDeque<usize> = channels.into();
        let mut is_ready = false;
        while !waiting.is_empty() {
            let part: Vec<usize> = waiting
                .drain(..waiting.len().min(DECIDED_AT_ONCE))
                .collect();
            self.wait_until_due(&part)?;
            if self.lane.denies || !self.lane.proofs.contains_key(&server) {
                self.queue.extend(part);
                self.queue.extend(waiting);
                return self.go();
            }
            if !is_ready {
                self.lane.enough = None;
                self.find_pause(server, Certainty::Sure)?;
                is_ready = true;
            }
            if self.lane.denies {
                waiting.extend(part);
                continue;
            }
            let gone = self.ask_second_time(&part)?;
            if gone.is_empty() {
                continue;
            }
            let Some(proof) = self.proofs(server).first().copied() else {
                continue;
            };
            let answer = self.ask_one(proof, self.lane.pause)?;
            if answer == Answer::Works {
                believed.extend(gone);
                continue;
            }
            self.slow_down();
            self.miss(answer)?;
            is_ready = false;
            for channel in gone {
                let attempts = self.attempts.entry(channel).or_insert(0);
                *attempts += 1;
                if *attempts == 1 {
                    waiting.push_back(channel);
                }
            }
        }
        Ok(())
    }

    fn ask_second_time(&mut self, channels: &[usize]) -> Result<Vec<usize>, Stop> {
        let mut gone = Vec::new();
        for channel in channels {
            let gap = self.lane.pause.max(self.lane.quiet);
            let answer = self.ask_one(*channel, gap)?;
            if answer.is_gone() {
                gone.push(*channel);
            } else if answer.is_trouble() {
                self.settle(*channel, answer)?;
            }
        }
        Ok(gone)
    }
}

#[cfg(test)]
mod tests;
