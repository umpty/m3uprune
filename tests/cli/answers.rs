//! One attempt at a time: what every kind of answer is called.

use crate::common::{Place, lines};
use crate::provider::{Provider, Reply, packets};

const MASTER: &str = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nlow.m3u8\n";
const MEDIA: &str = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6,\na.ts\n#EXTINF:6,\nb.ts\n";

fn text(text: &str) -> Reply {
    Reply::Body(text.as_bytes().to_vec())
}

/// Next to a channel that works, since nothing is dead without one.
fn verdict(provider: &Provider, path: &str) -> (Option<i32>, String, String) {
    let list = [
        ("Works", provider.address("/works")),
        ("One", provider.address(path)),
    ];
    let (code, mut verdicts) = Place::with(&list).verdicts(&[]);
    let (kind, reason) = verdicts.pop().expect("two channels");
    (code, kind, reason)
}

#[test]
fn names_every_answer() {
    let film = Reply::Body(packets(7, 50));
    let provider = Provider::with(&[
        ("/works", Reply::Live),
        ("/live.ts", Reply::Live),
        ("/hop", Reply::Redirect("/hop2".into())),
        ("/hop2", Reply::Redirect("live.ts".into())),
        ("/film.ts", film.clone()),
        ("/ending.ts", Reply::Ending(packets(8, 50))),
        ("/film.mp4", film),
        ("/page", text("<!doctype html><title>Sign in</title>")),
        ("/words", text("too many connections")),
        ("/empty", text("")),
        ("/401", Reply::Status(401)),
        ("/403", Reply::Status(403)),
        ("/458", Reply::Status(458)),
        ("/silence", Reply::Silence),
        ("/garbage", Reply::Garbage),
        ("/loop", Reply::Redirect("/loop".into())),
        ("/out", Reply::Redirect("rtmp://127.0.0.1/x".into())),
        ("/dash", text("<?xml version=\"1.0\"?><MPD></MPD>")),
    ]);
    let cases = [
        ("/live.ts", 0, "works", ""),
        ("/hop", 0, "works", ""),
        ("/film.mp4", 0, "works", ""),
        ("/film.ts", 3, "unsure", "a short film instead of a channel"),
        (
            "/ending.ts",
            3,
            "unsure",
            "a short film instead of a channel",
        ),
        ("/page", 3, "unsure", "a web page instead of a stream"),
        ("/words", 3, "unsure", "no sound or pictures recognised"),
        ("/empty", 3, "unsure", "an empty answer"),
        ("/401", 1, "refused", "401: the login is not accepted"),
        ("/403", 1, "refused", "403: country, subscription or player"),
        ("/404", 1, "dead", "404, twice"),
        ("/458", 3, "unsure", "answers 458"),
        ("/silence", 3, "unsure", "no answer in time"),
        ("/garbage", 3, "unsure", "the answer is not HTTP"),
        ("/loop", 3, "unsure", "redirects without end"),
        (
            "/out",
            3,
            "unsure",
            "redirects without end or to another protocol",
        ),
        ("/dash", 3, "unsure", "a DASH list, which is not followed"),
    ];
    std::thread::scope(|scope| {
        for (path, code, kind, reason) in cases {
            let provider = &provider;
            scope.spawn(move || {
                let found = verdict(provider, path);
                assert_eq!(
                    (found.0, found.1.as_str()),
                    (Some(code), kind),
                    "{path}: {}",
                    found.2
                );
                assert!(found.2.starts_with(reason), "{path}: {}", found.2);
            });
        }
    });
}

#[test]
fn follows_a_list_to_a_segment() {
    let segment = Reply::Body(packets(1, 50));
    let provider = Provider::with(&[
        ("/works", Reply::Live),
        ("/good/index.m3u8", text(MASTER)),
        ("/good/low.m3u8", text(MEDIA)),
        ("/good/a.ts", segment.clone()),
        ("/gone/index.m3u8", text(MEDIA)),
        (
            "/moved/index.m3u8",
            Reply::Turns(vec![text(MEDIA), text(&MEDIA.replace("a.ts", "c.ts"))]),
        ),
        ("/moved/c.ts", segment.clone()),
        ("/empty/index.m3u8", text("#EXTM3U\n")),
        (
            "/notice/index.m3u8",
            text(&format!("{MEDIA}#EXT-X-ENDLIST\n")),
        ),
        ("/notice/a.ts", segment),
        (
            "/locked/index.m3u8",
            text(&MEDIA.replace(
                "#EXTINF:6,\na",
                "#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:6,\na",
            )),
        ),
        ("/locked/a.ts", Reply::Body(vec![0x9c; 160])),
    ]);
    let cases = [
        ("/good/index.m3u8", "works", ""),
        ("/locked/index.m3u8", "works", ""),
        ("/moved/index.m3u8", "works", ""),
        (
            "/gone/index.m3u8",
            "unsure",
            "its list answers, its segments are 404",
        ),
        ("/empty/index.m3u8", "unsure", "a list without segments"),
        (
            "/notice/index.m3u8",
            "unsure",
            "a short film instead of a channel",
        ),
    ];
    std::thread::scope(|scope| {
        for (path, kind, reason) in cases {
            let provider = &provider;
            scope.spawn(move || {
                let (_, found, why) = verdict(provider, path);
                assert_eq!(found, kind, "{path}: {why}");
                assert!(why.starts_with(reason), "{path}: {why}");
            });
        }
    });
}

#[test]
fn says_what_it_does_not_check() {
    let place = Place::with(&[
        ("Cable", "udp://@239.0.0.1:1234".into()),
        ("Page", "@http://127.0.0.1/x".into()),
        ("Home", "http://127.0.0.1:9/x".into()),
    ]);
    let ran = place.run(&["check", "list.m3u", "--quiet"]);
    assert_eq!(ran.code, Some(3));
    assert!(ran.out.contains("not checked       3   1 a web page that a player searches for a stream; 1 in your own network, see --allow-local; 1 not an HTTP address"), "{}", ran.out);
}

#[test]
fn never_follows_into_the_network_at_home() {
    let home = Provider::with(&[("/router", Reply::Live)]);
    let provider = Provider::with(&[
        ("/works", Reply::Live),
        (
            "/hop",
            Reply::Redirect(format!("http://localhost:{}/router", home.port)),
        ),
        (
            "/index.m3u8",
            text(&format!(
                "#EXTM3U\n#EXTINF:6,\nhttp://localhost:{}/router\n",
                home.port
            )),
        ),
    ]);
    for path in ["/hop", "/index.m3u8"] {
        let (_, kind, reason) = verdict(&provider, path);
        assert_eq!(
            (kind.as_str(), reason.as_str()),
            ("unsure", "leads into your own network"),
            "{path}"
        );
    }
    assert_eq!(home.requests(), [""; 0]);
}

#[test]
fn a_server_name_is_gone_only_while_others_answer() {
    let provider = Provider::with(&[("/live.ts", Reply::Live)]);
    let missing = "http://no-such-name.invalid/1.ts".to_owned();
    let (_, alone) = Place::with(&[("One", missing.clone())]).verdicts(&[]);
    assert_eq!(alone[0].0, "unsure", "{}", alone[0].1);
    let more: Vec<_> = std::iter::repeat_n(("Live", provider.address("/live.ts")), 1)
        .chain([("One", missing)])
        .collect();
    let (_, found) = Place::with(&more).verdicts(&["--verbose"]);
    assert_eq!(found[0].0, "works");
    assert!(
        matches!(found[1].0.as_str(), "dead" | "unsure"),
        "{}",
        found[1].1
    );
}

#[test]
fn sends_what_the_list_asks_for() {
    let provider = Provider::with(&[
        ("/a", Reply::Live),
        ("/b", Reply::Live),
        ("/c", Reply::Redirect("/d".into())),
        ("/d", Reply::Live),
    ]);
    let place = Place::new();
    place.write("list.m3u", format!(
        "#EXTINF:-1,A\n#EXTVLCOPT:http-user-agent=Box 1\n{}\n#EXTINF:-1,B\n{}|Cookie=c%3D1&Host=evil\n#EXTINF:-1,C\nhttp://me:pw@127.0.0.1:{}/c\n",
        provider.address("/a"), provider.address("/b"), provider.port,
    ));
    assert_eq!(place.check(&["--user-agent", "Player/9"]).code, Some(0));
    let requests: Vec<String> = provider
        .requests()
        .iter()
        .map(|request| request.to_lowercase())
        .collect();
    assert!(requests[0].contains("user-agent: box 1\r\n"));
    assert!(
        requests[1].contains("user-agent: player/9\r\n")
            && requests[1].contains("cookie: c=1\r\n")
            && !requests[1].contains("evil")
    );
    assert!(
        requests[2].contains("authorization: basic bwu6chc=\r\n")
            && requests[3].contains("authorization: basic bwu6chc=\r\n")
    );
}

#[test]
fn describes_each_channel_in_json() {
    let provider = Provider::with(&[("/a", Reply::Live)]);
    let place = Place::new();
    let address = provider.address("/a");
    place.write("list.m3u", format!("#EXTINF:-1 group-title=\"X;Y\",A \u{202e}\n{address}\n#EXTINF:-1,B\n{address}\n#EXTINF:-1,C\nrtp://1.2.3.4\n"));
    let ran = place.check(&["--json"]);
    assert_eq!(ran.code, Some(1));
    assert!(ran.out.is_ascii());
    let lines = lines(&ran.out);
    assert_eq!(lines[0]["name"], "A \u{202e}");
    assert_eq!(lines[0]["groups"], serde_json::json!(["X", "Y"]));
    assert_eq!(lines[0]["server"], format!("127.0.0.1:{}", provider.port));
    assert_eq!(lines[0]["first"]["answer"], "works");
    assert!(
        lines[0]["first"]["at"]
            .as_u64()
            .is_some_and(|at| at > 1_700_000_000)
    );
    assert!(
        lines[0]["second"].is_null()
            && lines[0]["double"].is_null()
            && lines[0]["reason"].is_null()
    );
    assert_eq!(
        lines[1]["double"],
        serde_json::json!({"kind": "same_stream", "line": 2})
    );
    assert_eq!(
        (&lines[2]["verdict"], &lines[2]["server"]),
        (&"unchecked".into(), &serde_json::Value::Null)
    );
    assert_eq!(provider.requests().len(), 1);
}

#[test]
fn checks_only_the_groups_asked_for() {
    let provider = Provider::with(&[("/a", Reply::Live), ("/b", Reply::Live)]);
    let place = Place::new();
    place.write(
        "list.m3u",
        format!(
            "#EXTINF:-1 group-title=\"X\",A\n{}\n#EXTINF:-1 group-title=\"Y\",B\n{}\n",
            provider.address("/a"),
            provider.address("/b")
        ),
    );
    let ran = place.check(&["--group", "Y"]);
    assert_eq!(
        (ran.code, provider.count("/a"), provider.count("/b")),
        (Some(0), 0, 1)
    );
    let ran = place.check(&["--group", "Z"]);
    assert_eq!(
        (ran.code, ran.err.as_str()),
        (Some(3), "m3uprune: no channel is in the group Z\n")
    );
}

#[test]
fn finds_the_way_of_a_player_through_a_list() {
    let segment = || Box::new(Reply::Body(packets(1, 50)));
    let gone = || Box::new(Reply::Status(404));
    let variants = |names: Vec<String>| {
        let mut list = "#EXTM3U\n".to_owned();
        for name in names {
            list.extend(["#EXT-X-STREAM-INF:BANDWIDTH=1\n", &name, ".m3u8\n"]);
        }
        list
    };
    let five = variants((1..=5).map(|n| n.to_string()).collect());
    let twenty = variants((1..=20).map(|n| format!("no{n}")).collect());
    let gap = "#EXTM3U\n#EXTINF:6,\na.ts\n#EXTINF:6,\nb.ts\n#EXT-X-GAP\n#EXTINF:6,\nc.ts\n#EXT-X-GAP\n#EXTINF:6,\nd.ts\n";
    let provider = Provider::with(&[
        ("/works", Reply::Live),
        (
            "/cookie/index.m3u8",
            Reply::SettingCookie("way=in", MEDIA.into()),
        ),
        (
            "/cookie/a.ts",
            Reply::WithCookie("way=in", segment(), gone()),
        ),
        (
            "/door",
            Reply::Headers(302, "Location: /behind\r\nSet-Cookie: key=1"),
        ),
        (
            "/behind",
            Reply::WithCookie("key=1", Box::new(Reply::Live), gone()),
        ),
        ("/five/index.m3u8", text(&five)),
        ("/five/5.m3u8", text(MEDIA)),
        ("/five/a.ts", *segment()),
        ("/gap/index.m3u8", text(gap)),
        ("/gap/a.ts", *segment()),
        ("/twenty/index.m3u8", text(&twenty)),
        ("/elsewhere", Reply::Redirect("/nothing".into())),
        (
            "/round",
            Reply::WithCookie(
                "way=round",
                gone(),
                Box::new(Reply::Headers(
                    302,
                    "Location: /round\r\nSet-Cookie: way=round",
                )),
            ),
        ),
    ]);
    let cases = [
        ("/cookie/index.m3u8", "works", ""),
        ("/door", "works", ""),
        ("/five/index.m3u8", "works", ""),
        ("/gap/index.m3u8", "works", ""),
        (
            "/twenty/index.m3u8",
            "unsure",
            "its list answers, its segments are 404",
        ),
        ("/round", "unsure", "leads to an address that is 404"),
        ("/elsewhere", "unsure", "leads to an address that is 404"),
        ("/nothing", "dead", "404, twice"),
    ];
    std::thread::scope(|scope| {
        for (path, kind, reason) in cases {
            let provider = &provider;
            scope.spawn(move || {
                let (_, found, why) = verdict(provider, path);
                assert_eq!(found, kind, "{path}: {why}");
                assert!(why.starts_with(reason), "{path}: {why}");
            });
        }
    });
}
