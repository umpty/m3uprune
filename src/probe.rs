//! Watches one channel for a moment and says what came.

use std::cell::RefCell;
use std::io::Read;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use url::Url;

use crate::answer::Answer;
use crate::hls::{self, List, Segments};
use crate::lane::Patience;
use crate::media::{Content, recognise};
use crate::network::{Cookies, Failure, Network, Reply};
use crate::request::Request;

/// As much of a stream as is read at most.
const SAMPLE: usize = 64 * 1024;
/// The start of a stream that is compared with that of other channels.
const COMPARED: usize = 32 * 1024;
/// How long a stream that is recognised is read on, to see whether it ends.
const WATCHED: Duration = Duration::from_secs(3);
const LONGEST_LIST: usize = 2 * 1024 * 1024;
/// A channel does not end. An answer of a known size below this one is taken
/// for a notice, such as a film that says that there are too many connections.
const SHORT_FILM_BYTES: u64 = 20 * 1024 * 1024;
const SHORT_FILM_SECONDS: u64 = 180;
const MOST_VARIANTS: usize = 10;
/// No attempt takes longer than this many times the time for one answer.
const ANSWERS_IN_AN_ATTEMPT: u32 = 3;

/// The start of a stream or the place where it came from, in short.
pub type Mark = [u8; 16];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub answer: Answer,
    /// What makes this stream equal to that of another channel.
    pub marks: Vec<Mark>,
    pub retry_after: Option<Duration>,
}

impl From<Answer> for Outcome {
    fn from(answer: Answer) -> Self {
        Self {
            answer,
            marks: Vec::new(),
            retry_after: None,
        }
    }
}

impl From<Failure> for Outcome {
    fn from(failure: Failure) -> Self {
        Self::from(match failure {
            Failure::NoName => Answer::NoName,
            Failure::NameLookup => Answer::NameLookup,
            Failure::Timeout => Answer::Timeout,
            Failure::Connection => Answer::Connection,
            Failure::Certificate => Answer::Certificate,
            Failure::Protocol => Answer::Protocol,
            Failure::Local { is_redirect: true } => Answer::LocalRedirect,
            Failure::Local { is_redirect: false } => Answer::Local,
            Failure::Redirect => Answer::BadRedirect,
        })
    }
}

pub fn probe(network: &Network, request: &Request, patience: Patience) -> Outcome {
    let attempt = Attempt {
        network,
        request,
        patience,
        cookies: RefCell::default(),
        deadline: Instant::now() + network.timeout(patience) * ANSWERS_IN_AN_ATTEMPT,
    };
    attempt.watch().unwrap_or_else(|outcome| outcome)
}

struct Attempt<'a> {
    network: &'a Network,
    request: &'a Request,
    patience: Patience,
    cookies: RefCell<Cookies>,
    deadline: Instant,
}

struct Sample {
    bytes: Vec<u8>,
    content: Content,
    has_ended: bool,
}

impl Attempt<'_> {
    fn watch(&self) -> Result<Outcome, Outcome> {
        let mut reply = self.open_own()?;
        let sample = self.sample(&mut reply)?;
        let mut marks = Vec::new();
        if reply.url != self.request.url {
            marks.push(mark(reply.url.as_str().as_bytes()));
        }
        let answer = match sample.content {
            Content::HlsList => {
                let text = self.rest_of_list(&mut reply, sample.bytes)?;
                let url = reply.url.clone();
                drop(reply);
                self.follow(&url, &text, &mut marks)?
            }
            Content::Media => {
                let is_short = sample.has_ended
                    || reply.length.is_some_and(|length| length < SHORT_FILM_BYTES);
                if sample.bytes.len() >= COMPARED {
                    marks.push(mark(&sample.bytes[..COMPARED]));
                }
                if is_short {
                    Answer::ShortFilm
                } else {
                    Answer::Works
                }
            }
            Content::DashList => Answer::DashList,
            Content::WebPage => Answer::WebPage,
            Content::Unknown if sample.bytes.is_empty() => Answer::Empty,
            Content::Unknown => Answer::Unknown,
        };
        Ok(if self.request.is_film() && answer == Answer::ShortFilm {
            Answer::Works.into()
        } else {
            Outcome {
                answer,
                marks: if self.request.is_film() {
                    Vec::new()
                } else {
                    marks
                },
                retry_after: None,
            }
        })
    }

    /// Opens the address of the channel itself. Only its own no is one about the
    /// channel.
    fn open_own(&self) -> Result<Reply, Outcome> {
        let reply = self.fetch(&self.request.url)?;
        let gone = if reply.url == self.request.url {
            Answer::Gone
        } else {
            Answer::TargetGone
        };
        accept(reply, gone)
    }

    /// Opens what the list of a channel leads to.
    fn open(&self, url: &Url) -> Result<Reply, Outcome> {
        accept(self.fetch(url)?, Answer::SegmentsGone)
    }

    fn fetch(&self, url: &Url) -> Result<Reply, Outcome> {
        if Instant::now() >= self.deadline {
            return Err(Answer::Timeout.into());
        }
        let (headers, home) = (&self.request.headers, &self.request.url);
        let mut cookies = self.cookies.borrow_mut();
        Ok(self
            .network
            .open(url, headers, home, self.patience, &mut cookies)?)
    }

    /// Reads until it is clear what comes and whether it goes on.
    fn sample(&self, reply: &mut Reply) -> Result<Sample, Outcome> {
        let mut bytes = Vec::new();
        let mut buffer = [0; 16 * 1024];
        let mut content = Content::Unknown;
        let mut recognised = None;
        while bytes.len() < SAMPLE {
            let is_long_enough =
                recognised.is_some_and(|since: Instant| since.elapsed() >= WATCHED);
            if is_long_enough || Instant::now() >= self.deadline {
                break;
            }
            match reply.read(&mut buffer) {
                Ok(0) => {
                    return Ok(Sample {
                        content: recognise(&bytes),
                        bytes,
                        has_ended: true,
                    });
                }
                Ok(length) => bytes.extend_from_slice(&buffer[..length]),
                Err(_) if recognised.is_some() => break,
                Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                    return Err(Answer::Timeout.into());
                }
                Err(_) if bytes.is_empty() => return Err(Answer::Empty.into()),
                Err(_) => return Err(Answer::Connection.into()),
            }
            if recognised.is_none() {
                content = recognise(&bytes);
                match content {
                    Content::Media => recognised = Some(Instant::now()),
                    Content::HlsList | Content::WebPage => break,
                    Content::DashList | Content::Unknown => {}
                }
            }
        }
        Ok(Sample {
            bytes,
            content,
            has_ended: false,
        })
    }

    fn rest_of_list(&self, reply: &mut Reply, mut bytes: Vec<u8>) -> Result<String, Outcome> {
        let mut buffer = [0; 16 * 1024];
        loop {
            if bytes.len() > LONGEST_LIST {
                return Err(Answer::Unknown.into());
            }
            if Instant::now() >= self.deadline {
                return Err(Answer::Timeout.into());
            }
            match reply.read(&mut buffer) {
                Ok(0) => return Ok(String::from_utf8_lossy(&bytes).into_owned()),
                Ok(length) => bytes.extend_from_slice(&buffer[..length]),
                Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                    return Err(Answer::Timeout.into());
                }
                Err(_) => return Err(Answer::Connection.into()),
            }
        }
    }

    fn list(&self, url: &Url) -> Result<(Url, List), Outcome> {
        let mut reply = self.open(url)?;
        let sample = self.sample(&mut reply)?;
        if sample.content != Content::HlsList {
            return Err(Answer::Unknown.into());
        }
        let text = self.rest_of_list(&mut reply, sample.bytes)?;
        Ok((reply.url, hls::parse(&text)))
    }

    /// Goes from a list to one of its segments, which is the only proof that
    /// there is something to see.
    fn follow(&self, url: &Url, text: &str, marks: &mut Vec<Mark>) -> Result<Answer, Outcome> {
        let variants = match hls::parse(text) {
            List::Segments(segments) => return self.segment(url, &segments, marks),
            List::Variants(variants) => variants,
        };
        let mut last = Outcome::from(Answer::NoSegments);
        for variant in variants.iter().take(MOST_VARIANTS) {
            let Ok(address) = url.join(variant) else {
                continue;
            };
            let found = match self.list(&address) {
                Ok((url, List::Segments(segments))) => self.segment(&url, &segments, marks),
                Ok((_, List::Variants(_))) => Err(Answer::Unknown.into()),
                Err(outcome) => Err(outcome),
            };
            match found {
                Err(outcome) if matches!(outcome.answer, Answer::SegmentsGone(_)) => last = outcome,
                found => return found,
            }
        }
        Err(last)
    }

    fn segment(
        &self,
        url: &Url,
        segments: &Segments,
        marks: &mut Vec<Mark>,
    ) -> Result<Answer, Outcome> {
        let first_try = self.watch_segment(url, segments, marks);
        let is_gone = |tried: &Result<Answer, Outcome>| {
            tried
                .as_ref()
                .is_err_and(|outcome| matches!(outcome.answer, Answer::SegmentsGone(_)))
        };
        if !is_gone(&first_try) || segments.has_ended {
            return first_try;
        }
        // The segment may have left the live list in the meantime.
        match self.list(url)? {
            (url, List::Segments(segments)) => self.watch_segment(&url, &segments, marks),
            _ => first_try,
        }
    }

    fn watch_segment(
        &self,
        url: &Url,
        segments: &Segments,
        marks: &mut Vec<Mark>,
    ) -> Result<Answer, Outcome> {
        // The last one may still be on its way to the server.
        let addresses = &segments.addresses;
        let Some(address) = addresses.iter().rev().nth(1).or(addresses.last()) else {
            return Err(Answer::NoSegments.into());
        };
        let address = url
            .join(address)
            .map_err(|_| Outcome::from(Answer::Protocol))?;
        let mut reply = self.open(&address)?;
        let sample = self.sample(&mut reply)?;
        let is_media = match sample.content {
            Content::Media => true,
            Content::Unknown => {
                segments.is_encrypted && !sample.bytes.is_empty() && !is_text(&sample.bytes)
            }
            _ => false,
        };
        if !is_media {
            return Err(if sample.bytes.is_empty() {
                Answer::Empty
            } else {
                Answer::Unknown
            }
            .into());
        }
        marks.push(mark(reply.url.as_str().as_bytes()));
        if segments.has_ended && segments.seconds < SHORT_FILM_SECONDS {
            Ok(Answer::ShortFilm)
        } else {
            Ok(Answer::Works)
        }
    }
}

fn accept(reply: Reply, gone: fn(u16) -> Answer) -> Result<Reply, Outcome> {
    let answer = match reply.status {
        200..=299 => return Ok(reply),
        401 | 403 | 451 => Answer::Refused(reply.status),
        404 | 410 => gone(reply.status),
        status => Answer::Status(status),
    };
    Err(Outcome {
        answer,
        marks: Vec::new(),
        retry_after: reply.retry_after,
    })
}

fn is_text(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .take(512)
        .all(|byte| (b' '..=b'~').contains(byte) || byte.is_ascii_whitespace())
}

fn mark(content: &[u8]) -> Mark {
    let mut mark = Mark::default();
    mark.copy_from_slice(&Sha256::digest(content)[..16]);
    mark
}
