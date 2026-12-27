//! Recognises sound and pictures by the first bytes of an answer.

const PACKET: usize = 188;
/// A packet with a time in front of it, and one with error correction behind it.
const PACKETS: [usize; 3] = [PACKET, 192, 204];
const SYNC: u8 = 0x47;
/// One packet that starts with the right byte is chance, five in a row are not.
const PACKETS_IN_A_ROW: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    Media,
    /// A list of variants or segments, which has to be followed.
    HlsList,
    DashList,
    WebPage,
    Unknown,
}

pub fn recognise(bytes: &[u8]) -> Content {
    let text = bytes
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(bytes)
        .trim_ascii_start();
    if text.starts_with(b"#EXTM3U") {
        return Content::HlsList;
    }
    if text.starts_with(b"<") {
        let head = String::from_utf8_lossy(&text[..text.len().min(1024)]).to_ascii_lowercase();
        return if head.contains("<mpd") {
            Content::DashList
        } else {
            Content::WebPage
        };
    }
    if is_transport_stream(bytes) || is_file(bytes) || is_audio(bytes) {
        Content::Media
    } else {
        Content::Unknown
    }
}

fn is_transport_stream(bytes: &[u8]) -> bool {
    PACKETS.iter().any(|size| {
        (0..*size).any(|start| {
            (0..PACKETS_IN_A_ROW).all(|number| bytes.get(start + number * size) == Some(&SYNC))
        })
    })
}

fn is_file(bytes: &[u8]) -> bool {
    let is_box = bytes.get(4..8).is_some_and(|name| {
        [
            b"ftyp", b"styp", b"moof", b"sidx", b"moov", b"emsg", b"mdat", b"prft", b"free",
        ]
        .iter()
        .any(|known| name == *known)
    });
    let starts: [&[u8]; 8] = [
        b"\x1a\x45\xdf\xa3",
        b"FLV\x01",
        b"\x00\x00\x01\xba",
        b"OggS\x00",
        b"fLaC",
        b"RIFF",
        b"\x30\x26\xb2\x75\x8e\x66\xcf\x11",
        b"ID3",
    ];
    is_box || starts.iter().any(|start| bytes.starts_with(start))
}

/// Walks from one frame of MPEG audio or AAC to the next.
fn is_audio(bytes: &[u8]) -> bool {
    const FRAMES_IN_A_ROW: usize = 3;
    // A radio station starts somewhere inside a frame.
    const LONGEST_FRAME: usize = 8191;
    (0..bytes.len().min(LONGEST_FRAME)).any(|start| {
        let mut at = start;
        (0..FRAMES_IN_A_ROW).all(|_| match bytes.get(at..).and_then(frame_length) {
            Some(length) => {
                at += length;
                true
            }
            None => false,
        })
    })
}

fn frame_length(bytes: &[u8]) -> Option<usize> {
    let header: &[u8; 6] = bytes.first_chunk()?;
    if header[0] != 0xff || header[1] & 0xe0 != 0xe0 {
        return None;
    }
    if header[1] & 0xf6 == 0xf0 {
        let length = usize::from(header[3] & 3) << 11
            | usize::from(header[4]) << 3
            | usize::from(header[5]) >> 5;
        return (length > 7).then_some(length);
    }
    mpeg_frame_length(*header)
}

/// The length of a frame of MPEG 1, 2 or 2.5, layer II or III.
fn mpeg_frame_length(header: [u8; 6]) -> Option<usize> {
    const FIRST_LAYER_2: [usize; 14] = [
        32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
    ];
    const FIRST_LAYER_3: [usize; 14] = [
        32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const SECOND: [usize; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let (version, layer) = (header[1] >> 3 & 3, header[1] >> 1 & 3);
    let is_first = version == 3;
    let rates = match (is_first, layer) {
        (true, 2) => FIRST_LAYER_2,
        (true, 1) => FIRST_LAYER_3,
        (false, 1 | 2) if version != 1 => SECOND,
        _ => return None,
    };
    let kilobits = *rates.get(usize::from(header[2] >> 4).checked_sub(1)?)?;
    let halved = match version {
        3 => 1,
        2 => 2,
        _ => 4,
    };
    let hertz = *[44_100, 48_000, 32_000].get(usize::from(header[2] >> 2 & 3))? / halved;
    let samples = if layer == 1 && !is_first { 72 } else { 144 };
    Some(samples * kilobits * 1000 / hertz + usize::from(header[2] >> 1 & 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn packets(size: usize, before: usize, count: usize) -> Vec<u8> {
        let mut bytes = vec![0; before];
        for _ in 0..count {
            bytes.push(SYNC);
            bytes.extend(vec![0xff; size - 1]);
        }
        bytes
    }

    #[test]
    fn recognises_a_transport_stream_from_five_packets() {
        for (size, before) in [(188, 0), (188, 100), (192, 4), (204, 0)] {
            assert_eq!(
                recognise(&packets(size, before, 5)),
                Content::Media,
                "{size} {before}"
            );
            assert_eq!(
                recognise(&packets(size, before, 4)),
                Content::Unknown,
                "{size} {before}"
            );
        }
    }

    #[test]
    fn recognises_files() {
        for start in [
            &b"\0\0\0\x1cftypisom"[..],
            b"\0\0\0\x18styp",
            b"\x1a\x45\xdf\xa3",
            b"FLV\x01",
            b"ID3\x04",
            b"OggS\0",
        ] {
            assert_eq!(recognise(start), Content::Media);
        }
    }

    #[test]
    fn walks_the_frames_of_a_radio_station() {
        let frame = |header: &[u8], length: usize| {
            let mut frame = header.to_vec();
            frame.resize(length, 0);
            frame
        };
        for frame in [
            frame(b"\xff\xfb\x90\x00", 417),
            frame(b"\xff\xf3\x40\x00", 104),
            frame(b"\xff\xfd\x80\x00", 417),
            frame(b"\xff\xf1\x50\x80\x20\x1f\xfc", 256),
        ] {
            let mut stream = b"tail of a frame".to_vec();
            stream.extend(frame.repeat(3));
            assert_eq!(recognise(&stream), Content::Media, "{:x?}", &frame[..4]);
            assert_eq!(recognise(&frame.repeat(2)), Content::Unknown);
        }
        assert_eq!(recognise(&[0xff; 5000]), Content::Unknown);
    }

    #[test]
    fn knows_text_from_a_stream() {
        for (text, content) in [
            ("#EXTM3U\n", Content::HlsList),
            ("\u{feff}\n#EXTM3U", Content::HlsList),
            ("<!doctype html>", Content::WebPage),
            (
                "<?xml version=\"1.0\"?>\n<MPD xmlns=\"\">",
                Content::DashList,
            ),
            ("too many connections", Content::Unknown),
            ("", Content::Unknown),
        ] {
            assert_eq!(recognise(text.as_bytes()), content, "{text}");
        }
    }

    proptest! {
        #[test]
        fn any_bytes_are_judged(bytes in proptest::collection::vec(any::<u8>(), 0..2000), start in 0_usize..4) {
            let start = [&b"\xff\xfb"[..], b"\xff\xf1", b"\x47", b"<mpd"][start];
            let _ = recognise(&[start, &bytes].concat());
        }
    }
}
