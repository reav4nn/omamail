//! The watcher's INBOX unread counts, kept in one small private file so the
//! bar widget can show them without opening an IMAP connection. It holds
//! account addresses and counts, nothing from the mail itself.

use crate::accounts::{self, Accounts};
use crate::config;
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;

/// Account id -> (address, unread count). One watcher thread per account
/// updates it, and the file always lists every account seen so far.
static COUNTS: Mutex<BTreeMap<String, (String, u32)>> = Mutex::new(BTreeMap::new());

#[derive(Serialize)]
struct Entry<'a> {
    email: &'a str,
    unread: u32,
}

#[derive(Serialize)]
struct File<'a> {
    v: u8,
    total: u32,
    accounts: Vec<Entry<'a>>,
}

pub(crate) fn render(counts: &BTreeMap<String, (String, u32)>, known: &HashSet<String>) -> Vec<u8> {
    let mut accounts: Vec<Entry> = counts
        .iter()
        .filter(|(id, _)| known.contains(*id))
        .map(|(_, (email, unread))| Entry { email, unread: *unread })
        .collect();
    accounts.sort_by(|a, b| a.email.cmp(b.email));
    let total = accounts.iter().fold(0u32, |sum, a| sum.saturating_add(a.unread));
    serde_json::to_vec(&File { v: 1, total, accounts }).unwrap_or_default()
}

pub fn record(account_id: &str, email: &str, count: u32) {
    let Ok(mut counts) = COUNTS.lock() else { return };
    counts.insert(account_id.to_string(), (email.to_string(), count));
    // Removal takes this lock too: a watcher finishing a round must not bring
    // back the line of an account that was just forgotten.
    let Ok(_lock) = accounts::lock() else { return };
    let Ok(saved) = Accounts::load() else { return };
    let known: HashSet<String> = saved.accounts.iter().map(|e| e.id.clone()).collect();
    counts.retain(|id, _| known.contains(id));
    let bytes = render(&counts, &known);
    let _ = config::write_private(&config::state_dir().join("unread.json"), &bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_sorts_and_totals() {
        let mut m = BTreeMap::new();
        m.insert("id2".to_string(), ("b@example.test".to_string(), 2));
        m.insert("id1".to_string(), ("a@example.test".to_string(), 3));
        let known: HashSet<String> = ["id1", "id2"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            String::from_utf8(render(&m, &known)).unwrap(),
            r#"{"v":1,"total":5,"accounts":[{"email":"a@example.test","unread":3},{"email":"b@example.test","unread":2}]}"#
        );
    }

    #[test]
    fn render_drops_unknown_accounts() {
        let mut m = BTreeMap::new();
        m.insert("gone".to_string(), ("old@example.test".to_string(), 9));
        m.insert("id1".to_string(), ("a@example.test".to_string(), 1));
        let known: HashSet<String> = ["id1"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            String::from_utf8(render(&m, &known)).unwrap(),
            r#"{"v":1,"total":1,"accounts":[{"email":"a@example.test","unread":1}]}"#
        );
    }

    #[test]
    fn render_total_saturates() {
        let mut m = BTreeMap::new();
        m.insert("a".to_string(), ("a@x.test".to_string(), u32::MAX));
        m.insert("b".to_string(), ("b@x.test".to_string(), 5));
        let known: HashSet<String> = ["a", "b"].iter().map(|s| s.to_string()).collect();
        let v: serde_json::Value = serde_json::from_slice(&render(&m, &known)).unwrap();
        assert_eq!(v["total"], u32::MAX);
    }
}
