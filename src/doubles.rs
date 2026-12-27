//! Finds channels that are in the list more than once.

use std::collections::HashMap;

use serde::Serialize;

use crate::playlist::Channel;
use crate::request::Request;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Likeness {
    /// The same address with the same options, so nothing is lost without it.
    SameStream,
    /// The same address, played in another way: another program or sound track.
    OtherOptions,
    /// The same stream of a provider in another container.
    OtherFormat,
    /// The same name but for the quality.
    SameChannel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Double {
    pub likeness: Likeness,
    /// The first channel in the list that it is like.
    pub of: usize,
}

/// Says for every channel whether an earlier one is the same.
pub fn find(channels: &[Channel], requests: &[Option<Request>]) -> Vec<Option<Double>> {
    let mut streams = HashMap::new();
    let mut addresses = HashMap::new();
    let mut formats = HashMap::new();
    let mut names = Names::default();
    let of_channel = |(index, (channel, request)): (usize, (&Channel, &Option<Request>))| {
        let address = match request {
            Some(request) => request.identity(),
            None => channel.address.clone(),
        };
        let fragment = channel
            .address
            .split_once('#')
            .map(|(_, fragment)| fragment);
        let whole = format!(
            "{address}\n{fragment:?}\n{:?}\n{:?}",
            channel.headers, channel.options
        );
        let same_address = *addresses.entry(address).or_insert(index);
        let first = *streams.entry(whole).or_insert(index);
        if first != index {
            return Some(Double {
                likeness: Likeness::SameStream,
                of: first,
            });
        }
        if same_address != index {
            return Some(Double {
                likeness: Likeness::OtherOptions,
                of: same_address,
            });
        }
        let format = request.as_ref().and_then(|request| {
            Some((
                request.login.clone()?,
                request.host(),
                request.stream.clone()?,
            ))
        });
        let same_format = format.map_or(index, |format| *formats.entry(format).or_insert(index));
        if same_format != index {
            return Some(Double {
                likeness: Likeness::OtherFormat,
                of: same_format,
            });
        }
        names.find(index, channel).map(|of| Double {
            likeness: Likeness::SameChannel,
            of,
        })
    };
    channels
        .iter()
        .zip(requests)
        .enumerate()
        .map(of_channel)
        .collect()
}

/// Equal names say little: a channel exists for each country and each time
/// shift. So the guide has to agree as well, or without one the group.
#[derive(Default)]
struct Names {
    by_guide: HashMap<(String, String, String), usize>,
    by_group: HashMap<(String, String, Vec<String>), usize>,
}

impl Names {
    fn find(&mut self, index: usize, channel: &Channel) -> Option<usize> {
        let name = name_without_quality(&channel.name);
        if name.is_empty() {
            return None;
        }
        let guide = name_without_quality(&channel.guide_id);
        let group = (name.clone(), channel.shift.clone(), channel.groups.clone());
        let in_group = *self.by_group.entry(group).or_insert(index);
        let found = if guide.is_empty() {
            in_group
        } else {
            *self
                .by_guide
                .entry((name, channel.shift.clone(), guide))
                .or_insert(index)
        };
        (found != index).then_some(found)
    }
}

const QUALITIES: [&str; 32] = [
    "sd", "hd", "fhd", "uhd", "qhd", "hq", "lq", "4k", "8k", "hdr", "raw", "hevc", "avc", "h264",
    "h265", "x264", "x265", "50fps", "60fps", "25fps", "30fps", "360p", "480p", "540p", "576p",
    "720p", "720i", "1080p", "1080i", "1440p", "2160p", "4320p",
];

/// The words of a name in lower case, without those that say the quality.
pub fn name_without_quality(name: &str) -> String {
    let plain: String = name
        .chars()
        .map(plain_letter)
        .collect::<String>()
        .to_lowercase();
    let plain = plain.replace("h.26", "h26").replace("x.26", "x26");
    let words = plain.split(|character: char| !character.is_alphanumeric() && character != '+');
    let kept: Vec<&str> = words
        .filter(|word| !word.is_empty() && !QUALITIES.contains(word))
        .collect();
    kept.join(" ")
}

/// Lists like to write the quality in raised letters.
fn plain_letter(letter: char) -> char {
    match letter {
        '\u{1d2c}' => 'A',
        '\u{1d30}' => 'D',
        '\u{1d31}' => 'E',
        '\u{1d34}' => 'H',
        '\u{1d37}' => 'K',
        '\u{1d3f}' => 'R',
        '\u{1d41}' => 'U',
        '\u{1d42}' => 'W',
        '\u{2c7d}' => 'V',
        '\u{1d9c}' => 'C',
        '\u{1da0}' => 'F',
        '\u{2e2}' => 'S',
        '\u{2074}' => '4',
        '\u{2078}' => '8',
        '\u{2076}' => '6',
        '\u{2070}' => '0',
        '\u{1d56}' => 'p',
        '\u{b2}' => '2',
        '\u{b9}' => '1',
        _ => letter,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doubles(channels: &[(&str, &str, &str, &str)]) -> Vec<Option<(Likeness, usize)>> {
        let channels: Vec<Channel> = channels
            .iter()
            .map(|(name, guide, group, address)| Channel {
                name: (*name).into(),
                guide_id: (*guide).into(),
                groups: vec![(*group).into()],
                address: (*address).into(),
                ..Channel::default()
            })
            .collect();
        let requests: Vec<_> = channels
            .iter()
            .map(|channel| Request::new(channel).ok())
            .collect();
        find(&channels, &requests)
            .into_iter()
            .map(|double| double.map(|double| (double.likeness, double.of)))
            .collect()
    }

    #[test]
    fn finds_the_same_stream() {
        let found = doubles(&[
            ("One", "", "A", "http://h/live/user/pass/1.ts"),
            ("Other", "", "B", "http://H:80/live/user/pass/1.ts"),
            ("Third", "", "B", "http://h/live/user/pass/1.m3u8"),
            ("Fourth", "", "B", "http://h/movie/user/pass/1.ts"),
            ("Cable", "", "B", "udp://@239.0.0.1:1"),
            ("Wire", "", "B", "udp://@239.0.0.1:1"),
        ]);
        let same = |of| Some((Likeness::SameStream, of));
        assert_eq!(
            found,
            [
                None,
                same(0),
                Some((Likeness::OtherFormat, 0)),
                None,
                None,
                same(4)
            ]
        );
    }

    #[test]
    fn options_and_fragments_make_another_channel() {
        let list = "#EXTINF:-1,A\n#EXTVLCOPT:program=101\nhttp://h/1.ts\n\
            #EXTINF:-1,B\n#EXTVLCOPT:program=102\nhttp://h/1.ts\n\
            #EXTINF:-1,C\n#KODIPROP:inputstream.adaptive.license_key=k\nhttp://h/1.ts\n\
            #EXTINF:-1,D\nhttp://h/1.ts#2\n\
            #EXTINF:-1 catchup-source=\"x\",E\nhttp://h/1.ts\n\
            #EXTINF:-1,F\n#EXTVLCOPT:program=102\nhttp://h/1.ts\n\
            #EXTINF:-1 audio-track=\"nl\" tvg-logo=\"a\",G\nhttp://h/1.ts\n\
            #EXTINF:-1 audio-track=\"en\",H\nhttp://h/1.ts\n\
            #EXTINF:-1 tvg-logo=\"b\" tvg-id=\"g\" tvg-chno=\"7\" group-title=\"X\" AUDIO-TRACK=nl,I\nhttp://h/1.ts\n";
        let channels = crate::playlist::Playlist::parse(list.into())
            .unwrap()
            .channels;
        let requests: Vec<_> = channels
            .iter()
            .map(|channel| Request::new(channel).ok())
            .collect();
        let found: Vec<_> = find(&channels, &requests)
            .iter()
            .map(|double| double.map(|double| (double.likeness, double.of)))
            .collect();
        let other = Some((Likeness::OtherOptions, 0));
        assert_eq!(
            found,
            [
                None,
                other,
                other,
                other,
                other,
                Some((Likeness::SameStream, 1)),
                other,
                other,
                Some((Likeness::SameStream, 6))
            ]
        );
    }

    #[test]
    fn equal_names_are_not_enough() {
        let found = doubles(&[
            ("News", "news.uk", "UK", "http://h/1"),
            ("News \u{1d34}\u{1d30}", "news.hd.uk", "Other", "http://h/2"),
            ("News FHD", "news.de", "UK", "http://h/3"),
            ("News +1", "news.uk", "UK", "http://h/4"),
            ("News H.265", "", "UK", "http://h/5"),
            ("News", "", "US", "http://h/6"),
            ("HD", "", "UK", "http://h/7"),
            ("4K", "", "UK", "http://h/8"),
        ]);
        let same = Some((Likeness::SameChannel, 0));
        assert_eq!(found, [None, same, None, None, same, None, None, None]);
    }
}
