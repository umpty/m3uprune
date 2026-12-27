//! Keeps the answers of a check, so that it can go on after an interruption
//! and a list can be cleaned without asking everything again.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::verdict::History;

const VERSION: u32 = 1;
/// Results of lists that nobody asked about for this long are removed.
const KEPT: Duration = Duration::from_hours(30 * 24);

/// The answers for one list. The addresses are only here as hashes with a salt,
/// since they hold the login.
#[derive(Debug, Serialize, Deserialize)]
pub struct Results {
    version: u32,
    salt: String,
    /// Seconds since 1970.
    pub started: u64,
    pub finished: Option<u64>,
    pub again_after: Duration,
    answers: HashMap<String, History>,
}

impl Results {
    pub fn new(started: u64, again_after: Duration) -> Result<Self, getrandom::Error> {
        let mut salt = [0; 16];
        getrandom::fill(&mut salt)?;
        Ok(Self {
            version: VERSION,
            salt: hexadecimal(&salt),
            started,
            finished: None,
            again_after,
            answers: HashMap::new(),
        })
    }

    fn key(&self, identity: &str) -> String {
        let digest = Sha256::new()
            .chain_update(&self.salt)
            .chain_update(identity)
            .finalize();
        hexadecimal(&digest[..16])
    }

    pub fn get(&self, identity: &str) -> Option<History> {
        self.answers.get(&self.key(identity)).copied()
    }

    /// When the last answer came, or else when the check started.
    pub fn last_answer(&self) -> u64 {
        let attempts = self
            .answers
            .values()
            .flat_map(|history| [history.first, history.second]);
        attempts
            .flatten()
            .map(|attempt| attempt.at)
            .max()
            .unwrap_or(self.started)
    }

    pub fn len(&self) -> usize {
        self.answers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.answers.is_empty()
    }

    pub fn set(&mut self, identity: &str, history: History) {
        self.answers.insert(self.key(identity), history);
    }
}

fn hexadecimal(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The directory with one file for each list.
#[derive(Debug, Clone)]
pub struct Store {
    directory: PathBuf,
}

impl Store {
    /// The directory of the platform for the state of programs.
    pub fn of_user(variable: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        let path = |name| {
            variable(name)
                .map(PathBuf::from)
                .filter(|path: &PathBuf| path.is_absolute())
        };
        let directory = if cfg!(windows) {
            path("LOCALAPPDATA")
        } else {
            path("XDG_STATE_HOME").or_else(|| {
                let standard = if cfg!(target_os = "macos") {
                    "Library/Application Support"
                } else {
                    ".local/state"
                };
                path("HOME").map(|home| home.join(standard))
            })
        };
        directory.map(|directory| Self {
            directory: directory.join("m3uprune"),
        })
    }

    /// The name of the results for a list, by its path or its content.
    pub fn name(list: &[u8]) -> String {
        hexadecimal(&Sha256::digest(list)[..16])
    }

    fn file(&self, name: &str) -> PathBuf {
        self.directory.join(format!("{name}.json"))
    }

    pub fn load(&self, name: &str) -> io::Result<Option<Results>> {
        let content = match fs::read(self.file(name)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            content => content?,
        };
        let results: Results = serde_json::from_slice(&content)
            .map_err(|_| io::Error::other("the saved results are damaged"))?;
        if results.version != VERSION {
            return Err(io::Error::other(
                "the saved results are of another version of m3uprune",
            ));
        }
        Ok(Some(results))
    }

    pub fn save(&self, name: &str, results: &Results) -> io::Result<()> {
        self.create()?;
        let content = serde_json::to_vec(results).map_err(io::Error::other)?;
        write_whole(&self.file(name), &content, None)
    }

    fn create(&self) -> io::Result<()> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.directory)
    }

    /// Two checks at once would use more connections than each of them thinks.
    /// Returns nothing when another one is running.
    pub fn lock(&self) -> io::Result<Option<File>> {
        self.create()?;
        let file = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.directory.join("lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// Removes the results of lists that were not checked for a month.
    pub fn forget_old(&self) {
        let Ok(files) = fs::read_dir(&self.directory) else {
            return;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let is_ours = name
                .to_str()
                .and_then(|name| name.strip_suffix(".json"))
                .is_some_and(|name| {
                    name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
                });
            let age = file
                .metadata()
                .and_then(|data| data.modified())
                .ok()
                .and_then(|time| time.elapsed().ok());
            if is_ours && age.is_some_and(|age| age > KEPT) {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

/// Writes a file so that its name always has either the old or the whole new
/// content. A new file is readable by its owner only, since it holds a login.
pub fn write_whole(
    path: &Path,
    content: &[u8],
    permissions: Option<fs::Permissions>,
) -> io::Result<()> {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let mut file = tempfile::Builder::new()
        .prefix(".m3uprune-")
        .tempfile_in(directory)?;
    file.write_all(content)?;
    if let Some(permissions) = permissions {
        file.as_file().set_permissions(permissions)?;
    }
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::answer::Answer;
    use crate::lane::Round;
    use crate::verdict::Attempt;

    fn store() -> (tempfile::TempDir, Store) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store {
            directory: directory.path().join("state"),
        };
        (directory, store)
    }

    #[test]
    fn keeps_answers_and_no_address() {
        let (_directory, store) = store();
        assert!(store.load("a").unwrap().is_none());
        let mut results = Results::new(5, Duration::from_secs(600)).unwrap();
        let mut history = History::default();
        history.record(
            Attempt {
                answer: Answer::Gone(404),
                at: 7,
            },
            Round::First,
        );
        results.set("http://h/live/marker/marker/1.ts", history);
        store.save("a", &results).unwrap();
        let text = fs::read_to_string(store.file("a")).unwrap();
        assert!(!text.contains("marker"));
        let loaded = store.load("a").unwrap().unwrap();
        assert_eq!(
            loaded.get("http://h/live/marker/marker/1.ts"),
            Some(history)
        );
        assert_eq!(loaded.get("http://h/2"), None);
    }

    #[test]
    fn says_when_results_cannot_be_used() {
        let (_directory, store) = store();
        store.create().unwrap();
        fs::write(store.file("a"), "{").unwrap();
        assert!(store.load("a").unwrap_err().to_string().contains("damaged"));
        let mut results = Results::new(5, Duration::ZERO).unwrap();
        results.version = 9;
        store.save("a", &results).unwrap();
        assert!(
            store
                .load("a")
                .unwrap_err()
                .to_string()
                .contains("another version")
        );
    }

    #[test]
    fn only_one_check_runs() {
        let (_directory, store) = store();
        let first = store.lock().unwrap();
        assert!(first.is_some());
        assert!(store.lock().unwrap().is_none());
        drop(first);
        assert!(store.lock().unwrap().is_some());
    }

    #[test]
    fn forgets_only_its_own_old_files() {
        let (_directory, store) = store();
        store.create().unwrap();
        let old = std::time::SystemTime::now() - KEPT * 2;
        let name = Store::name(b"list");
        for file in [format!("{name}.json"), "notes.json".into(), "lock".into()] {
            let file = File::create(store.directory.join(file)).unwrap();
            file.set_modified(old).unwrap();
        }
        store
            .save(
                &Store::name(b"new"),
                &Results::new(1, Duration::ZERO).unwrap(),
            )
            .unwrap();
        store.forget_old();
        assert!(!store.file(&name).exists());
        assert!(store.file(&Store::name(b"new")).exists() && store.file("notes").exists());
    }

    #[test]
    fn finds_the_directory_of_the_platform() {
        let home = std::env::temp_dir();
        let store = Store::of_user(|name| {
            matches!(name, "HOME" | "LOCALAPPDATA").then(|| home.clone().into())
        })
        .unwrap();
        assert!(store.directory.starts_with(&home) && store.directory.ends_with("m3uprune"));
        assert!(Store::of_user(|_| Some("relative".into())).is_none());
    }
}
