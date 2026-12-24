//! The control connection: messages of the DevTools protocol, one JSON value after another, each ended
//! by a zero byte, over the browser's two pipes.
//!
//! Commands are never waited for while writing: a thread of its own sends them, and another reads what
//! the browser says, so that a browser that is busy or stuck does not hold the screen.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

/// Longest message accepted. What a page holds is inside some of them, so it is bounded.
const MESSAGE_LIMIT: u64 = 64 << 20;
/// Messages that may wait to be read; then the browser waits too.
const WAITING: usize = 512;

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

pub(crate) struct Connection {
    commands: Sender<Vec<u8>>,
    messages: Receiver<Incoming>,
    last: u64,
}

impl Connection {
    /// Talks over `output`, what the browser writes, and `input`, what it reads.
    pub(crate) fn new(
        output: Box<dyn Read + Send>,
        mut input: Box<dyn Write + Send>,
    ) -> io::Result<Self> {
        let (commands, queued) = mpsc::channel::<Vec<u8>>();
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
        let (read, messages) = mpsc::sync_channel(WAITING);
        thread::Builder::new()
            .name("tern-browser-read".into())
            .spawn(move || {
                let mut output = BufReader::with_capacity(1 << 16, output);
                loop {
                    match next_message(&mut output, MESSAGE_LIMIT) {
                        Ok(Some(message)) => {
                            if let Some(message) = parse(&message)
                                && read.send(message).is_err()
                            {
                                return;
                            }
                        }
                        Ok(None) => return,
                        Err(e) => {
                            tracing::warn!("could not read from the browser: {e}");
                            return;
                        }
                    }
                }
            })?;
        Ok(Self {
            commands,
            messages,
            last: 0,
        })
    }

    /// Sends a command to the tab of `session`, or to the browser. Gives the number of its answer.
    pub(crate) fn send(&mut self, session: Option<&str>, method: &str, params: Value) -> u64 {
        self.last += 1;
        let mut command = json!({ "id": self.last, "method": method, "params": params });
        if let Some(session) = session {
            command["sessionId"] = Value::from(session);
        }
        let mut bytes = command.to_string().into_bytes();
        bytes.push(0);
        // If the browser is gone, reading says so.
        let _ = self.commands.send(bytes);
        self.last
    }

    /// The next message, waiting `timeout` at most. `None` if there is none yet.
    pub(crate) fn receive(&mut self, timeout: Duration) -> Result<Option<Incoming>, Closed> {
        match self.messages.recv_timeout(timeout) {
            Ok(message) => Ok(Some(message)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(Closed),
        }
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
            Err(io::Error::other("the browser sent too long a message"))
        }
        // Cut short by the end.
        Some(_) => Ok(None),
    }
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
