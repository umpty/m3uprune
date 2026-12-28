//! Reads a channel list without changing or losing a byte of it.

use std::collections::HashSet;
use std::ops::Range;

/// One channel: an address and the lines that belong to it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Channel {
    /// The number of the line with the address, starting at 1.
    pub line: usize,
    pub name: String,
    pub groups: Vec<String>,
    pub guide_id: String,
    pub shift: String,
    pub address: String,
    /// Headers that the list asks to send, in the order of the list.
    pub headers: Vec<(String, String)>,
    /// Everything else that the list says about how to play this channel.
    pub options: Vec<String>,
    /// Lines that go when the channel goes.
    pub lines: Vec<Range<usize>>,
    /// A line that names a group for this channel, and in some players also for
    /// those after it.
    pub group_line: Option<Range<usize>>,
    pub names_its_group: bool,
}

/// Why a file is not a channel list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotAList {
    #[error("has no channels")]
    Empty,
    #[error("is the playlist of a single stream and not a list of channels")]
    Stream,
    #[error("is a web page and not a playlist. The provider may have refused the download")]
    WebPage,
    #[error("is in UTF-16. Save it as UTF-8")]
    Utf16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Playlist {
    bytes: Vec<u8>,
    pub channels: Vec<Channel>,
}

const BYTE_ORDER_MARK: &[u8] = b"\xef\xbb\xbf";

impl Playlist {
    pub fn parse(bytes: Vec<u8>) -> Result<Self, NotAList> {
        if bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff") {
            return Err(NotAList::Utf16);
        }
        let mut reader = Reader::default();
        for (number, range) in lines(&bytes).enumerate() {
            let content = content(&bytes, &range);
            if reader.read(number + 1, range, &decode(content))? == Next::Stop {
                break;
            }
        }
        if reader.channels.is_empty() {
            return Err(NotAList::Empty);
        }
        Ok(Self {
            bytes,
            channels: reader.channels,
        })
    }

    /// The list without some of its channels. Every other byte stays.
    pub fn without(&self, removed: &HashSet<usize>) -> Vec<u8> {
        let mut gone: Vec<Range<usize>> = Vec::new();
        for (index, channel) in self.channels.iter().enumerate() {
            if !removed.contains(&index) {
                continue;
            }
            gone.extend(channel.lines.iter().cloned());
            if let Some(line) = &channel.group_line
                && !self.is_group_needed_after(index, removed)
            {
                gone.push(line.clone());
            }
        }
        gone.sort_by_key(|range| range.start);
        let mut kept = Vec::with_capacity(self.bytes.len());
        let mut at = 0;
        for range in gone {
            kept.extend_from_slice(&self.bytes[at..range.start]);
            at = range.end;
        }
        kept.extend_from_slice(&self.bytes[at..]);
        kept
    }

    fn is_group_needed_after(&self, index: usize, removed: &HashSet<usize>) -> bool {
        let following = self.channels.iter().enumerate().skip(index + 1);
        following
            .take_while(|(_, channel)| channel.group_line.is_none())
            .any(|(next, channel)| !channel.names_its_group && !removed.contains(&next))
    }
}

/// The ranges of the lines with their ends, which are LF, CR LF or CR.
fn lines(bytes: &[u8]) -> impl Iterator<Item = Range<usize>> {
    let mut start = if bytes.starts_with(BYTE_ORDER_MARK) {
        BYTE_ORDER_MARK.len()
    } else {
        0
    };
    std::iter::from_fn(move || {
        if start >= bytes.len() {
            return None;
        }
        let rest = &bytes[start..];
        let length = match rest.iter().position(|byte| matches!(byte, b'\n' | b'\r')) {
            Some(at) if rest[at..].starts_with(b"\r\n") => at + 2,
            Some(at) => at + 1,
            None => rest.len(),
        };
        let line = start..start + length;
        start = line.end;
        Some(line)
    })
}

fn content<'a>(bytes: &'a [u8], range: &Range<usize>) -> &'a [u8] {
    bytes[range.clone()].trim_ascii()
}

/// Older lists are not in UTF-8. Bytes that are not are kept visible in an
/// address, as the escapes that a player would send.
fn decode(line: &[u8]) -> String {
    use std::fmt::Write;
    let is_address = !line.starts_with(b"#");
    let mut text = String::with_capacity(line.len());
    for chunk in line.utf8_chunks() {
        text.push_str(chunk.valid());
        for byte in chunk.invalid() {
            if is_address {
                let _ = write!(text, "%{byte:02X}");
            } else {
                text.push(char::from(*byte));
            }
        }
    }
    text
}

#[derive(PartialEq, Eq)]
enum Next {
    Go,
    Stop,
}

#[derive(Default)]
struct Reader {
    channels: Vec<Channel>,
    next: Channel,
    has_title: bool,
    /// The groups of the last `#EXTGRP`, which hold until another one.
    running_groups: Vec<String>,
}

impl Reader {
    fn read(&mut self, number: usize, range: Range<usize>, line: &str) -> Result<Next, NotAList> {
        if line.is_empty() {
            return Ok(Next::Go);
        }
        let Some(directive) = line.strip_prefix('#') else {
            return self.address(number, range, line);
        };
        let (key, value) = directive.split_once(':').unwrap_or((directive, ""));
        let key = key.trim().to_ascii_uppercase();
        match key.as_str() {
            "EXTINF" => {
                if self.has_title {
                    // A title without an address goes with the next channel, or
                    // it would become the title of the one after that.
                    self.next = Channel {
                        lines: std::mem::take(&mut self.next.lines),
                        group_line: self.next.group_line.take(),
                        names_its_group: self.next.names_its_group,
                        ..Channel::default()
                    };
                }
                self.has_title = true;
                self.title(value);
            }
            "EXTGRP" => {
                self.running_groups = split_groups(value);
                self.next.lines.extend(self.next.group_line.replace(range));
                self.next.names_its_group = true;
                return Ok(Next::Go);
            }
            "EXTVLCOPT" => self.option(value),
            "KODIPROP" => self.property(value),
            "EXTHTTP" => self.headers_of_json(value),
            "EXT-X-TARGETDURATION" | "EXT-X-STREAM-INF" | "EXT-X-MEDIA-SEQUENCE" => {
                return Err(NotAList::Stream);
            }
            "WEBPROP" | "EXT-X-PLAYLIST-TYPE" => {}
            // Between the title and the address it can only be about this channel.
            _ if key.starts_with("EXT") && self.has_title && !is_about_the_list(&key) => {}
            // Not known, so it stays in the list. It may be for a player that is
            // not known either, which plays this channel in another way.
            _ => {
                let is_option = line.contains(':') && !key.contains(char::is_whitespace);
                if (self.has_title || is_option) && !is_about_the_list(&key) {
                    self.next.options.push(line.to_owned());
                }
                return Ok(Next::Go);
            }
        }
        if key != "EXTINF" {
            self.next.options.push(line.to_owned());
        }
        self.next.lines.push(range);
        Ok(Next::Go)
    }

    fn address(
        &mut self,
        number: usize,
        range: Range<usize>,
        line: &str,
    ) -> Result<Next, NotAList> {
        if self.channels.is_empty() && !self.has_title && is_web_page(line) {
            return Err(NotAList::WebPage);
        }
        if !self.has_title && !line.contains("://") {
            return Ok(Next::Go);
        }
        let mut channel = std::mem::take(&mut self.next);
        self.has_title = false;
        let (address, headers) = split_headers(line);
        address.clone_into(&mut channel.address);
        channel.headers.extend(headers);
        channel.line = number;
        channel.lines.push(range);
        if channel.groups.is_empty() {
            channel.groups.clone_from(&self.running_groups);
        } else {
            channel.names_its_group = true;
        }
        self.channels.push(channel);
        Ok(Next::Go)
    }

    fn title(&mut self, value: &str) {
        let (attributes, name) = split_title(value);
        name.trim().clone_into(&mut self.next.name);
        let mut options = Vec::new();
        for (key, value) in Attributes(attributes) {
            match key.to_ascii_lowercase().as_str() {
                "group-title" => self.next.groups = split_groups(value),
                "tvg-id" => value.trim().clone_into(&mut self.next.guide_id),
                "tvg-shift" => value.trim().clone_into(&mut self.next.shift),
                "tvg-name" if self.next.name.is_empty() => {
                    value.trim().clone_into(&mut self.next.name);
                }
                key if only_describes(key) => {}
                key => options.push(format!("{key}={value}")),
            }
        }
        options.sort();
        self.next.options.extend(options);
    }

    fn option(&mut self, value: &str) {
        let Some((key, value)) = value.split_once('=') else {
            return;
        };
        let name = match key.trim().to_ascii_lowercase().as_str() {
            "http-user-agent" => "User-Agent",
            "http-referrer" | "http-referer" => "Referer",
            "http-origin" => "Origin",
            "http-cookie" | "http-cookies" => "Cookie",
            _ => return,
        };
        let value = value.trim().trim_matches('"');
        self.next.headers.push((name.into(), value.into()));
    }

    fn property(&mut self, value: &str) {
        if let Some((key, value)) = value.split_once('=')
            && matches!(
                key.trim().to_ascii_lowercase().as_str(),
                "inputstream.adaptive.stream_headers" | "inputstream.adaptive.common_headers"
            )
        {
            self.next.headers.extend(parse_headers(value));
        }
    }

    fn headers_of_json(&mut self, value: &str) {
        if let Ok(serde_json::Value::Object(fields)) = serde_json::from_str(value) {
            for (name, value) in fields {
                if let serde_json::Value::String(value) = value {
                    self.next.headers.push((name, value));
                }
            }
        }
    }
}

/// Whether an attribute says nothing about what is played: a name, a logo, a
/// group, a place in the list or in the guide.
fn only_describes(key: &str) -> bool {
    matches!(
        key,
        "tvg-name"
            | "tvg-logo"
            | "tvg-logo-small"
            | "logo"
            | "tvg-chno"
            | "channel-number"
            | "tvg-group"
    )
}

fn is_web_page(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    ["<!doctype", "<html", "<head", "<?xml"]
        .iter()
        .any(|start| line.starts_with(start))
}

fn is_about_the_list(key: &str) -> bool {
    matches!(
        key,
        "EXTM3U" | "PLAYLIST" | "EXTENC" | "EXT-X-VERSION" | "EXT-X-INDEPENDENT-SEGMENTS"
    )
}

fn split_groups(value: &str) -> Vec<String> {
    let groups = value.split(';').map(str::trim);
    groups
        .filter(|group| !group.is_empty())
        .map(String::from)
        .collect()
}

/// Splits `-1 tvg-id="a" group-title="b,c",Name` at the first comma outside
/// quotes. When a quote is never closed, the last comma is the best guess.
fn split_title(value: &str) -> (&str, &str) {
    let mut is_quoted = false;
    for (at, character) in value.char_indices() {
        if is_quote(character) {
            is_quoted = !is_quoted;
        } else if character == ',' && !is_quoted {
            return (&value[..at], &value[at + 1..]);
        }
    }
    value.rsplit_once(',').unwrap_or((value, ""))
}

fn is_quote(character: char) -> bool {
    matches!(character, '"' | '\u{201c}' | '\u{201d}' | '\u{201e}')
}

struct Attributes<'a>(&'a str);

impl<'a> Iterator for Attributes<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        let (before, after) = self.0.split_once('=')?;
        let key = before.rsplit(char::is_whitespace).next().unwrap_or(before);
        let after = after.trim_start();
        let (value, rest) = match after.strip_prefix(is_quote) {
            Some(quoted) => quoted.split_once(is_quote).unwrap_or((quoted, "")),
            None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        self.0 = rest;
        Some((key, value))
    }
}

/// Splits `http://host/1.ts|User-Agent=x&Referer=y`. A bar without a header
/// behind it belongs to the address.
fn split_headers(line: &str) -> (&str, Vec<(String, String)>) {
    match line.split_once('|') {
        Some((address, headers)) if headers.contains('=') => {
            (address.trim(), parse_headers(headers))
        }
        _ => (line, Vec::new()),
    }
}

fn parse_headers(text: &str) -> Vec<(String, String)> {
    let pairs = url::form_urlencoded::parse(text.trim().as_bytes());
    pairs
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn parse(text: &str) -> Playlist {
        Playlist::parse(text.as_bytes().to_vec()).unwrap()
    }

    const LIST: &str = "\u{feff}#EXTM3U x-tvg-url=\"http://g/\"\r\n\r\n#EXTINF:-1 tvg-id=\"n.uk\" group-title=\"News, World;UK\",News, 24\r\nhttp://h/1.ts\r\n# mine\r\n#EXTINF:0 tvg-shift=-3.5 group-title=Sport tvg-logo=\u{201c}a b\u{201d},Two\n#EXTVLCOPT:http-user-agent=Box/1\nhttp://h/2.ts|Referer=http%3A%2F%2Fr%2F&X-A=b\nhttp://h/3.ts";

    #[test]
    fn reads_what_players_read() {
        let list = parse(LIST);
        let [news, two, three] = &list.channels[..] else {
            panic!("three channels")
        };
        assert_eq!(
            (news.name.as_str(), news.line, news.guide_id.as_str()),
            ("News, 24", 4, "n.uk")
        );
        assert_eq!(news.groups, ["News, World", "UK"]);
        assert_eq!((two.name.as_str(), two.shift.as_str()), ("Two", "-3.5"));
        assert_eq!(two.address, "http://h/2.ts");
        let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        assert_eq!(
            two.headers,
            [
                pair("User-Agent", "Box/1"),
                pair("Referer", "http://r/"),
                pair("X-A", "b")
            ]
        );
        assert_eq!((three.name.as_str(), three.line), ("", 9));
    }

    #[test]
    fn reads_headers_of_other_players() {
        let list = parse(
            "#EXTINF:-1,A\n#KODIPROP:inputstream.adaptive.stream_headers=User-Agent=B&Origin=C\n#EXTHTTP:{\"cookie\":\"D\",\"n\":1}\n#EXTVLCOPT:http-referrer=\"E\"\n#EXTVLCOPT:network-caching=1\n#EXTVLCOPT:odd\nhttp://h/|\n",
        );
        let headers: Vec<_> = list.channels[0]
            .headers
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        assert_eq!(
            headers,
            ["User-Agent=B", "Origin=C", "cookie=D", "Referer=E"]
        );
        assert_eq!(list.channels[0].address, "http://h/|");
    }

    #[test]
    fn guesses_the_name_behind_a_quote_that_never_closes() {
        assert_eq!(
            parse("#EXTINF:-1 group-title=\"A,Name\nhttp://h/").channels[0].name,
            "Name"
        );
        assert_eq!(
            parse("#EXTINF:-1 tvg-name=\"T\"\nhttp://h/").channels[0].name,
            "T"
        );
    }

    #[test]
    fn keeps_every_other_byte() {
        let list = parse(LIST);
        assert_eq!(list.without(&HashSet::new()), LIST.as_bytes());
        assert_eq!(list.without(&HashSet::from([0, 2])), "\u{feff}#EXTM3U x-tvg-url=\"http://g/\"\r\n\r\n# mine\r\n#EXTINF:0 tvg-shift=-3.5 group-title=Sport tvg-logo=\u{201c}a b\u{201d},Two\n#EXTVLCOPT:http-user-agent=Box/1\nhttp://h/2.ts|Referer=http%3A%2F%2Fr%2F&X-A=b\n".as_bytes());
    }

    #[test]
    fn a_group_outlives_the_channel_that_opened_it() {
        let list = parse(
            "#EXTINF:-1,A\n#EXTGRP:News\nhttp://h/1\n#EXTINF:-1,B\nhttp://h/2\n#EXTINF:-1,C\n#EXTGRP:Sport\nhttp://h/3\n#EXTGRP:\n#EXTINF:-1,D\nhttp://h/4\n",
        );
        let groups: Vec<_> = list
            .channels
            .iter()
            .map(|channel| channel.groups.join(";"))
            .collect();
        assert_eq!(groups, ["News", "News", "Sport", ""]);
        let kept = String::from_utf8(list.without(&HashSet::from([0, 2]))).unwrap();
        assert_eq!(
            kept,
            "#EXTGRP:News\n#EXTINF:-1,B\nhttp://h/2\n#EXTGRP:\n#EXTINF:-1,D\nhttp://h/4\n"
        );
    }

    #[test]
    fn a_title_without_an_address_goes_with_the_next_channel() {
        let list = parse("#EXTINF:-1,Lost\n#EXTINF:-1,A\nhttp://h/1\nhttp://h/2\n");
        assert_eq!(list.channels.len(), 2);
        assert_eq!(list.without(&HashSet::from([0])), b"http://h/2\n");
    }

    #[test]
    fn a_stray_line_does_not_make_a_web_page() {
        let list = parse("http://h/1\n<b>note</b>\nhttp://h/2\n");
        let kept = Playlist::parse(list.without(&HashSet::from([0]))).unwrap();
        assert_eq!(kept.channels[0].address, "http://h/2");
    }

    #[test]
    fn lines_about_the_whole_list_stay() {
        let head = "#EXTM3U\n#EXTENC:windows-1252\n#EXT-X-VERSION:3\n#PLAYLIST:Mine\n";
        let list = parse(&format!(
            "{head}#EXTVLCOPT:a=1\n#EXTINF:-1,A\n#EXTIMG:x\nhttp://h/1\n"
        ));
        assert_eq!(list.without(&HashSet::from([0])), head.as_bytes());
        assert_eq!(list.channels[0].options, ["#EXTVLCOPT:a=1", "#EXTIMG:x"]);
    }

    #[test]
    fn reads_old_encodings_and_line_ends() {
        let list =
            Playlist::parse(b"#EXTM3U\r#EXTINF:-1,T\xe9l\xe9\rhttp://h/\xe9\r".to_vec()).unwrap();
        assert_eq!(list.channels[0].name, "T\u{e9}l\u{e9}");
        assert_eq!(list.channels[0].address, "http://h/%E9");
    }

    #[test]
    fn refuses_what_is_not_a_list() {
        for (text, reason) in [
            (&b""[..], NotAList::Empty),
            (b"#EXTM3U\n\nhello\n", NotAList::Empty),
            (
                b"#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6,\na.ts\n",
                NotAList::Stream,
            ),
            (
                b"\n<!doctype html>\n<a href=\"http://h/\">",
                NotAList::WebPage,
            ),
            (b"\xff\xfe#\0", NotAList::Utf16),
        ] {
            assert_eq!(Playlist::parse(text.to_vec()), Err(reason));
        }
    }

    fn piece() -> impl Strategy<Value = Vec<u8>> {
        prop_oneof![
            Just(b"#EXTINF:-1 group-title=\"a,b\",N\n".to_vec()),
            Just(b"#EXTGRP:g\r\n".to_vec()),
            Just(b"#EXTVLCOPT:http-user-agent=x\r".to_vec()),
            Just(b"http://h/1.ts|A=b\n".to_vec()),
            Just(b"# note\n".to_vec()),
            Just(b"\n".to_vec()),
            proptest::collection::vec(any::<u8>(), 0..20),
        ]
    }

    fn told(channel: &Channel) -> (String, Vec<String>, String, Vec<(String, String)>) {
        (
            channel.name.clone(),
            channel.groups.clone(),
            channel.address.clone(),
            channel.headers.clone(),
        )
    }

    proptest! {
        #[test]
        fn any_list_comes_back_byte_for_byte(pieces in proptest::collection::vec(piece(), 0..40), removed in proptest::collection::hash_set(0_usize..20, 0..8)) {
            let bytes = pieces.concat();
            if let Ok(list) = Playlist::parse(bytes.clone()) {
                prop_assert_eq!(list.without(&HashSet::new()), bytes);
                let kept = list.channels.iter().enumerate().filter(|(index, _)| !removed.contains(index));
                let expected: Vec<_> = kept.map(|(_, channel)| told(channel)).collect();
                let left = Playlist::parse(list.without(&removed)).map_or_else(|_| Vec::new(), |list| list.channels);
                prop_assert_eq!(left.iter().map(told).collect::<Vec<_>>(), expected);
            }
        }
    }
}
