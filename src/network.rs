//! Sends one request at a time over a connection of its own, and never into the
//! network at home unless asked to.

use std::io::{self, Read};
use std::net::{SocketAddr, ToSocketAddrs};
use std::sync::mpsc;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ureq::Agent;
use ureq::config::Config;
use ureq::http::{Uri, header};
use ureq::unversioned::resolver::{ArrayVec, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use url::Url;

use crate::address::is_public;
use crate::lane::Patience;

const MOST_REDIRECTS: usize = 8;
/// How old an answer of another server may be to show that the own connection
/// works.
const RECENT: Duration = Duration::from_secs(300);
/// Enough for most channels that work.
const SHORT_TIMEOUT: Duration = Duration::from_secs(5);
const MOST_ADDRESSES: usize = 16;

#[derive(Debug, Clone)]
pub struct Settings {
    pub timeout: Duration,
    pub user_agent: String,
    /// Servers in the own network that may be asked.
    pub local: Vec<String>,
}

/// Why there was no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The name of the server does not exist, while other servers answer.
    NoName,
    NameLookup,
    Timeout,
    Connection,
    Certificate,
    Protocol,
    /// The address is in the own network, and was not allowed.
    Local {
        is_redirect: bool,
    },
    /// Redirected to something else than HTTP, or without end.
    Redirect,
}

pub struct Reply {
    pub status: u16,
    /// Where the answer came from after all redirects.
    pub url: Url,
    pub is_redirected: bool,
    pub length: Option<u64>,
    pub retry_after: Option<Duration>,
    body: Box<dyn Read + Send>,
}

impl Read for Reply {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.body.read(buffer)
    }
}

/// The cookies of one attempt to watch a channel, each for the server that set
/// it.
#[derive(Debug, Default)]
pub struct Cookies(Vec<Cookie>);

#[derive(Debug)]
struct Cookie {
    host: String,
    is_secure: bool,
    name: String,
    value: String,
}

const MOST_COOKIES: usize = 50;
const LONGEST_COOKIE: usize = 4096;

impl Cookies {
    fn keep(&mut self, url: &Url, header: &str) {
        let mut parts = header.split(';').map(str::trim);
        let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else {
            return;
        };
        let is_removed = parts.any(|part| part.eq_ignore_ascii_case("max-age=0"));
        let host = url.host_str().unwrap_or_default();
        self.0
            .retain(|known| known.host != host || known.name != name);
        if !is_removed && header.len() <= LONGEST_COOKIE && self.0.len() < MOST_COOKIES {
            self.0.push(Cookie {
                host: host.to_owned(),
                is_secure: url.scheme() == "https",
                name: name.to_owned(),
                value: value.to_owned(),
            });
        }
    }

    /// The header for a server, with what the playlist asks to send in front.
    fn header(&self, url: &Url, from_list: Option<&str>) -> Option<String> {
        let is_for = |cookie: &&Cookie| {
            Some(cookie.host.as_str()) == url.host_str()
                && (!cookie.is_secure || url.scheme() == "https")
        };
        let own = self
            .0
            .iter()
            .filter(is_for)
            .map(|cookie| format!("{}={}", cookie.name, cookie.value));
        let all: Vec<String> = from_list
            .map(str::to_owned)
            .into_iter()
            .chain(own)
            .collect();
        (!all.is_empty()).then(|| all.join("; "))
    }
}

pub struct Network {
    patient: Agent,
    impatient: Agent,
    timeout: Duration,
    last_answer: Mutex<Option<Instant>>,
}

impl Network {
    pub fn new(settings: &Settings) -> Self {
        Self {
            patient: agent(settings, settings.timeout),
            impatient: agent(settings, settings.timeout.min(SHORT_TIMEOUT)),
            timeout: settings.timeout,
            last_answer: Mutex::new(None),
        }
    }

    /// The time that is waited for one answer.
    pub fn timeout(&self, patience: Patience) -> Duration {
        match patience {
            Patience::Short => self.timeout.min(SHORT_TIMEOUT),
            Patience::Full => self.timeout,
        }
    }

    /// Asks for an address and follows redirects. Headers with a login only go
    /// to the server that the list names.
    pub fn open(
        &self,
        url: &Url,
        headers: &[(String, String)],
        home: &Url,
        patience: Patience,
        cookies: &mut Cookies,
    ) -> Result<Reply, Failure> {
        let mut url = url.clone();
        for hop in 0..=MOST_REDIRECTS {
            let reply = self
                .ask(&url, headers, home, patience, cookies)
                .map_err(|failure| match failure {
                    Failure::Local { .. } => Failure::Local {
                        is_redirect: hop > 0 || !is_same_server(&url, home),
                    },
                    failure => failure,
                })?;
            let Answered::Elsewhere(target) = reply else {
                let Answered::Here(reply) = reply else {
                    continue;
                };
                return Ok(Reply {
                    is_redirected: hop > 0,
                    ..reply
                });
            };
            url = target;
        }
        Err(Failure::Redirect)
    }

    fn ask(
        &self,
        url: &Url,
        headers: &[(String, String)],
        home: &Url,
        patience: Patience,
        cookies: &mut Cookies,
    ) -> Result<Answered, Failure> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Failure::Redirect);
        }
        let uri: Uri = url
            .as_str()
            .replace('|', "%7C")
            .parse()
            .map_err(|_| Failure::Protocol)?;
        let mut request = self.agent(patience).get(uri);
        let mut from_list = None;
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("cookie") {
                from_list = is_same_server(url, home).then_some(value.as_str());
                continue;
            }
            let is_harmless =
                matches!(name.to_ascii_lowercase().as_str(), "user-agent" | "referer");
            if is_harmless || is_same_server(url, home) {
                request = request.header(name, value);
            }
        }
        if let Some(value) = cookies.header(url, from_list) {
            request = request.header(header::COOKIE, value);
        }
        let response = request.call().map_err(|error| self.failure(&error))?;
        *self
            .last_answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
        for cookie in response.headers().get_all(header::SET_COOKIE) {
            if let Ok(cookie) = cookie.to_str() {
                cookies.keep(url, cookie);
            }
        }
        let header = |name| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308)
            && let Some(location) = header(header::LOCATION)
        {
            return url
                .join(location)
                .map(Answered::Elsewhere)
                .map_err(|_| Failure::Redirect);
        }
        let number = |name| header(name).and_then(|value| value.trim().parse().ok());
        Ok(Answered::Here(Reply {
            status,
            url: url.clone(),
            is_redirected: false,
            length: number(header::CONTENT_LENGTH),
            retry_after: number(header::RETRY_AFTER).map(Duration::from_secs),
            body: Box::new(response.into_body().into_reader()),
        }))
    }

    fn failure(&self, error: &ureq::Error) -> Failure {
        match error {
            ureq::Error::Timeout(ureq::Timeout::Resolve) | ureq::Error::HostNotFound => {
                Failure::NameLookup
            }
            ureq::Error::Timeout(_) => Failure::Timeout,
            ureq::Error::Other(other) => match other.downcast_ref() {
                Some(NameError::Unknown) if self.others_answer() => Failure::NoName,
                Some(NameError::Local) => Failure::Local { is_redirect: false },
                _ => Failure::NameLookup,
            },
            ureq::Error::Rustls(_) | ureq::Error::Tls(_) => Failure::Certificate,
            ureq::Error::ConnectionFailed => Failure::Connection,
            ureq::Error::Io(error) => failure_of_io(error),
            _ => Failure::Protocol,
        }
    }

    fn agent(&self, patience: Patience) -> &Agent {
        match patience {
            Patience::Short => &self.impatient,
            Patience::Full => &self.patient,
        }
    }

    fn others_answer(&self) -> bool {
        let last = *self
            .last_answer
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        last.is_some_and(|last| last.elapsed() < RECENT)
    }
}

fn agent(settings: &Settings, timeout: Duration) -> Agent {
    let config = Config::builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .max_idle_connections(0)
        .proxy(None)
        .user_agent(&settings.user_agent)
        .timeout_resolve(Some(timeout))
        .timeout_connect(Some(timeout))
        .timeout_recv_response(Some(timeout))
        .timeout_per_read(Some(timeout))
        .build();
    let guard = Guard {
        local: settings.local.iter().map(|host| plain_host(host)).collect(),
    };
    Agent::with_parts(config, DefaultConnector::default(), guard)
}

/// Tells a certificate that is not valid from a connection that broke, which
/// both arrive as an error of the connection.
fn failure_of_io(error: &io::Error) -> Failure {
    let is_tls = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        .is_some();
    match error.kind() {
        _ if is_tls => Failure::Certificate,
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Failure::Timeout,
        _ => Failure::Connection,
    }
}

enum Answered {
    Here(Reply),
    Elsewhere(Url),
}

fn is_same_server(one: &Url, other: &Url) -> bool {
    one.scheme() == other.scheme()
        && one.host() == other.host()
        && one.port_or_known_default() == other.port_or_known_default()
}

fn plain_host(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// Looks up a name and only passes on addresses that may be connected to. The
/// connection goes to the address that was judged here.
#[derive(Debug)]
struct Guard {
    local: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
enum NameError {
    #[error("the name does not exist")]
    Unknown,
    #[error("the name could not be looked up")]
    Trouble,
    #[error("the address is in the own network")]
    Local,
}

impl From<NameError> for ureq::Error {
    fn from(error: NameError) -> Self {
        Self::Other(Box::new(error))
    }
}

impl Resolver for Guard {
    fn resolve(
        &self,
        uri: &Uri,
        _: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let host = plain_host(uri.host().unwrap_or_default());
        let port = uri
            .port_u16()
            .unwrap_or(if uri.scheme_str() == Some("https") {
                443
            } else {
                80
            });
        let (sender, receiver) = mpsc::sync_channel(1);
        let name = host.clone();
        // The system has no way to stop a lookup, so a slow one is left behind.
        std::thread::Builder::new()
            .spawn(move || sender.send((name.as_str(), port).to_socket_addrs()))
            .map_err(ureq::Error::Io)?;
        let addresses = receiver
            .recv_timeout(*timeout.after)
            .map_err(|_| ureq::Error::Timeout(ureq::Timeout::Resolve))?
            .map_err(|error| judge_lookup(&error))?;
        self.judge(&host, addresses).map_err(Into::into)
    }
}

impl Guard {
    fn judge(
        &self,
        host: &str,
        addresses: impl Iterator<Item = SocketAddr>,
    ) -> Result<ResolvedSocketAddrs, NameError> {
        let mut found: ResolvedSocketAddrs =
            ArrayVec::from_fn(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
        let is_allowed = self.local.iter().any(|local| local == host);
        for address in addresses.take(MOST_ADDRESSES) {
            if !is_allowed && !is_public(address.ip()) {
                return Err(NameError::Local);
            }
            found.push(address);
        }
        if found.is_empty() {
            Err(NameError::Trouble)
        } else {
            Ok(found)
        }
    }
}

/// A name that does not exist has no error kind of its own, only a number on
/// Windows and a text elsewhere.
fn judge_lookup(error: &io::Error) -> NameError {
    const HOST_NOT_FOUND: i32 = 11001;
    let text = error.to_string();
    let texts = [
        "Name or service not known",
        "nodename nor servname provided",
        "Name does not resolve",
    ];
    if error.raw_os_error() == Some(HOST_NOT_FOUND)
        || texts.iter().any(|known| text.contains(known))
    {
        NameError::Unknown
    } else {
        NameError::Trouble
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_on_no_address_at_home() {
        let guard = Guard {
            local: vec!["tv.lan".into()],
        };
        let judge = |host: &str, addresses: &[&str]| {
            let addresses = addresses.iter().map(|address| address.parse().unwrap());
            guard.judge(host, addresses).map(|found| found.len())
        };
        assert_eq!(judge("h", &["1.1.1.1:80", "8.8.8.8:80"]), Ok(2));
        assert_eq!(
            judge("h", &["1.1.1.1:80", "192.168.1.1:80"]),
            Err(NameError::Local)
        );
        assert_eq!(judge("tv.lan", &["192.168.1.1:80"]), Ok(1));
        assert_eq!(judge("h", &[]), Err(NameError::Trouble));
    }

    #[test]
    fn cookies_go_back_to_the_server_that_set_them() {
        let url = |address: &str| Url::parse(address).unwrap();
        let mut cookies = Cookies::default();
        cookies.keep(&url("http://a/x"), "one=1; Path=/; HttpOnly");
        cookies.keep(&url("https://a/x"), "two=2");
        cookies.keep(&url("http://b/"), "other=3");
        cookies.keep(&url("http://a/"), "no name");
        assert_eq!(
            cookies.header(&url("http://a:81/y"), None).as_deref(),
            Some("one=1")
        );
        assert_eq!(
            cookies
                .header(&url("https://a/"), Some("list=0"))
                .as_deref(),
            Some("list=0; one=1; two=2")
        );
        assert_eq!(cookies.header(&url("http://c/"), None), None);
        cookies.keep(&url("http://a/"), "one=4");
        cookies.keep(&url("https://a/"), "two=; Max-Age=0");
        assert_eq!(
            cookies.header(&url("https://a/"), None).as_deref(),
            Some("one=4")
        );
    }

    #[test]
    fn a_failed_lookup_is_no_proof_that_a_name_is_gone() {
        let missing =
            io::Error::other("failed to lookup address information: Name or service not known");
        assert_eq!(judge_lookup(&missing), NameError::Unknown);
        let failed = io::Error::other(
            "failed to lookup address information: Temporary failure in name resolution",
        );
        assert_eq!(judge_lookup(&failed), NameError::Trouble);
    }

    #[test]
    fn a_missing_name_counts_only_while_others_answer() {
        let network = Network::new(&Settings {
            timeout: Duration::from_secs(1),
            user_agent: "t".into(),
            local: Vec::new(),
        });
        let error = NameError::Unknown.into();
        assert_eq!(network.failure(&error), Failure::NameLookup);
        *network.last_answer.lock().unwrap() = Some(Instant::now());
        assert_eq!(network.failure(&error), Failure::NoName);
    }
}
