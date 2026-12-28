//! Drafts: saving them in Gmail's Drafts folder, and holding the mail being
//! written while the window is closed.
//!
//! The window sends what the composer holds with `hold` as it changes. It is
//! kept in memory only, handed back by `status` when the window opens again,
//! and saved to Drafts when that takes a while or the backend ends, so a
//! closed window never costs a half-written mail.

use super::*;
use crate::mailbox::MailResult;
use crate::send::{BuiltDraft, DraftRef};
use crate::signin;

/// Chores, the backend's own requests to the worker.
const DISCARD_DRAFT: &str = "discard_draft";
const SAVE_HELD: &str = "save_held";

/// How long a closed window's mail waits before it goes to Drafts: long
/// enough to look something up and come back, short enough to be there when
/// the computer is switched off.
pub(super) const HOLD_WAIT: Duration = Duration::from_secs(15);
/// A leaving backend waits this long for a message being sent, and for a
/// draft being saved.
const SEND_WAIT: Duration = Duration::from_secs(60);
const SAVE_WAIT: Duration = Duration::from_secs(15);
/// More than a window can leave behind.
const HELD_MAX: usize = 8;

/// One mail being written. There is more than one when a message fails to
/// go out after its window closed and the next window is writing another.
pub(super) struct Held {
    /// The composer's fields as the window sent them, with `owner`, the
    /// account it is written in, and `composer`, which tells them apart.
    draft: Value,
    saved: Saved,
    /// Where Drafts has its text, saved without files that did not fit or
    /// could not be read. What `draft` replaces stays until all of it is in.
    pub(super) copy: Option<DraftRef>,
}

/// Whether Drafts has the mail as it is held.
#[derive(Clone, Copy, PartialEq)]
enum Saved {
    No,
    WithoutFiles,
    Yes,
}

impl Held {
    fn is(&self, composer: &Value) -> bool {
        self.draft["composer"] == *composer
    }
}

/// A `send` request as the window would have held it.
pub(super) fn held_form(req: &Value, owner: &str) -> Value {
    let mut draft = req.clone();
    if let Some(fields) = draft.as_object_mut() {
        for key in ["id", "cmd", "session", CLIENT] {
            fields.remove(key);
        }
        fields.insert("owner".into(), json!(owner));
    }
    draft
}

impl Inbox {
    /// The mail in this composer from now on. None once there is none, which
    /// returns what was held.
    pub(super) fn hold(&self, composer: &Value, draft: Option<Value>) -> Option<Held> {
        let mut held = lock(&self.held);
        let at = held.iter().position(|h| h.is(composer));
        match (at, draft.filter(Value::is_object)) {
            // Said again, not changed: a saved one stays saved.
            (Some(i), Some(draft)) if held[i].draft == draft => {}
            (Some(i), Some(draft)) => {
                held[i].draft = draft;
                held[i].saved = Saved::No;
            }
            (None, Some(draft)) => {
                if held.len() >= HELD_MAX {
                    held.remove(0);
                }
                held.push(Held { draft, saved: Saved::No, copy: None });
            }
            (Some(i), None) => return Some(held.remove(i)),
            (None, None) => {}
        }
        None
    }

    /// The window is done with the mail in this composer.
    pub(super) fn release(&self, composer: &Value) {
        if let Some(Held { draft, copy: Some(copy), .. }) = self.hold(composer, None) {
            self.discard(&draft["owner"], &copy);
        }
    }

    /// Moves a saved draft that is not needed any more to Trash.
    pub(super) fn discard(&self, owner: &Value, draft: &DraftRef) {
        self.chore(json!({"cmd": DISCARD_DRAFT, "owner": owner, "draft": draft}));
    }

    /// The newest mail held for this account, and whether Drafts has all of
    /// it as it is.
    pub(super) fn held(&self, owner: &str) -> Option<(Value, bool)> {
        lock(&self.held).iter().rev().find(|h| h.draft["owner"] == owner).map(|h| (h.draft.clone(), h.saved == Saved::Yes))
    }

    /// An account that is removed takes what was written in it along.
    pub(super) fn forget(&self, owner: &str) {
        lock(&self.held).retain(|h| h.draft["owner"] != owner);
    }

    pub(super) fn unsaved(&self) -> bool {
        lock(&self.held).iter().any(|h| h.saved == Saved::No)
    }

    pub(super) fn busy(&self) -> bool {
        self.chores.load(Ordering::Acquire) > 0
    }

    /// Gives the worker something to do that no window asked for.
    pub(super) fn chore(&self, mut job: Value) {
        job[CHORE] = json!(true);
        self.chores.fetch_add(1, Ordering::AcqRel);
        if self.try_send(job).is_err() {
            self.chores.fetch_sub(1, Ordering::AcqRel);
        }
    }

    pub(super) fn save_held(&self) {
        self.chore(json!({"cmd": SAVE_HELD}));
    }

    /// A mail that could not be sent, with the copy of its text in Drafts,
    /// if any. When its window is gone, the next one finds it with the
    /// reason, and it goes to Drafts.
    pub(super) fn put_back(&self, mut draft: Value, copy: Option<DraftRef>, error: &str, out: &Out) {
        let gone = !out.attached();
        if gone {
            draft["error"] = json!(error);
        }
        let composer = draft["composer"].clone();
        self.hold(&composer, Some(draft));
        if copy.is_some()
            && let Some(held) = lock(&self.held).iter_mut().find(|h| h.is(&composer))
        {
            held.copy = copy;
        }
        if gone {
            out.events().emit(&json!({"event": "unsent"}));
            self.save_held();
        }
    }

    /// Before the process ends: a message on its way out is finished, and a
    /// held one saved. A window still open goes on with the version it
    /// knows, so that one stays.
    pub(super) fn settle(&self, sending: &AtomicBool, out: &Out) {
        let wait = |most: Duration, busy: &dyn Fn() -> bool| {
            let deadline = Instant::now() + most;
            while busy() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait(SEND_WAIT, &|| sending.load(Ordering::Acquire));
        if self.unsaved() {
            self.chore(json!({"cmd": SAVE_HELD, "window_open": out.attached()}));
        }
        wait(SAVE_WAIT, &|| self.busy());
        // As big as the message was, and on the same line.
        wait(SEND_WAIT, &|| self.filing.load(Ordering::Acquire) > 0);
    }
}

/// A closed window's draft that is due to be saved, tried again later and
/// later while Gmail cannot be reached.
#[derive(Default)]
pub(super) struct Saving {
    tries: u32,
    next: Option<Instant>,
}

impl Saving {
    pub(super) fn reset(&mut self) {
        *self = Saving::default();
    }

    /// Whether to try now, `alone` after the window closed.
    pub(super) fn due(&mut self, alone: Duration, linger: Duration) -> bool {
        if alone < HOLD_WAIT.min(linger) || self.next.is_some_and(|t| Instant::now() < t) {
            return false;
        }
        self.next = Some(Instant::now() + Duration::from_secs(30 << self.tries.min(6)));
        self.tries += 1;
        true
    }
}

impl Server {
    /// The attachments a mail carries over from the one it came from.
    pub(super) fn forwarded(&mut self, out: &Outgoing, validity: u32) -> Result<Vec<(String, String, Vec<u8>)>, Failure> {
        if out.forward_uid == 0 {
            return Ok(vec![]);
        }
        let raw = self.raw(&out.forward_folder, out.forward_uid, false, validity)?;
        Ok(carried(&raw, out))
    }

    pub(super) fn save_draft(&mut self, req: &Value) -> Reply {
        let out: Outgoing = serde_json::from_value(req.clone()).map_err(|e| fail(format!("bad message: {e}")))?;
        let forwarded = self.forwarded(&out, optional_u32(req, "uidvalidity"))?;
        let count = forwarded.len();
        let s = self.session()?;
        let draft = send::build_draft(&s.account, &out, forwarded).map_err(fail)?;
        let saved = store(&mut s.mailbox, &draft, out.replaces.as_ref())?;
        // The window may close before it learns where its draft is now.
        if let Some(held) = lock(&self.inbox.held).iter_mut().find(|h| h.is(&req["composer"])) {
            let same = ["to", "cc", "bcc", "subject", "body", "files"].iter().all(|key| held.draft[key] == req[key]);
            held.saved = if same { Saved::Yes } else { Saved::No };
            held.draft = moved_on(&held.draft, &saved, count);
            if let Some(copy) = held.copy.take() {
                self.inbox.discard(&held.draft["owner"], &copy);
            }
        }
        Ok(json!(saved))
    }

    /// Whether a saved draft is still in Drafts: sent or changed elsewhere,
    /// it is not.
    pub(super) fn draft_there(&mut self, req: &Value) -> Reply {
        let draft: DraftRef = serde_json::from_value(req["draft"].clone()).map_err(|e| fail(format!("bad draft: {e}")))?;
        Ok(json!(self.session()?.mailbox.has_draft(&draft)?))
    }

    pub(super) fn do_chore(&mut self, req: &Value) {
        match cmd_of(req) {
            DISCARD_DRAFT => {
                if let Ok(old) = serde_json::from_value::<DraftRef>(req["draft"].clone()) {
                    // Left behind, it is only a second copy.
                    let _ = self.in_mailbox_of(&req["owner"], |mailbox, _| Ok(mailbox.discard_draft(&old)?));
                }
            }
            SAVE_HELD => {
                let unsaved: Vec<_> = lock(&self.inbox.held)
                    .iter()
                    .filter(|h| h.saved == Saved::No)
                    .map(|h| (h.draft.clone(), h.copy.clone()))
                    .collect();
                for (draft, copy) in unsaved {
                    let kept = self.keep(&draft, copy.as_ref(), req["window_open"] == true);
                    let mut held = lock(&self.inbox.held);
                    // Only a window that is open as the backend ends can have
                    // changed it meanwhile, and that window has the text.
                    let Some(i) = held.iter().position(|h| h.draft == draft) else { continue };
                    match kept {
                        Ok(Some(kept)) => held[i] = kept,
                        Ok(None) => {
                            held.remove(i);
                        }
                        Err(_) => {}
                    }
                }
            }
            _ => {}
        }
    }

    /// Saves a held mail to the Drafts of the account it is written in, and
    /// returns it as it is to be held from now on. None when that account
    /// is no longer here.
    fn keep(&mut self, draft: &Value, copy: Option<&DraftRef>, window_open: bool) -> Result<Option<Held>, Failure> {
        if cfg!(feature = "demo") {
            return Ok(Some(Held { draft: draft.clone(), saved: Saved::Yes, copy: None }));
        }
        let Ok(out) = serde_json::from_value::<Outgoing>(draft.clone()) else { return Ok(None) };
        self.in_mailbox_of(&draft["owner"], |mailbox, account| keep_in(mailbox, account, draft, &out, copy, window_open))
    }

    /// Does something in the mailbox of one of the accounts, the active one
    /// or not. None when that account is no longer here.
    fn in_mailbox_of<T>(
        &mut self,
        owner: &Value,
        act: impl FnOnce(&mut Mailbox, &Account) -> Result<T, Failure>,
    ) -> Result<Option<T>, Failure> {
        let Some(account) = self.accounts.by_id(owner.as_str().unwrap_or_default()).map(|e| e.account.clone()) else {
            return Ok(None);
        };
        if *owner == self.active_id() && self.session.is_some() {
            return act(&mut self.session()?.mailbox, &account).map(Some);
        }
        let password = signin::credential(&account)
            .map_err(fail)?
            .ok_or_else(|| fail("Nothing to sign in with in the keyring"))?;
        let mut mailbox = Mailbox::new(account.clone(), password);
        let done = act(&mut mailbox, &account);
        mailbox.close();
        done.map(Some)
    }
}

fn carried(raw: &[u8], out: &Outgoing) -> Vec<(String, String, Vec<u8>)> {
    let mut files = message::all_attachments(raw);
    files.truncate(out.forward_take.unwrap_or(usize::MAX));
    files
}

/// Saves the new version first, and removes the old one only once the new
/// one is known to be there.
fn store(mailbox: &mut Mailbox, draft: &BuiltDraft, replaces: Option<&DraftRef>) -> MailResult<DraftRef> {
    let saved = mailbox.save_draft(draft)?;
    if let Some(old) = replaces
        && saved.uid != 0
    {
        // Left behind, it is only a second copy.
        let _ = mailbox.discard_draft(old);
    }
    Ok(saved)
}

fn keep_in(
    mailbox: &mut Mailbox,
    account: &Account,
    draft: &Value,
    out: &Outgoing,
    copy: Option<&DraftRef>,
    window_open: bool,
) -> Result<Held, Failure> {
    let mut whole = true;
    let mut forwarded = vec![];
    if out.forward_uid > 0 {
        match mailbox.fetch_raw(&out.forward_folder, out.forward_uid, false, optional_u32(draft, "uidvalidity")) {
            Ok(raw) => forwarded = carried(&raw, out),
            // Its files are out of reach for good; the text is not.
            Err(MailError::Gone | MailError::Server(_)) => whole = false,
            Err(e) => return Err(e.into()),
        }
    }
    let count = forwarded.len();
    let (built, all) = send::build_draft_leniently(account, out, forwarded).map_err(fail)?;
    whole &= all;
    // The version before may be the only place the missing files are in.
    let saved = store(mailbox, &built, out.replaces.as_ref().filter(|_| whole && !window_open))?;
    let mut copy = copy.cloned();
    if saved.uid != 0
        && let Some(old) = copy.take()
    {
        let _ = mailbox.discard_draft(&old);
    }
    Ok(if whole {
        Held { draft: moved_on(draft, &saved, count), saved: Saved::Yes, copy }
    } else {
        let copy = if saved.uid != 0 { Some(saved) } else { copy };
        Held { draft: draft.clone(), saved: Saved::WithoutFiles, copy }
    })
}

/// The held mail after it was saved as `saved` with `count` files from
/// where it came from.
fn moved_on(draft: &Value, saved: &DraftRef, count: usize) -> Value {
    let mut draft = draft.clone();
    if saved.uid == 0 {
        return draft;
    }
    // The files came from the version just removed; the new one has them.
    let old = &draft["replaces"];
    if old.is_object() && old["uid"] == draft["forward_uid"] && old["folder"] == draft["forward_folder"] {
        draft["forward_folder"] = json!(saved.folder);
        draft["forward_uid"] = json!(saved.uid);
        draft["uidvalidity"] = json!(saved.uidvalidity);
        draft["forward_take"] = json!(count);
    }
    draft["replaces"] = json!(saved);
    draft
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inbox() -> (Inbox, mpsc::Receiver<Value>) {
        let (tx, rx) = mpsc::sync_channel(4);
        (Inbox::new(tx, Arc::default(), 4), rx)
    }

    #[test]
    fn a_draft_said_again_unchanged_stays_saved() {
        let (inbox, _rx) = inbox();
        let none = Value::Null;
        inbox.hold(&none, Some(json!({"owner": "a", "body": "x"})));
        assert!(inbox.unsaved());
        lock(&inbox.held)[0].saved = Saved::Yes;
        inbox.hold(&none, Some(json!({"owner": "a", "body": "x"})));
        assert!(!inbox.unsaved());
        inbox.hold(&none, Some(json!({"owner": "a", "body": "xy"})));
        assert!(inbox.unsaved());
        assert!(inbox.held("b").is_none());
        // Whatever is no draft is none.
        inbox.hold(&none, Some(Value::Null));
        assert!(inbox.held("a").is_none() && !inbox.unsaved());
    }

    #[test]
    fn each_composer_holds_its_own_mail() {
        let (inbox, _rx) = inbox();
        let draft = |composer: &str, body: &str| Some(json!({"owner": "a", "composer": composer, "body": body}));
        inbox.hold(&json!("1"), draft("1", "one"));
        inbox.hold(&json!("2"), draft("2", "two"));
        assert_eq!(inbox.held("a").unwrap().0["body"], "two");
        inbox.hold(&json!("2"), None);
        assert_eq!(inbox.held("a").unwrap().0["body"], "one");
        for n in 0..20 {
            inbox.hold(&json!(n), Some(json!({"owner": "a", "composer": n})));
        }
        assert_eq!(lock(&inbox.held).len(), HELD_MAX);
        inbox.forget("a");
        assert!(inbox.held("a").is_none());
    }

    #[test]
    fn a_save_waits_for_the_window_to_stay_closed_and_backs_off() {
        let mut saving = Saving::default();
        let day = Duration::from_secs(86_400);
        assert!(!saving.due(Duration::from_secs(5), day));
        assert!(saving.due(HOLD_WAIT, day));
        assert!(!saving.due(HOLD_WAIT, day), "not again at once");
        saving.reset();
        assert!(saving.due(Duration::ZERO, Duration::ZERO), "a backend that does not linger saves right away");
    }

    #[test]
    fn a_full_queue_does_not_leave_a_chore_counted() {
        let (tx, _rx) = mpsc::sync_channel(1);
        let inbox = Inbox::new(tx, Arc::default(), 1);
        inbox.save_held();
        assert!(inbox.busy());
        inbox.save_held();
        assert_eq!(inbox.chores.load(Ordering::Acquire), 1);
    }
}
