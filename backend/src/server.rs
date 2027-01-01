//! `omamail serve`: the backend the QML window talks to.
//!
//! Protocol: one JSON object per line on stdin/stdout.
//!   request  {"id": 1, "cmd": "status"} returns the session token
//!   request  {"id": 2, "cmd": "list", "session": "...", "folder": "INBOX", "before_uid": 0}
//!   reply    {"id": 1, "ok": true, "data": ...} | {"id": 1, "ok": false, "code": "auth", "error": "..."}
//!   event    {"event": "changed", "folder": "INBOX", "session": token}
//! Requests run one at a time on a worker thread that owns the IMAP
//! connection; a second connection sits in IDLE on INBOX to push changes.
//! Rendering and sending run separately. The window's `hold` requests
//! are answered as they are read (see drafts.rs).

mod account_commands;
mod drafts;
mod linger;
#[cfg(feature = "demo")]
mod demo_commands;

use crate::accounts::{self, Accounts};
use crate::config::Account;
use crate::liveness;
use crate::mailbox::{MailError, Mailbox};
use crate::message;
use crate::send::{self, Outgoing};
use crate::settings::Settings;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// The newest page, and the on-disk cache, are the same window: the list
/// paints from disk and this reply updates those rows in place.
const PAGE_SIZE: u32 = crate::listcache::LIMIT as u32;
const IDLE_TIMEOUT: Duration = Duration::from_secs(9 * 60);
const RAW_CACHE: usize = 6;
/// Bytes all cached bodies may take together. A body larger than half of
/// this is shown but not kept.
const RAW_CACHE_BYTES: usize = 24 * 1024 * 1024;
/// Bodies read ahead per request: the next and the previous message.
const PREFETCH_MAX: usize = 2;
/// Mail larger than this (big attachments) is not read ahead: it would
/// hold the one connection while the user waits for something else.
const PREFETCH_BYTES: u32 = 1024 * 1024;
const PREFETCH_TIMEOUT: Duration = Duration::from_secs(4);
/// Accounts just left whose connection stays open, and for how long: going
/// back and forth between accounts then needs no new login.
const PARKED_MAX: usize = 3;
const PARKED_FOR: Duration = Duration::from_secs(5 * 60);
/// Limit the number of bodies being parsed in parallel. Downloading images
/// is mostly waiting on other servers, so it has its own cap and doesn't
/// block plain message opens.
const MAX_RENDER_JOBS: usize = 4;
const MAX_IMAGE_RENDER_JOBS: usize = 8;
/// Local request line and backlog caps between the window and the worker.
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_PENDING: usize = 64;
/// Shown in the window's About card.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where replies and events go: stdout, or the window attached to the
/// lingering backend (see linger.rs). Each window is a new client; a reply
/// is written only while the client that asked is still the one attached,
/// so a reply meant for a closed window never reaches the next one.
struct Sink {
    writer: Option<Box<dyn Write + Send>>,
    client: u64,
}

#[derive(Clone)]
struct Out {
    sink: Arc<Mutex<Sink>>,
    /// None: events, for whichever window is attached.
    client: Option<u64>,
}

impl Out {
    fn new(writer: Option<Box<dyn Write + Send>>) -> Self {
        Out { sink: Arc::new(Mutex::new(Sink { writer, client: 0 })), client: None }
    }

    fn emit(&self, value: &Value) {
        let Ok(mut sink) = self.sink.lock() else { return };
        if self.client.is_some_and(|c| c != sink.client) {
            return;
        }
        if let Some(w) = sink.writer.as_mut()
            && writeln!(w, "{value}").and_then(|_| w.flush()).is_err()
        {
            sink.writer = None;
        }
    }

    fn for_client(&self, client: u64) -> Out {
        Out { sink: Arc::clone(&self.sink), client: Some(client) }
    }

    fn events(&self) -> Out {
        Out { sink: Arc::clone(&self.sink), client: None }
    }

    /// Whether the window this answers is still there.
    fn attached(&self) -> bool {
        self.sink.lock().is_ok_and(|s| s.writer.is_some() && self.client.is_none_or(|c| c == s.client))
    }

    fn attach(&self, client: u64, writer: Box<dyn Write + Send>) {
        if let Ok(mut sink) = self.sink.lock() {
            sink.client = client;
            sink.writer = Some(writer);
        }
    }

    fn detach(&self, client: u64) {
        if let Ok(mut sink) = self.sink.lock()
            && sink.client == client
        {
            sink.writer = None;
        }
    }
}

/// The window a request came from (see `Out`); stdio has only one.
fn client_of(req: &Value) -> u64 {
    req.get(CLIENT).and_then(Value::as_u64).unwrap_or(0)
}

/// Set on each request by the backend itself, never taken from the window.
const CLIENT: &str = "_client";
/// Marks the backend's own requests, likewise.
const CHORE: &str = "_chore";

struct Failure {
    code: &'static str,
    message: String,
}

impl From<MailError> for Failure {
    fn from(e: MailError) -> Self {
        let code = if matches!(e, MailError::Auth(_)) {
            "auth"
        } else {
            "error"
        };
        Failure {
            code,
            message: e.to_string(),
        }
    }
}

fn fail(message: impl Into<String>) -> Failure {
    Failure {
        code: "error",
        message: message.into(),
    }
}

fn fail_io(e: std::io::Error) -> Failure { fail(format!("Could not access account settings or state: {e}")) }

type Reply = Result<Value, Failure>;

fn str_arg<'a>(req: &'a Value, key: &str) -> Result<&'a str, Failure> {
    req.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| fail(format!("missing {key}")))
}

/// The generation the body was actually read under, so later flag, move,
/// and forward requests can be refused after the mailbox is rebuilt.
fn stamp_validity(mut view: Value, validity: u32) -> Value {
    if let Some(obj) = view.as_object_mut() {
        obj.insert("uidvalidity".to_string(), json!(validity));
    }
    view
}

/// Absent or unparsable means "the client has not learned UIDVALIDITY".
fn optional_u32(req: &Value, key: &str) -> u32 {
    req.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0)
}

fn u32_arg(req: &Value, key: &str) -> Result<u32, Failure> {
    req.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| fail(format!("missing {key}")))
}

fn uids_arg(req: &Value) -> Result<Vec<u32>, Failure> {
    let list = req
        .get("uids")
        .and_then(Value::as_array)
        .ok_or_else(|| fail("missing uids"))?;
    list.iter()
        .map(|v| {
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| fail("bad uid"))
        })
        .collect()
}

struct Session {
    account: Account,
    password: String,
    mailbox: Mailbox,
    idle_stop: Arc<liveness::SocketCancel>,
}

/// The connection of an account that was left a moment ago. No IDLE runs on
/// it, and nothing of it reaches the window.
struct Parked {
    id: String,
    account: Account,
    password: String,
    mailbox: Mailbox,
    until: Instant,
}

struct Render {
    owner: String,
    images: bool,
    job: std::thread::JoinHandle<()>,
}

struct Server {
    out: Out,
    session: Option<Session>,
    parked: Vec<Parked>,
    accounts: Accounts,
    boot: String,
    epoch: u64,
    sending: Arc<AtomicBool>,
    renders: Vec<Render>,
    credential_error: String,
    /// Body cache keyed by folder, UID, and the UIDVALIDITY it was fetched
    /// under. A rebuilt mailbox reuses UIDs, so a hit under another
    /// generation would show the wrong message.
    raw_cache: RawCache,
    /// Requests sent to the worker and not yet taken off the channel.
    pending: Arc<AtomicUsize>,
    /// A body served from `raw_cache` that still has to be marked read. The
    /// mark goes out once rendering is underway, so it never delays the view.
    deferred_seen: Option<(String, u32, u32)>,
    /// The last move, which `undo` can put back. Only the last one: the
    /// window offers it for a few seconds, like Gmail.
    undo: Option<Undo>,
    undo_seq: u64,
    /// Address suggestions for the composer, built on first use for the
    /// account of `epoch`. Memory only; shared with the send thread, which
    /// adds the recipients of a message once it went out.
    contacts: Arc<Mutex<Option<(u64, crate::contacts::Index)>>>,
    /// The way back into the worker, for work that is not the window's.
    inbox: Inbox,
    visiting: Option<Arc<account_commands::Visiting>>,
}

/// Messages moved into `folder` as `uids`, and where they came from.
struct Undo {
    id: u64,
    folder: String,
    uids: Vec<u32>,
    uidvalidity: u32,
    back_to: String,
    /// Put back with COPY, not MOVE (see `move_messages`).
    copy: bool,
}

impl Server {
    /// mailbox: one that is signed in already, if there is.
    fn start_session(&mut self, account: Account, password: String, mailbox: Option<Mailbox>) {
        let idle_stop = Arc::new(liveness::SocketCancel::default());
        spawn_idle(
            account.clone(),
            password.clone(),
            self.out.events(),
            Arc::clone(&idle_stop),
            self.token(),
        );
        self.session = Some(Session {
            mailbox: mailbox.unwrap_or_else(|| Mailbox::new(account.clone(), password.clone())),
            account,
            password,
            idle_stop,
        });
    }

    fn end_session(&mut self) {
        if let Some(mut s) = self.session.take() {
            s.idle_stop.stop();
            s.mailbox.close();
        }
        self.forget_mail();
    }

    /// Ends the session of account `id` but keeps its connection for a while.
    fn park_session(&mut self, id: String) {
        if let Some(s) = self.session.take() {
            s.idle_stop.stop();
            if s.mailbox.is_connected() {
                self.unpark(|p| p.id == id);
                if self.parked.len() >= PARKED_MAX {
                    hang_up(self.parked.remove(0).mailbox);
                }
                let Session { account, password, mailbox, .. } = s;
                self.parked.push(Parked { id, account, password, mailbox, until: Instant::now() + PARKED_FOR });
            }
        }
        self.forget_mail();
    }

    fn unpark(&mut self, which: impl Fn(&Parked) -> bool) {
        for p in self.parked.extract_if(.., |p| which(p)) {
            hang_up(p.mailbox);
        }
    }

    fn forget_mail(&mut self) {
        self.raw_cache.clear();
        self.deferred_seen = None;
        self.undo = None;
        *lock(&self.contacts) = None;
    }

    fn session(&mut self) -> Result<&mut Session, Failure> {
        self.session.as_mut().ok_or(Failure {
            code: "not_configured",
            message: "Sign in first".into(),
        })
    }

    /// The generation a body from `raw` belongs to. A nonzero `expected` was
    /// checked there (by the cache key or against the SELECT); otherwise
    /// `raw` just selected `folder`. The last SELECT alone may be another
    /// folder's, or stale after a dropped connection.
    fn generation(&mut self, folder: &str, expected: u32) -> u32 {
        if expected != 0 {
            return expected;
        }
        self.session()
            .ok()
            .and_then(|s| s.mailbox.validity_if_selected(folder))
            .unwrap_or(0)
    }

    fn raw(
        &mut self,
        folder: &str,
        uid: u32,
        mark_seen: bool,
        expected_validity: u32,
    ) -> Result<Vec<u8>, Failure> {
        // Unknown generation must not alias a real one, and must not be stored.
        if expected_validity != 0 {
            let key = (folder.to_string(), uid, expected_validity);
            if let Some(index) = self.raw_cache.iter().position(|(k, _)| *k == key) {
                let current = self.session()?.mailbox.validity_if_selected(folder);
                if current.is_none() || current == Some(expected_validity) {
                    let raw = self.raw_cache[index].1.clone();
                    // The UI asks for this when its row is unread or only
                    // saved. The body is in memory, so a failed mark (offline)
                    // must not fail the open; the next list shows the flag.
                    // The worker can send it while the view renders.
                    if mark_seen {
                        self.deferred_seen = Some((folder.to_string(), uid, expected_validity));
                    }
                    return Ok(raw);
                }
                // A different number for this folder means the body is from
                // before a rebuild.
                self.raw_cache.remove(index);
            }
        }
        let raw = self
            .session()?
            .mailbox
            .fetch_raw(folder, uid, mark_seen, expected_validity)?;
        let validity = self.generation(folder, expected_validity);
        if validity != 0 {
            let key = (folder.to_string(), uid, validity);
            if let Some(index) = self.raw_cache.iter().position(|(k, _)| *k == key) {
                self.raw_cache.remove(index);
            }
            remember(&mut self.raw_cache, key, &raw);
        }
        Ok(raw)
    }

    fn flush_deferred(&mut self) {
        let Some((folder, uid, validity)) = self.deferred_seen.take() else {
            return;
        };
        if let Ok(s) = self.session() {
            let _ = s.mailbox.set_flag(&folder, &[uid], "seen", true, validity);
        }
    }

    /// A request has arrived that the worker has not picked up yet.
    fn waiting(&self) -> bool {
        self.pending.load(Ordering::Acquire) > 0
    }

    fn is_cached(&self, folder: &str, uid: u32, validity: u32) -> bool {
        self.raw_cache
            .iter()
            .any(|((f, u, v), _)| f == folder && *u == uid && *v == validity)
    }

    /// Reads the bodies the reader is likely to open next into `raw_cache`,
    /// without marking them read. Replies with the UIDs now in memory; a
    /// failure here is not worth a message, the open will report it.
    fn prefetch(&mut self, req: &Value) -> Reply {
        let folder = str_arg(req, "folder")?.to_string();
        let validity = optional_u32(req, "uidvalidity");
        // Only a known generation is cached (see `raw`).
        if validity == 0 {
            return Ok(json!([]));
        }
        let mut warm = Vec::new();
        let mut cold = Vec::new();
        for uid in uids_arg(req)?.into_iter().take(PREFETCH_MAX) {
            if self.is_cached(&folder, uid, validity) {
                warm.push(uid);
            } else if !cold.contains(&uid) {
                cold.push(uid);
            }
        }
        if cold.is_empty() || self.waiting() || !self.session()?.mailbox.is_connected() {
            return Ok(json!(warm));
        }
        let deadline = Instant::now() + PREFETCH_TIMEOUT;
        // Only sizes missing from the list need a separate fetch.
        let sizes = match self.session()?.mailbox.sizes_within(&folder, &cold, validity, deadline) {
            Ok(sizes) => sizes,
            Err(_) => return Ok(json!(warm)),
        };
        for uid in cold {
            // Whatever the window asks next goes first.
            if self.waiting() || Instant::now() >= deadline {
                break;
            }
            if !sizes.get(&uid).is_some_and(|&size| size <= PREFETCH_BYTES) {
                continue;
            }
            match self
                .session()?
                .mailbox
                .fetch_raw_bounded(&folder, uid, validity, PREFETCH_BYTES, deadline)
            {
                Ok(Some(raw)) => {
                    let key = (folder.clone(), uid, validity);
                    if let Some(index) = self.raw_cache.iter().position(|(k, _)| *k == key) {
                        self.raw_cache.remove(index);
                    }
                    remember(&mut self.raw_cache, key, &raw);
                    if self.is_cached(&folder, uid, validity) {
                        warm.push(uid);
                    }
                }
                Ok(None) => {}
                Err(_) => break,
            }
        }
        Ok(json!(warm))
    }

    /// Tells the window the next request has to sign in first, so it can
    /// say "Connecting" instead of a bare wait.
    fn announce_connect(&mut self, req: &Value) {
        let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or_default();
        if !matches!(cmd, "list" | "search" | "folders" | "open") || cfg!(feature = "demo") {
            return;
        }
        if req["session"].as_str() != Some(&self.token()) {
            return;
        }
        let Some(s) = self.session.as_ref() else { return };
        if !s.mailbox.is_connected() {
            self.out.emit(&json!({"event": "stage", "stage": "connecting", "session": self.token()}));
        }
    }

    /// None when another thread answers the request.
    fn handle(&mut self, req: &Value) -> Option<Reply> {
        let cmd = req.get("cmd").and_then(Value::as_str).unwrap_or_default();
        if cmd == "status" {
            // A new window knows nothing of the sign-in in the browser.
            self.stop_browsing();
            return Some(Ok(self.status()));
        }
        if req["session"].as_str() != Some(&self.token()) {
            return Some(Err(fail("This account session has ended")));
        }
        if matches!(cmd, "login" | "select" | "remove" | "send") && self.sending.load(Ordering::Acquire) {
            return Some(Err(fail("Wait for the current message to finish sending")));
        }
        if cfg!(feature = "demo") {
            #[cfg(feature = "demo")]
            return Some(self.demo(req, cmd));
        }
        if cmd == "send" {
            return self.send(req);
        }
        if cmd == "open" {
            return self.open(req).err().map(Err);
        }
        Some(self.dispatch(cmd, req))
    }

    fn dispatch(&mut self, cmd: &str, req: &Value) -> Reply {
        match cmd {
            "login" | "select" | "remove" => self.change_account(cmd, req),
            "browse" => self.browse(req),
            "stop_browsing" => {
                self.stop_browsing();
                Ok(Value::Null)
            }
            "online_accounts" => self.online_accounts(),
            "open_online_accounts" => crate::signin::online::open().map(|()| Value::Null).map_err(fail),
            "contacts" => self.contacts(req),
            "folders" => self
                .session()
                .and_then(|s| Ok(json!(s.mailbox.folders(true)?))),
            "unread" => {
                let folder = str_arg(req, "folder")?.to_string();
                self.session()
                    .and_then(|s| Ok(json!(s.mailbox.unread(&folder)?)))
            }
            "list" => {
                let folder = str_arg(req, "folder")?.to_string();
                let before = u32_arg(req, "before_uid").unwrap_or(0);
                // The newest page grows from the saved headers: only new mail
                // is fetched whole, the rest is one flags fetch.
                let saved = if before == 0 {
                    let email = self.session()?.account.email.clone();
                    Some(crate::listcache::load(self.active_id(), &email, &folder))
                } else {
                    None
                };
                let page = self.session().and_then(|s| {
                    if let Some(saved) = &saved
                        && let Some(page) = s.mailbox.page_since(&folder, saved, PAGE_SIZE)?
                    {
                        return Ok(page);
                    }
                    Ok(s.mailbox.page(&folder, before, PAGE_SIZE)?)
                })?;
                // Older pages ("load more") stay out of the cache: storing
                // them would replace the newest headers the window opens on.
                if before == 0 {
                    let email = self.session()?.account.email.clone();
                    crate::listcache::store(self.active_id(), &email, &folder, &page);
                }
                Ok(json!(page))
            }
            "cached" => {
                let folder = str_arg(req, "folder")?.to_string();
                let email = self.session()?.account.email.clone();
                Ok(json!(crate::listcache::load(self.active_id(), &email, &folder)))
            }
            "search" => {
                let folder = str_arg(req, "folder")?.to_string();
                let query = str_arg(req, "query")?.to_string();
                self.session()
                    .and_then(|s| Ok(json!(s.mailbox.search(&folder, &query, 100)?)))
            }
            "prefetch" => self.prefetch(req),
            "flag" => {
                let folder = str_arg(req, "folder")?.to_string();
                let flag = str_arg(req, "flag")?.to_string();
                let on = req.get("on").and_then(Value::as_bool).unwrap_or(true);
                let uids = uids_arg(req)?;
                let validity = optional_u32(req, "uidvalidity");
                self.session().and_then(|s| {
                    s.mailbox.set_flag(&folder, &uids, &flag, on, validity)?;
                    Ok(Value::Null)
                })
            }
            "move" => self.move_messages(req),
            "undo" => self.undo_move(req),
            "thread" => self.conversation(req),
            "save_draft" => self.save_draft(req),
            "draft_there" => self.draft_there(req),
            "attachment" => self.save_attachment(req),
            "draft" => {
                let folder = str_arg(req, "folder")?.to_string();
                let uid = u32_arg(req, "uid")?;
                let mode = str_arg(req, "mode")?.to_string();
                let validity = optional_u32(req, "uidvalidity");
                let me = self.session()?.account.email.clone();
                let raw = self.raw(&folder, uid, false, validity)?;
                message::draft(&raw, &mode, &me)
                    .map(|d| json!(d))
                    .ok_or_else(|| fail("Could not read the message"))
            }
            "settings" => Ok(json!(Settings::load())),
            "set_setting" => {
                let key = str_arg(req, "key")?;
                let mut settings = Settings::load();
                settings
                    .apply(key, req.get("value").unwrap_or(&Value::Null))
                    .map_err(fail)?;
                settings
                    .save()
                    .map_err(|e| fail(format!("Could not save the settings: {e}")))?;
                Ok(json!(settings))
            }
            other => Err(fail(format!("unknown command {other}"))),
        }
    }

    /// The rest of a message's conversation, for the list over the reader.
    fn conversation(&mut self, req: &Value) -> Reply {
        let folder = str_arg(req, "folder")?.to_string();
        let uid = u32_arg(req, "uid")?;
        let validity = optional_u32(req, "uidvalidity");
        // Whatever the window asks next goes first, and it asks again.
        if self.waiting() || !self.session()?.mailbox.is_connected() {
            return Ok(no_conversation());
        }
        let found = self.session()?.mailbox.conversation(&folder, uid, validity, CONVERSATION_MAX)?;
        Ok(found.map_or_else(no_conversation, |c| json!(c)))
    }

    /// Moves messages to a system folder (`to`, a role) or to one of the
    /// user's own labels or the inbox (`path`).
    fn move_messages(&mut self, req: &Value) -> Reply {
        let folder = str_arg(req, "folder")?.to_string();
        let uids = uids_arg(req)?;
        let to_label = req.get("path").and_then(Value::as_str).is_some();
        let mut made = false;
        let s = self.session()?;
        let dest = if let Some(path) = req.get("path").and_then(Value::as_str) {
            s.mailbox
                .label(path)?
                .ok_or_else(|| fail("Mail cannot be moved to that folder"))?
        } else {
            // Archived mail is in All Mail only where that holds everything.
            let role = match str_arg(req, "to")? {
                "all" if !s.mailbox.is_gmail()? => "archive",
                role => role,
            };
            made = s.mailbox.folder_by_role(role)?.is_none();
            s.mailbox
                .folder_for(role)?
                .ok_or_else(|| fail(format!("This account has no {role} folder")))?
        };
        if dest == folder {
            return Err(fail("The message is already there"));
        }
        // These hold mail by what it is, not by where it was put: moving it
        // out would delete it, or take its star. It gets the label and stays.
        if to_label && s.mailbox.keeps_its_mail(&folder)? {
            s.mailbox.copy_to(&folder, &uids, &dest, optional_u32(req, "uidvalidity"))?;
            return Ok(json!({"undo": null, "copied": true}));
        }
        let validity = optional_u32(req, "uidvalidity");
        let moved = s.mailbox.move_to(&folder, &uids, &dest, validity)?;
        let copy = !to_label && s.mailbox.folder_by_role("all")?.as_ref() == Some(&dest);
        self.raw_cache
            .retain(|((f, u, _), _)| !(f == &folder && uids.contains(u)));
        self.undo = moved.map(|m| {
            self.undo_seq += 1;
            Undo {
                id: self.undo_seq,
                folder: dest,
                uids: m.uids,
                uidvalidity: m.uidvalidity,
                back_to: folder,
                // All Mail holds every message, so moving one out of it would
                // delete it (Gmail trashes or expunges it, per account
                // setting). Copying it back re-adds the label it lost.
                copy,
            }
        });
        Ok(json!({"undo": self.undo.as_ref().map(|u| u.id), "copied": false, "made": made}))
    }

    /// Puts the last move back, if `undo` still names it. Kept for another
    /// try when the server could not be reached.
    fn undo_move(&mut self, req: &Value) -> Reply {
        let id = req
            .get("undo")
            .and_then(Value::as_u64)
            .ok_or_else(|| fail("missing undo"))?;
        let undo = match self.undo.take() {
            Some(u) if u.id == id => u,
            other => {
                self.undo = other;
                return Err(fail("Nothing to undo"));
            }
        };
        let mailbox = &mut self.session()?.mailbox;
        let result = if undo.copy {
            mailbox.copy_to(&undo.folder, &undo.uids, &undo.back_to, undo.uidvalidity)
        } else {
            mailbox.move_to(&undo.folder, &undo.uids, &undo.back_to, undo.uidvalidity)
        };
        let restored = match result {
            Ok(restored) => restored,
            Err(e) => {
                // A retry is harmless even if this one got through: UIDs no
                // longer in `folder` are skipped, and a second COPY adds a
                // label the message already has.
                if matches!(e, MailError::Offline(_) | MailError::Network(_)) {
                    self.undo = Some(undo);
                    // Tells the window this same id can be sent again.
                    return Err(Failure {
                        code: "retry",
                        message: e.to_string(),
                    });
                }
                return Err(e.into());
            }
        };
        self.raw_cache
            .retain(|((f, u, _), _)| !(f == &undo.folder && undo.uids.contains(u)));
        // Its UID back in `back_to`, so the window can select it again, and
        // the generation that UID belongs to.
        let (uid, uidvalidity) = match restored {
            Some(m) if m.uids.len() == 1 => (Some(m.uids[0]), m.uidvalidity),
            _ => (None, 0),
        };
        Ok(json!({
            "folder": undo.back_to,
            "from": undo.folder,
            "moved": undo.uids,
            "copied": undo.copy,
            "uid": uid,
            "uidvalidity": uidvalidity,
        }))
    }

    fn save_attachment(&mut self, req: &Value) -> Reply {
        let folder = str_arg(req, "folder")?.to_string();
        let uid = u32_arg(req, "uid")?;
        let index = u32_arg(req, "index")? as usize;
        let open = req.get("open").and_then(Value::as_bool).unwrap_or(false);
        let raw = self.raw(&folder, uid, false, optional_u32(req, "uidvalidity"))?;
        let (name, bytes) =
            message::attachment(&raw, index).ok_or_else(|| fail("Attachment not found"))?;
        let path = write_unique(&Settings::load().download_dir(), &name, &bytes)
            .map_err(|e| fail(format!("Could not save {name}: {e}")))?;
        let opened = open && safe_to_open(&path) && content_is_viewable(&path);
        if opened {
            let _ = Command::new("xdg-open")
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
        Ok(json!({"path": path, "opened": opened}))
    }

    /// Keep the IMAP connection on this worker. Once the bytes are here,
    /// parsing MIME, cleaning HTML and loading images can run independently.
    fn open(&mut self, req: &Value) -> Result<(), Failure> {
        let folder = str_arg(req, "folder")?;
        let uid = u32_arg(req, "uid")?;
        let images = req.get("images").and_then(Value::as_bool).unwrap_or(false);
        let mark = !images && req.get("mark").and_then(Value::as_bool).unwrap_or(true);
        let validity = optional_u32(req, "uidvalidity");
        let raw = self.raw(folder, uid, mark, validity)?;
        let observed = self.generation(folder, validity);
        let owner = self.active_id().to_owned();
        let account = owner.clone();
        let out = self.out.clone();
        let id = req["id"].clone();
        let job = std::thread::Builder::new()
            .spawn(move || {
                let view = message::render_for(&raw, uid, images, Some(&account));
                let data = stamp_validity(json!(view), observed);
                out.emit(&json!({"id": id, "ok": true, "data": data}));
            })
            .map_err(|e| fail(format!("Could not start the message reader: {e}")))?;
        self.renders.push(Render { owner, images, job });
        Ok(())
    }

    /// Up to six addresses for what the composer has typed. The index is
    /// built from recent Sent recipients and the saved senders the first time
    /// it is asked for, and again after the account changes.
    fn contacts(&mut self, req: &Value) -> Reply {
        let query = req.get("query").and_then(Value::as_str).unwrap_or_default();
        let epoch = self.epoch;
        if !matches!(&*lock(&self.contacts), Some((e, _)) if *e == epoch) {
            let email = self.session()?.account.email.clone();
            let mut index = crate::contacts::Index::new(&email);
            let sent = self.session()?.mailbox.folder_by_role("sent").ok().flatten();
            if let Some(sent) = sent
                && let Ok(people) = self.session()?.mailbox.recent_recipients(&sent, CONTACT_SCAN)
            {
                index.add_sent(&people);
            }
            // Spam and Trash senders are not people to write to.
            let mut skip = vec![];
            for role in ["junk", "trash"] {
                if let Ok(Some(path)) = self.session()?.mailbox.folder_by_role(role) {
                    skip.push(path);
                }
            }
            index.add_received(&crate::listcache::senders(self.active_id(), &email, &skip));
            *lock(&self.contacts) = Some((epoch, index));
        }
        let found = lock(&self.contacts)
            .as_ref()
            .map(|(_, i)| i.suggest(query, 6))
            .unwrap_or_default();
        Ok(json!(found))
    }

    /// Sending runs on its own thread so the window stays usable meanwhile;
    /// it answers the request itself and returns None here.
    fn send(&mut self, req: &Value) -> Option<Reply> {
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let outgoing: Outgoing = match serde_json::from_value(req.clone()) {
            Ok(o) => o,
            Err(e) => return Some(Err(fail(format!("bad message: {e}")))),
        };
        let out = self.out.clone();
        let draft = held_form(req, self.active_id());
        let ready = self
            .forwarded(&outgoing, optional_u32(req, "uidvalidity"))
            .and_then(|files| self.session().map(|s| (files, s.account.clone(), s.password.clone())));
        let (forwarded, account, password) = match ready {
            Ok(ready) => ready,
            Err(e) => {
                self.inbox.put_back(draft, None, &e.message, &out);
                return Some(Err(e));
            }
        };
        let sending = self.sending.clone();
        let contacts = Arc::clone(&self.contacts);
        let epoch = self.epoch;
        // On its way out it is no draft any more; if it does not get out, it
        // is one again.
        let inbox = self.inbox.clone();
        let copy = inbox.hold(&draft["composer"], None).and_then(|h| h.copy);
        sending.store(true, Ordering::Release);
        std::thread::spawn(move || {
            let mut to_keep = None;
            let reply = match send::send(&account, &password, &outgoing, forwarded) {
                Ok(sent) => {
                    if account.service() != "Gmail" {
                        // Counted before the message stops counting as being
                        // sent, so a leaving backend waits for both.
                        to_keep = Some((sent, Counted::new(&inbox.filing)));
                    }
                    remember_recipients(&contacts, epoch, &outgoing);
                    for old in outgoing.replaces.iter().chain(&copy) {
                        inbox.discard(&draft["owner"], old);
                    }
                    json!({"id": id, "ok": true, "data": null})
                }
                Err(e) => {
                    inbox.put_back(draft, copy, &e, &out);
                    json!({"id": id, "ok": false, "code": "error", "error": e})
                }
            };
            sending.store(false, Ordering::Release);
            out.emit(&reply);
            if let Some((sent, _filing)) = to_keep {
                let email = account.email.clone();
                let mut mailbox = Mailbox::new(account, password);
                if let Err(e) = mailbox.keep_sent(&sent) {
                    // Any window will do.
                    let out = out.events();
                    if out.attached() {
                        out.emit(&json!({"event": "unfiled", "error": e.to_string()}));
                    } else {
                        crate::watch::notify_unfiled(&email, &e.to_string());
                    }
                }
                mailbox.close();
            }
        });
        None
    }
}

/// Messages listed of one conversation.
const CONVERSATION_MAX: usize = 50;

fn no_conversation() -> Value {
    json!({"messages": []})
}

/// Recipients scanned in the Sent folder when the suggestions are built.
const CONTACT_SCAN: u32 = 500;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Adds who a sent message went to, when the suggestions already exist for
/// the account it was sent from.
fn remember_recipients(
    contacts: &Mutex<Option<(u64, crate::contacts::Index)>>,
    epoch: u64,
    out: &Outgoing,
) {
    let people: Vec<crate::mailbox::Person> = [&out.to, &out.cc, &out.bcc]
        .into_iter()
        .filter_map(|field| send::parse_recipients(field).ok())
        .flatten()
        .map(|m| crate::mailbox::Person {
            name: m.name.unwrap_or_default(),
            email: m.email.to_string(),
        })
        .collect();
    if let Some((e, index)) = lock(contacts).as_mut()
        && *e == epoch
    {
        index.add_sent(&people);
    }
}

type RawCache = VecDeque<((String, u32, u32), Vec<u8>)>;

/// Keeps a body, dropping the oldest ones past RAW_CACHE bodies or
/// RAW_CACHE_BYTES in all. A body larger than half the budget is not kept.
fn remember(cache: &mut RawCache, key: (String, u32, u32), raw: &[u8]) {
    if raw.len() > RAW_CACHE_BYTES / 2 {
        return;
    }
    let mut held: usize = cache.iter().map(|(_, r)| r.len()).sum();
    while cache.len() >= RAW_CACHE || held + raw.len() > RAW_CACHE_BYTES {
        let Some((_, old)) = cache.pop_front() else { break };
        held -= old.len();
    }
    cache.push_back((key, raw.to_vec()));
}

/// Types handed to xdg-open straight from a mail. Anything that a handler
/// may execute or render with local file access (.desktop, scripts, .jar,
/// .html, .svg) is only saved, never opened.
fn safe_to_open(path: &std::path::Path) -> bool {
    const VIEWABLE: &[&str] = &[
        "pdf", "png", "jpg", "jpeg", "gif", "webp", "bmp", "heic", "txt", "csv", "md", "mp3",
        "m4a", "ogg", "opus", "wav", "flac", "mp4", "m4v", "mkv", "webm", "mov", "avi", "odt",
        "ods", "odp", "docx", "xlsx", "pptx", "doc", "xls", "ppt", "zip", "epub",
    ];
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIEWABLE.contains(&e.to_ascii_lowercase().as_str()))
}

/// xdg-open picks the program from the file's *content* (a JAR named
/// "invoice.pdf" opens in java), so the content type is checked too, with
/// the same tool xdg-open itself asks.
fn content_is_viewable(path: &std::path::Path) -> bool {
    let Ok(out) = Command::new("xdg-mime")
        .args(["query", "filetype"])
        .arg(path)
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    out.status.success() && viewable_mime(String::from_utf8_lossy(&out.stdout).trim())
}

fn viewable_mime(mime: &str) -> bool {
    const EXACT: &[&str] = &[
        "application/pdf",
        "image/png",
        "image/jpeg",
        "image/gif",
        "image/webp",
        "image/bmp",
        "image/heic",
        // shared-mime-info's names for .heic and animated .png.
        "image/heif",
        "image/apng",
        "text/plain",
        "text/csv",
        "text/markdown",
        "application/zip",
        "application/epub+zip",
        "application/msword",
        "application/vnd.ms-excel",
        "application/vnd.ms-powerpoint",
    ];
    const PREFIX: &[&str] = &[
        "audio/",
        "video/",
        "application/vnd.oasis.opendocument.",
        "application/vnd.openxmlformats-officedocument.",
    ];
    EXACT.contains(&mime) || PREFIX.iter().any(|p| mime.starts_with(p))
}

/// Best effort: the notification service is optional and may not be installed.
fn watcher(action: &str) {
    let mut cmd = Command::new("systemctl");
    cmd.arg("--user");
    if action != "stop" {
        cmd.arg("--no-block");
    }
    let _ = cmd
        .args([action, "omamail-watch.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Writes `bytes` as `name` in `dir`, picking "name (2).ext" etc. when taken.
/// `create_new` means an existing file is never overwritten. Linux caps a
/// file name at 255 bytes, not characters, so a long stem is cut to fit.
fn write_unique(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    // A name too long to fit keeps only a real (short) extension.
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && (name.len() - i <= 16 || name.len() <= NAME_MAX - 6) => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    for n in 1..1000 {
        let suffix = if n == 1 { String::new() } else { format!(" ({n})") };
        let candidate = dir.join(fit_name(stem, &suffix, ext));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut f) => {
                f.write_all(bytes)?;
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("too many files with that name"))
}

const NAME_MAX: usize = 255;

/// `stem + suffix + ext`, with the stem cut to fit NAME_MAX bytes. A cut
/// without an extension ends in "…", so it can never end in an extension
/// from the middle of the name (an inner ".desktop" or ".pdf").
fn fit_name(stem: &str, suffix: &str, ext: &str) -> String {
    if stem.len() + suffix.len() + ext.len() <= NAME_MAX {
        return format!("{stem}{suffix}{ext}");
    }
    let mark = if ext.is_empty() { "…" } else { "" };
    let mut end = NAME_MAX.saturating_sub(suffix.len() + ext.len() + mark.len()).min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let stem = stem[..end].trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    format!("{stem}{mark}{suffix}{ext}")
}

/// Pushes "changed" for INBOX to the window. Each round looks at INBOX (one
/// SELECT) and then waits in IDLE. A refresh is sent after a wake (which may
/// be a flag change made elsewhere) or when the counts moved since the last
/// look: mail that arrived while not in IDLE, at startup or across a
/// reconnect, is caught that way. The first round only records the counts:
/// the window loads its own list when it opens.
fn spawn_idle(account: Account, password: String, out: Out, stop: Arc<liveness::SocketCancel>, token: String) {
    std::thread::spawn(move || {
        let mut mailbox = Mailbox::new(account, password).with_cancel(Arc::clone(&stop));
        let mut backoff = liveness::Backoff::new(120);
        let mut seen: Option<(u32, u32)> = None;
        let mut woke = false;
        while !stop.stopped() {
            let kicks = liveness::kicks();
            let started = Instant::now();
            let result = mailbox.counts("INBOX").and_then(|now| {
                if (woke || (seen.is_some() && seen != Some(now))) && !stop.stopped() {
                    out.emit(&json!({"event": "changed", "folder": "INBOX", "session": token}));
                }
                seen = Some(now);
                mailbox.idle(IDLE_TIMEOUT, |wait| stop.sleep(wait, kicks))
            });
            match result {
                Ok(changed) => {
                    woke = changed;
                    if let Some(wait) = backoff.after_round(started.elapsed()) {
                        stop.sleep(wait, kicks);
                    }
                }
                // The worker's requests report a rejected login to the window,
                // and signing in again starts a fresh thread.
                Err(MailError::Auth(_)) => return,
                Err(e) => {
                    // Changes may have been missed while disconnected.
                    woke = true;
                    if stop.sleep(backoff.next(e.is_offline()), kicks) {
                        backoff.reset();
                    }
                }
            }
        }
        mailbox.close();
    });
}

/// Closes a connection without waiting for the server's goodbye.
fn hang_up(mut mailbox: Mailbox) {
    std::thread::spawn(move || mailbox.close());
}

fn cmd_of(req: &Value) -> &str {
    req.get("cmd").and_then(Value::as_str).unwrap_or_default()
}

/// Requests that only read. A request may run ahead of these, never ahead
/// of one that changes the mailbox or the account.
fn reads_only(req: &Value) -> bool {
    matches!(cmd_of(req), "status" | "cached" | "list" | "search" | "folders" | "unread" | "prefetch" | "thread")
}

/// Requests for what the user may look at next.
const AHEAD: [&str; 2] = ["thread", "prefetch"];

/// Picks the next request to run. Requests run one at a time on one IMAP
/// connection, so a message the user clicked would otherwise wait behind
/// the folder counts and list pages queued when the window opened. An
/// `open` goes first when only reads are ahead of it, and what is only read
/// ahead (`AHEAD`) waits for everything else; a newer one replaces it. Those
/// replaced are put in `dropped`, to be answered with nothing found.
fn next_request(
    queue: &mut VecDeque<Value>,
    dropped: &mut Vec<Value>,
    can_open: bool,
    can_open_images: bool,
) -> Option<Value> {
    for cmd in AHEAD {
        let asked: Vec<usize> = (0..queue.len()).filter(|&i| cmd_of(&queue[i]) == cmd).collect();
        if let Some((_, older)) = asked.split_last() {
            for &i in older.iter().rev() {
                dropped.extend(queue.remove(i));
            }
        }
    }
    let mut pick = None;
    for (i, req) in queue.iter().enumerate() {
        if cmd_of(req) == "open" {
            let busy = if req["images"] == true { !can_open_images } else { !can_open };
            if busy {
                // Leave opens in the bounded request queue, before fetching
                // any bodies. Reads can still run up to the next change.
                let at = queue.iter()
                    .take_while(|r| reads_only(r) || cmd_of(r) == "open")
                    .position(|r| reads_only(r) && !AHEAD.contains(&cmd_of(r)))?;
                return queue.remove(at);
            }
            pick = Some(i);
            break;
        }
        if !reads_only(req) {
            break;
        }
    }
    let pick = pick
        .or_else(|| queue.iter().position(|r| !AHEAD.contains(&cmd_of(r))))
        .unwrap_or(0);
    queue.remove(pick)
}

#[derive(Debug, PartialEq, Eq)]
enum RequestLine {
    Text(String),
    TooLong,
    Eof,
}

/// Reads a single newline-delimited request without letting an oversized or
/// unterminated line grow past `limit` bytes.
fn read_request_line(reader: &mut impl BufRead, limit: usize) -> std::io::Result<RequestLine> {
    let mut buf = Vec::new();
    loop {
        let available = match reader.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(RequestLine::Eof);
            }
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len() + pos > limit {
                reader.consume(pos + 1);
                return Ok(RequestLine::TooLong);
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            break;
        }
        if buf.len() + available.len() > limit {
            let len = available.len();
            reader.consume(len);
            return Ok(RequestLine::TooLong);
        }
        let len = available.len();
        buf.extend_from_slice(available);
        reader.consume(len);
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(RequestLine::Text)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[derive(Debug)]
enum SendError {
    Full(Value),
    Closed,
}

/// Counts as one until it is dropped, also by a panic.
struct Counted(Arc<AtomicUsize>);

impl Counted {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Counted(Arc::clone(count))
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The worker's side of the channel, counting every unstarted request across
/// both the channel and the worker's reordered queue.
#[derive(Clone)]
struct Inbox {
    tx: mpsc::SyncSender<Value>,
    queued: Arc<AtomicUsize>,
    limit: usize,
    held: Arc<Mutex<Vec<Held>>>,
    /// Work the backend gave the worker and that is not done yet.
    chores: Arc<AtomicUsize>,
    /// Sent messages on their way to the Sent folder.
    filing: Arc<AtomicUsize>,
}

impl Inbox {
    fn new(tx: mpsc::SyncSender<Value>, queued: Arc<AtomicUsize>, limit: usize) -> Self {
        Inbox { tx, queued, limit, held: Arc::default(), chores: Arc::default(), filing: Arc::default() }
    }

    fn try_send(&self, req: Value) -> Result<(), SendError> {
        let mut cur = self.queued.load(Ordering::Acquire);
        loop {
            if cur >= self.limit {
                return Err(SendError::Full(req));
            }
            match self.queued.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
        match self.tx.try_send(req) {
            Ok(()) => Ok(()),
            Err(mpsc::TrySendError::Full(req)) => {
                self.queued.fetch_sub(1, Ordering::AcqRel);
                Err(SendError::Full(req))
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.queued.fetch_sub(1, Ordering::AcqRel);
                Err(SendError::Closed)
            }
        }
    }
}

fn ingest_requests(
    reader: &mut impl BufRead,
    client: Option<u64>,
    tx: &Inbox,
    replies: &Out,
) {
    loop {
        let line = match read_request_line(reader, MAX_REQUEST_BYTES) {
            Ok(RequestLine::Text(line)) => line,
            Ok(RequestLine::TooLong) => {
                replies.emit(&json!({"id": null, "ok": false, "code": "error", "error": "request too large"}));
                break;
            }
            Ok(RequestLine::Eof) | Err(_) => break,
        };
        if line.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(&line) {
            Ok(Value::Object(mut obj)) => {
                match client {
                    Some(id) => {
                        obj.insert(CLIENT.into(), json!(id));
                    }
                    None => {
                        obj.remove(CLIENT);
                    }
                }
                obj.remove(CHORE);
                if obj.get("cmd").and_then(Value::as_str) == Some("hold") {
                    let draft = obj.remove("draft").filter(Value::is_object);
                    let composer = draft.as_ref().map_or(obj.get("composer"), |d| d.get("composer"));
                    let composer = composer.cloned().unwrap_or(Value::Null);
                    if draft.is_some() {
                        tx.hold(&composer, draft);
                    } else {
                        tx.release(&composer);
                    }
                    replies.emit(&json!({"id": obj.get("id"), "ok": true, "data": null}));
                    continue;
                }
                match tx.try_send(Value::Object(obj)) {
                    Ok(()) => {}
                    Err(SendError::Full(req)) => {
                        let id = req.get("id").cloned().unwrap_or(Value::Null);
                        replies.emit(&json!({
                            "id": id,
                            "ok": false,
                            "code": "busy",
                            "error": "Too many pending requests; try again"
                        }));
                    }
                    Err(SendError::Closed) => break,
                }
            }
            Ok(_) => replies.emit(&json!({"id": null, "ok": false, "code": "error", "error": "bad request: expected JSON object"})),
            Err(e) => replies.emit(&json!({"id": null, "ok": false, "code": "error", "error": format!("bad request: {e}")})),
        }
    }
}

/// The worker that owns the accounts and the IMAP connection, fed by the
/// returned sender. It holds the panel lock for as long as it lives.
/// `sending` is set while a message is on its way out. With `exit_on_fail`
/// a worker that cannot open the accounts answers the first request and
/// ends the process, so the next window starts a fresh one.
fn start_worker(out: Out, sending: Arc<AtomicBool>, exit_on_fail: bool) -> Inbox {
    let (tx, rx) = mpsc::sync_channel::<Value>(MAX_PENDING);
    let queued = Arc::new(AtomicUsize::new(0));
    let inbox = Inbox::new(tx, Arc::clone(&queued), MAX_PENDING);
    let worker_inbox = inbox.clone();
    let worker_out = out;
    std::thread::spawn(move || {
        let boot = accounts::nonce();
        let init = boot.and_then(|boot| {
            let (panel, accounts) = if cfg!(feature="demo") {
                (None, Accounts::default())
            } else {
                let panel = accounts::panel_lock()?;
                let _lock = accounts::lock()?;
                (Some(panel), Accounts::load()?)
            };
            Ok((panel, Server { out: worker_out.clone(), session: None, parked: vec![], accounts, boot, epoch: 0,
                credential_error: String::new(), sending, renders: vec![],
                raw_cache: VecDeque::new(), pending: Arc::clone(&queued), deferred_seen: None, undo: None, undo_seq: 0, contacts: Arc::new(Mutex::new(None)), inbox: worker_inbox, visiting: None }))
        });
        let (_panel, mut server) = match init {
            Ok(s) => s,
            Err(e) => {
                for req in rx {
                    queued.fetch_sub(1, Ordering::AcqRel);
                    worker_out.for_client(client_of(&req)).emit(&json!({"id":req["id"],"ok":false,"error":format!("Could not open accounts: {e}")}));
                    if exit_on_fail {
                        std::process::exit(1);
                    }
                }
                return;
            }
        };
        if !cfg!(feature="demo") { server.restore(); }
        #[cfg(feature="demo")]
        server.init_demo();
        let mut queue: VecDeque<Value> = VecDeque::new();
        loop {
            if queue.is_empty() {
                // With connections parked, wake up to close them in time.
                let next = match server.parked.iter().map(|p| p.until).min() {
                    Some(until) => rx.recv_timeout(until.saturating_duration_since(Instant::now())),
                    None => rx.recv().map_err(mpsc::RecvTimeoutError::from),
                };
                let now = Instant::now();
                server.unpark(|p| p.until <= now);
                match next {
                    Ok(req) => queue.push_back(req),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            for req in rx.try_iter() {
                queue.push_back(req);
            }
            let now = Instant::now();
            server.unpark(|p| p.until <= now);
            let mut dropped = Vec::new();
            server.renders.retain(|r| !r.job.is_finished());
            let parsing = server.renders.iter().filter(|r| !r.images).count();
            let imaging = server.renders.iter().filter(|r| r.images).count();
            let next = next_request(
                &mut queue,
                &mut dropped,
                parsing < MAX_RENDER_JOBS,
                imaging < MAX_IMAGE_RENDER_JOBS,
            );
            let taken = dropped.len() + usize::from(next.is_some());
            if taken > 0 {
                server.pending.fetch_sub(taken, Ordering::AcqRel);
            }
            for req in dropped {
                let nothing = if cmd_of(&req) == "thread" { no_conversation() } else { json!([]) };
                worker_out
                    .for_client(client_of(&req))
                    .emit(&json!({"id": req.get("id").cloned().unwrap_or(Value::Null), "ok": true, "data": nothing}));
            }
            let Some(req) = next else {
                // All render slots are taken and an open is waiting. Wake
                // immediately for new work, otherwise recheck the slots.
                match rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(req) => queue.push_back(req),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                continue;
            };
            if req.get(CHORE).is_some() {
                server.out = worker_out.events();
                server.do_chore(&req);
                server.inbox.chores.fetch_sub(1, Ordering::AcqRel);
                continue;
            }
            let id = req.get("id").cloned().unwrap_or(Value::Null);
            server.out = worker_out.for_client(client_of(&req));
            server.announce_connect(&req);
            let Some(reply) = server.handle(&req) else {
                server.flush_deferred();
                continue;
            };
            let value = match reply {
                Ok(data) => json!({"id": id, "ok": true, "data": data}),
                Err(f) => json!({"id": id, "ok": false, "code": f.code, "error": f.message}),
            };
            server.out.emit(&value);
            server.flush_deferred();
        }
    });
    inbox
}

use drafts::{Held, held_form};
pub use linger::{attach, linger};

/// `omamail serve`: one window on stdin and stdout, ending with it.
pub fn run() {
    if !cfg!(feature="demo") { liveness::start(); }
    let out = Out::new(Some(Box::new(std::io::stdout())));
    let sending = Arc::new(AtomicBool::new(false));
    let tx = start_worker(out.clone(), Arc::clone(&sending), false);
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    ingest_requests(&mut reader, None, &tx, &out);
    // stdin closed: the window is gone, so the process ends with it, once
    // what was written in it is out or in Drafts.
    out.detach(0);
    tx.settle(&sending, &out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmds(queue: &VecDeque<Value>) -> Vec<String> {
        queue.iter().map(|r| cmd_of(r).to_string()).collect()
    }

    fn queue_of(list: &[&str]) -> VecDeque<Value> {
        list.iter().enumerate().map(|(i, c)| json!({"id": i, "cmd": c})).collect()
    }

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn cached_bodies_stay_within_their_byte_budget() {
        let mut cache = RawCache::new();
        let key = |uid| ("INBOX".to_string(), uid, 7);
        let mb = 1024 * 1024;
        for uid in 1..=3 {
            remember(&mut cache, key(uid), &vec![0; 10 * mb]);
        }
        // 30 MB asked, 24 MB allowed: the oldest went.
        assert_eq!(cache.iter().map(|(k, _)| k.1).collect::<Vec<_>>(), vec![2, 3]);
        remember(&mut cache, key(4), &vec![0; 13 * mb]);
        assert_eq!(cache.iter().map(|(k, _)| k.1).collect::<Vec<_>>(), vec![2, 3], "too large to keep");
        for uid in 10..20 {
            remember(&mut cache, key(uid), b"small");
        }
        assert_eq!(cache.len(), RAW_CACHE);
        assert!(cache.iter().map(|(_, r)| r.len()).sum::<usize>() <= RAW_CACHE_BYTES);
    }

    #[test]
    fn replies_reach_only_the_window_that_asked() {
        let out = Out::new(None);
        let (first, second) = (Shared::default(), Shared::default());
        out.attach(1, Box::new(first.clone()));
        let old = out.for_client(1);
        out.attach(2, Box::new(second.clone()));
        old.emit(&json!({"id": 1, "for": "closed window"}));
        out.for_client(2).emit(&json!({"id": 1, "for": "this window"}));
        out.events().emit(&json!({"event": "changed"}));
        let text = String::from_utf8(second.0.lock().unwrap().clone()).unwrap();
        assert!(!text.contains("closed window") && text.contains("this window") && text.contains("changed"), "{text}");
        assert!(first.0.lock().unwrap().is_empty());
        out.detach(2);
        out.for_client(2).emit(&json!({"id": 2}));
        assert!(!String::from_utf8(second.0.lock().unwrap().clone()).unwrap().contains("\"id\":2"));
    }

    #[test]
    fn open_runs_ahead_of_queued_reads() {
        let mut q = queue_of(&["list", "folders", "open"]);
        let mut dropped = vec![];
        assert_eq!(cmd_of(&next_request(&mut q, &mut dropped, true, true).unwrap()), "open");
        assert_eq!(cmds(&q), ["list", "folders"]);
    }

    #[test]
    fn busy_renderers_leave_opens_queued_but_let_reads_through() {
        let mut q = queue_of(&["open", "open", "folders", "move", "list"]);
        let mut dropped = vec![];
        assert_eq!(cmd_of(&next_request(&mut q, &mut dropped, false, true).unwrap()), "folders");
        assert!(next_request(&mut q, &mut dropped, false, true).is_none());
        assert_eq!(cmds(&q), ["open", "open", "move", "list"]);
        assert_eq!(next_request(&mut q, &mut dropped, true, true).unwrap()["id"], 0);
        assert!(dropped.is_empty());
    }

    #[test]
    fn slow_image_downloads_hold_nothing_back() {
        let mut q: VecDeque<Value> = [json!({"id": 0, "cmd": "open", "images": true}), json!({"id": 1, "cmd": "move"})].into();
        assert_eq!(next_request(&mut q, &mut vec![], false, true).unwrap()["id"], 0);
        assert_eq!(next_request(&mut q, &mut vec![], false, true).unwrap()["id"], 1);
    }

    #[test]
    fn image_renders_have_their_own_cap() {
        let mut q: VecDeque<Value> = [json!({"id": 0, "cmd": "open", "images": true}), json!({"id": 1, "cmd": "folders"})].into();
        assert_eq!(cmd_of(&next_request(&mut q, &mut vec![], true, false).unwrap()), "folders");
        assert!(next_request(&mut q, &mut vec![], true, false).is_none());
        assert_eq!(next_request(&mut q, &mut vec![], true, true).unwrap()["id"], 0);
    }

    #[test]
    fn open_never_passes_a_change() {
        let mut q = queue_of(&["folders", "move", "open"]);
        let mut dropped = vec![];
        assert_eq!(cmd_of(&next_request(&mut q, &mut dropped, true, true).unwrap()), "folders");
        assert_eq!(cmd_of(&next_request(&mut q, &mut dropped, true, true).unwrap()), "move");
        assert_eq!(cmd_of(&next_request(&mut q, &mut dropped, true, true).unwrap()), "open");
    }

    #[test]
    fn read_ahead_waits_and_only_the_newest_is_kept() {
        let mut q = queue_of(&["prefetch", "unread", "prefetch"]);
        let mut dropped = vec![];
        assert_eq!(cmd_of(&next_request(&mut q, &mut dropped, true, true).unwrap()), "unread");
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0]["id"], 0);
        let last = next_request(&mut q, &mut dropped, true, true).unwrap();
        assert_eq!(last["id"], 2);
        assert!(q.is_empty());
    }

    #[test]
    fn a_conversation_waits_like_the_read_ahead_does() {
        let mut q = queue_of(&["thread", "prefetch", "thread", "folders", "open"]);
        let mut dropped = vec![];
        let order: Vec<String> = std::iter::from_fn(|| next_request(&mut q, &mut dropped, true, true))
            .map(|r| format!("{}{}", cmd_of(&r), r["id"]))
            .collect();
        assert_eq!(order, ["open4", "folders3", "prefetch1", "thread2"]);
        assert_eq!(dropped.len(), 1);
        assert_eq!(dropped[0]["id"], 0);
    }

    #[test]
    fn a_mail_being_written_is_held_even_when_the_worker_is_busy() {
        let (tx, _rx) = mpsc::sync_channel::<Value>(1);
        let inbox = Inbox::new(tx, Arc::new(AtomicUsize::new(1)), 1);
        let buf = Shared::default();
        let out = Out::new(Some(Box::new(buf.clone())));
        let input = "{\"id\":5,\"cmd\":\"hold\",\"draft\":{\"owner\":\"a\",\"body\":\"x\"}}\n";
        ingest_requests(&mut std::io::Cursor::new(input), None, &inbox, &out);
        assert_eq!(inbox.held("a"), Some((json!({"owner": "a", "body": "x"}), false)));
        let reply: Value = serde_json::from_slice(&buf.0.lock().unwrap()).unwrap();
        assert_eq!(reply, json!({"id": 5, "ok": true, "data": null}));
        ingest_requests(&mut std::io::Cursor::new("{\"id\":6,\"cmd\":\"hold\",\"draft\":null}\n"), None, &inbox, &out);
        assert_eq!(inbox.held("a"), None);
    }

    #[test]
    fn only_viewable_types_open() {
        use std::path::Path;
        assert!(safe_to_open(Path::new("/d/report.PDF")));
        assert!(safe_to_open(Path::new("/d/clip.mp4")));
        for bad in [
            "x.desktop",
            "x.sh",
            "x.jar",
            "x.html",
            "x.svg",
            "x.AppImage",
            "noext",
            "pdf",
        ] {
            assert!(!safe_to_open(Path::new(bad)), "{bad}");
        }
    }

    #[test]
    fn content_types_that_run_code_are_refused() {
        for ok in [
            "application/pdf",
            "video/mp4",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ] {
            assert!(viewable_mime(ok), "{ok}");
        }
        for bad in [
            "application/java-archive",
            "application/x-desktop",
            "text/x-shellscript",
            "text/html",
            "image/svg+xml",
            "application/x-executable",
            "",
        ] {
            assert!(!viewable_mime(bad), "{bad}");
        }
    }

    #[test]
    fn allowlisted_images_open_under_their_shared_mime_info_names() {
        // xdg-mime answers from shared-mime-info on most desktops, which
        // names a .heic photo image/heif (image/heic is only an alias) and
        // an animated .png image/apng. `file` says image/heic and image/png.
        for ok in ["image/heif", "image/heic", "image/apng", "image/png"] {
            assert!(viewable_mime(ok), "{ok}");
        }
    }

    #[test]
    fn unique_names_never_overwrite() {
        let dir = std::env::temp_dir().join(format!("omamail-dl-{}", std::process::id()));
        let a = write_unique(&dir, "report.pdf", b"1").unwrap();
        let b = write_unique(&dir, "report.pdf", b"2").unwrap();
        let c = write_unique(&dir, ".hidden", b"3").unwrap();
        assert_eq!(a.file_name().unwrap(), "report.pdf");
        assert_eq!(b.file_name().unwrap(), "report (2).pdf");
        assert_eq!(c.file_name().unwrap(), ".hidden");
        assert_eq!(std::fs::read(&a).unwrap(), b"1");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn attached_mail_has_matching_displayed_size_download_and_forward_bytes() {
        use crate::test_support::{TempDir, attached_mail};
        use base64::{Engine, engine::general_purpose::STANDARD};

        let dir = TempDir::new();
        let inner = "From: sender@example.test\r\nSubject: Invoice 3/2026\r\n\r\nA = B\r\n";
        let base64 = STANDARD.encode(inner);
        let quoted_printable = inner.replace('=', "=3D");
        for (headers, body) in [
            ("", inner),
            ("Content-Transfer-Encoding: base64\r\n", base64.as_str()),
            ("Content-Transfer-Encoding: quoted-printable\r\n", quoted_printable.as_str()),
        ] {
            let mail = attached_mail(headers, body);
            let raw = mail.as_bytes();
            let view = message::render(raw, 1, false);
            assert_eq!(view.attachments.len(), 1);
            let shown = &view.attachments[0];
            assert_eq!(shown.name, "Invoice 3-2026.eml");
            assert_eq!(shown.size, inner.len());
            let (name, bytes) = message::attachment(raw, shown.index).unwrap();
            assert_eq!(name, shown.name);
            let path = write_unique(dir.path(), &name, &bytes).unwrap();
            assert_eq!(path.extension().unwrap(), "eml");
            assert!(!safe_to_open(&path));
            assert_eq!(std::fs::read(path).unwrap(), inner.as_bytes());
            assert_eq!(message::draft(raw, "forward", "").unwrap().attachments, std::slice::from_ref(&name));
            assert_eq!(
                message::all_attachments(raw),
                [(name, "message/rfc822".to_string(), inner.as_bytes().to_vec())],
            );
        }
    }

    #[test]
    fn long_subject_download_fits_the_filesystem_without_losing_eml() {
        use crate::test_support::{TempDir, attached_mail};

        let dir = TempDir::new();
        let inner = format!("From: sender@example.test\r\nSubject: {}\r\n\r\nBody", "報".repeat(200));
        let mail = attached_mail("", &inner);
        let (name, bytes) = message::attachment(mail.as_bytes(), 0).unwrap();
        for _ in 0..2 {
            let path = write_unique(dir.path(), &name, &bytes).unwrap();
            assert_eq!(path.extension().unwrap(), "eml");
            assert!(path.file_name().unwrap().len() <= NAME_MAX);
            assert_eq!(std::fs::read(path).unwrap(), inner.as_bytes());
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn long_names_fit_in_255_bytes() {
        // 180 characters pass safe_filename but are 540 bytes in CJK.
        let dir = std::env::temp_dir().join(format!("omamail-long-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let name = format!("{}.pdf", "報告".repeat(88));
        let a = write_unique(&dir, &name, b"1").unwrap();
        let b = write_unique(&dir, &name, b"2").unwrap();
        let ascii = write_unique(&dir, &format!("{}.pdf", "a".repeat(300)), b"3").unwrap();
        let tail = write_unique(&dir, &format!("{}x.pdf.{}", "報".repeat(80), "あ".repeat(6)), b"4").unwrap();
        let tail = tail.file_name().unwrap().to_str().unwrap();
        assert!(tail.len() <= 255 && tail.ends_with('…'), "{tail}");
        let (a, b) = (a.file_name().unwrap().to_str().unwrap(), b.file_name().unwrap().to_str().unwrap());
        assert!(a.len() <= 255 && a.ends_with("報.pdf"), "{} bytes: {a}", a.len());
        assert!(b.len() <= 255 && b.ends_with("告 (2).pdf"), "{} bytes: {b}", b.len());
        assert_eq!(ascii.file_name().unwrap(), format!("{}.pdf", "a".repeat(251)).as_str());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cut_names_never_end_in_an_inner_extension() {
        // The tail after the last dot is too long to be an extension, so the
        // name is cut; it must not end in ".desktop" from the middle.
        for pad in 0..12 {
            let name = format!("{}{}x.pdf.{}", "a".repeat(pad), "報".repeat(80), "あ".repeat(6));
            let cut = fit_name(&name, "", "");
            assert!(cut.len() <= NAME_MAX && cut.ends_with('…'), "{cut}");
            assert!(!safe_to_open(std::path::Path::new(&cut)), "{cut}");
        }
        assert_eq!(fit_name("report .pdf", "", ""), "report .pdf");
        assert_eq!(fit_name(&"a ".repeat(200), "", ".pdf"), format!("{}.pdf", "a ".repeat(126).trim_end()));
        // The cut lands right after an ideographic space, which is trimmed.
        let wide = format!("abcde{}", "報\u{3000}".repeat(70));
        assert_eq!(fit_name(&wide, "", ".pdf"), format!("abcde{}報.pdf", "報\u{3000}".repeat(40)));
        assert_eq!(fit_name("Dr. Smith report", " (2)", ".verylongextension1"), "Dr. Smith report (2).verylongextension1");
    }

    #[test]
    fn read_request_line_bounds_length_handles_crlf_and_invalid_utf8() {
        let mut exact = std::io::Cursor::new(b"12345\nnext\r\n");
        assert_eq!(
            read_request_line(&mut exact, 5).unwrap(),
            RequestLine::Text("12345".into())
        );
        assert_eq!(
            read_request_line(&mut exact, 5).unwrap(),
            RequestLine::Text("next".into())
        );
        assert_eq!(read_request_line(&mut exact, 5).unwrap(), RequestLine::Eof);

        let mut eof_tail = std::io::Cursor::new(b"abcde");
        assert_eq!(
            read_request_line(&mut eof_tail, 5).unwrap(),
            RequestLine::Text("abcde".into())
        );

        let mut over = std::io::Cursor::new(b"123456\n");
        assert_eq!(read_request_line(&mut over, 5).unwrap(), RequestLine::TooLong);

        let mut bad_utf8 = std::io::Cursor::new(b"\xff\xfe\n");
        assert_eq!(
            read_request_line(&mut bad_utf8, 16).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn inbox_caps_channel_plus_worker_queue_and_admits_after_drain() {
        let (tx, rx) = mpsc::sync_channel::<Value>(2);
        let queued = Arc::new(AtomicUsize::new(0));
        let inbox = Inbox::new(tx, Arc::clone(&queued), 2);

        inbox.try_send(json!({"id": 1, "cmd": "list"})).unwrap();
        inbox.try_send(json!({"id": 2, "cmd": "open"})).unwrap();
        assert!(matches!(
            inbox.try_send(json!({"id": 3, "cmd": "folders"})),
            Err(SendError::Full(_))
        ));

        // Draining rx into the worker's VecDeque keeps `queued` occupied until popped.
        let mut queue: VecDeque<Value> = rx.try_iter().collect();
        assert_eq!(queue.len(), 2);
        assert!(matches!(
            inbox.try_send(json!({"id": 4, "cmd": "folders"})),
            Err(SendError::Full(_))
        ));

        let mut dropped = Vec::new();
        let next = next_request(&mut queue, &mut dropped, true, true).unwrap();
        assert_eq!(next["id"], 2);
        queued.fetch_sub(1 + dropped.len(), Ordering::AcqRel);

        inbox.try_send(json!({"id": 5, "cmd": "folders"})).unwrap();
    }

    #[test]
    fn ingest_requests_rejects_oversized_non_objects_and_full_queues() {
        // Full queue returns busy with the request id and keeps reading later lines if room opens.
        let (tx, rx) = mpsc::sync_channel::<Value>(1);
        let queued = Arc::new(AtomicUsize::new(0));
        let inbox = Inbox::new(tx, Arc::clone(&queued), 1);
        let buf = Shared::default();
        let out = Out::new(Some(Box::new(buf.clone())));
        let input = concat!(
            "42\n",
            "{\"id\":1,\"cmd\":\"status\",\"_client\":99}\n",
            "{\"id\":2,\"cmd\":\"folders\"}\n"
        );
        let mut cursor = std::io::Cursor::new(input.as_bytes());
        ingest_requests(&mut cursor, Some(7), &inbox, &out);
        let written = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<Value> = written
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines[0]["ok"], false);
        assert!(lines[0]["error"].as_str().unwrap().contains("JSON object"));
        assert_eq!(lines[1], json!({"id": 2, "ok": false, "code": "busy", "error": "Too many pending requests; try again"}));
        let accepted = rx.recv().unwrap();
        assert_eq!(accepted["_client"], 7);

        // Oversized line emits an error and stops reading further lines.
        let (tx2, rx2) = mpsc::sync_channel::<Value>(2);
        let queued2 = Arc::new(AtomicUsize::new(0));
        let inbox2 = Inbox::new(tx2, queued2, 2);
        let buf2 = Shared::default();
        let out2 = Out::new(Some(Box::new(buf2.clone())));
        let huge = format!("{{\"id\":1,\"cmd\":\"{}\"}}\n{{\"id\":2,\"cmd\":\"status\"}}\n", "a".repeat(MAX_REQUEST_BYTES + 8));
        let mut cursor2 = std::io::Cursor::new(huge.as_bytes());
        ingest_requests(&mut cursor2, None, &inbox2, &out2);
        let written2 = String::from_utf8(buf2.0.lock().unwrap().clone()).unwrap();
        let reply: Value = serde_json::from_str(written2.lines().next().unwrap()).unwrap();
        assert_eq!(reply["error"], "request too large");
        assert!(rx2.try_recv().is_err());
    }
}
