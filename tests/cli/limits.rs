//! Nothing that works is ever called dead, and the limit of the account holds.

use std::time::Duration;

use crate::common::Place;
use crate::provider::{Provider, Reply, Rules, packets, table};

fn account(user: &str) -> Reply {
    Reply::Body(
        format!("{{\"user_info\":{{\"auth\":1,\"status\":\"Active\",{user}}}}}").into_bytes(),
    )
}

const QUESTION: &str = "/player_api.php?username=user&password=pass";

fn channels(provider: &Provider, count: usize) -> Vec<(&'static str, String)> {
    (1..=count)
        .map(|number| {
            (
                "Channel",
                provider.address(&format!("/live/user/pass/{number}.ts")),
            )
        })
        .collect()
}

fn live(count: usize) -> Vec<(String, Reply)> {
    (1..=count)
        .map(|number| (format!("/live/user/pass/{number}.ts"), Reply::Live))
        .collect()
}

#[test]
fn no_refusal_makes_a_working_channel_dead() {
    let refusals = [
        ("403", Reply::Status(403)),
        ("404", Reply::Status(404)),
        ("429", Reply::Status(429)),
        ("458", Reply::Status(458)),
        ("empty", Reply::Body(Vec::new())),
        ("film", Reply::Body(packets(9, 400))),
        ("long film", Reply::Redirect("/film".into())),
    ];
    std::thread::scope(|scope| {
        for (name, refusal) in refusals {
            scope.spawn(move || {
                let mut routes: std::collections::HashMap<_, _> = live(6).into_iter().collect();
                routes.insert("/live/user/pass/3.ts".into(), Reply::Status(404));
                // Large enough to pass for a channel when it is seen alone.
                routes.insert("/film".into(), Reply::Body(packets(9, 120_000)));
                let provider = Provider::start(Rules {
                    routes,
                    allowed: Some(1),
                    linger: Duration::from_millis(2500),
                    refusal: Some(refusal),
                });
                let (code, verdicts) =
                    Place::with(&channels(&provider, 6)).verdicts(&["--again-after", "4s"]);
                let kinds: Vec<&str> = verdicts.iter().map(|(kind, _)| kind.as_str()).collect();
                assert_eq!(
                    kinds,
                    ["works", "works", "dead", "works", "works", "works"],
                    "{name}: {verdicts:?}"
                );
                assert_eq!((code, provider.most_at_once()), (Some(1), 1), "{name}");
            });
        }
    });
}

#[test]
fn uses_what_the_account_allows_and_leaves_one_free() {
    let mut routes = live(8);
    routes.push((
        QUESTION.into(),
        account("\"max_connections\":\"4\",\"active_cons\":\"1\""),
    ));
    let provider = Provider::start(Rules {
        routes: routes.into_iter().collect(),
        allowed: Some(3),
        ..Rules::default()
    });
    let place = Place::with(&channels(&provider, 8));
    let ran = place.check(&[]);
    assert_eq!(
        (ran.code, provider.most_at_once()),
        (Some(0), 2),
        "{}",
        ran.err
    );
    assert!(
        ran.err
            .contains("127.0.0.1 allows 4 connections, 1 in use: 2 channels at a time"),
        "{}",
        ran.err
    );
    assert_eq!(ran.err.matches("allows").count(), 1);
    assert_eq!(place.check(&["--connections", "1"]).code, Some(0));
    assert_eq!(provider.most_refused_in_a_row(), 0);
}

#[test]
fn asks_one_at_a_time_when_nothing_is_known() {
    let provider = Provider::start(Rules {
        routes: live(4).into_iter().collect(),
        ..Rules::default()
    });
    assert_eq!(
        Place::with(&channels(&provider, 4)).check(&[]).code,
        Some(0)
    );
    assert_eq!(provider.most_at_once(), 1);
}

#[test]
fn a_closed_account_is_not_asked_for_channels() {
    let answer = Reply::Body(br#"{"user_info":{"auth":1,"status":"Expired"}}"#.to_vec());
    let provider = Provider::with(&[(QUESTION, answer)]);
    let ran = Place::with(&channels(&provider, 3)).check(&[]);
    assert_eq!((ran.code, provider.requests().len()), (Some(3), 1));
    assert!(ran.err.contains("the account has expired"));
    assert!(
        ran.out
            .contains("not checked       3   3 the account has expired"),
        "{}",
        ran.out
    );
}

#[test]
fn respects_a_long_rest() {
    let provider = Provider::with(&[("/a", Reply::Headers(429, "Retry-After: 3600"))]);
    let place = Place::with(&[("A", provider.address("/a")), ("B", provider.address("/b"))]);
    let ran = place.check(&[]);
    assert_eq!((ran.code, provider.requests().len()), (Some(3), 1));
    assert!(
        ran.err.contains("the provider asks to wait 60 minutes"),
        "{}",
        ran.err
    );
}

#[test]
fn many_servers_are_asked_at_once_and_a_dead_one_is_found() {
    let one = Provider::with(&[("/a", Reply::Live)]);
    let place = Place::with(&[
        ("A", one.address("/a")),
        ("B", one.address("/gone")),
        ("A again", one.address("/a")),
    ]);
    let ran = place.check(&[]);
    assert_eq!(ran.code, Some(1));
    assert!(ran.out.contains("dead     line 5      B"), "{}", ran.out);
    assert!(
        ran.out.contains("double   line 7      A again"),
        "{}",
        ran.out
    );
    assert!(
        ran.err
            .contains("1 channel did not work, asked for again 1 second after the first time"),
        "{}",
        ran.err
    );
}

#[test]
fn a_channel_that_comes_back_is_not_dead() {
    let provider = Provider::with(&[("/a", Reply::Turns(vec![Reply::Status(404), Reply::Live]))]);
    let (code, verdicts) = Place::with(&[("A", provider.address("/a"))]).verdicts(&[]);
    assert_eq!((code, verdicts[0].0.as_str()), (Some(0), "works"));
}

#[test]
fn an_account_of_which_nothing_works_has_no_dead_channels() {
    let provider = Provider::start(Rules {
        routes: table(&[]),
        ..Rules::default()
    });
    let (code, verdicts) = Place::with(&channels(&provider, 2)).verdicts(&[]);
    assert_eq!(code, Some(3));
    assert_eq!(
        verdicts[0],
        (
            "unsure".into(),
            "404, but nothing else of this provider worked then".into()
        )
    );
}
