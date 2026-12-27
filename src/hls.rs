//! Reads the lists of HTTP Live Streaming (RFC 8216).

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum List {
    /// Addresses of the same channel in several qualities.
    Variants(Vec<String>),
    Segments(Segments),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Segments {
    pub addresses: Vec<String>,
    pub is_encrypted: bool,
    /// The list will not grow anymore.
    pub has_ended: bool,
    pub seconds: u64,
}

pub fn parse(text: &str) -> List {
    let mut variants = Vec::new();
    let mut segments = Segments::default();
    let (mut is_variant, mut is_gap, mut milliseconds) = (false, false, 0_u64);
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.starts_with("#EXT-X-STREAM-INF:") {
            is_variant = true;
        } else if let Some(duration) = line.strip_prefix("#EXTINF:") {
            milliseconds = milliseconds.saturating_add(milliseconds_of(duration));
        } else if let Some(key) = line.strip_prefix("#EXT-X-KEY:") {
            segments.is_encrypted = !key.contains("METHOD=NONE");
        } else if line == "#EXT-X-ENDLIST" {
            segments.has_ended = true;
        } else if line == "#EXT-X-GAP" {
            is_gap = true;
        } else if !line.starts_with('#') {
            // A player skips what the list itself says is missing.
            if std::mem::take(&mut is_gap) {
                continue;
            }
            let addresses = if is_variant {
                &mut variants
            } else {
                &mut segments.addresses
            };
            addresses.push(line.to_owned());
            is_variant = false;
        }
    }
    segments.seconds = milliseconds / 1000;
    if variants.is_empty() {
        List::Segments(segments)
    } else {
        List::Variants(variants)
    }
}

fn milliseconds_of(duration: &str) -> u64 {
    let number = duration.split(',').next().unwrap_or_default().trim();
    let (whole, part) = number.split_once('.').unwrap_or((number, ""));
    let digits: String = part.chars().chain("000".chars()).take(3).collect();
    let whole: u64 = whole.parse().unwrap_or(0);
    whole
        .saturating_mul(1000)
        .saturating_add(digits.parse().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn reads_variants() {
        let text = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,URI=\"a.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=1\nlow.m3u8\r\n#EXT-X-STREAM-INF:BANDWIDTH=2\n\nhigh.m3u8";
        assert_eq!(
            parse(text),
            List::Variants(vec!["low.m3u8".into(), "high.m3u8".into()])
        );
    }

    #[test]
    fn skips_segments_that_are_said_to_be_missing() {
        let text = "#EXTM3U\n#EXTINF:6,\na.ts\n#EXT-X-GAP\n#EXTINF:6,\nb.ts\n#EXTINF:6,\n#EXT-X-GAP\nc.ts\n";
        let List::Segments(segments) = parse(text) else {
            panic!("segments")
        };
        assert_eq!(segments.addresses, ["a.ts"]);
    }

    #[test]
    fn reads_segments() {
        let text = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:5.96,\na.ts\n#EXTINF:6,t\nb.ts\n#EXTINF:nan,\n#EXT-X-ENDLIST\n";
        let expected = Segments {
            addresses: vec!["a.ts".into(), "b.ts".into()],
            is_encrypted: true,
            has_ended: true,
            seconds: 11,
        };
        assert_eq!(parse(text), List::Segments(expected));
        assert_eq!(
            parse("#EXTM3U\n#EXTINF:99999999999999999999,\n#EXT-X-KEY:METHOD=NONE"),
            List::Segments(Segments::default())
        );
    }

    proptest! {
        #[test]
        fn any_text_is_read(text in "(#EXTINF:|#EXT-X-KEY:|#EXT-X-STREAM-INF:|[0-9.,]{0,30}|\\PC{0,10}|\n){0,40}") {
            let _ = parse(&text);
        }
    }
}
