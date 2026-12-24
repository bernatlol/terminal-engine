//! The character encoding of a document: byte order mark, then what the server says, then what the
//! document says of itself, then a guess.

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};

/// How far into a document a `<meta charset>` is looked for.
const PRESCAN: usize = 4096;

/// The encoding named by a `<meta>` tag near the start of the document.
fn declared(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = bytes[..bytes.len().min(PRESCAN)].to_ascii_lowercase();
    let find = |from: usize, needle: &[u8]| {
        head.get(from..)?
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|p| p + from)
    };
    let mut at = 0;
    while let Some(meta) = find(at, b"<meta") {
        let end = find(meta, b">").unwrap_or(head.len());
        at = meta + 5;
        let Some(name) = find(meta, b"charset").filter(|&p| p < end) else {
            continue;
        };
        let rest = &head[name + 7..end];
        let rest = rest.trim_ascii_start();
        let Some(rest) = rest.strip_prefix(b"=") else {
            continue;
        };
        let rest = rest.trim_ascii_start();
        let rest = rest
            .strip_prefix(b"\"")
            .or_else(|| rest.strip_prefix(b"'"))
            .unwrap_or(rest);
        let label: Vec<u8> = rest
            .iter()
            .copied()
            .take_while(|&c| !matches!(c, b'"' | b'\'' | b';' | b'/' | b'>') && c > b' ')
            .collect();
        if let Some(encoding) = Encoding::for_label(&label) {
            // A meta tag that could be read byte by byte cannot be in UTF-16.
            return Some(if encoding == UTF_16LE || encoding == UTF_16BE {
                UTF_8
            } else {
                encoding
            });
        }
    }
    None
}

/// The text of a document and the encoding it was in. `header` is the `charset` of the response, `markup`
/// says whether a `<meta>` tag counts.
pub(crate) fn decode(
    bytes: &[u8],
    header: Option<&str>,
    markup: bool,
) -> (String, &'static Encoding) {
    let (encoding, rest) = match Encoding::for_bom(bytes) {
        Some((encoding, length)) => (encoding, &bytes[length..]),
        None => {
            let encoding = header
                .and_then(|label| Encoding::for_label(label.as_bytes()))
                .or_else(|| declared(bytes).filter(|_| markup))
                .unwrap_or_else(|| {
                    // A cut off document may end in the middle of a character: it is still UTF-8 if
                    // it had other characters that are.
                    let valid = match std::str::from_utf8(bytes) {
                        Ok(_) => true,
                        Err(e) => e.error_len().is_none() && !bytes[..e.valid_up_to()].is_ascii(),
                    };
                    if valid { UTF_8 } else { WINDOWS_1252 }
                });
            (encoding, bytes)
        }
    };
    let text = encoding.decode_without_bom_handling(rest).0.into_owned();
    (text, encoding)
}

#[cfg(test)]
mod tests {
    fn decode(bytes: &[u8], header: Option<&str>, markup: bool) -> String {
        super::decode(bytes, header, markup).0
    }

    #[test]
    fn the_order_of_the_sources() {
        assert_eq!(
            decode(b"\xef\xbb\xbfa\xc3\xb1", Some("latin1"), true),
            "a\u{f1}"
        );
        assert_eq!(decode(b"\xff\xfea\x00", None, true), "a");
        assert_eq!(decode(b"a\xf1", Some("ISO-8859-1"), true), "a\u{f1}");
        let meta = b"<html><meta name=x content=y><META Charset = 'windows-1251'>\xe4";
        assert!(decode(meta, None, true).ends_with('\u{434}'));
        let http_equiv =
            b"<meta http-equiv=content-type content=\"text/html; charset=koi8-r\">\xc4";
        assert!(decode(http_equiv, None, true).ends_with('\u{434}'));
        assert!(decode(meta, None, false).ends_with('\u{e4}'));
        assert_eq!(decode(b"a\xc3\xb1", None, true), "a\u{f1}");
        assert_eq!(decode(b"a\xf1", None, true), "a\u{f1}");
        // Cut in the middle of a character: still UTF-8.
        assert!(decode(b"a\xc3\xb1\xe2\x82", None, true).starts_with("a\u{f1}"));
        // A label nobody knows falls through to the guess.
        assert_eq!(decode(b"\xc3\xb1", Some("klingon"), true), "\u{f1}");
    }
}
