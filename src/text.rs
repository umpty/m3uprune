//! Makes text from outside fit to be shown: no logins, nothing a terminal obeys.

use std::collections::BTreeSet;
use std::fmt::Write;

use aho_corasick::{AhoCorasick, MatchKind};

const MASK: &str = "***";
/// A login shorter than this is only hidden where it stands as a word of its
/// own, since nearly every text contains the letter a.
const SHORT: usize = 4;
/// Names of values in an address that are a login or part of one.
const SECRET_KEYS: [&str; 14] = [
    "username", "user", "password", "pass", "pwd", "token", "auth", "key", "apikey", "api_key",
    "login", "u", "p", "mac",
];

/// Whether the value with this name in an address belongs to a login.
pub fn is_secret_key(key: &str) -> bool {
    SECRET_KEYS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(key))
}

/// Around text that comes from a list or a file, inside a message.
const FOREIGN: (char, char) = ('\u{e000}', '\u{e001}');

/// Marks text that is not our own, so that logins are looked for in it. In the
/// words of this program they are not: somebody may be called `check`.
pub fn foreign(text: &str) -> String {
    let text = text.replace([FOREIGN.0, FOREIGN.1], "");
    format!("{}{text}{}", FOREIGN.0, FOREIGN.1)
}

/// Knows every login in the playlist and removes it from whatever is shown.
#[derive(Debug, Default)]
pub struct Mask {
    logins: Option<AhoCorasick>,
}

impl Mask {
    pub fn new(logins: impl IntoIterator<Item = String>) -> Self {
        let logins: BTreeSet<String> = logins
            .into_iter()
            .filter(|login| !login.is_empty())
            .collect();
        let search = AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostLongest)
            .ascii_case_insensitive(true)
            .build(logins);
        Self {
            logins: search.ok(),
        }
    }

    /// Text without logins, for a program to read.
    pub fn hide(&self, text: &str) -> String {
        let text = hide_addresses(text);
        let Some(logins) = &self.logins else {
            return text;
        };
        let mut shown = String::with_capacity(text.len());
        let mut done = 0;
        for found in logins.find_iter(&text) {
            if found.len() < SHORT && !stands_alone(&text, found.start(), found.end()) {
                continue;
            }
            shown.push_str(&text[done..found.start()]);
            shown.push_str(MASK);
            done = found.end();
        }
        shown.push_str(&text[done..]);
        shown
    }

    /// A message of this program with foreign text in it, for a terminal.
    pub fn message(&self, message: &str) -> String {
        let mut shown = String::with_capacity(message.len());
        let mut rest = message;
        while let Some((own, marked)) = rest.split_once(FOREIGN.0) {
            let (text, after) = marked.split_once(FOREIGN.1).unwrap_or((marked, ""));
            shown.push_str(&escape(&hide_addresses(own)));
            shown.push_str(&self.show(text));
            rest = after;
        }
        shown.push_str(&escape(&hide_addresses(rest)));
        shown
    }

    /// Foreign text without logins, for a terminal.
    pub fn show(&self, text: &str) -> String {
        escape(&self.hide(text))
    }
}

fn stands_alone(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
}

/// Cuts every address behind its server, and hides the values of names such as
/// `password`. This also covers a login that is not in the playlist, such as
/// the one in a file name that a download made of the address.
fn hide_addresses(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (before, after) = rest.split_at(at + 3);
        shown.push_str(before);
        let end = after.find(is_end_of_address).unwrap_or(after.len());
        let (address, following) = after.split_at(end);
        let server = address
            .split(['/', '?', '#', '|'])
            .next()
            .unwrap_or_default();
        shown.push_str(server.rsplit('@').next().unwrap_or_default());
        if server.len() < address.len() {
            shown.push('/');
            shown.push_str(MASK);
        }
        rest = following;
    }
    shown.push_str(rest);
    hide_values(&shown)
}

fn is_end_of_address(character: char) -> bool {
    character.is_whitespace() || matches!(character, '"' | '\'' | '<' | '>' | '`')
}

fn hide_values(text: &str) -> String {
    let is_part = |character: char| character.is_alphanumeric() || character == '_';
    let mut shown = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('=') {
        let (before, after) = rest.split_at(at + 1);
        shown.push_str(before);
        let name = before[..at]
            .rsplit(|character| !is_part(character))
            .next()
            .unwrap_or_default();
        rest = after;
        if is_secret_key(name) {
            let end = after.find(['&', ' ', '"', '\'']).unwrap_or(after.len());
            if end > 0 {
                shown.push_str(MASK);
            }
            rest = &after[end..];
        }
    }
    shown.push_str(rest);
    shown
}

/// Writes characters that move the cursor, reorder or hide text as escapes.
pub fn escape(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for character in text.chars() {
        if is_deceiving(character) {
            shown.extend(character.escape_default());
        } else {
            shown.push(character);
        }
    }
    shown
}

/// Writes the same characters in a JSON document as escapes of JSON, which
/// leaves the value as it is.
pub fn escape_json(document: &str) -> String {
    let mut shown = String::with_capacity(document.len());
    for character in document.chars() {
        if is_deceiving(character) {
            for unit in character.encode_utf16(&mut [0; 2]) {
                let _ = write!(shown, "\\u{unit:04x}");
            }
        } else {
            shown.push(character);
        }
    }
    shown
}

fn is_deceiving(character: char) -> bool {
    character.is_control()
        || matches!(character,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn mask() -> Mask {
        Mask::new(["marker.user", "s3cretMARK", "ab"].map(String::from))
    }

    #[test]
    fn hides_every_login_of_the_list() {
        let mask = mask();
        assert_eq!(
            mask.show("USER marker.user until May"),
            "USER *** until May"
        );
        assert_eq!(mask.show("x_S3CRETmark_y"), "x_***_y");
        assert_eq!(mask.show("cable ab, tab"), "cable ***, tab");
    }

    #[test]
    fn leaves_the_words_of_the_program_alone() {
        let mask = Mask::new(["a", "check", "day"].map(String::from));
        let message = format!(
            "{} is more than a day old. Run check first",
            foreign("a check\u{e001}\u{1b}")
        );
        assert_eq!(
            mask.message(&message),
            "*** ***\\u{1b} is more than a day old. Run check first"
        );
    }

    #[test]
    fn hides_addresses_of_any_login() {
        let mask = Mask::default();
        assert_eq!(
            mask.show("get http://h.example:80/live/u/p/1.ts now"),
            "get http://h.example:80/*** now"
        );
        assert_eq!(mask.show("http://john:pw@h.example"), "http://h.example");
        assert_eq!(
            mask.show("http://h.example?username=john"),
            "http://h.example/***"
        );
        assert_eq!(
            mask.show("cannot read get.php?username=john&password=pw&type=m3u"),
            "cannot read get.php?username=***&password=***&type=m3u"
        );
        assert_eq!(mask.show("a=b password="), "a=b password=");
    }

    #[test]
    fn shows_what_a_terminal_would_obey() {
        assert_eq!(
            escape("News\u{1b}[2J\r\u{202e}\u{200b}é"),
            "News\\u{1b}[2J\\r\\u{202e}\\u{200b}é"
        );
        assert_eq!(
            escape_json("\"\u{9b}\u{e0001}é\""),
            "\"\\u009b\\udb40\\udc01é\""
        );
    }

    proptest! {
        #[test]
        fn no_text_brings_a_login_out(before in "\\PC{0,12}", after in "\\PC{0,12}") {
            let shown = mask().show(&format!("{before}s3cretMARK{after} http://{before}/{after}?password={after}"));
            prop_assert!(!shown.to_lowercase().contains("s3cretmark"));
            prop_assert!(!shown.chars().any(char::is_control));
        }
    }
}
