//! With a proxy named in the environment that cannot be used, nothing goes out another way: the browser
//! says so instead.
//!
//! Variables of the environment are those of a process, so each case runs this program again with them.

mod common;

use std::process::Command;

use common::{Reply, Screen, Server};
use te_web::Config;

const NAMES: [&str; 8] = [
    "ALL_PROXY",
    "all_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
];
/// Set in the process that is run again, to what is to happen there.
const CASE: &str = "TE_WEB_PROXY_CASE";
/// The page is reached; the browser says why the proxy cannot be used; the proxy is not there.
const REACHED: &str = "reached";
const UNUSABLE: &str = "unusable";
const ABSENT: &str = "absent";

/// Opens a page of a server of this machine and says what came of it.
fn child(case: &str) {
    let server = Server::start(|_| Reply::html("<p>page reached"));
    let mut screen = Screen::sized(Config::default(), 100, 20);
    let text = screen.open(&server.url("/"));
    if case == REACHED {
        assert!(text.contains("page reached"), "{text}");
        return;
    }
    assert!(server.requests().is_empty(), "{:?}", server.paths());
    let error = screen.browser.error().unwrap_or_else(|| panic!("{text}"));
    assert!(
        case != UNUSABLE || error.contains("proxy"),
        "{error}\n{text}"
    );
}

#[test]
fn a_proxy_that_cannot_be_used_is_never_gone_around() {
    if let Ok(case) = std::env::var(CASE) {
        return child(&case);
    }
    let run = |variables: &[(&str, &str)], case: &str| {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "a_proxy_that_cannot_be_used_is_never_gone_around",
            ])
            .env(CASE, case);
        for name in NAMES {
            command.env_remove(name);
        }
        command.envs(variables.iter().copied());
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{variables:?}: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(said.contains("1 passed"), "{variables:?}: {said}");
    };
    for value in [
        "socks5://127.0.0.1:1",
        "socks4://127.0.0.1:1",
        "socks4a://127.0.0.1:1",
        "socks5h://127.0.0.1:1",
        "socks://127.0.0.1:1",
        "SOCKS5://127.0.0.1:1",
        "ftp://127.0.0.1:1",
        "http://",
        "not an address",
    ] {
        run(&[("ALL_PROXY", value)], UNUSABLE);
    }
    for name in &NAMES[..6] {
        run(&[(name, "socks5://127.0.0.1:1")], UNUSABLE);
        // A proxy that is not there: the page does not come another way.
        run(&[(name, "http://127.0.0.1:1")], ABSENT);
    }
    // What the first one names cannot be used, whatever the others say.
    run(
        &[
            ("ALL_PROXY", "socks5://127.0.0.1:1"),
            ("HTTP_PROXY", "http://127.0.0.1:1"),
        ],
        UNUSABLE,
    );
    // An empty variable names nothing, and what `NO_PROXY` lists goes direct.
    run(&[("ALL_PROXY", "")], REACHED);
    run(
        &[
            ("ALL_PROXY", "socks5://127.0.0.1:1"),
            ("NO_PROXY", "localhost, 127.0.0.1"),
        ],
        REACHED,
    );
}
