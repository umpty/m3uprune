//! Reads from a provider how many connections an account allows.

use std::io::Read;

use serde_json::Value;

use crate::lane::Patience;
use crate::network::{Cookies, Network};
use crate::request::Request;

const LONGEST_ANSWER: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Account {
    /// The most connections at the same time, and how many there are now.
    Open {
        most: u32,
        in_use: u32,
    },
    Closed(Closed),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closed {
    WrongLogin,
    Expired,
    Banned,
    Disabled,
}

impl Closed {
    pub fn describe(self) -> &'static str {
        match self {
            Self::WrongLogin => "the provider does not accept the login",
            Self::Expired => "the account has expired",
            Self::Banned => "the account is banned",
            Self::Disabled => "the account is disabled",
        }
    }
}

impl Account {
    /// How many channels may be watched at the same time. One connection stays
    /// free where the account has several, so that nobody is thrown out.
    pub fn free(self) -> u32 {
        match self {
            Self::Open { most: 0 | 1, .. } => 1,
            Self::Open { most, in_use } => (most - 1).saturating_sub(in_use).max(1),
            Self::Closed(_) => 0,
        }
    }

    /// The connections that the account allows, when it says so.
    pub fn allowed(self) -> Option<usize> {
        match self {
            Self::Open { most, .. } if most > 0 => usize::try_from(most).ok(),
            _ => None,
        }
    }

    pub fn is_full(self) -> bool {
        matches!(self, Self::Open { most, in_use } if most > 0 && in_use >= most)
    }
}

/// Asks for the state of the account. Nothing is returned for a provider that
/// does not tell.
pub fn read(network: &Network, request: &Request) -> Option<Account> {
    let login = request.login.as_ref()?;
    let mut url = request.url.clone();
    url.set_path("/player_api.php");
    url.set_query(None);
    url.query_pairs_mut()
        .append_pair("username", &login.user)
        .append_pair("password", &login.password);
    let reply = network
        .open(
            &url,
            &request.headers,
            &request.url,
            Patience::Full,
            &mut Cookies::default(),
        )
        .ok()?;
    if reply.status != 200 {
        return None;
    }
    let mut answer = Vec::new();
    reply.take(LONGEST_ANSWER).read_to_end(&mut answer).ok()?;
    parse(&answer)
}

fn parse(answer: &[u8]) -> Option<Account> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    let user = answer.get("user_info")?;
    if number(user.get("auth")) == Some(0) {
        return Some(Account::Closed(Closed::WrongLogin));
    }
    let status = user
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match status.to_ascii_lowercase().as_str() {
        "expired" => return Some(Account::Closed(Closed::Expired)),
        "banned" => return Some(Account::Closed(Closed::Banned)),
        "disabled" => return Some(Account::Closed(Closed::Disabled)),
        _ => {}
    }
    let most = number(user.get("max_connections"))?;
    let in_use = number(user.get("active_cons")).unwrap_or(0);
    Some(Account::Open { most, in_use })
}

/// Panels write a number as a number or as text.
fn number(value: Option<&Value>) -> Option<u32> {
    match value? {
        Value::Number(number) => number
            .as_u64()
            .and_then(|number| u32::try_from(number).ok()),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_panels_write() {
        for (answer, expected) in [
            (
                r#"{"user_info":{"auth":1,"status":"Active","exp_date":null,"max_connections":"2","active_cons":"1"}}"#,
                Some(Account::Open { most: 2, in_use: 1 }),
            ),
            (
                r#"{"user_info":{"max_connections":3,"active_cons":0}}"#,
                Some(Account::Open { most: 3, in_use: 0 }),
            ),
            (
                r#"{"user_info":{"auth":"0"}}"#,
                Some(Account::Closed(Closed::WrongLogin)),
            ),
            (
                r#"{"user_info":{"auth":1,"status":"Expired","max_connections":"1"}}"#,
                Some(Account::Closed(Closed::Expired)),
            ),
            (
                r#"{"user_info":{"auth":1,"status":"BANNED"}}"#,
                Some(Account::Closed(Closed::Banned)),
            ),
            (r#"{"user_info":{"auth":1,"status":"Active"}}"#, None),
            (r#"{"user_info":[]}"#, None),
            ("<html>", None),
        ] {
            assert_eq!(parse(answer.as_bytes()), expected, "{answer}");
        }
    }

    #[test]
    fn leaves_a_connection_for_the_one_who_watches() {
        let free = |most, in_use| Account::Open { most, in_use }.free();
        assert_eq!(
            [
                free(0, 0),
                free(1, 0),
                free(2, 0),
                free(3, 0),
                free(5, 2),
                free(5, 5)
            ],
            [1, 1, 1, 2, 2, 1]
        );
        assert!(Account::Open { most: 1, in_use: 1 }.is_full());
        assert!(!Account::Open { most: 0, in_use: 3 }.is_full());
    }
}
