//! What must not be written to the history or the bookmarks: the passwords sent with forms, wherever an
//! address carries them, and the addresses a form put one in.

use std::collections::HashSet;

use url::Url;

/// The shortest password looked for anywhere in a query. A shorter one must be a whole value of it, or
/// too many addresses would seem to hold it.
const ANYWHERE: usize = 4;
/// How many times percent encoding is undone: an address may carry another, which carries the password.
const LAYERS: usize = 3;

#[derive(Debug, Default)]
pub(super) struct Secrets {
    /// Without their fragment, which only names a place in the page.
    addresses: HashSet<String>,
    /// As bytes, in each encoding they were typed or sent in.
    passwords: HashSet<Vec<u8>>,
}

fn key(url: &Url) -> String {
    let mut url = url.clone();
    url.set_fragment(None);
    url.into()
}

impl Secrets {
    /// Notes a password that was sent.
    pub(super) fn password(&mut self, password: &[u8]) {
        if !password.is_empty() {
            self.passwords.insert(password.to_vec());
        }
    }

    /// Notes an address that holds one, whether or not it can be seen there.
    pub(super) fn address(&mut self, url: &Url) {
        self.addresses.insert(key(url));
    }

    /// Whether the address must not be kept.
    pub(super) fn holds(&self, url: &Url) -> bool {
        self.addresses.contains(&key(url))
            || [url.query(), url.fragment()]
                .into_iter()
                .flatten()
                .any(|part| self.passwords.iter().any(|p| carries(part, p)))
    }
}

/// `text` with its `%XX` sequences replaced by the bytes they stand for.
fn decoded(text: &[u8]) -> Vec<u8> {
    let hex = |b: Option<&u8>| char::from(*b?).to_digit(16);
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while let Some(&byte) = text.get(i) {
        match (byte, hex(text.get(i + 1)), hex(text.get(i + 2))) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            _ => {
                out.push(byte);
                i += 1;
            }
        }
    }
    out
}

/// Whether the query or fragment `part` of an address says `password`, however it is written.
fn carries(part: &str, password: &[u8]) -> bool {
    let anywhere = password.len() >= ANYWHERE;
    let says = |text: &[u8]| {
        if anywhere {
            text.windows(password.len()).any(|w| w == password)
        } else {
            text == password
        }
    };
    let mut layer = part.as_bytes().to_vec();
    for _ in 0..=LAYERS {
        let found = layer
            .split(|b| !anywhere && matches!(b, b'&' | b'=' | b';' | b'?' | b'#' | b'/'))
            .any(|piece| {
                // In a query a plus sign may stand for a space.
                let spaced: Vec<u8> = piece
                    .iter()
                    .map(|&b| if b == b'+' { b' ' } else { b })
                    .collect();
                says(piece) || says(&decoded(piece)) || says(&decoded(&spaced))
            });
        if found {
            return true;
        }
        layer = decoded(&layer);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_seen_however_an_address_writes_it() {
        let mut secrets = Secrets::default();
        secrets.password("pässword 1+".as_bytes());
        secrets.password(b"p\xe4ss");
        secrets.password(b"q7");
        let holds =
            |rest: &str| secrets.holds(&Url::parse(&format!("http://a.org/{rest}")).unwrap());
        for yes in [
            "x?k=p%C3%A4ssword+1%2B",
            "x?k=p%c3%a4ssword%201%2b&n=2",
            "x?k=pässword%201+",
            "x?back=%2Flogin%3Fk%3Dp%25C3%25A4ssword%2B1%252B",
            "x#p%C3%A4ssword+1%2B",
            "x?p%E4ss",
            "x?a=1&k=q7",
            "x?q7",
            "x?back=%3Fk%3Dq7",
        ] {
            assert!(holds(yes), "{yes}");
        }
        for no in ["x", "x?k=password", "x?page=q70", "x?q=7", "q7?a=1"] {
            assert!(!holds(no), "{no}");
        }
    }
}
