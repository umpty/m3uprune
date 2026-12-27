//! A provider in memory, with a clock that only moves when somebody rests.

use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Refusal {
    Status(u16),
    Film,
}

struct Simulated {
    allowed: usize,
    /// How long a connection counts after it was closed.
    linger: Duration,
    refusal: Refusal,
    gone: HashSet<usize>,
    no_access: HashSet<usize>,
    /// From when to when somebody else watches.
    others: Option<(u64, u64)>,
    /// From when to when every channel is said to be gone, in seconds.
    broken: Vec<(u64, u64)>,
    now: Duration,
    held: Vec<Duration>,
    first: HashMap<usize, Duration>,
    answers: HashMap<usize, Vec<(Answer, Round)>>,
    proven: HashSet<usize>,
    asked: usize,
    over_limit: usize,
}

fn lane(channels: usize, has_login: bool) -> Lane {
    Lane::new(
        (0..channels).collect(),
        (0..channels).collect(),
        &[],
        has_login,
        AGAIN_AFTER,
    )
}

const WATCHING: Duration = Duration::from_millis(500);
const AGAIN_AFTER: Duration = Duration::from_secs(600);

impl Simulated {
    fn new(allowed: usize, linger: u64, refusal: Refusal) -> Self {
        Self {
            allowed,
            linger: Duration::from_secs(linger),
            refusal,
            gone: (0..100).filter(|channel| channel % 10 == 9).collect(),
            no_access: HashSet::new(),
            others: None,
            broken: Vec::new(),
            now: Duration::ZERO,
            held: Vec::new(),
            first: HashMap::new(),
            answers: HashMap::new(),
            proven: HashSet::new(),
            asked: 0,
            over_limit: 0,
        }
    }

    fn is_broken(&self) -> bool {
        self.broken
            .iter()
            .any(|(from, to)| (*from..*to).contains(&self.now.as_secs()))
    }

    fn answer(&mut self, channel: usize) -> Outcome {
        self.asked += 1;
        if self.gone.contains(&channel) || self.is_broken() {
            return Answer::Gone(404).into();
        }
        if self.no_access.contains(&channel) {
            return Answer::Refused(403).into();
        }
        let now = self.now;
        self.held.retain(|until| *until > now);
        let others = self
            .others
            .is_some_and(|(from, to)| (from..to).contains(&now.as_secs()));
        if self.held.len() + usize::from(others) >= self.allowed {
            self.over_limit += 1;
            return match self.refusal {
                Refusal::Status(403) => Answer::Refused(403).into(),
                Refusal::Status(404) => Answer::Gone(404).into(),
                Refusal::Status(status) => Answer::Status(status).into(),
                Refusal::Film => Outcome {
                    answer: Answer::Works,
                    marks: vec![[0; 16]],
                    retry_after: None,
                },
            };
        }
        self.held.push(now + WATCHING + self.linger);
        let mut mark = [1; 16];
        mark[..8].copy_from_slice(&(self.asked as u64).to_be_bytes());
        Outcome {
            answer: Answer::Works,
            marks: vec![mark],
            retry_after: None,
        }
    }

    /// Runs both rounds the way the check does.
    fn check(&mut self, channels: usize, width: usize) -> Result<(), Stop> {
        let mut lane = lane(channels, true);
        lane.width = width;
        lane.first_round(self)?;
        let again = (0..channels).filter(|channel| self.last(*channel) != Some(Answer::Works));
        let is_missing = |channel: &usize| self.last(*channel).is_some_and(Answer::is_gone);
        let (missing, others): (Vec<usize>, Vec<usize>) = again.partition(is_missing);
        lane.second_round(self, &missing, &others)
    }

    /// Works when it ever did, unless it was found out to be a notice.
    fn last(&self, channel: usize) -> Option<Answer> {
        let answers = self.answers.get(&channel)?;
        let last = answers.last()?.0;
        let has_worked = answers.iter().any(|(answer, _)| *answer == Answer::Works);
        Some(if has_worked && last != Answer::SameAsOther {
            Answer::Works
        } else {
            last
        })
    }

    fn dead(&self) -> HashSet<usize> {
        let is_dead = |channel: &&usize| {
            let answers = &self.answers[*channel];
            answers
                .iter()
                .any(|(answer, round)| answer.is_gone() && *round == Round::First)
                && answers
                    .last()
                    .is_some_and(|(answer, round)| answer.is_gone() && *round == Round::Second)
        };
        self.proven.iter().filter(is_dead).copied().collect()
    }
}

impl Provider for Simulated {
    fn ask(&mut self, channels: &[usize]) -> Vec<Outcome> {
        let answers = channels
            .iter()
            .map(|channel| self.answer(*channel))
            .collect();
        self.now += WATCHING;
        answers
    }

    fn rest(&mut self, time: Duration) -> bool {
        self.now += time;
        true
    }

    fn rest_until_due(&mut self, channel: usize) -> bool {
        self.now = self.now.max(self.first[&channel] + AGAIN_AFTER);
        true
    }

    fn record(&mut self, channel: usize, answer: Answer, round: Round) {
        self.first.entry(channel).or_insert(self.now);
        self.answers
            .entry(channel)
            .or_default()
            .push((answer, round));
    }

    fn prove(&mut self, channels: &[usize]) {
        self.proven.extend(channels);
    }

    fn is_same_channel(&self, _: usize, _: usize) -> bool {
        false
    }
}

const REFUSALS: [Refusal; 5] = [
    Refusal::Status(404),
    Refusal::Status(403),
    Refusal::Status(429),
    Refusal::Status(458),
    Refusal::Film,
];

#[test]
fn finds_the_dead_and_only_those_under_any_limit() {
    for refusal in REFUSALS {
        for linger in [0, 2, 5, 10, 25] {
            for (allowed, width) in [(1, 1), (3, 2), (2, 4)] {
                let mut provider = Simulated::new(allowed, linger, refusal);
                assert_eq!(provider.check(100, width), Ok(()));
                assert_eq!(
                    provider.dead(),
                    provider.gone,
                    "linger {linger}, {allowed} allowed"
                );
                for channel in (0..100).filter(|channel| channel % 10 != 9) {
                    assert_eq!(
                        provider.last(channel),
                        Some(Answer::Works),
                        "channel {channel}, linger {linger}, {allowed} allowed"
                    );
                }
            }
        }
    }
}

#[test]
fn learns_the_pause_instead_of_being_refused_again_and_again() {
    for linger in [2, 10, 25] {
        let mut provider = Simulated::new(1, linger, Refusal::Status(458));
        provider.check(1000, 1).unwrap();
        assert!(
            provider.over_limit <= 25,
            "refused {} times with linger {linger}",
            provider.over_limit
        );
    }
}

#[test]
fn tells_a_channel_without_access_from_a_limit() {
    let mut provider = Simulated::new(1, 3, Refusal::Status(403));
    provider.no_access = (20..60).collect();
    assert_eq!(provider.check(100, 1), Ok(()));
    for channel in (0..100).filter(|channel| channel % 10 != 9) {
        let expected = if provider.no_access.contains(&channel) {
            Answer::Refused(403)
        } else {
            Answer::Works
        };
        assert_eq!(provider.last(channel), Some(expected), "{channel}");
    }
    let expected: HashSet<usize> = provider.gone.iter().copied().collect();
    assert_eq!(provider.dead(), expected);
}

#[test]
fn starts_in_a_package_without_access() {
    let mut provider = Simulated::new(1, 0, Refusal::Status(403));
    provider.no_access = (0..40).collect();
    assert_eq!(provider.check(100, 1), Ok(()));
    assert_eq!(provider.dead(), provider.gone);
}

#[test]
fn stops_after_ten_refusals_in_a_row() {
    let mut provider = Simulated::new(0, 0, Refusal::Status(403));
    assert_eq!(
        provider.check(100, 1),
        Err(Stop::Misses(Answer::Refused(403)))
    );
    assert_eq!(provider.over_limit, 10);
    assert!(provider.dead().is_empty());
}

#[test]
fn survives_somebody_who_watches_for_a_while() {
    for refusal in REFUSALS {
        let mut provider = Simulated::new(1, 2, refusal);
        provider.others = Some((60, 105));
        assert_eq!(provider.check(100, 1), Ok(()));
        assert_eq!(provider.dead(), provider.gone);
        let working = (0..100)
            .filter(|channel| provider.last(*channel) == Some(Answer::Works))
            .count();
        assert_eq!(working, 90);
    }
}

#[test]
fn a_film_that_everybody_gets_is_never_a_channel_that_works() {
    let mut provider = Simulated::new(0, 0, Refusal::Film);
    assert!(matches!(provider.check(100, 1), Err(Stop::Misses(_))));
    let working = (0..100)
        .filter(|channel| provider.last(*channel) == Some(Answer::Works))
        .count();
    assert_eq!(working, 0);
}

#[test]
fn a_provider_that_breaks_down_makes_no_channel_dead() {
    // During the first round, between the rounds, and in the second round.
    for broken_from in [20, 300, 602, 640] {
        let mut provider = Simulated::new(1, 0, Refusal::Status(403));
        provider.gone.clear();
        provider.gone.extend([3, 50]);
        provider.broken = vec![(broken_from, u64::MAX)];
        let _ = provider.check(100, 1);
        assert!(
            provider.dead().is_subset(&provider.gone),
            "{broken_from}: {:?}",
            provider.dead()
        );
    }
}

#[test]
fn an_account_of_which_nothing_works_has_no_dead_channels() {
    let mut provider = Simulated::new(1, 0, Refusal::Status(403));
    provider.gone = (0..100).collect();
    assert_eq!(provider.check(100, 1), Err(Stop::NothingWorks));
    assert_eq!(provider.asked, GONE_WITHOUT_PROOF);
    provider.gone = (0..4).collect();
    assert_eq!(provider.check(4, 1), Ok(()));
    assert!(provider.dead().is_empty());
}

#[test]
fn a_server_without_logins_can_be_dead_as_a_whole() {
    let mut provider = Simulated::new(1, 0, Refusal::Status(403));
    provider.gone = (0..100).collect();
    let mut lane = lane(100, false);
    lane.first_round(&mut provider).unwrap();
    lane.second_round(&mut provider, &(0..100).collect::<Vec<usize>>(), &[])
        .unwrap();
    assert_eq!(provider.dead().len(), 100);
}

#[test]
fn a_provider_that_was_down_both_times_makes_no_channel_dead() {
    let short = (1..60).map(|length| (610, 610 + length));
    let long = (605..670).map(|start| (start, start + 160));
    for (from, to) in short.chain(long) {
        let mut provider = Simulated::new(1, 0, Refusal::Status(403));
        provider.broken = vec![(20, 40), (from, to)];
        let _ = provider.check(100, 1);
        assert!(
            provider.dead().is_subset(&provider.gone),
            "{from} to {to}: {:?}",
            provider.dead()
        );
    }
}
