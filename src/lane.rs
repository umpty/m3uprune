//! Asks one provider for its channels, at the speed that it turns out to bear.
//!
//! Everything that can go wrong because of the limit of an account shows as a
//! refusal of a channel that works. So no refusal is believed before a channel
//! that worked a moment ago has worked again.

use std::collections::{HashMap, HashSet, VecDeque};
use std::mem::discriminant;
use std::time::Duration;

use crate::answer::Answer;
use crate::probe::{Mark, Outcome};

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
/// A provider that asks for more rest than this is left alone.
const LONGEST_RETRY_AFTER: Duration = Duration::from_secs(300);
/// Answers in a row that may point to a limit, after which it is over.
const MOST_MISSES: u32 = 10;
const ATTEMPTS_WITHOUT_PROOF: u32 = 3;
/// Equal refusals in a row that are believed on the proof of the first one.
const LONGEST_STREAK: u32 = 3;
const GONE_BEFORE_PROOF: usize = 20;
const GONE_WITHOUT_PROOF: usize = 50;
const MOST_PROOFS: usize = 3;
/// Channels in a row that have to work before a shorter pause is tried.
const WORKING_BEFORE_FASTER: u32 = 20;

/// The world as a lane sees it.
pub trait Provider {
    /// Watches channels at the same time, each for a moment.
    fn ask(&mut self, channels: &[usize]) -> Vec<Outcome>;
    /// Does nothing for a while. Returns whether to go on after it.
    fn rest(&mut self, time: Duration) -> bool;
    /// Rests until it is time to ask this channel again.
    fn rest_until_due(&mut self, channel: usize) -> bool;
    fn record(&mut self, channel: usize, answer: Answer, round: Round);
    /// The last answers were given while the provider was working well.
    fn prove(&mut self, channels: &[usize]);
    /// Whether two channels may well be the same, so that equal streams are no
    /// sign of a notice.
    fn is_same_channel(&self, one: usize, other: usize) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Round {
    First,
    Second,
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
    /// The server is in the own network, and was not allowed.
    Local,
}

/// What the last answer used of the account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Last {
    Nothing,
    Gone,
    /// A connection, or a refusal to give one.
    Stream,
}

pub struct Lane {
    pub channels: Vec<usize>,
    /// The ones that were not asked before.
    new: Vec<usize>,
    /// How many channels are watched at the same time.
    pub width: usize,
    /// Whether these addresses hold a login. Such a provider can say of every
    /// channel that it is gone when the account is the problem.
    pub has_login: bool,
    pause: Duration,
    extra_rest: Duration,
    /// Channels that worked, the last one first.
    proofs: VecDeque<usize>,
    had_proof: bool,
    misses: u32,
    streak: Option<(Answer, u32)>,
    gone: usize,
    working: u32,
    working_before_faster: u32,
    /// The pause that was enough before a shorter one was tried.
    slower: Option<Duration>,
    last: Last,
    seen: HashMap<Mark, usize>,
    notices: HashSet<Mark>,
}

struct Run<'a, P> {
    lane: &'a mut Lane,
    provider: &'a mut P,
    round: Round,
    queue: VecDeque<usize>,
    attempts: HashMap<usize, u32>,
    unproven: Vec<usize>,
}

impl Lane {
    /// Of the channels, `new` have to be asked, and `working` worked in a check
    /// that this one goes on with.
    pub fn new(channels: Vec<usize>, new: Vec<usize>, working: &[usize], has_login: bool) -> Self {
        Self {
            channels,
            new,
            width: 1,
            has_login,
            pause: FIRST_PAUSE,
            extra_rest: Duration::ZERO,
            proofs: working.iter().rev().take(MOST_PROOFS).copied().collect(),
            had_proof: !working.is_empty(),
            misses: 0,
            streak: None,
            gone: 0,
            working: 0,
            working_before_faster: WORKING_BEFORE_FASTER,
            slower: None,
            last: Last::Nothing,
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
        self.run(provider, Round::First, queue)
    }

    /// Asks later once more for the channels that did not work.
    pub fn second_round(
        &mut self,
        provider: &mut impl Provider,
        channels: Vec<usize>,
    ) -> Result<(), Stop> {
        let Some(first) = channels.first() else {
            return Ok(());
        };
        if !provider.rest_until_due(*first) {
            return Err(Stop::Interrupted);
        }
        (self.misses, self.streak, self.gone) = (0, None, 0);
        if self.proofs.is_empty() {
            self.pause = FIRST_PAUSE;
        }
        self.run(provider, Round::Second, channels.into())
    }

    fn run(
        &mut self,
        provider: &mut impl Provider,
        round: Round,
        queue: VecDeque<usize>,
    ) -> Result<(), Stop> {
        let mut run = Run {
            lane: self,
            provider,
            round,
            queue,
            attempts: HashMap::new(),
            unproven: Vec::new(),
        };
        if round == Round::Second && !run.lane.proofs.is_empty() {
            run.is_provider_well()?;
        }
        run.go()?;
        run.prove()
    }
}

fn longer(pause: Duration) -> Duration {
    (pause * 2).min(LONGEST_PAUSE)
}

impl<P: Provider> Run<'_, P> {
    fn go(&mut self) -> Result<(), Stop> {
        while !self.queue.is_empty() {
            let batch = self.next_batch();
            if self.round == Round::Second
                && !batch
                    .iter()
                    .all(|channel| self.provider.rest_until_due(*channel))
            {
                return Err(Stop::Interrupted);
            }
            let answers = self.attempt(&batch)?;
            for (channel, answer) in batch.into_iter().zip(answers) {
                if answer.is_trouble() {
                    self.settle(channel, answer)?;
                } else if answer.is_gone() {
                    self.count_gone()?;
                }
            }
            if self.unproven.len() >= GONE_BEFORE_PROOF {
                self.prove()?;
            }
        }
        Ok(())
    }

    /// While nothing worked yet, channels are taken from all over the list: the
    /// first ones may all belong to a package that this account does not have.
    fn next_batch(&mut self) -> Vec<usize> {
        if self.lane.proofs.is_empty() {
            let at = if self.lane.misses > 0 {
                self.queue.len() / 2
            } else {
                0
            };
            return self.queue.remove(at).into_iter().collect();
        }
        let width = self.lane.width.min(self.queue.len());
        self.queue.drain(..width).collect()
    }

    /// Asks after a pause, which is short when the last answer was that there is
    /// nothing, since that took no connection.
    fn attempt(&mut self, channels: &[usize]) -> Result<Vec<Answer>, Stop> {
        let pause = match self.lane.last {
            Last::Nothing => Duration::ZERO,
            Last::Gone => FIRST_PAUSE,
            Last::Stream => self.lane.pause,
        };
        let rest = pause.max(std::mem::take(&mut self.lane.extra_rest));
        if !self.provider.rest(rest) {
            return Err(Stop::Interrupted);
        }
        let outcomes = self.provider.ask(channels);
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
        let is_gone = answers.iter().all(|answer| answer.is_gone());
        self.lane.last = if is_gone { Last::Gone } else { Last::Stream };
        Ok(answers)
    }

    fn note(&mut self, channel: usize, answer: Answer) {
        self.provider.record(channel, answer, self.round);
        self.unproven.retain(|unproven| *unproven != channel);
        if answer.is_gone() && self.round == Round::Second {
            self.unproven.push(channel);
        }
        if answer != Answer::Works {
            return;
        }
        let lane = &mut *self.lane;
        (lane.misses, lane.streak, lane.gone, lane.had_proof) = (0, None, 0, true);
        lane.proofs.retain(|proof| *proof != channel);
        lane.proofs.push_front(channel);
        lane.proofs.truncate(MOST_PROOFS);
        lane.working += 1;
        if lane.working >= lane.working_before_faster && lane.pause > FIRST_PAUSE {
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
            self.lane.proofs.retain(|proof| *proof != other);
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

    fn count_gone(&mut self) -> Result<(), Stop> {
        self.lane.gone += 1;
        if self.lane.proofs.is_empty() {
            let is_hopeless = self.lane.has_login && self.lane.gone >= GONE_WITHOUT_PROOF;
            return if is_hopeless {
                Err(Stop::NothingWorks)
            } else {
                Ok(())
            };
        }
        if self.lane.gone >= GONE_BEFORE_PROOF {
            self.is_provider_well()?;
        }
        Ok(())
    }

    /// Watches a channel that worked before, with longer and longer pauses.
    /// Returns false when no such channel is left.
    fn is_provider_well(&mut self) -> Result<bool, Stop> {
        let mut turn = 0;
        while !self.lane.proofs.is_empty() {
            let proof = self.lane.proofs[turn % self.lane.proofs.len()];
            turn += 1;
            let answer = self.attempt(&[proof])?.pop().unwrap_or(Answer::Protocol);
            if answer == Answer::Works {
                return Ok(true);
            }
            self.lane.pause = longer(self.lane.pause);
            if answer.is_trouble() {
                self.miss(answer)?;
            } else {
                self.lane.proofs.retain(|known| *known != proof);
            }
        }
        Ok(false)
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
        if let Some(slower) = self.lane.slower.take() {
            self.lane.pause = slower;
            self.lane.working_before_faster = self.lane.working_before_faster.saturating_mul(2);
        }
        if !self.is_provider_well()? {
            self.lane.pause = longer(self.lane.pause);
            let attempts = self.attempts.entry(channel).or_insert(1);
            *attempts += 1;
            if self.round == Round::First && *attempts <= ATTEMPTS_WITHOUT_PROOF {
                self.queue.push_back(channel);
            }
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
        let answer = self.attempt(&[channel])?.pop().unwrap_or(Answer::Protocol);
        if answer.is_trouble() {
            self.miss(answer)?;
            return Ok(true);
        }
        if answer == Answer::Works && self.lane.width > 1 {
            self.lane.width -= 1;
        }
        Ok(false)
    }

    /// Only a no from a provider that works well at that moment counts.
    fn prove(&mut self) -> Result<(), Stop> {
        if self.unproven.is_empty() {
            return Ok(());
        }
        let is_believed = if self.lane.proofs.is_empty() {
            !self.lane.has_login && !self.lane.had_proof
        } else {
            let waiting = std::mem::take(&mut self.unproven);
            let is_well = self.is_provider_well()?;
            self.unproven.extend(waiting);
            is_well
        };
        let channels = std::mem::take(&mut self.unproven);
        if is_believed {
            self.provider.prove(&channels);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
