//! A memory cache of responses that say how long they stay fresh.

use std::collections::HashMap;
use std::time::Instant;

use super::{Response, Space};

/// What is kept of a response.
#[derive(Debug, Clone)]
struct Entry {
    response: Response,
    expires: Instant,
    used: u64,
}

/// A least recently used cache bounded by the size of the bodies.
#[derive(Debug, Default)]
pub(crate) struct Cache {
    entries: HashMap<String, Entry>,
    bytes: usize,
    clock: u64,
}

/// How long a response may be reused, from its `Cache-Control` and `Vary` headers.
pub(crate) fn freshness<'a>(
    cache_control: impl Iterator<Item = &'a str>,
    vary: impl Iterator<Item = &'a str>,
) -> Option<u64> {
    let mut max_age = None;
    for directive in cache_control.flat_map(|v| v.split(',')) {
        let directive = directive.trim().to_ascii_lowercase();
        if directive == "no-store" || directive == "no-cache" {
            return None;
        }
        if let Some(value) = directive.strip_prefix("max-age=") {
            max_age = value.trim_matches('"').parse::<u64>().ok();
        }
    }
    // What depends on a request header other than the encoding cannot be told apart here.
    let depends = vary
        .flat_map(|v| v.split(','))
        .any(|v| !v.trim().eq_ignore_ascii_case("accept-encoding"));
    max_age.filter(|&age| age > 0 && !depends)
}

impl Cache {
    pub(crate) fn get(&mut self, key: &str, now: Instant) -> Option<(Response, Space)> {
        self.clock += 1;
        let entry = self.entries.get_mut(key)?;
        if entry.expires <= now {
            let old = self.entries.remove(key)?;
            self.bytes -= old.response.body.len();
            return None;
        }
        entry.used = self.clock;
        Some((entry.response.clone(), entry.response.space))
    }

    pub(crate) fn put(&mut self, key: String, response: &Response, expires: Instant, limit: usize) {
        let size = response.body.len();
        // One response never takes more than a quarter of the cache.
        if size > limit / 4 {
            return;
        }
        self.clock += 1;
        let entry = Entry {
            response: response.clone(),
            expires,
            used: self.clock,
        };
        if let Some(old) = self.entries.insert(key, entry) {
            self.bytes -= old.response.body.len();
        }
        self.bytes += size;
        while self.bytes > limit || self.entries.len() > 500 {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(old) = self.entries.remove(&oldest) {
                self.bytes -= old.response.body.len();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_may_be_reused() {
        let fresh = |c: &str, v: &str| {
            freshness([c].into_iter(), [v].into_iter().filter(|v| !v.is_empty()))
        };
        assert_eq!(fresh("public, max-age=60", ""), Some(60));
        assert_eq!(fresh("max-age=60", "Accept-Encoding"), Some(60));
        assert_eq!(fresh("max-age=60", "Cookie"), None);
        assert_eq!(fresh("max-age=60, no-store", ""), None);
        assert_eq!(fresh("no-cache", ""), None);
        assert_eq!(fresh("max-age=0", ""), None);
        assert_eq!(fresh("public", ""), None);
    }
}
