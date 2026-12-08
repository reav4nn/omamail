//! Addresses the composer can suggest, kept in memory only.
//!
//! Built from the recipients of recent Sent mail and the senders in the saved
//! header cache; nothing here is ever written to disk. Names and addresses
//! come from mail headers, so callers pass them through
//! `mailbox::display_text` first and the index clips them again.

use crate::mailbox::{self, Person};
use std::collections::HashMap;

const MAX_ENTRIES: usize = 5000;
const MIN_QUERY: usize = 2;
const MAX_QUERY: usize = 254;

#[derive(Default)]
struct Entry {
    name: String,
    sent: u32,
    received: u32,
}

pub struct Index {
    me: String,
    entries: HashMap<String, Entry>,
}

/// Addresses nobody writes to: robots and bounce senders.
fn automated(email: &str) -> bool {
    let local = email.split('@').next().unwrap_or_default();
    let flat: String = local.chars().filter(|c| !matches!(c, '-' | '_' | '.')).collect();
    flat.starts_with("noreply") || flat.starts_with("donotreply") || flat == "mailerdaemon"
}

impl Index {
    pub fn new(me: &str) -> Index {
        Index {
            me: me.trim().to_lowercase(),
            entries: HashMap::new(),
        }
    }

    pub fn add_sent(&mut self, people: &[Person]) {
        self.add(people, true);
    }

    pub fn add_received(&mut self, people: &[Person]) {
        self.add(people, false);
    }

    fn add(&mut self, people: &[Person], sent: bool) {
        for p in people {
            let email = mailbox::display_text(p.email.trim()).to_lowercase();
            // Whole addresses only: "a@x.com;b@y.com" or "y@evil.com>" is
            // header junk, and an overlong one is dropped, not clipped.
            if email.chars().count() > MAX_QUERY
                || email.parse::<lettre::Address>().is_err()
                || email == self.me
                || automated(&email)
            {
                continue;
            }
            if !self.entries.contains_key(&email) && self.entries.len() >= MAX_ENTRIES {
                continue;
            }
            let entry = self.entries.entry(email).or_default();
            if entry.name.is_empty() {
                entry.name = mailbox::display_text(p.name.trim()).chars().take(200).collect();
            }
            if sent {
                entry.sent += 1;
            } else {
                entry.received += 1;
            }
        }
    }

    pub fn suggest(&self, query: &str, limit: usize) -> Vec<Person> {
        let q = query.trim().to_lowercase();
        let len = q.chars().count();
        if !(MIN_QUERY..=MAX_QUERY).contains(&len) {
            return vec![];
        }
        let mut hits: Vec<(&String, &Entry)> = self
            .entries
            .iter()
            .filter(|(email, e)| {
                let name = e.name.to_lowercase();
                email.starts_with(&q)
                    || name.starts_with(&q)
                    || name.split_whitespace().any(|w| w.starts_with(&q))
            })
            .collect();
        hits.sort_by(|a, b| {
            let score = |e: &Entry| 3 * e.sent + e.received;
            score(b.1).cmp(&score(a.1)).then_with(|| a.0.cmp(b.0))
        });
        hits.into_iter()
            .take(limit)
            .map(|(email, e)| Person {
                name: e.name.clone(),
                email: email.clone(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, email: &str) -> Person {
        Person {
            name: name.into(),
            email: email.into(),
        }
    }

    fn emails(v: Vec<Person>) -> Vec<String> {
        v.into_iter().map(|p| p.email).collect()
    }

    #[test]
    fn ranks_written_to_above_received() {
        let mut i = Index::new("me@x.test");
        i.add_received(&[p("", "ann@x.test")]);
        i.add_received(&[p("", "ann@x.test")]);
        i.add_sent(&[p("", "andy@x.test")]);
        assert_eq!(emails(i.suggest("an", 6)), ["andy@x.test", "ann@x.test"]);
    }

    #[test]
    fn matches_name_words_and_address_prefix() {
        let mut i = Index::new("me@x.test");
        i.add_sent(&[p("Lee Park", "lp@x.test")]);
        assert_eq!(i.suggest("par", 6).len(), 1);
        assert_eq!(i.suggest("lp", 6).len(), 1);
        assert!(i.suggest("ark", 6).is_empty());
    }

    #[test]
    fn excludes_me_and_noreply() {
        let mut i = Index::new("me@x.test");
        for e in ["Me@X.test", "no-reply@x.test", "noreply@x.test", "donotreply@x.test", "mailer-daemon@x.test"] {
            i.add_sent(&[p("", e)]);
            i.add_received(&[p("", e)]);
        }
        for q in ["me", "no", "do", "ma"] {
            assert!(i.suggest(q, 6).is_empty(), "{q}");
        }
    }

    #[test]
    fn dedups_case_insensitively_and_keeps_a_name() {
        let mut i = Index::new("me@x.test");
        i.add_received(&[p("", "Bo@x.test")]);
        i.add_received(&[p("Bo Diaz", "bo@x.test")]);
        let got = i.suggest("bo", 6);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].email.as_str(), got[0].name.as_str()), ("bo@x.test", "Bo Diaz"));
    }

    #[test]
    fn short_and_long_queries_return_nothing() {
        let mut i = Index::new("me@x.test");
        i.add_sent(&[p("", "a@x.test")]);
        assert!(i.suggest("a", 6).is_empty());
        assert!(i.suggest(&"a".repeat(255), 6).is_empty());
    }

    #[test]
    fn malformed_and_overlong_addresses_are_not_indexed() {
        let mut i = Index::new("me@x.test");
        for e in ["a@x.com;b@y.com", "y@evil.com>", "<z@x.com", "no at sign"] {
            i.add_received(&[p("", e)]);
        }
        let long = format!("{}@x.test", "a".repeat(250));
        i.add_received(&[p("", &long)]);
        i.add_received(&[p("", "good@x.test")]);
        assert_eq!(emails(i.suggest("a@", 6)), Vec::<String>::new());
        assert_eq!(emails(i.suggest("y@", 6)), Vec::<String>::new());
        assert_eq!(emails(i.suggest("aa", 6)), Vec::<String>::new());
        assert_eq!(emails(i.suggest("go", 6)), ["good@x.test"]);
    }

    #[test]
    fn limit_is_respected() {
        let mut i = Index::new("me@x.test");
        for n in 0..10 {
            i.add_sent(&[p("", &format!("pe{n}@x.test"))]);
        }
        assert_eq!(i.suggest("pe", 3).len(), 3);
    }
}
