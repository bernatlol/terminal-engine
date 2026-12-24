//! A whole session with the language server, message by message.

use std::io::Cursor;

use serde_json::{Value, json};

fn frame(message: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{message}", message.len()).into_bytes()
}

/// Sends the messages and returns the exit code and everything the server wrote.
fn session(messages: &[Value]) -> (u8, Vec<Value>) {
    let input: Vec<u8> = messages
        .iter()
        .flat_map(|m| frame(&m.to_string()))
        .collect();
    let mut output = Vec::new();
    let code = tern_lsp::serve(Cursor::new(input), &mut output).expect("the session");
    (code, replies(&output))
}

fn replies(mut output: &[u8]) -> Vec<Value> {
    let mut found = Vec::new();
    while !output.is_empty() {
        let text = std::str::from_utf8(output).expect("UTF-8");
        let (header, rest) = text.split_once("\r\n\r\n").expect("a header");
        let length: usize = header
            .strip_prefix("Content-Length: ")
            .and_then(|n| n.parse().ok())
            .expect("a length");
        found.push(serde_json::from_str(&rest[..length]).expect("JSON"));
        output = &output[header.len() + 4 + length..];
    }
    found
}

fn request(id: u32, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn notify(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

fn open(text: &str) -> Value {
    notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": "file:///a.tern", "text": text}}),
    )
}

fn change(text: &str) -> Value {
    notify(
        "textDocument/didChange",
        json!({"textDocument": {"uri": "file:///a.tern"}, "contentChanges": [{"text": text}]}),
    )
}

fn completion(id: u32, line: u32, character: u32) -> Value {
    request(
        id,
        "textDocument/completion",
        json!({
            "textDocument": {"uri": "file:///a.tern"},
            "position": {"line": line, "character": character},
        }),
    )
}

fn labels(reply: &Value) -> Vec<&str> {
    reply["result"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|item| item["label"].as_str().expect("a label"))
        .collect()
}

#[test]
fn a_session_from_start_to_exit() {
    let formatting = request(
        9,
        "textDocument/formatting",
        json!({"textDocument": {"uri": "file:///a.tern"}, "options": {}}),
    );
    let (code, got) = session(&[
        request(1, "initialize", json!({})),
        notify("initialized", json!({})),
        // The second line has a wide character before the error: columns count UTF-16 units.
        open("import te\ns = '\u{1F600}' + nope\n"),
        change("import te\nte.\n"),
        completion(2, 1, 3),
        change("x=1\n"),
        formatting.clone(),
        request(3, "textDocument/rename", json!({})),
        request(4, "shutdown", Value::Null),
        notify("exit", Value::Null),
    ]);
    assert_eq!(code, 0);
    assert_eq!(got.len(), 8);
    let capabilities = &got[0]["result"]["capabilities"];
    assert_eq!(capabilities["documentFormattingProvider"], true);
    assert_eq!(
        capabilities["completionProvider"]["triggerCharacters"][0],
        "."
    );

    let first = &got[1]["params"]["diagnostics"][0];
    assert_eq!(first["message"], "NameError: name 'nope' is not defined");
    assert_eq!(first["range"]["start"], json!({"line": 1, "character": 11}));
    assert_eq!(first["range"]["end"], json!({"line": 1, "character": 15}));

    let broken = &got[2]["params"]["diagnostics"][0];
    assert!(
        broken["message"]
            .as_str()
            .unwrap()
            .starts_with("SyntaxError")
    );
    let names = labels(&got[3]);
    for name in ["run", "cls", "text", "vec2", "Node3D", "ui", "mouse"] {
        assert!(names.contains(&name), "{name}");
    }

    assert_eq!(got[4]["params"]["diagnostics"], json!([]));
    assert_eq!(got[5]["result"][0]["newText"], "x = 1\n");
    assert_eq!(got[6]["error"]["code"], -32601);
    assert_eq!(got[7]["result"], Value::Null);
}

#[test]
fn completion_follows_imports_and_stays_out_of_strings() {
    let text = "import te as t\nfrom te import ui, mouse as m\nt.screen.\nui.\nm.\n\
                s = 'te.'\n# te.\nf'{t.}'\nother.\nfrom te import ru\nscore = 1\nsco\n";
    let mut messages = vec![open(text)];
    let places = [
        (2, 9),
        (3, 3),
        (4, 2),
        (5, 8),
        (6, 5),
        (7, 5),
        (8, 6),
        (9, 17),
        (11, 3),
    ];
    for (i, (line, character)) in places.iter().enumerate() {
        messages.push(completion(i as u32, *line, *character));
    }
    let (code, got) = session(&messages);
    // The input ended without `shutdown`.
    assert_eq!(code, 1);
    let got = &got[1..];
    assert!(labels(&got[0]).contains(&"set_mode"));
    assert!(labels(&got[1]).contains(&"Slider"));
    assert!(labels(&got[2]).contains(&"capture"));
    assert!(labels(&got[3]).is_empty(), "in a string");
    assert!(labels(&got[4]).is_empty(), "in a comment");
    assert!(labels(&got[5]).contains(&"run"), "in an f-string field");
    assert!(labels(&got[6]).is_empty(), "members of an unknown object");
    assert!(labels(&got[7]).contains(&"run"));
    let words = labels(&got[8]);
    assert!(words.contains(&"score") && words.contains(&"print") && words.contains(&"while"));
    assert!(!words.contains(&"sco"));
}

#[test]
fn bad_input_does_not_stop_the_server() {
    let mut input = frame("{not json");
    input.extend(frame(&completion(1, 99, 99).to_string()));
    input.extend(frame("{\"id\":2,\"result\":null}"));
    input.extend(frame(&open("x = 1\r\ny = x\r\n").to_string()));
    input.extend(frame(&completion(3, 99, 99).to_string()));
    let mut output = Vec::new();
    assert_eq!(tern_lsp::serve(Cursor::new(input), &mut output).unwrap(), 1);
    let got = replies(&output);
    assert_eq!(got[0]["error"]["code"], -32700);
    assert_eq!(got[1]["result"], json!([]));
    assert_eq!(got[2]["params"]["diagnostics"], json!([]));

    let cut = Cursor::new(b"Content-Length: 999999999999\r\n\r\n".to_vec());
    assert!(tern_lsp::serve(cut, Vec::new()).is_err());
}

#[test]
fn completion_knows_strings_of_many_lines_and_submodules() {
    let source = "from te.ui import Button\nfrom te import Mesh\n\"\"\"A docstring.\nte.\n\"\"\"\n\
                  Mesh.\ns = 'open\nte.\nfrom te.ui import P\n";
    let count = |line, column| tern_lsp::complete(source, line, column).len();
    assert_eq!(count(3, 3), 0, "inside a docstring");
    assert!(count(5, 5) > 3, "after the docstring");
    assert!(count(7, 3) > 50, "after an unterminated string");
    let widgets = tern_lsp::complete(source, 8, 19);
    assert!(widgets.iter().any(|c| c.label == "Panel"));
}
