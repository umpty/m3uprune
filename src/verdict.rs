//! What the answers of a channel add up to.

use std::fmt;
use std::mem::discriminant;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::account::Closed;
use crate::answer::Answer;
use crate::lane::{Round, Stop};
use crate::request::Skip;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Works,
    Dead,
    Refused,
    Unsure,
    Unchecked,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Works => "works",
            Self::Dead => "dead",
            Self::Refused => "refused",
            Self::Unsure => "unsure",
            Self::Unchecked => "not checked",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub answer: Answer,
    /// Seconds since 1970.
    pub at: u64,
}

/// The last answer of each round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct History {
    pub first: Option<Attempt>,
    pub second: Option<Attempt>,
    /// Whether the provider worked well when it gave the second answer.
    pub is_proven: bool,
}

/// Why a channel was not asked for, or not to the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    Skipped(Skip),
    Closed(Closed),
    InUse { most: u32 },
    Stopped(Stop),
    NotReached,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    None,
    Answer(Answer),
    /// Said twice with this time in between.
    Twice(Answer, Duration),
    Once(Answer),
    /// Said twice, but something else may be the cause.
    Unproven(Answer),
    Missing(Missing),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub kind: Kind,
    pub reason: Reason,
}

impl History {
    pub fn record(&mut self, attempt: Attempt, round: Round) {
        // A channel that worked is watched again when the provider is in doubt,
        // and a refusal then says nothing about the channel.
        if self.works() && attempt.answer != Answer::SameAsOther {
            return;
        }
        match round {
            Round::First => self.first = Some(attempt),
            Round::Second => self.second = Some(attempt),
        }
        self.is_proven = false;
    }

    fn last(&self) -> Option<Answer> {
        self.second.or(self.first).map(|attempt| attempt.answer)
    }

    pub fn works(&self) -> bool {
        let is = |attempt: Option<Attempt>| {
            attempt.is_some_and(|attempt| attempt.answer == Answer::Works)
        };
        self.last() != Some(Answer::SameAsOther) && (is(self.first) || is(self.second))
    }

    /// Nothing is dead without the same clear no twice, with enough time in
    /// between, from a provider that worked well.
    pub fn verdict(&self, again_after: Duration, missing: Missing) -> Verdict {
        let verdict = |kind, reason| Verdict { kind, reason };
        if self.works() {
            return verdict(Kind::Works, Reason::None);
        }
        let Some(last) = self.last() else {
            return verdict(Kind::Unchecked, Reason::Missing(missing));
        };
        if last == Answer::Local {
            return verdict(Kind::Unchecked, Reason::Answer(last));
        }
        let (Some(first), Some(second)) = (self.first, self.second) else {
            return verdict(Kind::Unsure, Reason::Once(last));
        };
        let apart = Duration::from_secs(second.at.saturating_sub(first.at));
        let is_same = discriminant(&first.answer) == discriminant(&second.answer);
        if is_same && last.is_gone() && apart >= again_after {
            return if self.is_proven {
                verdict(Kind::Dead, Reason::Twice(last, apart))
            } else {
                verdict(Kind::Unsure, Reason::Unproven(last))
            };
        }
        let kind = if is_same && last.is_refusal() {
            Kind::Refused
        } else {
            Kind::Unsure
        };
        verdict(kind, Reason::Answer(last))
    }

    /// Whether another attempt, after an interruption, starts from here.
    pub fn is_settled(&self, again_after: Duration) -> bool {
        let kind = self.verdict(again_after, Missing::NotReached).kind;
        matches!(kind, Kind::Works | Kind::Dead | Kind::Refused)
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => Ok(()),
            Self::Answer(Answer::Local) => {
                formatter.write_str("in your own network, see --allow-local")
            }
            Self::Answer(answer) => write!(formatter, "{answer}"),
            Self::Twice(answer, apart) => {
                write!(formatter, "{answer}, twice, {} apart", in_words(*apart))
            }
            Self::Once(answer) => write!(formatter, "{answer}, asked once"),
            Self::Unproven(answer) => write!(
                formatter,
                "{answer}, twice, without proof that the channel is the cause"
            ),
            Self::Missing(missing) => write!(formatter, "{missing}"),
        }
    }
}

impl fmt::Display for Missing {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Skipped(Skip::Protocol) => formatter.write_str("not an HTTP address"),
            Self::Skipped(Skip::Page) => {
                formatter.write_str("a web page that a player searches for a stream")
            }
            Self::Skipped(Skip::Address) => formatter.write_str("the address is not valid"),
            Self::Closed(closed) => formatter.write_str(closed.describe()),
            Self::InUse { most: 1 } => {
                formatter.write_str("the only connection of the account is in use")
            }
            Self::InUse { most } => write!(
                formatter,
                "all {most} connections of the account are in use"
            ),
            Self::Stopped(stop) => write!(formatter, "{stop}"),
            Self::NotReached => formatter.write_str("stopped before its turn"),
        }
    }
}

impl fmt::Display for Stop {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Interrupted => formatter.write_str("stopped before its turn"),
            Self::Misses(answer) => write!(
                formatter,
                "stopped after ten bad answers in a row, the last one: {answer}"
            ),
            Self::RetryAfter(time) => {
                write!(formatter, "the provider asks to wait {}", in_words(*time))
            }
            Self::LongHold => formatter.write_str(
                "stopped, because a closed connection counts for more than five minutes",
            ),
            Self::Contradictions => {
                formatter.write_str("stopped, because the provider gives another answer each time")
            }
            Self::NothingWorks => {
                formatter.write_str("stopped, because no channel of this provider works")
            }
            Self::Local => formatter.write_str("in your own network, see --allow-local"),
        }
    }
}

/// A time in the largest unit that says enough.
pub fn in_words(time: Duration) -> String {
    let seconds = time.as_secs();
    let (count, unit) = match seconds {
        0..=119 => (seconds, "second"),
        120..=7199 => (seconds / 60, "minute"),
        7200..=172_799 => (seconds / 3600, "hour"),
        _ => (seconds / 86400, "day"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEN_MINUTES: Duration = Duration::from_secs(600);

    fn verdict(first: Answer, second: Option<(Answer, u64)>, is_proven: bool) -> (Kind, String) {
        let mut history = History::default();
        history.record(
            Attempt {
                answer: first,
                at: 1000,
            },
            Round::First,
        );
        if let Some((answer, at)) = second {
            history.record(Attempt { answer, at }, Round::Second);
        }
        history.is_proven = is_proven;
        let verdict = history.verdict(TEN_MINUTES, Missing::NotReached);
        (verdict.kind, verdict.reason.to_string())
    }

    #[test]
    fn only_a_clear_and_repeated_no_is_dead() {
        let gone = Answer::Gone(404);
        assert_eq!(
            verdict(gone, Some((Answer::Gone(410), 1660)), true),
            (Kind::Dead, "410, twice, 11 minutes apart".into())
        );
        for (first, second, is_proven) in [
            (gone, None, true),
            (gone, Some((gone, 1599)), true),
            (gone, Some((gone, 900)), true),
            (gone, Some((gone, 1700)), false),
            (gone, Some((Answer::NoName, 1700)), true),
            (gone, Some((Answer::Refused(403), 1700)), true),
            (Answer::Status(458), Some((gone, 1700)), true),
            (Answer::Timeout, Some((Answer::Timeout, 1700)), true),
            (Answer::Empty, Some((Answer::Empty, 1700)), true),
            (Answer::Works, Some((Answer::SameAsOther, 1700)), true),
        ] {
            assert_eq!(
                verdict(first, second, is_proven).0,
                Kind::Unsure,
                "{first:?} {second:?}"
            );
        }
    }

    #[test]
    fn one_good_answer_is_enough() {
        assert_eq!(
            verdict(Answer::Works, Some((Answer::Gone(404), 1700)), true).0,
            Kind::Works
        );
        assert_eq!(
            verdict(Answer::Gone(404), Some((Answer::Works, 1700)), true).0,
            Kind::Works
        );
    }

    #[test]
    fn refused_and_unchecked_are_not_dead() {
        let refused = Answer::Refused(403);
        assert_eq!(
            verdict(refused, Some((refused, 1700)), false),
            (Kind::Refused, "403: country, subscription or player".into())
        );
        let missing = Missing::Skipped(Skip::Protocol);
        let nothing = History::default().verdict(TEN_MINUTES, missing);
        assert_eq!(
            (nothing.kind, nothing.reason),
            (Kind::Unchecked, Reason::Missing(missing))
        );
        assert_eq!(verdict(Answer::Local, None, false).0, Kind::Unchecked);
    }

    #[test]
    fn says_times_in_words() {
        let words = |seconds| in_words(Duration::from_secs(seconds));
        assert_eq!(
            [
                words(1),
                words(119),
                words(600),
                words(7200),
                words(172_800)
            ],
            ["1 second", "119 seconds", "10 minutes", "2 hours", "2 days"]
        );
    }
}
