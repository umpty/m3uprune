//! No login ends up anywhere but at the server it is for.

use crate::common::Place;
use crate::provider::{Provider, Reply};

#[test]
fn no_login_in_any_output_or_file() {
    let provider = Provider::with(&[("/live/MARKuser/MARK%20pass/1.ts", Reply::Live)]);
    let base = provider.address("");
    let place = Place::new();
    let list = format!(
        "#EXTM3U\n#EXTINF:-1 group-title=\"of MARKuser\",MARKuser until May\n{base}/live/MARKuser/MARK%20pass/1.ts\n\
         #EXTINF:-1,MARK pass\n{base}/live/MARKuser/MARK%20pass/2.ts\n\
         #EXTINF:-1,Query MARKtoken\n{base}/x.ts?token=MARKtoken&password=MARKword\n\
         #EXTINF:-1,Before MARKbefore\nhttp://MARKbefore:MARKword@127.0.0.1:{0}/y.ts\n\
         #EXTINF:-1,Cookie MARKcookie\n{base}/z.ts|Cookie=MARKcookie\n\
         #EXTINF:-1,Folder MARKfolder7\n{base}/MARKfolder7/other/index.m3u8\n\
         #EXTINF:-1,Short MARKst12\n{base}/s.ts?st=MARKst12\n\
         #EXTINF:-1,Odd\nrtmp://h/a?user=MARKrtmp\n",
        provider.port
    );
    let file = "get.php?username=MARKuser&password=MARKword&type=m3u";
    let file = if cfg!(windows) {
        "username=MARKuser&password=MARKword.m3u"
    } else {
        file
    };
    place.write(file, &list);
    let check = [
        "check",
        file,
        "--allow-local",
        "127.0.0.1",
        "--again-after",
        "1s",
        "--timeout",
        "2",
    ];
    let mut runs = Vec::new();
    for more in [
        &["--verbose"][..],
        &["--json"],
        &["--quiet"],
        &["--group", "MARK"],
    ] {
        runs.push(place.run(&[&check[..], more].concat()));
    }
    for arguments in [
        &["clean", file, "-o", "new.m3u"][..],
        &["clean", file, "-o", file],
        &["clean", "missing?password=MARKword", "-o", "new.m3u"],
        &[
            "check",
            "http://h/get.php?username=MARKuser&password=MARKword",
        ],
        &["check", "list.m3u", "http://h/live/MARKuser/MARKpass/1.ts"],
    ] {
        runs.push(place.run(arguments));
    }
    for ran in runs {
        assert!(
            !ran.out.contains("MARK") || ran.out.contains("#EXTINF"),
            "{}",
            ran.out
        );
        assert!(
            !ran.err.replace("group MARK\n", "").contains("MARK"),
            "{}",
            ran.err
        );
    }
    let state = std::fs::read_to_string(place.state()).unwrap();
    assert!(!state.contains("MARK") && !state.contains("127.0.0.1"));
    assert!(!place.state().to_string_lossy().contains("MARK"));
}

#[test]
fn a_login_goes_to_no_other_server() {
    let other = Provider::with(&[("/film", Reply::Live)]);
    let provider = Provider::with(&[("/a", Reply::Redirect(other.address("/film")))]);
    let address = format!(
        "http://me:MARK@127.0.0.1:{}/a|Cookie=MARK&X-Key=MARK&Referer=r",
        provider.port
    );
    Place::with(&[("A", address)]).check(&[]);
    let request = other.requests().concat().to_lowercase();
    assert!(request.contains("referer: r"));
    assert!(
        !request.contains("mark")
            && !request.contains("cookie")
            && !request.contains("authorization"),
        "{request}"
    );
}

#[test]
fn a_name_cannot_write_to_the_terminal() {
    let place = Place::with(&[("\u{1b}[2J\u{202e}Fake\u{7}", "http://127.0.0.1:1/a".into())]);
    let ran = place.check(&["--verbose"]);
    for text in [&ran.out, &ran.err] {
        assert!(
            !text.contains('\u{1b}') && !text.contains('\u{202e}') && !text.contains('\u{7}'),
            "{text}"
        );
    }
    assert!(ran.out.contains("\\u{1b}[2J\\u{202e}Fake"));
}

#[test]
fn a_login_does_not_change_the_words_of_the_program() {
    let provider = Provider::with(&[("/live/a/check/1.ts", Reply::Live)]);
    let place = Place::with(&[("a b", provider.address("/live/a/check/1.ts"))]);
    let ran = place.run(&["clean", "list.m3u", "-o", "new.m3u"]);
    assert_eq!(
        ran.err,
        "m3uprune: this list was not checked yet. Run m3uprune check first\n"
    );
    assert!(
        place
            .check(&["--verbose"])
            .err
            .contains("asked line 3 *** b: works")
    );
}

#[test]
fn a_login_that_is_a_word_in_names_and_groups_stays_hidden() {
    for lists in [
        [
            ("", "Welcome kestrel"),
            ("", "User kestrel / wachtw"),
            ("", "Password: wachtw"),
            ("", "News"),
        ],
        [
            ("VIP kestrel", "ch kestrel"),
            ("wachtw", "One"),
            ("", "Two"),
            ("", "Three"),
        ],
    ] {
        let provider = Provider::with(&[("/kestrel/wachtw/4.ts", Reply::Live)]);
        let place = Place::new();
        let mut list = "#EXTM3U\n".to_owned();
        for (number, (group, name)) in lists.iter().enumerate() {
            let address = provider.address(&format!("/kestrel/wachtw/{}.ts", number + 1));
            list.extend([
                "#EXTINF:-1 group-title=\"",
                group,
                "\",",
                name,
                "\n",
                &address,
                "\n",
            ]);
        }
        place.write("list.m3u", &list);
        std::fs::create_dir(place.path("kestrel")).unwrap();
        let runs = [
            place.check(&["--verbose"]),
            place.check(&["--json"]),
            place.run(&["clean", "list.m3u", "--dry-run"]),
            place.run(&["clean", "list.m3u", "-o", "kestrel/wachtw/new.m3u"]),
        ];
        let is_login = |text: &str| text.contains("kestrel") || text.contains("wachtw");
        for ran in &runs {
            assert!(
                !is_login(&ran.out) && !is_login(&ran.err),
                "{}{}",
                ran.out,
                ran.err
            );
        }
        assert!(runs[2].out.contains("dead"), "{}", runs[2].out);
        assert_eq!(runs[3].code, Some(3));
        assert!(!is_login(&std::fs::read_to_string(place.state()).unwrap()));
    }
}
