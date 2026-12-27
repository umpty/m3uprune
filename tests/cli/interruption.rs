//! Stopping, going on and running twice.

use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use crate::common::{Place, Ran};
use crate::provider::{Provider, Reply};

fn wait_for(what: &str, is_true: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_true() {
        assert!(start.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn start(place: &Place) -> Child {
    let arguments = [
        "check",
        "list.m3u",
        "--allow-local",
        "127.0.0.1",
        "--again-after",
        "2s",
        "--timeout",
        "30",
    ];
    place
        .command(&arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the program starts")
}

#[test]
fn only_one_check_runs_at_a_time() {
    let provider = Provider::with(&[("/a", Reply::Silence)]);
    let place = Place::with(&[("A", provider.address("/a"))]);
    let mut first = start(&place);
    wait_for("a request", || provider.count("/a") > 0);
    let second = place.check(&[]);
    first.kill().unwrap();
    first.wait().unwrap();
    assert_eq!(second.code, Some(3));
    assert!(second.err.contains("another check is running"));
    assert_eq!(provider.count("/a"), 1);
}

#[cfg(unix)]
#[test]
fn stops_at_once_and_goes_on_later() {
    use crate::common::lines;
    use crate::provider::packets;
    let provider = Provider::with(&[
        ("/a", Reply::Live),
        (
            "/c",
            Reply::Turns(vec![
                Reply::Silence,
                Reply::Silence,
                Reply::Body(packets(3, 120_000)),
            ]),
        ),
    ]);
    let place = Place::with(&[
        ("A", provider.address("/a")),
        ("B", provider.address("/b")),
        ("C", provider.address("/c")),
    ]);
    for (signal, code) in [("INT", 130), ("TERM", 143)] {
        let asked = provider.count("/c");
        let first = start(&place);
        wait_for("the third request", || provider.count("/c") > asked);
        let killed = std::process::Command::new("kill")
            .args([format!("-{signal}"), first.id().to_string()])
            .status()
            .unwrap();
        assert!(killed.success());
        let stopped = Instant::now();
        let ran = Ran::from(first.wait_with_output().unwrap());
        assert!(stopped.elapsed() < Duration::from_secs(15));
        assert_eq!(
            (ran.code, ran.out.as_str()),
            (Some(code), ""),
            "{}",
            ran.err
        );
        assert!(
            ran.err
                .contains("stopped after 2 of 3 channels. --resume goes on from here"),
            "{}",
            ran.err
        );
    }
    assert!(
        place
            .run(&["clean", "list.m3u", "-o", "new.m3u"])
            .err
            .contains("was not finished")
    );
    let asked = provider.count("/a");
    let ran = place.check(&["--resume", "--json"]);
    let verdicts: Vec<_> = lines(&ran.out)
        .iter()
        .map(|line| line["verdict"].clone())
        .collect();
    assert_eq!(verdicts, ["works", "dead", "works"], "{}", ran.out);
    // Only as a proof that the provider works, for the second no of B.
    assert!(provider.count("/a") <= asked + 2);
    assert_eq!(
        place.run(&["clean", "list.m3u", "-o", "new.m3u"]).code,
        Some(0)
    );
}

#[test]
fn says_when_there_is_nothing_to_go_on_with() {
    let place = Place::with(&[("A", "udp://1.2.3.4".into())]);
    let ran = place.check(&["--resume"]);
    assert_eq!(
        (ran.code, ran.err.as_str()),
        (
            Some(3),
            "m3uprune: there is no check of this list to go on with\n"
        )
    );
}

#[test]
fn a_list_on_standard_input_can_be_cleaned_too() {
    use std::io::Write;
    let provider = Provider::with(&[("/a", Reply::Live)]);
    let place = Place::with(&[("A", provider.address("/a")), ("B", provider.address("/a"))]);
    let list = place.read("list.m3u");
    let pipe = |arguments: &[&str]| -> Ran {
        let mut child = place
            .command(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(list.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap().into()
    };
    assert_eq!(
        pipe(&["check", "-", "--allow-local", "127.0.0.1", "--quiet"]).code,
        Some(1)
    );
    let ran = pipe(&["clean", "-", "-o", "-"]);
    assert_eq!(
        (ran.code, ran.out.matches("#EXTINF").count()),
        (Some(0), 1),
        "{}",
        ran.err
    );
}

#[cfg(unix)]
#[test]
fn shows_the_results_when_they_cannot_be_kept() {
    let provider = Provider::with(&[("/a", Reply::Live), ("/b", Reply::Silence)]);
    let place = Place::with(&[("A", provider.address("/a")), ("B", provider.address("/b"))]);
    let arguments = [
        "check",
        "list.m3u",
        "--allow-local",
        "127.0.0.1",
        "--again-after",
        "1s",
        "--timeout",
        "2",
    ];
    let child = place
        .command(&arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_for("a request", || provider.count("/b") > 0);
    let directory = place.state().parent().unwrap().to_owned();
    std::fs::remove_dir_all(&directory).unwrap();
    std::fs::write(&directory, "in the way").unwrap();
    let ran = Ran::from(child.wait_with_output().unwrap());
    assert_eq!(ran.code, Some(3));
    assert!(ran.out.contains("works             1"), "{}", ran.out);
    assert!(ran.err.contains("cannot keep the results"), "{}", ran.err);
}

#[test]
fn goes_on_for_a_day_after_the_last_answer() {
    let provider = Provider::with(&[("/a", Reply::Live)]);
    let place = Place::with(&[("A", provider.address("/a"))]);
    assert_eq!(place.check(&[]).code, Some(0));
    let change = |key: &str| {
        let state = std::fs::read_to_string(place.state()).unwrap();
        let (before, after) = state.split_once(&format!("\"{key}\":")).unwrap();
        let after = &after[after.find([',', '}']).unwrap()..];
        std::fs::write(place.state(), format!("{before}\"{key}\":1000{after}")).unwrap();
    };
    change("started");
    assert_eq!(place.check(&["--resume"]).code, Some(0));
    assert_eq!(provider.requests().len(), 1);
    change("at");
    let ran = place.check(&["--resume"]);
    assert_eq!(ran.code, Some(3));
    assert!(ran.err.contains("more than a day old"), "{}", ran.err);
}
