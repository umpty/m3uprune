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
    /// Closed connections are only forgotten every so many seconds, from a start.
    swept: Option<(u64, u64)>,
    /// Questions in a minute that are answered, counted from each full minute.
    each_minute: Option<usize>,
    this_minute: (u64, usize),
    /// The channels with a higher number are at another server, which is down.
    down_from: usize,
    tells_allowed: bool,
    refused_in_a_row: usize,
    most_refused_in_a_row: usize,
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
    /// A channel that worked was said to be gone.
    has_denied: bool,
}

fn lane(channels: usize) -> Lane {
    Lane::new(
        (0..channels).collect(),
        (0..channels).collect(),
        &[],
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
            swept: None,
            each_minute: None,
            this_minute: (0, 0),
            down_from: usize::MAX,
            tells_allowed: false,
            refused_in_a_row: 0,
            most_refused_in_a_row: 0,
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
            has_denied: false,
        }
    }

    fn is_broken(&self) -> bool {
        self.broken
            .iter()
            .any(|(from, to)| (*from..*to).contains(&self.now.as_secs()))
    }

    fn answer(&mut self, channel: usize) -> Outcome {
        self.asked += 1;
        if self.gone.contains(&channel) || self.is_broken() || channel >= self.down_from {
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
        let is_over = self.held.len() + usize::from(others) >= self.allowed;
        if is_over || self.is_too_fast() {
            self.over_limit += 1;
            self.refused_in_a_row += 1;
            self.most_refused_in_a_row = self.most_refused_in_a_row.max(self.refused_in_a_row);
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
        self.refused_in_a_row = 0;
        let closed = now + WATCHING;
        self.held.push(match self.swept {
            Some((start, period)) => {
                let sweeps = (closed.as_secs() + period - start) / period + 1;
                Duration::from_secs(start + (sweeps - 1) * period)
            }
            None => closed + self.linger,
        });
        let mut mark = [1; 16];
        mark[..8].copy_from_slice(&(self.asked as u64).to_be_bytes());
        Outcome {
            answer: Answer::Works,
            marks: vec![mark],
            retry_after: None,
        }
    }

    fn is_too_fast(&mut self) -> bool {
        let minute = self.now.as_secs() / 60;
        if self.this_minute.0 != minute {
            self.this_minute = (minute, 0);
        }
        self.this_minute.1 += 1;
        self.each_minute
            .is_some_and(|most| self.this_minute.1 > most)
    }

    /// Runs both rounds the way the check does.
    #[expect(clippy::panic_in_result_fn, reason = "the bound holds for every test")]
    fn check(&mut self, channels: usize, width: usize) -> Result<(), Stop> {
        let mut lane = lane(channels);
        lane.width = width;
        lane.allowed = self.tells_allowed.then_some(self.allowed);
        let most = lane.most_questions;
        let result = self.both_rounds(&mut lane, channels);
        assert!(
            self.asked <= most,
            "{} questions for {channels} channels",
            self.asked
        );
        result
    }

    fn both_rounds(&mut self, lane: &mut Lane, channels: usize) -> Result<(), Stop> {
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
    fn ask(&mut self, channels: &[usize], _: Patience) -> Vec<Outcome> {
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
        let has_worked = self.last(channel) == Some(Answer::Works);
        self.has_denied |= has_worked && answer.is_denial();
        self.answers
            .entry(channel)
            .or_default()
            .push((answer, round));
    }

    fn prove(&mut self, channels: &[usize]) {
        self.proven.extend(channels);
    }

    fn server(&self, channel: usize) -> usize {
        usize::from(channel >= self.down_from)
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

fn assert_none_too_many(provider: &Simulated, about: &str) {
    if provider.has_denied {
        assert_eq!(provider.dead(), HashSet::new(), "{about}");
    }
    let dead = provider.dead();
    let wrong: Vec<_> = dead.difference(&provider.gone).collect();
    assert_eq!(wrong, [&0; 0], "{about}");
}

fn working(provider: &Simulated, channels: usize) -> usize {
    (0..channels)
        .filter(|channel| provider.last(*channel) == Some(Answer::Works))
        .count()
}

#[test]
fn finds_the_dead_and_only_those_under_any_limit() {
    for refusal in REFUSALS {
        for linger in [0, 2, 5, 10, 25, 75, 120] {
            for (allowed, width) in [(1, 1), (3, 2), (2, 4)] {
                let mut provider = Simulated::new(allowed, linger, refusal);
                let about = format!("linger {linger}, {allowed} allowed");
                assert_eq!(provider.check(100, width), Ok(()), "{about}");
                assert_none_too_many(&provider, &about);
                // Where 404 also means too many, it proves nothing.
                if refusal != Refusal::Status(404) || linger == 0 && allowed >= width {
                    assert_eq!(provider.dead(), provider.gone, "{about}");
                } else if linger > 2 {
                    assert_eq!(provider.dead(), HashSet::new(), "{about}");
                }
                assert_eq!(working(&provider, 100), 90, "{about}");
            }
        }
    }
}

#[test]
fn a_limit_that_says_gone_makes_no_channel_dead() {
    let lists: [fn(usize) -> bool; 5] = [
        |n| n >= 12,
        |n| n % 10 == 9,
        |n| n == 17,
        |n| n > 0,
        |n| n % 2 == 0,
    ];
    for is_gone in lists {
        for (allowed, tells) in [(1, true), (1, false), (2, false), (4, true), (5, false)] {
            for linger in (0..90).chain((90..300).step_by(7)) {
                let mut provider = Simulated::new(allowed, linger, Refusal::Status(404));
                provider.gone = (0..40).filter(|n| is_gone(*n)).collect();
                provider.tells_allowed = tells;
                let result = provider.check(40, 1);
                assert_none_too_many(&provider, &format!("linger {linger}, {allowed} allowed"));
                assert!(
                    provider.most_refused_in_a_row <= DECIDED_AT_ONCE + 10,
                    "{}",
                    provider.most_refused_in_a_row
                );
                if linger <= 120 {
                    assert_eq!(result, Ok(()), "linger {linger}, {allowed} allowed");
                    let expected = 40 - provider.gone.len();
                    assert_eq!(
                        working(&provider, 40),
                        expected,
                        "linger {linger}, {allowed} allowed"
                    );
                }
            }
        }
    }
}

#[test]
fn a_hold_that_ends_at_fixed_times_makes_no_channel_dead() {
    for period in [30, 60, 90, 120, 300] {
        for start in 0..period {
            for allowed in [1, 2] {
                let mut provider = Simulated::new(allowed, 0, Refusal::Status(404));
                provider.gone = (0..40).filter(|n| n % 3 != 0).collect();
                provider.swept = Some((start, period));
                let _ = provider.check(40, 1);
                assert_none_too_many(
                    &provider,
                    &format!("every {period} s from {start}, {allowed} allowed"),
                );
            }
        }
    }
}

#[test]
fn a_limit_on_questions_that_says_gone_makes_no_channel_dead() {
    for most in 3..60 {
        for is_gone in [
            |n: &usize| n % 10 == 9,
            |n: &usize| n.is_multiple_of(2),
            |n: &usize| !n.is_multiple_of(9),
        ] {
            let mut provider = Simulated::new(1, 0, Refusal::Status(404));
            provider.gone = (0..100).filter(is_gone).collect();
            provider.each_minute = Some(most);
            let _ = provider.check(100, 1);
            assert_none_too_many(&provider, &format!("{most} a minute"));
        }
    }
}

#[test]
fn a_server_that_is_down_is_not_proved_by_another_one() {
    let mut provider = Simulated::new(1, 0, Refusal::Status(403));
    provider.down_from = 94;
    assert_eq!(provider.check(100, 1), Ok(()));
    assert_none_too_many(&provider, "six channels at a server that is down");
    assert_eq!(provider.dead().len(), 9);
}

#[test]
fn a_provider_that_contradicts_itself_is_left_alone() {
    // Every channel in turn works and is gone.
    struct Fickle(usize);
    impl Provider for Fickle {
        fn ask(&mut self, channels: &[usize], _: Patience) -> Vec<Outcome> {
            self.0 += 1;
            let answer = if self.0.is_multiple_of(2) {
                Answer::Gone(404)
            } else {
                Answer::Works
            };
            channels.iter().map(|_| answer.into()).collect()
        }
        fn rest(&mut self, _: Duration) -> bool {
            true
        }
        fn rest_until_due(&mut self, _: usize) -> bool {
            true
        }
        fn record(&mut self, _: usize, _: Answer, _: Round) {}
        fn prove(&mut self, channels: &[usize]) {
            assert_eq!(channels, [0; 0]);
        }
        fn is_same_channel(&self, _: usize, _: usize) -> bool {
            false
        }
        fn server(&self, _: usize) -> usize {
            0
        }
    }
    let mut provider = Fickle(0);
    let mut lane = lane(40);
    let _ = lane.first_round(&mut provider);
    let _ = lane.second_round(&mut provider, &(0..40).collect::<Vec<_>>(), &[]);
    assert!(provider.0 <= lane.most_questions);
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
        assert_none_too_many(&provider, "somebody watches");
        if refusal != Refusal::Status(404) {
            assert_eq!(provider.dead(), provider.gone);
        }
        assert_eq!(working(&provider, 100), 90);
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
fn a_provider_that_was_down_both_times_makes_no_channel_dead() {
    let short = (1..60).map(|length| (740, 740 + length));
    let long = (605..900).map(|start| (start, start + 160));
    for (from, to) in short.chain(long) {
        // Long enough to be noticed the first time, and too short for that.
        for first in [(20, 40), (20, 24)] {
            let mut provider = Simulated::new(1, 0, Refusal::Status(403));
            provider.broken = vec![first, (from, to)];
            let _ = provider.check(100, 1);
            assert_none_too_many(&provider, &format!("down from {from} to {to}"));
        }
    }
}

/// Answers that follow no rule, the same for each seed.
struct Random {
    state: u64,
    asked: usize,
    worked: HashSet<usize>,
}

impl Provider for Random {
    fn ask(&mut self, channels: &[usize], _: Patience) -> Vec<Outcome> {
        const ANSWERS: [Answer; 8] = [
            Answer::Works,
            Answer::Works,
            Answer::Works,
            Answer::Gone(404),
            Answer::Gone(404),
            Answer::Status(429),
            Answer::Timeout,
            Answer::Refused(403),
        ];
        let answer = |channel: &usize| {
            self.asked += 1;
            self.state ^= self.state << 13;
            self.state ^= self.state >> 7;
            self.state ^= self.state << 17;
            let answer = ANSWERS[usize::try_from(self.state >> 61).unwrap()];
            if answer == Answer::Works {
                self.worked.insert(*channel);
            }
            Outcome::from(answer)
        };
        channels.iter().map(answer).collect()
    }
    fn rest(&mut self, _: Duration) -> bool {
        true
    }
    fn rest_until_due(&mut self, _: usize) -> bool {
        true
    }
    fn record(&mut self, _: usize, _: Answer, _: Round) {}
    fn prove(&mut self, channels: &[usize]) {
        assert!(
            channels
                .iter()
                .all(|channel| !self.worked.contains(channel))
        );
    }
    fn is_same_channel(&self, _: usize, _: usize) -> bool {
        false
    }
    fn server(&self, channel: usize) -> usize {
        channel % 2
    }
}

#[test]
fn a_denial_after_a_proof_takes_the_proof_back() {
    let mut has_denied = 0;
    // One second at each moment of the second round, with two proofs in it.
    for from in 740..1100 {
        let mut provider = Simulated::new(1, 0, Refusal::Status(403));
        provider.gone = (0..100).filter(|channel| channel % 3 == 1).collect();
        provider.broken = vec![(from, from + 2)];
        let _ = provider.check(100, 1);
        assert_none_too_many(&provider, &format!("down at {from}"));
        has_denied += usize::from(provider.has_denied);
    }
    assert!(has_denied > 0);
}

#[test]
fn asks_no_more_than_the_most_questions() {
    let mut provider = Simulated::new(1, 0, Refusal::Status(403));
    let mut lane = lane(100);
    lane.most_questions = 30;
    assert_eq!(lane.first_round(&mut provider), Err(Stop::Contradictions));
    assert_eq!(provider.asked, 30);
}

#[test]
fn spends_no_time_on_proof_where_a_no_proves_nothing() {
    for gone in [28, 200, 400] {
        let mut provider = Simulated::new(1, 75, Refusal::Status(404));
        provider.gone = (12..12 + gone).collect();
        provider.tells_allowed = true;
        assert_eq!(provider.check(12 + gone, 1), Ok(()));
        assert_eq!(working(&provider, 12 + gone), 12);
        // Twelve streams with their pause, the search for it, the time until the
        // second round, and a few seconds for each channel that is gone.
        let most = 12 * 130 + 900 + 1200 + 5 * gone as u64;
        assert!(
            provider.now.as_secs() < most,
            "{:?} for {gone}",
            provider.now
        );
    }
}

#[test]
fn every_check_ends_within_its_bound() {
    for seed in 1_u64..3000 {
        let mut provider = Random {
            state: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15),
            asked: 0,
            worked: HashSet::new(),
        };
        let mut lane = lane(60);
        let _ = lane.first_round(&mut provider);
        let (missing, others): (Vec<usize>, Vec<usize>) =
            (0..60).partition(|channel| channel % 3 == 0);
        let missing: Vec<usize> = missing
            .into_iter()
            .filter(|channel| !provider.worked.contains(channel))
            .collect();
        let _ = lane.second_round(&mut provider, &missing, &others);
        assert!(
            provider.asked <= lane.most_questions,
            "{} for seed {seed}",
            provider.asked
        );
    }
}

#[test]
fn no_channel_is_dead_when_most_of_them_come_back() {
    let mut provider = Simulated::new(1, 0, Refusal::Status(403));
    provider.gone = HashSet::from([99]);
    assert_eq!(provider.check(100, 1), Ok(()));
    assert_eq!(provider.dead(), provider.gone);
    provider = Simulated::new(1, 0, Refusal::Status(403));
    provider.gone = HashSet::from([99]);
    provider.broken = vec![(20, 24)];
    assert_eq!(provider.check(100, 1), Ok(()));
    assert_eq!(provider.dead(), HashSet::new());
}
