use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

pub(crate) const BINARY: &str = env!("CARGO_BIN_EXE_m3uprune");

/// A directory with a list, and a home of its own for the program.
pub(crate) struct Place {
    directory: TempDir,
}

pub(crate) struct Ran {
    pub(crate) code: Option<i32>,
    pub(crate) out: String,
    pub(crate) err: String,
}

impl From<Output> for Ran {
    fn from(output: Output) -> Self {
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).expect("the output is UTF-8");
        Self {
            code: output.status.code(),
            out: text(output.stdout),
            err: text(output.stderr),
        }
    }
}

impl Place {
    pub(crate) fn new() -> Self {
        Self {
            directory: tempfile::tempdir().expect("a directory can be made"),
        }
    }

    /// With a list of channels, each with a name and an address.
    pub(crate) fn with(channels: &[(&str, String)]) -> Self {
        let mut list = "#EXTM3U\n".to_owned();
        for (name, address) in channels {
            list.extend(["#EXTINF:-1,", *name, "\n", address.as_str(), "\n"]);
        }
        let place = Self::new();
        place.write("list.m3u", &list);
        place
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    pub(crate) fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        fs::write(self.path(name), content).expect("a file can be written");
    }

    pub(crate) fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).expect("the file is there")
    }

    pub(crate) fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(BINARY);
        command.args(arguments).current_dir(self.directory.path());
        for name in ["HOME", "XDG_STATE_HOME", "LOCALAPPDATA"] {
            command.env(name, self.path("home"));
        }
        command
    }

    pub(crate) fn run(&self, arguments: &[&str]) -> Ran {
        self.command(arguments)
            .output()
            .expect("the program starts")
            .into()
    }

    /// Checks the list the way tests can wait for.
    pub(crate) fn check(&self, more: &[&str]) -> Ran {
        let mut arguments = vec![
            "check",
            "list.m3u",
            "--allow-local",
            "127.0.0.1",
            "--timeout",
            "2",
        ];
        if !more.contains(&"--again-after") {
            arguments.extend(["--again-after", "1s"]);
        }
        arguments.extend(more);
        self.run(&arguments)
    }

    /// The verdict and the reason of every channel, in the order of the list.
    pub(crate) fn verdicts(&self, more: &[&str]) -> (Option<i32>, Vec<(String, String)>) {
        let ran = self.check(&[&["--json"], more].concat());
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let verdicts = lines(&ran.out)
            .iter()
            .map(|line| (text(&line["verdict"]), text(&line["reason"])))
            .collect();
        (ran.code, verdicts)
    }

    pub(crate) fn state(&self) -> PathBuf {
        find(&self.path("home")).expect("the results are kept")
    }
}

fn find(directory: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(directory).ok()?.flatten();
    entries.map(|entry| entry.path()).find_map(|path| {
        if path.is_dir() {
            find(&path)
        } else {
            path.extension()
                .is_some_and(|extension| extension == "json")
                .then_some(path)
        }
    })
}

pub(crate) fn lines(out: &str) -> Vec<Value> {
    out.lines()
        .map(|line| serde_json::from_str(line).expect("every line is JSON"))
        .collect()
}
