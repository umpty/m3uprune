//! Turns verdicts into text for people and JSON for programs.

use std::collections::BTreeMap;
use std::io::{self, Write};

use serde::Serialize;

use crate::doubles::{Double, Likeness};
use crate::playlist::Channel;
use crate::request::Request;
use crate::text::{Mask, escape, escape_json};
use crate::verdict::{Attempt, History, Kind, Verdict};

/// One channel of the list with all that was found out about it.
pub struct Finding<'a> {
    pub channel: &'a Channel,
    pub request: Option<&'a Request>,
    pub verdict: Verdict,
    pub history: History,
    pub double: Option<Double>,
    /// The number of the line of the channel that it is a double of.
    pub double_line: Option<usize>,
}

const NAME_WIDTH: usize = 32;

#[derive(Serialize)]
struct Row<'a> {
    line: usize,
    name: String,
    groups: Vec<String>,
    server: Option<String>,
    verdict: Kind,
    reason: Option<String>,
    first: Option<&'a Attempt>,
    second: Option<&'a Attempt>,
    double: Option<DoubleOf>,
}

#[derive(Serialize)]
struct DoubleOf {
    kind: Likeness,
    line: usize,
}

/// Writes one JSON object for each channel.
pub fn json(out: &mut impl Write, mask: &Mask, findings: &[Finding<'_>]) -> io::Result<()> {
    for finding in findings {
        let reason = finding.verdict.reason.to_string();
        let double = finding.double.zip(finding.double_line);
        let row = Row {
            line: finding.channel.line,
            name: mask.hide(&finding.channel.name),
            groups: finding
                .channel
                .groups
                .iter()
                .map(|group| mask.hide(group))
                .collect(),
            server: finding.request.map(|request| mask.hide(&server(request))),
            verdict: finding.verdict.kind,
            reason: (!reason.is_empty()).then_some(reason),
            first: finding.history.first.as_ref(),
            second: finding.history.second.as_ref(),
            double: double.map(|(double, line)| DoubleOf {
                kind: double.likeness,
                line,
            }),
        };
        let document = serde_json::to_string(&row).map_err(io::Error::other)?;
        writeln!(out, "{}", escape_json(&document))?;
    }
    Ok(())
}

fn server(request: &Request) -> String {
    let port = request
        .url
        .port()
        .map_or_else(String::new, |port| format!(":{port}"));
    format!("{}{port}", request.host())
}

/// Writes one line for each channel that needs a look, and the totals.
pub fn text(out: &mut impl Write, mask: &Mask, findings: &[Finding<'_>]) -> io::Result<()> {
    for kind in [Kind::Dead, Kind::Refused, Kind::Unsure] {
        for finding in findings
            .iter()
            .filter(|finding| finding.verdict.kind == kind)
        {
            row(
                out,
                mask,
                kind.label(),
                finding.channel,
                &finding.verdict.reason.to_string(),
            )?;
        }
    }
    for finding in findings {
        if let Some((double, line)) = finding.double.zip(finding.double_line) {
            row(
                out,
                mask,
                "double",
                finding.channel,
                &likeness(double.likeness, line),
            )?;
        }
    }
    let has_rows = findings.iter().any(|finding| {
        finding.double.is_some() || !matches!(finding.verdict.kind, Kind::Works | Kind::Unchecked)
    });
    if has_rows {
        writeln!(out)?;
    }
    totals(out, findings)
}

fn likeness(likeness: Likeness, line: usize) -> String {
    match likeness {
        Likeness::SameStream => format!("same stream as line {line}"),
        Likeness::OtherOptions => format!("same address as line {line} with other options"),
        Likeness::OtherFormat => format!("same stream as line {line} in another format"),
        Likeness::SameChannel => format!("same channel as line {line}, by its name"),
    }
}

/// Writes the line of a channel that is not in the new list.
pub fn removed(out: &mut impl Write, mask: &Mask, finding: &Finding<'_>) -> io::Result<()> {
    if finding.verdict.kind == Kind::Dead {
        return row(
            out,
            mask,
            "dead",
            finding.channel,
            &finding.verdict.reason.to_string(),
        );
    }
    let line = finding.double_line.unwrap_or_default();
    row(
        out,
        mask,
        "double",
        finding.channel,
        &likeness(Likeness::SameStream, line),
    )
}

fn row(
    out: &mut impl Write,
    mask: &Mask,
    label: &str,
    channel: &Channel,
    reason: &str,
) -> io::Result<()> {
    let name = if channel.name.is_empty() {
        "(no name)".to_owned()
    } else {
        mask.show(&channel.name)
    };
    writeln!(
        out,
        "{label:<8} line {:<6} {name:<NAME_WIDTH$} {}",
        channel.line,
        escape(reason)
    )
}

fn totals(out: &mut impl Write, findings: &[Finding<'_>]) -> io::Result<()> {
    let count = |kind| {
        findings
            .iter()
            .filter(|finding| finding.verdict.kind == kind)
            .count()
    };
    for kind in [Kind::Works, Kind::Dead, Kind::Refused, Kind::Unsure] {
        writeln!(out, "{:<12}{:>7}", kind.label(), count(kind))?;
    }
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    for finding in findings
        .iter()
        .filter(|finding| finding.verdict.kind == Kind::Unchecked)
    {
        *reasons
            .entry(finding.verdict.reason.to_string())
            .or_default() += 1;
    }
    let total: usize = reasons.values().sum();
    let reasons: Vec<String> = reasons
        .iter()
        .map(|(reason, count)| format!("{count} {reason}"))
        .collect();
    writeln!(
        out,
        "{}",
        format!(
            "{:<12}{total:>7}   {}",
            Kind::Unchecked.label(),
            reasons.join("; ")
        )
        .trim_end()
    )?;
    let like = |likeness| {
        findings
            .iter()
            .filter(|finding| {
                finding
                    .double
                    .is_some_and(|double| double.likeness == likeness)
            })
            .count()
    };
    let (same, format, channel) = (
        like(Likeness::SameStream),
        like(Likeness::OtherFormat),
        like(Likeness::SameChannel),
    );
    let options = like(Likeness::OtherOptions);
    let total = same + options + format + channel;
    let kinds: Vec<String> = [
        (same, "same stream"),
        (options, "same address with other options"),
        (format, "same stream in another format"),
        (channel, "same channel by its name"),
    ]
    .iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, kind)| format!("{count} {kind}"))
    .collect();
    writeln!(
        out,
        "{}",
        format!("{:<12}{total:>7}   {}", "doubles", kinds.join(", ")).trim_end()
    )
}
