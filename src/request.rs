//! What to ask a server for one channel, and the login that is in it.

use std::collections::{HashMap, HashSet};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use url::Url;

use crate::playlist::Channel;
use crate::text::is_secret_key;

/// The user name and password of an account.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Login {
    pub user: String,
    pub password: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub url: Url,
    pub headers: Vec<(String, String)>,
    pub login: Option<Login>,
    /// The number of the stream at a provider with logins in the path.
    pub stream: Option<String>,
}

/// Why a channel cannot be checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// Another protocol than HTTP, mostly one that only works in the network of
    /// the provider.
    Protocol,
    Page,
    Address,
}

/// Parts of a path that are never a login.
const PLAIN_WORDS: [&str; 14] = [
    "hls", "live", "stream", "streams", "tv", "channel", "channels", "play", "video", "media",
    "iptv", "radio", "ts", "m3u8",
];
const FILMS: [&str; 8] = ["mp4", "mkv", "avi", "mov", "m4v", "wmv", "mpg", "mpeg"];
/// Headers that say how a message is sent and not what is asked.
const NOT_FROM_A_LIST: [&str; 9] = [
    "host",
    "connection",
    "content-length",
    "transfer-encoding",
    "upgrade",
    "te",
    "trailer",
    "expect",
    "range",
];

impl Request {
    pub fn new(channel: &Channel) -> Result<Self, Skip> {
        let address = channel.address.trim();
        if address.starts_with('@') {
            return Err(Skip::Page);
        }
        let mut url = Url::parse(address).map_err(|_| {
            if address.contains("://") {
                Skip::Address
            } else {
                Skip::Protocol
            }
        })?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Skip::Protocol);
        }
        if !url.has_host() {
            return Err(Skip::Address);
        }
        url.set_fragment(None);
        let mut headers: Vec<(String, String)> = Vec::new();
        for (name, value) in &channel.headers {
            let name = name.trim_start_matches('!');
            headers.retain(|(known, _)| !known.eq_ignore_ascii_case(name));
            if is_sendable(name, value) {
                headers.push((name.to_owned(), value.clone()));
            }
        }
        if !url.username().is_empty() || url.password().is_some() {
            let decode = |text| percent_decode(text);
            let pair = format!(
                "{}:{}",
                decode(url.username()),
                decode(url.password().unwrap_or_default())
            );
            headers.retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
            headers.push((
                "Authorization".into(),
                format!("Basic {}", BASE64_STANDARD.encode(pair)),
            ));
            url.set_username("")
                .and_then(|()| url.set_password(None))
                .map_err(|()| Skip::Address)?;
        }
        let (login, stream) = login_in_path(&url).or_else(|| login_in_query(&url)).unzip();
        Ok(Self {
            url,
            headers,
            login,
            stream,
        })
    }

    /// Whether this is a film or an episode, which ends, and not a channel.
    pub fn is_film(&self) -> bool {
        let mut parts = self.url.path().split('/').filter(|part| !part.is_empty());
        let extension = self
            .url
            .path()
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_ascii_lowercase());
        parts.next().is_some_and(|first| {
            matches!(
                first,
                "movie" | "movies" | "series" | "vod" | "film" | "films"
            )
        }) || extension.is_some_and(|extension| FILMS.contains(&extension.as_str()))
    }

    /// The same for two channels that ask for exactly the same thing.
    pub fn identity(&self) -> String {
        let mut identity = self.url.to_string();
        for (name, value) in &self.headers {
            identity.push('\n');
            identity.push_str(&name.to_ascii_lowercase());
            identity.push('=');
            identity.push_str(value);
        }
        identity
    }

    pub fn host(&self) -> String {
        self.url.host_str().unwrap_or_default().to_owned()
    }
}

fn is_sendable(name: &str, value: &str) -> bool {
    let is_token = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
    !name.is_empty()
        && name.bytes().all(is_token)
        && !value.is_empty()
        && value.bytes().all(|byte| (b' '..=b'~').contains(&byte))
        && !NOT_FROM_A_LIST.contains(&name.to_ascii_lowercase().as_str())
}

fn percent_decode(text: &str) -> String {
    let joined = format!("a={}", text.replace('+', "%2B").replace('&', "%26"));
    let decoded = url::form_urlencoded::parse(joined.as_bytes()).next();
    decoded.map_or_else(String::new, |(_, value)| value.into_owned())
}

/// Finds `/live/user/password/123.ts` and `/user/password/123`, the two forms
/// that panels of the Xtream kind use.
fn login_in_path(url: &Url) -> Option<(Login, String)> {
    let parts: Vec<&str> = url
        .path()
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let (kind, user, password, file) = match parts[..] {
        [kind @ ("live" | "movie" | "series"), user, password, file] => {
            (kind, user, password, file)
        }
        [user, password, file] => ("live", user, password, file),
        _ => return None,
    };
    let (number, extension) = file.split_once('.').unwrap_or((file, ""));
    let is_number = !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
    if !is_number || extension.contains('.') || (is_plain(user) && is_plain(password)) {
        return None;
    }
    let login = Login {
        user: percent_decode(user),
        password: percent_decode(password),
    };
    Some((login, format!("{kind}/{number}")))
}

fn login_in_query(url: &Url) -> Option<(Login, String)> {
    let value = |wanted: &str| {
        let mut pairs = url.query_pairs();
        pairs
            .find(|(key, _)| key.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.into_owned())
    };
    let login = Login {
        user: value("username")?,
        password: value("password")?,
    };
    let rest: Vec<String> = url
        .query_pairs()
        .filter(|(key, _)| {
            !matches!(
                key.to_ascii_lowercase().as_str(),
                "username" | "password" | "output" | "extension"
            )
        })
        .map(|(key, value)| format!("{key}={value}"))
        .collect();
    Some((login, format!("{}?{}", url.path(), rest.join("&"))))
}

/// Everything in the addresses and headers of a list that must not be shown, in
/// each spelling that it has there.
///
/// Where nothing says what is a login, a part of an address counts as one when it
/// looks made up, or when many channels of a server have it in common. A word that
/// the list uses for its channels, such as `sport`, is none of these.
pub fn secrets(channels: &[Channel]) -> Vec<String> {
    const MANY: usize = 3;
    let words = words(channels);
    let mut found = Vec::new();
    let mut add = |text: &str| {
        found.push(text.to_owned());
        found.push(percent_decode(text));
    };
    let mut common: HashMap<(String, usize, String), usize> = HashMap::new();
    let mut servers: HashMap<String, usize> = HashMap::new();
    for channel in channels {
        for (name, value) in &channel.headers {
            let name = name.to_ascii_lowercase();
            if matches!(name.as_str(), "cookie" | "authorization") || name.starts_with("x-") {
                add(value);
            }
        }
        let Ok(url) = Url::parse(channel.address.trim_start_matches('@')) else {
            continue;
        };
        add(url.username());
        add(url.password().unwrap_or_default());
        for pair in url.query().unwrap_or_default().split('&') {
            let (key, value) = pair.split_once('=').unwrap_or(("", pair));
            if is_secret_key(key) || is_made_up(value) {
                add(value);
            }
        }
        let folders: Vec<&str> = url.path().split('/').skip(1).collect();
        let (file, folders) = folders.split_last().unwrap_or((&"", &[]));
        if is_made_up(file.split('.').next().unwrap_or_default()) {
            add(file.split('.').next().unwrap_or_default());
        }
        if login_in_path(&url).is_some() {
            // Without `/live/` in front, it may as well be a path of words.
            let is_plain_path = folders.len() == 2;
            for folder in folders.iter().rev().take(2) {
                if !(is_plain_path && words.contains(&folder.to_lowercase())) {
                    add(folder);
                }
            }
        }
        let server = url.host_str().unwrap_or_default().to_owned();
        *servers.entry(server.clone()).or_default() += 1;
        for (place, folder) in folders
            .iter()
            .enumerate()
            .filter(|(_, folder)| !is_plain(folder) && !words.contains(&folder.to_lowercase()))
        {
            if is_made_up(folder) {
                add(folder);
            }
            *common
                .entry((server.clone(), place, (*folder).to_owned()))
                .or_default() += 1;
        }
    }
    for ((server, _, folder), count) in common {
        if count >= MANY && count == servers[&server] {
            add(&folder);
        }
    }
    found
}

/// The words that name channels: those in a group, and those in the names of
/// several channels. One name alone may hold the login itself.
fn words(channels: &[Channel]) -> HashSet<String> {
    let split = |text: &str| -> HashSet<String> {
        let words = text.split(|letter: char| !letter.is_alphanumeric());
        words
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut found = HashSet::new();
    for channel in channels {
        channel
            .groups
            .iter()
            .for_each(|group| found.extend(split(group)));
        for word in split(&channel.name) {
            *names.entry(word).or_default() += 1;
        }
    }
    found.extend(
        names
            .into_iter()
            .filter(|(_, count)| *count > 1)
            .map(|(word, _)| word),
    );
    found
}

fn is_plain(part: &str) -> bool {
    part.is_empty() || PLAIN_WORDS.contains(&part.to_ascii_lowercase().as_str())
}

/// Whether a part of an address looks like a token and not like a word.
fn is_made_up(part: &str) -> bool {
    const LONG: usize = 20;
    let has = |is: fn(&u8) -> bool| part.as_bytes().iter().any(is);
    let is_mixed = has(u8::is_ascii_digit) && has(u8::is_ascii_alphabetic);
    part.len() >= LONG || part.contains(['@', '%']) || (part.len() >= 8 && is_mixed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(address: &str, headers: &[(&str, &str)]) -> Channel {
        let headers = headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
        Channel {
            address: address.into(),
            headers: headers.collect(),
            ..Channel::default()
        }
    }

    fn request(address: &str) -> Request {
        Request::new(&channel(address, &[])).ok().unwrap()
    }

    fn login(address: &str) -> Option<(String, String, String)> {
        let request = request(address);
        let login = request.login?;
        Some((login.user, login.password, request.stream?))
    }

    #[test]
    fn finds_the_login_of_a_panel() {
        let known =
            |stream: &str| Some(("us@er".to_owned(), "pa ss".to_owned(), stream.to_owned()));
        for (address, expected) in [
            ("http://h/live/us%40er/pa%20ss/12.ts", known("live/12")),
            ("http://h:8080/us@er/pa%20ss/12", known("live/12")),
            ("http://h/movie/us@er/pa%20ss/12.mkv", known("movie/12")),
            (
                "http://h/play?username=us%40er&password=pa+ss&id=3&output=ts",
                known("/play?id=3"),
            ),
            ("http://h/hls/live/12.ts", None),
            ("http://h/us/er/index.m3u8", None),
            ("http://h/a/b/c/12.ts", None),
        ] {
            assert_eq!(login(address), expected, "{address}");
        }
    }

    #[test]
    fn a_login_before_the_host_becomes_a_header() {
        let request = request("http://us%3Aer:p%40ss@h/1.ts#x");
        assert_eq!(request.url.as_str(), "http://h/1.ts");
        assert_eq!(
            request.headers,
            [(
                "Authorization".to_owned(),
                "Basic dXM6ZXI6cEBzcw==".to_owned()
            )]
        );
    }

    #[test]
    fn says_what_cannot_be_checked() {
        for (address, skip) in [
            ("udp://@239.0.0.1:1234", Skip::Protocol),
            ("rtp://1.2.3.4", Skip::Protocol),
            ("plugin://plugin.video/x", Skip::Protocol),
            ("films/one.mkv", Skip::Protocol),
            ("C:\\films\\one.mkv", Skip::Protocol),
            ("@http://h/page.html", Skip::Page),
            ("http://", Skip::Address),
            ("http://a b/", Skip::Address),
        ] {
            assert_eq!(
                Request::new(&channel(address, &[])).err(),
                Some(skip),
                "{address}"
            );
        }
    }

    #[test]
    fn sends_no_header_that_changes_the_message() {
        let list = [
            ("user-agent", "A"),
            ("User-Agent", "B"),
            ("Host", "x"),
            ("X-A", "a\r\nHost: x"),
            ("X B", "c"),
            ("!X-C", "d"),
        ];
        let request = Request::new(&channel("http://h/", &list)).ok().unwrap();
        let headers: Vec<_> = request
            .headers
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        assert_eq!(headers, ["User-Agent=B", "X-C=d"]);
    }

    #[test]
    fn knows_films_and_equal_requests() {
        assert!(request("http://h/movie/a/b/1.mkv").is_film());
        assert!(request("http://h/x.MP4?a").is_film());
        assert!(!request("http://h/live/a/b/1.ts").is_film());
        assert_eq!(
            request("HTTP://H:80/1.ts").identity(),
            request("http://h/1.ts#a").identity()
        );
        let other = Request::new(&channel("http://h/1.ts", &[("Referer", "r")]))
            .ok()
            .unwrap();
        assert_ne!(request("http://h/1.ts").identity(), other.identity());
    }

    #[test]
    fn lists_every_spelling_of_a_secret() {
        let found = secrets(&[channel(
            "http://me:pw@h/live/us%40er/word/1.ts?token=t%3D1",
            &[("Cookie", "c=1")],
        )]);
        for spelling in [
            "me", "pw", "us%40er", "us@er", "word", "t%3D1", "t=1", "c=1",
        ] {
            assert!(found.iter().any(|known| known == spelling));
        }
    }

    #[test]
    fn finds_logins_that_no_name_gives_away() {
        let list = |addresses: &[&str]| {
            secrets(
                &addresses
                    .iter()
                    .map(|address| channel(address, &[]))
                    .collect::<Vec<_>>(),
            )
        };
        let has = |found: &[String], text: &str| found.iter().any(|known| known == text);
        let folders = list(&[
            "http://h/ann/kestrel/index.m3u8",
            "http://h/ann/kestrel/2.m3u8",
            "http://h/ann/kestrel/3.m3u8",
        ]);
        assert!(has(&folders, "ann") && has(&folders, "kestrel"));
        let mut sport: Vec<Channel> = (1..5)
            .map(|n| channel(&format!("http://h/sport/nl/{n}/index.m3u8"), &[]))
            .collect();
        for (number, channel) in sport.iter_mut().enumerate() {
            channel.name = format!("NL: Sport {number} nl");
        }
        assert!(!has(&secrets(&sport), "sport") && !has(&secrets(&sport), "nl"));
        // In the name of one channel, a word may be the login.
        sport.truncate(1);
        sport[0].address = "http://h/live/sport/nl/1.ts".into();
        assert!(has(&secrets(&sport), "sport") && has(&secrets(&sport), "nl"));
        let token = list(&["http://h/hls/live/news.m3u8?st=Ab3dEf9h&q=hd"]);
        assert!(
            has(&token, "Ab3dEf9h")
                && !has(&token, "news")
                && !has(&token, "hls")
                && !has(&token, "hd")
        );
        assert!(has(
            &list(&["http://h/a1b2c3d4e5/index.m3u8"]),
            "a1b2c3d4e5"
        ));
    }
}
