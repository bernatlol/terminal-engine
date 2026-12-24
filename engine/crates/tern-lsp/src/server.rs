//! The language server: JSON-RPC with `Content-Length` framing, as the Language Server Protocol
//! asks. Documents are synchronised whole.

use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::analyze::check_in;
use crate::complete::{Completion, CompletionKind, complete_in};
use crate::navigate;
use crate::text::LineIndex;

/// The largest message accepted.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;
/// Deeply nested files are walked recursively.
const STACK_SIZE: usize = 16 * 1024 * 1024;

const METHOD_NOT_FOUND: i64 = -32601;
const INTERNAL_ERROR: i64 = -32603;
const PARSE_ERROR: i64 = -32700;

/// Serves on standard input and output until the client says `exit` or closes the input. Returns
/// the exit code the protocol asks for.
pub fn serve_stdio() -> io::Result<u8> {
    let worker = std::thread::Builder::new()
        .name("tern-lsp".into())
        .stack_size(STACK_SIZE)
        .spawn(|| serve(io::stdin().lock(), io::stdout().lock()))?;
    worker
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("the language server stopped unexpectedly")))
}

/// Reads one message. `None` at the end of the input.
fn read_message(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    let mut length = None;
    loop {
        let mut line = Vec::new();
        if input.by_ref().take(8192).read_until(b'\n', &mut line)? == 0 {
            return Ok(None);
        }
        if !line.ends_with(b"\n") {
            return Err(invalid("broken message header"));
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.ok_or_else(|| invalid("message without Content-Length"))?;
    if length > MAX_MESSAGE {
        return Err(invalid("message too large"));
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

fn send(output: &mut impl Write, message: &Value) -> io::Result<()> {
    let body = message.to_string();
    write!(output, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    output.flush()
}

/// The server over any pair of streams.
pub fn serve(mut input: impl BufRead, mut output: impl Write) -> io::Result<u8> {
    let mut documents: HashMap<String, String> = HashMap::new();
    let mut shut_down = false;
    while let Some(body) = read_message(&mut input)? {
        let Ok(message) = serde_json::from_slice::<Value>(&body) else {
            let error = json!({"code": PARSE_ERROR, "message": "invalid JSON"});
            send(
                &mut output,
                &json!({"jsonrpc": "2.0", "id": null, "error": error}),
            )?;
            continue;
        };
        // Answers of the client to the server carry no method; there are none to wait for.
        let Some(method) = message["method"].as_str() else {
            continue;
        };
        if method == "exit" {
            return Ok(u8::from(!shut_down));
        }
        let id = message.get("id").cloned();
        let params = &message["params"];
        // A bug in the front end must not take the server down with it.
        let handled = panic::catch_unwind(AssertUnwindSafe(|| {
            handle(method, params, &mut documents, &mut shut_down)
        }));
        let (answer, notifications) = match handled {
            Ok(handled) => handled,
            Err(_) => (
                Err((INTERNAL_ERROR, "internal error".to_string())),
                Vec::new(),
            ),
        };
        if let Some(id) = id {
            let reply = match answer {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err((code, text)) => json!({
                    "jsonrpc": "2.0", "id": id, "error": {"code": code, "message": text}
                }),
            };
            send(&mut output, &reply)?;
        }
        for notification in notifications {
            send(&mut output, &notification)?;
        }
    }
    Ok(u8::from(!shut_down))
}

type Answer = Result<Value, (i64, String)>;

fn handle(
    method: &str,
    params: &Value,
    documents: &mut HashMap<String, String>,
    shut_down: &mut bool,
) -> (Answer, Vec<Value>) {
    let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
    let mut notifications = Vec::new();
    let answer = match method {
        "initialize" => Ok(json!({
            "capabilities": {
                "textDocumentSync": {"openClose": true, "change": 1},
                "completionProvider": {"triggerCharacters": ["."]},
                "hoverProvider": true,
                "definitionProvider": true,
                "documentFormattingProvider": true,
            },
            "serverInfo": {"name": "tern-lsp", "version": env!("CARGO_PKG_VERSION")},
        })),
        "shutdown" => {
            *shut_down = true;
            Ok(Value::Null)
        }
        "textDocument/didOpen" => {
            if let Some(text) = params["textDocument"]["text"].as_str() {
                documents.insert(uri.to_string(), text.to_string());
                notifications.push(publish(uri, text));
            }
            Ok(Value::Null)
        }
        "textDocument/didChange" => {
            let last = params["contentChanges"].as_array().and_then(|c| c.last());
            if let Some(text) = last.and_then(|c| c["text"].as_str()) {
                documents.insert(uri.to_string(), text.to_string());
                notifications.push(publish(uri, text));
            }
            Ok(Value::Null)
        }
        "textDocument/didClose" => {
            documents.remove(uri);
            notifications.push(diagnostics(uri, Vec::new()));
            Ok(Value::Null)
        }
        "textDocument/completion" => {
            let (line, column) = place(params);
            let folder = folder_of(uri);
            let items: Vec<Value> = documents
                .get(uri)
                .map(|text| complete_in(text, line, column, folder.as_deref()))
                .unwrap_or_default()
                .into_iter()
                .map(completion)
                .collect();
            Ok(Value::Array(items))
        }
        "textDocument/hover" => {
            let (line, column) = place(params);
            let folder = folder_of(uri);
            let found = documents.get(uri).and_then(|text| {
                let hover = navigate::hover(text, line, column, folder.as_deref())?;
                let index = LineIndex::new(text);
                Some(json!({
                    "contents": {"kind": "markdown", "value": hover.markdown},
                    "range": {
                        "start": position(&index, text, hover.start),
                        "end": position(&index, text, hover.end),
                    },
                }))
            });
            Ok(found.unwrap_or(Value::Null))
        }
        "textDocument/definition" => {
            let (line, column) = place(params);
            let folder = folder_of(uri);
            let found = documents.get(uri).and_then(|text| {
                let found = navigate::definition(text, line, column, folder.as_deref())?;
                let target = found.file.as_deref().map(uri_of);
                let text = found.text.as_deref().unwrap_or(text);
                let index = LineIndex::new(text);
                Some(json!({
                    "uri": target.as_deref().unwrap_or(uri),
                    "range": {
                        "start": position(&index, text, found.start),
                        "end": position(&index, text, found.end),
                    },
                }))
            });
            Ok(found.unwrap_or(Value::Null))
        }
        "textDocument/formatting" => Ok(documents
            .get(uri)
            .map_or(Value::Null, |text| formatting(text))),
        _ => Err((METHOD_NOT_FOUND, format!("unknown method '{method}'"))),
    };
    (answer, notifications)
}

fn place(params: &Value) -> (usize, usize) {
    let number = |name: &str| params["position"][name].as_u64().unwrap_or(0) as usize;
    (number("line"), number("character"))
}

fn completion(c: Completion) -> Value {
    let mut item = json!({"label": c.label, "kind": kind_number(c.kind)});
    if let Some(detail) = c.detail {
        item["detail"] = Value::String(detail);
    }
    if let Some(documentation) = c.documentation {
        item["documentation"] = Value::String(documentation);
    }
    item
}

/// The path of a `file:` address, as editors send them.
fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| rest.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                decoded.push(byte);
                at += 3;
            }
            None => {
                decoded.push(bytes[at]);
                at += 1;
            }
        }
    }
    let path = String::from_utf8(decoded).ok()?;
    // `/c:/x` is a path of Windows, and `server/share` one of its network.
    let drive = path.len() > 2 && path.starts_with('/') && path.as_bytes()[2] == b':';
    Some(PathBuf::from(if drive {
        path[1..].to_string()
    } else if path.starts_with('/') {
        path
    } else {
        format!("//{path}")
    }))
}

fn uri_of(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    if !text.starts_with('/') {
        out.push('/');
    }
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~:".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The folder of a document, when it is a file.
fn folder_of(uri: &str) -> Option<PathBuf> {
    path_of(uri)?.parent().map(Path::to_path_buf)
}

fn kind_number(kind: CompletionKind) -> u8 {
    match kind {
        CompletionKind::Method => 2,
        CompletionKind::Function => 3,
        CompletionKind::Variable => 6,
        CompletionKind::Class => 7,
        CompletionKind::Module => 9,
        CompletionKind::Property => 10,
        CompletionKind::Keyword => 14,
        CompletionKind::Constant => 21,
    }
}

fn diagnostics(uri: &str, list: Vec<Value>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "textDocument/publishDiagnostics",
        "params": {"uri": uri, "diagnostics": list},
    })
}

fn position(index: &LineIndex, text: &str, offset: usize) -> Value {
    let (line, character) = index.position(text, offset);
    json!({"line": line, "character": character})
}

fn publish(uri: &str, text: &str) -> Value {
    let index = LineIndex::new(text);
    let list = check_in(text, uri, folder_of(uri).as_deref())
        .into_iter()
        .map(|problem| {
            let start = index.floor(text, problem.span.start as usize);
            let mut end = index.floor(text, problem.span.end as usize).max(start);
            // An empty range is invisible in the editor.
            if end == start {
                end += text[start..].chars().next().map_or(0, char::len_utf8);
            }
            let mut message = format!("{}: {}", problem.kind, problem.message);
            if let Some(help) = &problem.help {
                message.push_str(&format!("\nhelp: {help}"));
            }
            json!({
                "range": {
                    "start": position(&index, text, start),
                    "end": position(&index, text, end),
                },
                "severity": 1,
                "source": "tern",
                "message": message,
            })
        })
        .collect();
    diagnostics(uri, list)
}

/// The file as `tern fmt` formats it, or `None` when it has errors or formatting it would damage it.
pub fn format_source(source: &str) -> Option<String> {
    tern_lang::format_source(source, "document.tern").ok()
}

fn formatting(text: &str) -> Value {
    match format_source(text) {
        None => Value::Null,
        Some(formatted) if formatted == text => json!([]),
        Some(formatted) => {
            let index = LineIndex::new(text);
            json!([{
                "range": {
                    "start": {"line": 0, "character": 0},
                    "end": position(&index, text, text.len()),
                },
                "newText": formatted,
            }])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_files_become_paths_and_back() {
        for (uri, path) in [
            ("file:///home/a%20b/%C3%A9.tern", "/home/a b/é.tern"),
            ("file:///c%3A/Users/x/a.tern", "c:/Users/x/a.tern"),
            ("file://server/share/a.tern", "//server/share/a.tern"),
        ] {
            assert_eq!(path_of(uri), Some(PathBuf::from(path)), "{uri}");
        }
        assert_eq!(path_of("untitled:Untitled-1"), None);
        let there = Path::new("/home/a b/é.tern");
        assert_eq!(path_of(&uri_of(there)), Some(there.to_path_buf()));
    }
}
