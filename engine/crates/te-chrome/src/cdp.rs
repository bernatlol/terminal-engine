//! The control connection: messages of the DevTools protocol, one JSON value after another, each ended
//! by a zero byte, over the browser's two pipes.
//!
//! Commands are never waited for while writing: a thread of its own sends them, and another reads what
//! the browser says, so that a browser that is busy or stuck does not hold the screen.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

/// Longest message accepted. What a page holds is inside some of them, so it is bounded: a longer one
/// is thrown away as it comes.
const MESSAGE_LIMIT: u64 = 64 << 20;
/// What the answer to a command says when it was thrown away for its length.
pub(crate) const TOO_LONG: &str = "the answer is too long";
/// Messages that may wait to be read; then the browser waits too.
const WAITING: usize = 512;
/// A picture of a page that has changed.
const PICTURE: &str = "Page.screencastFrame";

/// A message from the browser.
#[derive(Debug, PartialEq)]
pub(crate) enum Incoming {
    /// The answer to the command with this number.
    Answer {
        id: u64,
        result: Result<Value, String>,
    },
    /// Something that happened, in the tab of this session or in the browser.
    Event {
        session: Option<String>,
        method: String,
        params: Value,
    },
}

/// The browser has closed the connection.
#[derive(Debug, PartialEq)]
pub(crate) struct Closed;

/// The newest picture of each tab that has not been taken yet.
type Pictures = Arc<Mutex<HashMap<String, Value>>>;

/// Where commands go, and their numbers. The reading thread sends some of its own.
#[derive(Clone)]
struct Commands {
    queue: Sender<Vec<u8>>,
    last: Arc<AtomicU64>,
}

impl Commands {
    fn send(&self, session: Option<&str>, method: &str, params: Value) -> u64 {
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        let mut command = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            command["sessionId"] = Value::from(session);
        }
        let mut bytes = command.to_string().into_bytes();
        bytes.push(0);
        // If the browser is gone, reading says so.
        let _ = self.queue.send(bytes);
        id
    }
}

pub(crate) struct Connection {
    commands: Commands,
    messages: Receiver<Incoming>,
    pictures: Pictures,
}

impl Connection {
    /// Talks over `output`, what the browser writes, and `input`, what it reads.
    pub(crate) fn new(
        output: Box<dyn Read + Send>,
        input: Box<dyn Write + Send>,
    ) -> io::Result<Self> {
        Self::bounded(output, input, MESSAGE_LIMIT)
    }

    fn bounded(
        output: Box<dyn Read + Send>,
        mut input: Box<dyn Write + Send>,
        limit: u64,
    ) -> io::Result<Self> {
        let (queue, queued) = mpsc::channel::<Vec<u8>>();
        thread::Builder::new()
            .name("tern-browser-write".into())
            .spawn(move || {
                // Ends when the connection is dropped, which closes the pipe.
                for command in queued {
                    if let Err(e) = input.write_all(&command).and_then(|()| input.flush()) {
                        tracing::warn!("could not write to the browser: {e}");
                        return;
                    }
                }
            })?;
        let commands = Commands {
            queue,
            last: Arc::default(),
        };
        let pictures = Pictures::default();
        let (read, messages) = mpsc::sync_channel(WAITING);
        let (answering, newest) = (commands.clone(), pictures.clone());
        thread::Builder::new()
            .name("tern-browser-read".into())
            .spawn(move || {
                let mut output = BufReader::with_capacity(1 << 16, output);
                loop {
                    let message = match next_message(&mut output, limit) {
                        Ok(Some(message)) => parse(&message),
                        Ok(None) => return,
                        Err(e) => {
                            tracing::warn!("could not read from the browser: {e}");
                            let Some(TooLong(start)) = e.get_ref().and_then(|e| e.downcast_ref())
                            else {
                                return;
                            };
                            // The connection is kept: the rest of the message is read and dropped.
                            let answer = answered(start);
                            if !matches!(skip_message(&mut output), Ok(true)) {
                                return;
                            }
                            answer.map(|id| Incoming::Answer {
                                id,
                                result: Err(TOO_LONG.to_string()),
                            })
                        }
                    };
                    if let Some(message) = message
                        && let Some(message) = keep_newest(message, &answering, &newest)
                        && read.send(message).is_err()
                    {
                        return;
                    }
                }
            })?;
        Ok(Self {
            commands,
            messages,
            pictures,
        })
    }

    /// Sends a command to the tab of `session`, or to the browser. Gives the number of its answer.
    pub(crate) fn send(&mut self, session: Option<&str>, method: &str, params: Value) -> u64 {
        self.commands.send(session, method, params)
    }

    /// The next message, waiting `timeout` at most. `None` if there is none yet.
    pub(crate) fn receive(&mut self, timeout: Duration) -> Result<Option<Incoming>, Closed> {
        match self.messages.recv_timeout(timeout) {
            Ok(mut message) => {
                if let Incoming::Event {
                    session: Some(session),
                    method,
                    params,
                } = &mut message
                    && method == PICTURE
                {
                    let newest = lock(&self.pictures).remove(session);
                    *params = newest.unwrap_or_default();
                }
                Ok(Some(message))
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(Closed),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// A picture is acknowledged as soon as it is read, however long it is until it is taken: the browser
/// sends no more than a couple that are not, and drops the others, so the last picture of a change
/// could be lost. Only the newest one of a tab is kept, and one message says it is there.
fn keep_newest(message: Incoming, commands: &Commands, newest: &Pictures) -> Option<Incoming> {
    match message {
        Incoming::Event {
            session: Some(session),
            method,
            params,
        } if method == PICTURE => {
            let number = params["sessionId"].as_i64().unwrap_or_default();
            let first = lock(newest).insert(session.clone(), params).is_none();
            commands.send(
                Some(&session),
                "Page.screencastFrameAck",
                json!({ "sessionId": number }),
            );
            first.then_some(Incoming::Event {
                session: Some(session),
                method,
                params: Value::Null,
            })
        }
        other => Some(other),
    }
}

/// The bytes of the next message, without its ending zero. `None` at the end.
fn next_message(input: &mut impl BufRead, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let mut message = Vec::new();
    Read::take(input, limit + 1).read_until(0, &mut message)?;
    match message.pop() {
        Some(0) => Ok(Some(message)),
        None => Ok(None),
        Some(_) if message.len() as u64 >= limit => {
            message.truncate(64);
            message.shrink_to_fit();
            Err(io::Error::other(TooLong(message)))
        }
        // Cut short by the end.
        Some(_) => Ok(None),
    }
}

/// A message longer than the limit, of which only the start is kept.
#[derive(Debug)]
struct TooLong(Vec<u8>);

impl std::fmt::Display for TooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the browser sent too long a message")
    }
}

impl std::error::Error for TooLong {}

/// Reads up to the end of a message without keeping it. `false` if the input ends first.
fn skip_message(input: &mut impl BufRead) -> io::Result<bool> {
    loop {
        let bytes = match input.fill_buf() {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if bytes.is_empty() {
            return Ok(false);
        }
        let end = bytes.iter().position(|&b| b == 0);
        let used = end.map_or(bytes.len(), |end| end + 1);
        input.consume(used);
        if end.is_some() {
            return Ok(true);
        }
    }
}

/// The number of the command a message answers, from how it starts: the browser writes it first.
fn answered(start: &[u8]) -> Option<u64> {
    let digits = start.strip_prefix(br#"{"id":"#)?;
    let length = digits.iter().take_while(|b| b.is_ascii_digit()).count();
    std::str::from_utf8(&digits[..length]).ok()?.parse().ok()
}

/// What a message says, if it is one that can be understood.
fn parse(bytes: &[u8]) -> Option<Incoming> {
    let mut message: Value = serde_json::from_slice(bytes)
        .inspect_err(|e| tracing::warn!("a message of the browser cannot be read: {e}"))
        .ok()?;
    if let Some(id) = message.get("id").and_then(Value::as_u64) {
        let result = match message.get("error") {
            Some(error) => Err(error["message"].as_str().unwrap_or("error").to_string()),
            None => Ok(message["result"].take()),
        };
        return Some(Incoming::Answer { id, result });
    }
    let method = message.get("method")?.as_str()?.to_string();
    Some(Incoming::Event {
        session: message["sessionId"].as_str().map(str::to_string),
        method,
        params: message["params"].take(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_end_at_zero_bytes_and_are_bounded() {
        let mut input = &b"one\0two\0half"[..];
        assert_eq!(next_message(&mut input, 10).unwrap(), Some(b"one".to_vec()));
        assert_eq!(next_message(&mut input, 10).unwrap(), Some(b"two".to_vec()));
        assert_eq!(next_message(&mut input, 10).unwrap(), None);
        let mut long = &b"0123456789abc\0"[..];
        assert!(next_message(&mut long, 10).is_err());
        let mut fits = &b"0123456789\0"[..];
        assert!(next_message(&mut fits, 10).unwrap().is_some());
    }

    #[test]
    fn a_message_that_is_too_long_is_dropped_and_the_next_ones_are_read() {
        let mut sent = br#"{"id":7,"result":""#.to_vec();
        sent.resize(sent.len() + 200_000, b'x');
        sent.extend_from_slice(b"\"}\0{\"method\":\"Page.x\",\"params\":\"");
        sent.resize(sent.len() + 200_000, b'y');
        sent.extend_from_slice(b"\"}\0{\"id\":8,\"result\":{}}\0");
        let output = Box::new(io::Cursor::new(sent));
        let mut connection = Connection::bounded(output, Box::new(io::sink()), 100).unwrap();
        let wait = Duration::from_secs(10);
        assert_eq!(
            connection.receive(wait),
            Ok(Some(Incoming::Answer {
                id: 7,
                result: Err(TOO_LONG.into())
            }))
        );
        assert_eq!(
            connection.receive(wait),
            Ok(Some(Incoming::Answer {
                id: 8,
                result: Ok(json!({}))
            }))
        );
        assert_eq!(connection.receive(wait), Err(Closed));
    }

    /// Gives each command written to it to the test.
    struct Tap(Sender<Vec<u8>>);

    impl Write for Tap {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let _ = self.0.send(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn pictures_are_acknowledged_as_they_come_and_the_newest_is_kept() {
        let mut sent = Vec::new();
        for (number, data) in [(1, "old"), (2, "new")] {
            let frame = json!({
                "method": PICTURE, "sessionId": "tab",
                "params": { "data": data, "sessionId": number },
            });
            sent.extend_from_slice(frame.to_string().as_bytes());
            sent.push(0);
        }
        sent.extend_from_slice(b"{\"method\":\"Page.x\",\"params\":{}}\0");
        let (tap, written) = mpsc::channel();
        let output = Box::new(io::Cursor::new(sent));
        let mut connection = Connection::new(output, Box::new(Tap(tap))).unwrap();
        let wait = Duration::from_secs(10);
        // Both are answered before either is taken.
        for number in [1, 2] {
            let ack = written.recv_timeout(wait).expect("an acknowledgement");
            let ack: Value = serde_json::from_slice(&ack[..ack.len() - 1]).unwrap();
            assert_eq!(ack["method"], "Page.screencastFrameAck");
            assert_eq!(ack["params"]["sessionId"], number);
        }
        let Ok(Some(Incoming::Event { params, .. })) = connection.receive(wait) else {
            panic!("a picture");
        };
        assert_eq!(params["data"], "new");
        let Ok(Some(Incoming::Event { method, .. })) = connection.receive(wait) else {
            panic!("the event after them");
        };
        assert_eq!(method, "Page.x");
    }

    #[test]
    fn answers_and_events_are_told_apart() {
        assert_eq!(
            parse(br#"{"id":3,"result":{"a":1}}"#),
            Some(Incoming::Answer {
                id: 3,
                result: Ok(json!({"a": 1}))
            })
        );
        assert_eq!(
            parse(br#"{"id":4,"error":{"code":1,"message":"no"}}"#),
            Some(Incoming::Answer {
                id: 4,
                result: Err("no".into())
            })
        );
        assert_eq!(
            parse(br#"{"method":"Page.x","params":{},"sessionId":"s"}"#),
            Some(Incoming::Event {
                session: Some("s".into()),
                method: "Page.x".into(),
                params: json!({})
            })
        );
        assert_eq!(parse(b"nonsense"), None);
    }
}
