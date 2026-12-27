//! What one attempt to watch a channel gave.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    /// Sound or pictures arrived.
    Works,
    /// Its own address says 404 or 410.
    Gone(u16),
    /// Its address redirects to one that is 404 or 410.
    TargetGone(u16),
    /// The list answers, and what it lists is gone.
    SegmentsGone(u16),
    NoName,
    /// 401, 403 or 451.
    Refused(u16),
    /// Any other status, such as 429, 458 or 503.
    Status(u16),
    Empty,
    /// A recording of less than a few minutes where a channel should be.
    ShortFilm,
    /// Exactly what another channel of this provider gave.
    SameAsOther,
    WebPage,
    Unknown,
    NoSegments,
    /// A list in the format DASH, of which no segment was asked.
    DashList,
    Timeout,
    Connection,
    NameLookup,
    Certificate,
    Protocol,
    /// Led into the own network.
    LocalRedirect,
    Local,
    BadRedirect,
}

impl Answer {
    /// A clear no to the address in the list. Behind it a player may still find
    /// a way that is not known here.
    pub fn is_gone(self) -> bool {
        matches!(self, Self::Gone(_) | Self::NoName)
    }

    /// The server says that this channel is not there. Some say that of a stream
    /// too many as well.
    pub fn is_denial(self) -> bool {
        matches!(
            self,
            Self::Gone(_) | Self::TargetGone(_) | Self::SegmentsGone(_)
        )
    }

    /// Whether the server may count a connection for this answer.
    pub fn takes_a_connection(self) -> bool {
        !matches!(
            self,
            Self::Gone(_)
                | Self::Refused(_)
                | Self::Status(_)
                | Self::Empty
                | Self::NoName
                | Self::NameLookup
        )
    }

    pub fn is_refusal(self) -> bool {
        matches!(self, Self::Refused(_))
    }

    /// Whether the cause may be the limit of the account or trouble of the
    /// server, and not this channel.
    pub fn is_trouble(self) -> bool {
        !matches!(
            self,
            Self::Works | Self::DashList | Self::LocalRedirect | Self::Local | Self::BadRedirect
        ) && !self.is_gone()
            && !self.is_denial()
    }
}

impl fmt::Display for Answer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Works => formatter.write_str("works"),
            Self::Gone(status) => write!(formatter, "{status}"),
            Self::TargetGone(status) => write!(formatter, "leads to an address that is {status}"),
            Self::SegmentsGone(status) => {
                write!(formatter, "its list answers, its segments are {status}")
            }
            Self::NoName => formatter.write_str("the name of the server does not exist"),
            Self::Refused(401) => formatter.write_str("401: the login is not accepted"),
            Self::Refused(451) => formatter.write_str("451: blocked for legal reasons"),
            Self::Refused(status) => write!(formatter, "{status}: country, subscription or player"),
            Self::Status(429) => formatter.write_str("429: too many requests"),
            Self::Status(status) => write!(formatter, "answers {status}"),
            Self::Empty => formatter.write_str("an empty answer"),
            Self::ShortFilm => formatter.write_str("a short film instead of a channel"),
            Self::SameAsOther => formatter.write_str("the same film as another channel"),
            Self::WebPage => formatter.write_str("a web page instead of a stream"),
            Self::Unknown => formatter.write_str("no sound or pictures recognised"),
            Self::NoSegments => formatter.write_str("a list without segments"),
            Self::DashList => formatter.write_str("a DASH list, which is not followed"),
            Self::Timeout => formatter.write_str("no answer in time"),
            Self::Connection => formatter.write_str("no connection with the server"),
            Self::NameLookup => {
                formatter.write_str("the name of the server could not be looked up")
            }
            Self::Certificate => formatter.write_str("the certificate of the server is not valid"),
            Self::Protocol => formatter.write_str("the answer is not HTTP"),
            Self::LocalRedirect => formatter.write_str("leads into your own network"),
            Self::Local => formatter.write_str("in your own network"),
            Self::BadRedirect => {
                formatter.write_str("redirects without end or to another protocol")
            }
        }
    }
}
