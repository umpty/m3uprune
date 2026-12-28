use crate::common::Place;
use crate::provider::{Provider, Reply};

/// A list with a channel that works, a dead one, one that is refused and the
/// first one once more, with everything around them that lists have.
fn checked() -> (Place, Provider, String) {
    let provider = Provider::with(&[("/good", Reply::Live), ("/refused", Reply::Status(403))]);
    let list = format!(
        "\u{feff}#EXTM3U url-tvg=\"http://guide.example/\"\r\n\r\n# mine\r\n#EXTINF:-1 group-title=\"A, B\",Good\r\n{0}/good\r\n#EXTINF:-1,Dead\r\n#EXTVLCOPT:network-caching=1\r\n# a note\r\n{0}/dead\r\n#EXTINF:-1,Refused\r\n{0}/refused\r\n#EXTINF:-1,Twice\r\n{0}/good\r\nudp://@239.0.0.1:1",
        provider.address("")
    );
    let place = Place::new();
    place.write("list.m3u", &list);
    assert_eq!(place.check(&[]).code, Some(1));
    (place, provider, list)
}

#[test]
fn removes_the_dead_and_the_double_and_nothing_else() {
    let (place, provider, list) = checked();
    let asked = provider.requests().len();
    let address = provider.address("");
    let dry = place.run(&["clean", "list.m3u", "--dry-run"]);
    assert!(!place.path("new.m3u").exists());
    let ran = place.run(&["clean", "list.m3u", "-o", "new.m3u"]);
    assert_eq!((dry.code, ran.code), (Some(0), Some(0)));
    assert_eq!(dry.out, ran.out);
    assert!(ran.out.starts_with("dead     line 9 "), "{}", ran.out);
    assert!(
        ran.out.contains("double   line 13 ") && ran.out.contains("same stream as line 5"),
        "{}",
        ran.out
    );
    assert_eq!(
        dry.err,
        "would remove 1 dead and 1 double of 5 channels\nkept 1 refused, 1 not checked\n"
    );
    assert_eq!(
        ran.err,
        "removed 1 dead and 1 double of 5 channels\nkept 1 refused, 1 not checked\n"
    );
    let expected = list
        .replace(
            &format!(
                "#EXTINF:-1,Dead\r\n#EXTVLCOPT:network-caching=1\r\n# a note\r\n{address}/dead\r\n"
            ),
            "# a note\r\n",
        )
        .replace(&format!("#EXTINF:-1,Twice\r\n{address}/good\r\n"), "");
    assert_eq!(place.read("new.m3u"), expected);
    assert_eq!(place.read("list.m3u"), list);
    assert_eq!(provider.requests().len(), asked, "clean asks nobody");
}

#[test]
fn writes_to_standard_output() {
    let (place, _provider, list) = checked();
    let ran = place.run(&["clean", "list.m3u", "-o", "-", "--keep-doubles"]);
    assert_eq!(ran.code, Some(0));
    assert_eq!(ran.out.matches("#EXTINF").count(), 3);
    assert!(ran.out.len() < list.len() && ran.err.contains("removed 1 dead and 0 doubles"));
    let quiet = place.run(&["clean", "list.m3u", "-o", "quiet.m3u", "--quiet"]);
    assert_eq!((quiet.out.as_str(), quiet.err.as_str()), ("", ""));
}

#[test]
fn a_list_without_faults_stays_the_same_to_the_byte() {
    let provider = Provider::with(&[("/a", Reply::Live)]);
    let place = Place::new();
    let list = format!(
        "#EXTM3U\n\n#EXTINF:-1,T\u{e9}l\u{e9}\r{}\r\n#EXT-X-ODD\n\n",
        provider.address("/a")
    );
    place.write("list.m3u", &list);
    assert_eq!(place.check(&[]).code, Some(0));
    assert_eq!(
        place.run(&["clean", "list.m3u", "-o", "new.m3u"]).code,
        Some(0)
    );
    assert_eq!(place.read("new.m3u"), list);
}

#[test]
fn never_writes_over_a_file_by_surprise() {
    let (place, _provider, list) = checked();
    place.write("other.m3u", "mine");
    let refused = |output: &str, more: &[&str]| {
        let ran = place.run(&[&["clean", "list.m3u", "-o", output], more].concat());
        assert_eq!((ran.code, ran.out.as_str()), (Some(3), ""), "{}", ran.err);
        ran.err
    };
    assert_eq!(
        refused("other.m3u", &[]),
        "m3uprune: other.m3u exists. --force replaces it\n"
    );
    assert!(refused("list.m3u", &["--force"]).contains("cannot take the place of the old one"));
    assert!(refused("./list.m3u", &["--force"]).contains("cannot take the place of the old one"));
    assert!(refused("home", &["--force"]).contains("is not a regular file"));
    assert!(refused("missing/new.m3u", &[]).contains("cannot write missing"));
    assert_eq!(
        (place.read("other.m3u").as_str(), place.read("list.m3u")),
        ("mine", list)
    );
    assert_eq!(
        place
            .run(&["clean", "list.m3u", "-o", "other.m3u", "--force"])
            .code,
        Some(0)
    );
    assert!(place.read("other.m3u").contains("#EXTINF"));
}

#[cfg(unix)]
#[test]
fn keeps_links_and_permissions() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    let (place, _provider, list) = checked();
    symlink("list.m3u", place.path("same")).unwrap();
    assert_eq!(
        place
            .run(&["clean", "list.m3u", "-o", "same", "--force"])
            .code,
        Some(3)
    );
    place.write("target.m3u", "old");
    std::fs::set_permissions(place.path("target.m3u"), PermissionsExt::from_mode(0o644)).unwrap();
    symlink("target.m3u", place.path("link")).unwrap();
    assert_eq!(
        place
            .run(&["clean", "list.m3u", "-o", "link", "--force"])
            .code,
        Some(0)
    );
    assert!(place.path("link").symlink_metadata().unwrap().is_symlink());
    assert!(place.read("target.m3u").contains("#EXTINF"));
    let mode = |name: &str| place.path(name).metadata().unwrap().mode() & 0o777;
    assert_eq!(mode("target.m3u"), 0o644);
    assert_eq!(
        place.run(&["clean", "list.m3u", "-o", "new.m3u"]).code,
        Some(0)
    );
    assert_eq!(mode("new.m3u"), 0o600);
    assert_eq!(place.read("list.m3u"), list);
    assert_eq!(
        place
            .run(&["clean", "list.m3u", "-o", "/dev/null", "--force"])
            .code,
        Some(3)
    );
}

#[test]
fn needs_a_finished_and_recent_check() {
    let place = Place::with(&[("A", "http://127.0.0.1/a".into())]);
    let refusal = || {
        let ran = place.run(&["clean", "list.m3u", "-o", "new.m3u"]);
        assert_eq!((ran.code, place.path("new.m3u").exists()), (Some(3), false));
        ran.err
    };
    assert_eq!(
        refusal(),
        "m3uprune: this list was not checked yet. Run m3uprune check first\n"
    );
    place.run(&["check", "list.m3u"]);
    let state = std::fs::read_to_string(place.state()).unwrap();
    let (before, after) = state.split_once("\"finished\":").unwrap();
    let after = after.split_once(',').unwrap().1;
    std::fs::write(place.state(), format!("{before}\"finished\":1000,{after}")).unwrap();
    assert!(refusal().contains("more than a day old"));
    std::fs::write(place.state(), format!("{before}\"finished\":null,{after}")).unwrap();
    assert!(refusal().contains("was not finished"));
    std::fs::write(place.state(), "{").unwrap();
    assert!(refusal().contains("the saved results are damaged"));
}

#[test]
fn never_leaves_an_empty_list() {
    let (place, provider, _) = checked();
    place.write(
        "list.m3u",
        format!("#EXTINF:-1,Dead\n{}\n", provider.address("/dead")),
    );
    let ran = place.run(&["clean", "list.m3u", "-o", "new.m3u"]);
    assert_eq!((ran.code, place.path("new.m3u").exists()), (Some(3), false));
    assert!(
        ran.err.contains("every channel would be removed"),
        "{}",
        ran.err
    );
}

#[test]
fn channels_that_are_new_since_the_check_stay() {
    let (place, provider, list) = checked();
    place.write(
        "list.m3u",
        format!("{list}\n#EXTINF:-1,New\n{}\n", provider.address("/new")),
    );
    let ran = place.run(&["clean", "list.m3u", "-o", "new.m3u"]);
    assert_eq!(ran.code, Some(0));
    assert!(
        ran.err.contains("kept 1 refused, 2 not checked"),
        "{}",
        ran.err
    );
    assert!(place.read("new.m3u").contains("/new\n"));
}

#[test]
fn channels_with_other_options_stay() {
    let provider = Provider::with(&[("/mux", Reply::Live)]);
    let place = Place::new();
    let address = provider.address("/mux");
    let list = format!(
        "#EXTENC:utf-8\n#EXTINF:-1,One\n#EXTVLCOPT:program=101\n{address}\n#EXTINF:-1,Two\n#EXTVLCOPT:program=102\n{address}\n"
    );
    place.write("list.m3u", &list);
    let ran = place.check(&[]);
    assert_eq!((ran.code, provider.count("/mux")), (Some(0), 1));
    assert!(
        ran.out
            .contains("same address as line 4 with other options"),
        "{}",
        ran.out
    );
    assert_eq!(
        place.run(&["clean", "list.m3u", "-o", "new.m3u"]).code,
        Some(0)
    );
    assert_eq!(place.read("new.m3u"), list);
}

#[test]
fn another_sound_track_is_another_channel() {
    let provider = Provider::with(&[("/a", Reply::Live)]);
    let place = Place::new();
    let address = provider.address("/a");
    let list = format!(
        "#EXTINF:-1 audio-track=\"nl\",NL\n{address}\n#EXTINF:-1 audio-track=\"en\",EN\n{address}\n"
    );
    let list = format!("{list}#EXTINF:-1 audio-track=\"en\",Other\n#MYPLAYER:sub=nl\n{address}\n");
    place.write(
        "list.m3u",
        format!("{list}#EXTINF:-1 tvg-logo=\"x\" audio-track=\"en\",Again\n{address}\n"),
    );
    assert_eq!(place.check(&[]).code, Some(1));
    assert_eq!(
        place.run(&["clean", "list.m3u", "-o", "new.m3u"]).code,
        Some(0)
    );
    assert_eq!(place.read("new.m3u"), list);
}
