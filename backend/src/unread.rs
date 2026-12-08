//! The watcher's INBOX unread counts, kept in one small private file so the
//! bar widget can show them without opening an IMAP connection. It holds
//! account addresses and counts, nothing from the mail itself.

use crate::accounts::{self, Accounts};
use crate::config;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

/// Account id -> (address, unread count), plus the bytes last written so an
/// unchanged round does not touch the disk. One watcher thread per account
/// updates it, and the file always lists every account seen so far.
struct State {
    counts: BTreeMap<String, (String, u32)>,
    last: Option<Vec<u8>>,
}

static STATE: Mutex<State> = Mutex::new(State {
    counts: BTreeMap::new(),
    last: None,
});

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

/// Brings the file in line with `known`: lines of forgotten accounts go, and
/// the file itself goes when no account is left. Identical output is not
/// written again.
fn write_state(state: &mut State, known: &HashSet<String>, path: &Path) {
    state.counts.retain(|id, _| known.contains(id));
    if state.counts.is_empty() {
        state.last = None;
        let _ = std::fs::remove_file(path);
        return;
    }
    let bytes = render(&state.counts, known);
    if state.last.as_deref() == Some(&bytes) && path.exists() {
        return;
    }
    if config::write_private(path, &bytes).is_ok() {
        state.last = Some(bytes);
    } else {
        state.last = None;
    }
}

fn known_ids() -> Option<HashSet<String>> {
    let saved = Accounts::load().ok()?;
    Some(saved.accounts.iter().map(|e| e.id.clone()).collect())
}

pub fn record(account_id: &str, email: &str, count: u32) {
    let Ok(mut state) = STATE.lock() else { return };
    state
        .counts
        .insert(account_id.to_string(), (email.to_string(), count));
    // Removal takes this lock too: a watcher finishing a round must not bring
    // back the line of an account that was just forgotten.
    let Ok(_lock) = accounts::lock() else { return };
    let Some(known) = known_ids() else { return };
    write_state(&mut state, &known, &config::state_dir().join("unread.json"));
}

#[derive(Deserialize)]
struct StoredEntry {
    email: String,
    unread: u32,
}

#[derive(Deserialize)]
struct Stored {
    accounts: Vec<StoredEntry>,
}

/// Drops from the file every address that is not a saved account, and the
/// file itself when none is left.
fn prune_file(path: &Path, emails: &HashSet<String>) {
    let Ok(bytes) = std::fs::read(path) else { return };
    let Ok(stored) = serde_json::from_slice::<Stored>(&bytes) else {
        let _ = std::fs::remove_file(path);
        return;
    };
    let kept: Vec<StoredEntry> = stored
        .accounts
        .into_iter()
        .filter(|e| emails.contains(&e.email))
        .collect();
    if kept.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let total = kept.iter().fold(0u32, |sum, a| sum.saturating_add(a.unread));
    let accounts = kept.iter().map(|e| Entry { email: &e.email, unread: e.unread }).collect();
    let out = serde_json::to_vec(&File { v: 1, total, accounts }).unwrap_or_default();
    if out != bytes {
        let _ = config::write_private(path, &out);
    }
}

/// After an account is removed: the watcher runs in another process and a
/// stopped one will not write again, so drop the line from the file here.
pub fn refresh() {
    let Ok(_lock) = accounts::lock() else { return };
    let Ok(saved) = Accounts::load() else { return };
    let emails: HashSet<String> = saved.accounts.iter().map(|e| e.account.email.clone()).collect();
    prune_file(&config::state_dir().join("unread.json"), &emails);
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

    fn state(rows: &[(&str, &str, u32)]) -> State {
        State {
            counts: rows
                .iter()
                .map(|(id, e, n)| (id.to_string(), (e.to_string(), *n)))
                .collect(),
            last: None,
        }
    }

    fn ids(v: &[&str]) -> HashSet<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn removed_account_leaves_the_file_and_the_last_one_deletes_it() {
        let dir = crate::test_support::TempDir::new();
        let path = dir.path().join("unread.json");
        let mut st = state(&[("a", "a@example.test", 2), ("b", "b@example.test", 3)]);
        write_state(&mut st, &ids(&["a", "b"]), &path);
        assert!(std::fs::read_to_string(&path).unwrap().contains("b@example.test"));
        write_state(&mut st, &ids(&["a"]), &path);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("a@example.test") && !text.contains("b@example.test"));
        write_state(&mut st, &ids(&[]), &path);
        assert!(!path.exists());
        // the same account coming back must be written, not skipped as unchanged
        st.counts.insert("a".into(), ("a@example.test".into(), 2));
        write_state(&mut st, &ids(&["a"]), &path);
        assert!(path.exists());
    }

    #[test]
    fn prune_file_drops_removed_addresses_and_empties_out() {
        let dir = crate::test_support::TempDir::new();
        let path = dir.path().join("unread.json");
        let mut st = state(&[("a", "a@example.test", 2), ("b", "b@example.test", 3)]);
        write_state(&mut st, &ids(&["a", "b"]), &path);
        prune_file(&path, &ids(&["a@example.test"]));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("a@example.test") && !text.contains("b@example.test"));
        assert!(text.contains("\"total\":2"));
        prune_file(&path, &ids(&[]));
        assert!(!path.exists());
    }

    #[test]
    fn identical_output_is_not_written_twice() {
        let dir = crate::test_support::TempDir::new();
        let path = dir.path().join("unread.json");
        let mut st = state(&[("a", "a@example.test", 2)]);
        write_state(&mut st, &ids(&["a"]), &path);
        let first = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_state(&mut st, &ids(&["a"]), &path);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), first);
        st.counts.get_mut("a").unwrap().1 = 4;
        write_state(&mut st, &ids(&["a"]), &path);
        assert!(std::fs::read_to_string(&path).unwrap().contains("\"unread\":4"));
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
