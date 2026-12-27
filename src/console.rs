//! The one way to the terminal. Everything that is written passes the mask.

use std::fmt::Display;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

use crate::text::Mask;

const REDRAWN: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loudness {
    Quiet,
    Normal,
    Verbose,
}

pub struct Console {
    pub mask: Mask,
    loudness: Loudness,
    is_terminal: bool,
    has_progress: bool,
    drawn: Option<Instant>,
    started: Instant,
}

impl Console {
    pub fn new(loudness: Loudness) -> Self {
        Self {
            mask: Mask::default(),
            loudness,
            is_terminal: io::stderr().is_terminal(),
            has_progress: false,
            drawn: None,
            started: Instant::now(),
        }
    }

    /// Something that went wrong, or that was not done.
    pub fn complain(&mut self, message: &impl Display) {
        let message = self.mask.message(&message.to_string());
        self.write(&format!("m3uprune: {message}\n"));
    }

    pub fn note(&mut self, message: &impl Display) {
        if self.loudness != Loudness::Quiet {
            let message = self.mask.message(&message.to_string());
            self.write(&format!("{message}\n"));
        }
    }

    pub fn detail(&mut self, message: &impl Display) {
        if self.loudness == Loudness::Verbose {
            let message = self.mask.message(&message.to_string());
            let seconds = self.started.elapsed().as_secs_f32();
            self.write(&format!("{seconds:8.1} s  {message}\n"));
        }
    }

    /// Replaces the last line of the terminal, a few times a second at most.
    pub fn progress(&mut self, message: impl FnOnce() -> String) {
        let is_due = self.drawn.is_none_or(|drawn| drawn.elapsed() >= REDRAWN);
        if !self.is_terminal || self.loudness == Loudness::Quiet || !is_due {
            return;
        }
        let message = self.mask.message(&message());
        self.write(&message);
        self.has_progress = true;
        self.drawn = Some(Instant::now());
    }

    pub fn clear(&mut self) {
        self.write("");
    }

    /// There is nowhere to tell that this failed.
    fn write(&mut self, text: &str) {
        let start = if self.has_progress { "\r\u{1b}[K" } else { "" };
        self.has_progress = false;
        let _ = io::stderr().write_all(format!("{start}{text}").as_bytes());
    }
}
