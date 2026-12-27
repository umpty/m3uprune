use crate::common::Place;

#[test]
fn explains_itself() {
    let place = Place::new();
    for arguments in [
        &["--help"][..],
        &["-h"],
        &["check", "--help"],
        &["clean", "--help"],
        &["help", "check"],
    ] {
        let ran = place.run(arguments);
        assert_eq!((ran.code, ran.err.as_str()), (Some(0), ""));
        assert!(
            ran.out.contains("Usage: m3uprune") && ran.out.contains("Example"),
            "{}",
            ran.out
        );
    }
    assert_eq!(
        place.run(&["--version"]).out,
        concat!("m3uprune ", env!("CARGO_PKG_VERSION"), "\n")
    );
    assert!(place.run(&["man"]).out.contains(".TH m3uprune"));
    assert!(place.run(&["man", "check"]).out.contains("again\\-after"));
    assert!(place.run(&["man", "clean"]).out.contains("keep\\-doubles"));
    assert!(place.run(&["completions", "bash"]).out.contains("m3uprune"));
}

#[test]
fn refuses_wrong_usage() {
    let place = Place::new();
    for (arguments, wrong) in [
        (&[][..], "Usage: m3uprune"),
        (&["checks"], "'check'"),
        (&["check"], "<LIST>"),
        (&["check", ""], "a path cannot be empty"),
        (&["check", "http://h/list"], "Download the list first"),
        (&["check", "a", "--again-after", "10"], "s, m or h"),
        (&["check", "a", "--connections", "0"], "1..=16"),
        (&["check", "a", "--timeout", "0"], "1..=120"),
        (&["check", "a", "--user-agent", "a\nb"], "plain letters"),
        (
            &["check", "a", "--quiet", "--verbose"],
            "cannot be used with",
        ),
        (&["clean", "a"], "--output"),
    ] {
        let ran = place.run(arguments);
        assert_eq!((ran.code, ran.out.as_str()), (Some(2), ""), "{arguments:?}");
        assert!(
            ran.err.contains(wrong) && ran.err.contains("Usage: "),
            "{arguments:?}: {}",
            ran.err
        );
    }
}

#[test]
fn says_what_is_wrong_with_a_list() {
    let place = Place::new();
    place.write("empty.m3u", "");
    place.write("page.m3u", "<html>");
    place.write("stream.m3u8", "#EXTM3U\n#EXT-X-TARGETDURATION:6\n");
    for (file, wrong) in [
        ("missing.m3u", "cannot read missing.m3u: "),
        ("empty.m3u", "empty.m3u has no channels"),
        ("page.m3u", "page.m3u is a web page"),
        (
            "stream.m3u8",
            "stream.m3u8 is the playlist of a single stream",
        ),
        (".", "cannot read .: "),
    ] {
        let ran = place.run(&["check", file]);
        assert_eq!((ran.code, ran.out.as_str()), (Some(3), ""), "{file}");
        assert!(ran.err.contains(wrong), "{file}: {}", ran.err);
    }
}

#[test]
fn needs_a_place_for_results() {
    let place = Place::with(&[("A", "udp://1.2.3.4".into())]);
    let mut command = place.command(&["check", "list.m3u"]);
    for name in ["HOME", "XDG_STATE_HOME", "LOCALAPPDATA"] {
        command.env_remove(name);
    }
    let output = command.output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no directory to keep results in"));
}
