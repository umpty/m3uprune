//! A made up provider on this machine, which behaves as badly as real ones.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone)]
pub(crate) enum Reply {
    /// A stream without end, which counts as a connection of the account.
    Live,
    Status(u16),
    /// A whole answer with a known length.
    Body(Vec<u8>),
    /// An answer of which only the end tells the length.
    Ending(Vec<u8>),
    Redirect(String),
    /// Takes the request and never answers.
    Silence,
    /// Answers with something that is not HTTP.
    Garbage,
    /// Gives the first answers in turn, and the last one from then on.
    Turns(Vec<Reply>),
    /// The first for who sends this cookie, and the second for others.
    WithCookie(&'static str, Box<Reply>, Box<Reply>),
    /// A whole answer that sets a cookie.
    SettingCookie(&'static str, Vec<u8>),
    /// Status and further headers.
    Headers(u16, &'static str),
}

#[derive(Default)]
pub(crate) struct Rules {
    pub(crate) routes: HashMap<String, Reply>,
    /// Connections at the same time, or none for no limit.
    pub(crate) allowed: Option<usize>,
    pub(crate) linger: Duration,
    /// What a stream too many gets.
    pub(crate) refusal: Option<Reply>,
}

struct State {
    rules: Rules,
    /// Until when each connection counts. One that is open has no end yet.
    held: Mutex<Vec<Option<Instant>>>,
    most: AtomicU32,
    refused_in_a_row: AtomicU32,
    most_refused_in_a_row: AtomicU32,
    requests: Mutex<Vec<String>>,
}

impl State {
    fn held(&self) -> MutexGuard<'_, Vec<Option<Instant>>> {
        self.held.lock().expect("no thread panicked")
    }
}

pub(crate) struct Provider {
    pub(crate) port: u16,
    state: Arc<State>,
}

impl Provider {
    pub(crate) fn start(rules: Rules) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port is free");
        let port = listener.local_addr().expect("the port is known").port();
        let state = Arc::new(State {
            rules,
            held: Mutex::default(),
            most: AtomicU32::default(),
            refused_in_a_row: AtomicU32::default(),
            most_refused_in_a_row: AtomicU32::default(),
            requests: Mutex::default(),
        });
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let state = Arc::clone(&shared);
                thread::spawn(move || serve(stream, &state));
            }
        });
        Self { port, state }
    }

    /// With these answers and no limit.
    pub(crate) fn with(routes: &[(&str, Reply)]) -> Self {
        Self::start(Rules {
            routes: table(routes),
            ..Rules::default()
        })
    }

    pub(crate) fn address(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// Every request with its headers, in the order in which they came.
    pub(crate) fn requests(&self) -> Vec<String> {
        self.state
            .requests
            .lock()
            .expect("no thread panicked")
            .clone()
    }

    pub(crate) fn count(&self, path: &str) -> usize {
        let start = format!("GET {path} ");
        self.requests()
            .iter()
            .filter(|request| request.starts_with(&start))
            .count()
    }

    pub(crate) fn most_at_once(&self) -> u32 {
        self.state.most.load(Ordering::SeqCst)
    }

    pub(crate) fn most_refused_in_a_row(&self) -> u32 {
        self.state.most_refused_in_a_row.load(Ordering::SeqCst)
    }
}

pub(crate) fn table(routes: &[(&str, Reply)]) -> HashMap<String, Reply> {
    routes
        .iter()
        .map(|(path, reply)| ((*path).to_owned(), reply.clone()))
        .collect()
}

fn serve(mut stream: TcpStream, state: &State) {
    let mut reader = BufReader::new(stream.try_clone().expect("the stream can be shared"));
    let mut request = String::new();
    while reader
        .read_line(&mut request)
        .is_ok_and(|length| length > 2)
    {}
    let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
    let earlier = {
        let mut requests = state.requests.lock().expect("no thread panicked");
        let start = format!("GET {path} ");
        let earlier = requests
            .iter()
            .filter(|request| request.starts_with(&start))
            .count();
        requests.push(request.clone());
        earlier
    };
    let mut reply = state
        .rules
        .routes
        .get(&path)
        .cloned()
        .unwrap_or(Reply::Status(404));
    if let Reply::WithCookie(cookie, with, without) = reply {
        let has_cookie = request.lines().any(|line| {
            line.split_once(": ").is_some_and(|(name, value)| {
                name.eq_ignore_ascii_case("cookie") && value.split("; ").any(|pair| pair == cookie)
            })
        });
        reply = if has_cookie { *with } else { *without };
    }
    // The other side may be gone already, which is no fault here.
    let _ = answer(&mut stream, state, reply, earlier);
}

fn answer(
    stream: &mut TcpStream,
    state: &State,
    reply: Reply,
    earlier: usize,
) -> std::io::Result<()> {
    match reply {
        Reply::Turns(turns) => {
            let turn = turns[earlier.min(turns.len() - 1)].clone();
            answer(stream, state, turn, earlier)
        }
        Reply::Live => live(stream, state),
        Reply::Status(status) => write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: 0\r\n\r\n"),
        Reply::Headers(status, headers) => write!(
            stream,
            "HTTP/1.1 {status} X\r\nContent-Length: 0\r\n{headers}\r\n\r\n"
        ),
        Reply::Body(body) => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )?;
            stream.write_all(&body)
        }
        Reply::WithCookie(..) => unreachable!("chosen by the request"),
        Reply::SettingCookie(cookie, body) => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nSet-Cookie: {cookie}; Path=/\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )?;
            stream.write_all(&body)
        }
        Reply::Ending(body) => {
            stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")?;
            stream.write_all(&body)
        }
        Reply::Redirect(target) => {
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\n\r\n"
            )
        }
        Reply::Silence => {
            thread::sleep(Duration::from_secs(20));
            Ok(())
        }
        Reply::Garbage => stream.write_all(b"ICY 200 OK\r\n\r\n"),
    }
}

fn live(stream: &mut TcpStream, state: &State) -> std::io::Result<()> {
    let place = {
        let mut held = state.held();
        let now = Instant::now();
        let counting = |until: &Option<Instant>| until.is_none_or(|until| until > now);
        let used = held.iter().filter(|until| counting(until)).count();
        if state.rules.allowed.is_some_and(|allowed| used >= allowed) {
            drop(held);
            let row = state.refused_in_a_row.fetch_add(1, Ordering::SeqCst) + 1;
            state.most_refused_in_a_row.fetch_max(row, Ordering::SeqCst);
            let refusal = state.rules.refusal.clone().unwrap_or(Reply::Status(403));
            return answer(stream, state, refusal, 0);
        }
        held.push(None);
        state.refused_in_a_row.store(0, Ordering::SeqCst);
        state.most.fetch_max(
            u32::try_from(used).unwrap_or(u32::MAX) + 1,
            Ordering::SeqCst,
        );
        held.len() - 1
    };
    let result = send_packets(stream, u32::try_from(place).unwrap_or_default());
    state.held()[place] = Some(Instant::now() + state.rules.linger);
    result
}

/// Sends a transport stream that differs from every other one, until the other
/// side goes.
fn send_packets(stream: &mut TcpStream, number: u32) -> std::io::Result<()> {
    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: video/mp2t\r\n\r\n")?;
    loop {
        stream.write_all(&packets(number, 100))?;
        thread::sleep(Duration::from_millis(20));
    }
}

/// Packets of a transport stream with a number in each.
pub(crate) fn packets(number: u32, count: usize) -> Vec<u8> {
    let mut packet = vec![0x47, 0x01, 0x00, 0x10];
    packet.extend(number.to_be_bytes());
    packet.resize(188, 0xff);
    packet.repeat(count)
}
