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
use crate::secret;

/// Chores, the backend's own requests to the worker.
pub(super) const DISCARD_DRAFT: &str = "discard_draft";
const SAVE_HELD: &str = "save_held";
const SAVE_APART: &str = "save_apart";

/// How long a closed window's mail waits before it goes to Drafts: long
/// enough to look something up and come back, short enough to be there when
/// the computer is switched off.
pub(super) const HOLD_WAIT: Duration = Duration::from_secs(15);
/// A leaving backend waits this long for a message being sent, and for a
/// draft being saved.
const SEND_WAIT: Duration = Duration::from_secs(60);
const SAVE_WAIT: Duration = Duration::from_secs(15);

pub(super) struct Held {
    /// The composer's fields as the window sent them, with `owner`, the
    /// account it is written in.
    draft: Value,
    saved: bool,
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
    /// The mail in the composer from now on; None once there is none.
    pub(super) fn hold(&self, draft: Option<Value>) {
        let mut held = lock(&self.held);
        match draft.filter(Value::is_object) {
            // Said again, not changed: a saved one stays saved.
            Some(draft) if held.as_ref().is_some_and(|h| h.draft == draft) => {}
            Some(draft) => *held = Some(Held { draft, saved: false }),
            None => *held = None,
        }
    }

    pub(super) fn held(&self, owner: &str) -> Option<Value> {
        lock(&self.held).as_ref().filter(|h| h.draft["owner"] == owner).map(|h| h.draft.clone())
    }

    pub(super) fn unsaved(&self) -> bool {
        lock(&self.held).as_ref().is_some_and(|h| !h.saved)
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

    /// A mail that could not be sent. Its composer may be gone by now: then
    /// the next window finds it with the reason, or it goes to Drafts if
    /// another mail is being written already.
    pub(super) fn put_back(&self, mut draft: Value, error: &str, out: &Out) {
        if !out.attached() {
            draft["error"] = json!(error);
        }
        if lock(&self.held).is_none() {
            self.hold(Some(draft));
            out.events().emit(&json!({"event": "unsent"}));
        } else {
            self.chore(json!({"cmd": SAVE_APART, "draft": draft}));
        }
    }

    /// Before the process ends: a message on its way out is finished, and a
    /// held one saved.
    pub(super) fn settle(&self, sending: &AtomicBool) {
        let wait = |most: Duration, busy: &dyn Fn() -> bool| {
            let deadline = Instant::now() + most;
            while busy() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        wait(SEND_WAIT, &|| sending.load(Ordering::Acquire));
        if self.unsaved() {
            self.save_held();
        }
        wait(SAVE_WAIT, &|| self.busy());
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
        let s = self.session()?;
        let draft = send::build_draft(&s.account, &out, forwarded).map_err(fail)?;
        Ok(json!(store(&mut s.mailbox, &draft, out.replaces.as_ref())?))
    }

    pub(super) fn do_chore(&mut self, req: &Value) {
        match cmd_of(req) {
            DISCARD_DRAFT => {
                if req["owner"] == self.active_id()
                    && let Ok(old) = serde_json::from_value::<DraftRef>(req["draft"].clone())
                    && let Ok(s) = self.session()
                {
                    let _ = s.mailbox.discard_draft(&old);
                }
            }
            SAVE_APART => {
                let _ = self.keep(&req["draft"]);
            }
            SAVE_HELD => {
                let Some(draft) = lock(&self.inbox.held).as_ref().filter(|h| !h.saved).map(|h| h.draft.clone()) else {
                    return;
                };
                let kept = self.keep(&draft);
                let mut held = lock(&self.inbox.held);
                // The window may have changed it meanwhile.
                if held.as_ref().is_some_and(|h| h.draft == draft) {
                    match kept {
                        Ok(Some(draft)) => *held = Some(Held { draft, saved: true }),
                        Ok(None) => *held = None,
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
    fn keep(&mut self, draft: &Value) -> Result<Option<Value>, Failure> {
        let Some(account) = self.accounts.by_id(draft["owner"].as_str().unwrap_or_default()).map(|e| e.account.clone())
        else {
            return Ok(None);
        };
        if cfg!(feature = "demo") {
            return Ok(Some(draft.clone()));
        }
        let Ok(out) = serde_json::from_value::<Outgoing>(draft.clone()) else { return Ok(None) };
        if draft["owner"] == self.active_id() && self.session.is_some() {
            let s = self.session()?;
            return Ok(Some(keep_in(&mut s.mailbox, &account, draft, &out)?));
        }
        let password = secret::lookup(&account.email)
            .map_err(fail)?
            .ok_or_else(|| fail("No app password"))?;
        let mut mailbox = Mailbox::new(account.clone(), password);
        let kept = keep_in(&mut mailbox, &account, draft, &out);
        mailbox.close();
        Ok(Some(kept?))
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

fn keep_in(mailbox: &mut Mailbox, account: &Account, draft: &Value, out: &Outgoing) -> Result<Value, Failure> {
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
    let built = send::build_draft_leniently(account, out, forwarded).map_err(fail)?;
    let saved = store(mailbox, &built, out.replaces.as_ref().filter(|_| whole))?;
    let mut kept = draft.clone();
    // The files came from the version just removed; the new one has them.
    if saved.uid != 0
        && out.replaces.as_ref().is_some_and(|r| r.uid == out.forward_uid && r.folder == out.forward_folder)
    {
        kept["forward_folder"] = json!(saved.folder);
        kept["forward_uid"] = json!(saved.uid);
        kept["uidvalidity"] = json!(saved.uidvalidity);
        kept["forward_take"] = json!(count);
    }
    if saved.uid != 0 {
        kept["replaces"] = json!(saved);
    }
    Ok(kept)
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
        inbox.hold(Some(json!({"owner": "a", "body": "x"})));
        assert!(inbox.unsaved());
        lock(&inbox.held).as_mut().unwrap().saved = true;
        inbox.hold(Some(json!({"owner": "a", "body": "x"})));
        assert!(!inbox.unsaved());
        inbox.hold(Some(json!({"owner": "a", "body": "xy"})));
        assert!(inbox.unsaved());
        assert!(inbox.held("b").is_none());
        // Whatever is no draft is none.
        inbox.hold(Some(Value::Null));
        assert!(inbox.held("a").is_none() && !inbox.unsaved());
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
