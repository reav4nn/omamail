//! `omamail watch`: the user service behind new-mail notifications.
//!
//! Sits in IMAP IDLE on INBOX and posts one desktop notification per new
//! unread message (one summary when several land at once). Clicking it opens
//! the message in the Omamail window. Only mail that arrives while the
//! watcher runs is announced: the first start records the current UIDNEXT
//! instead of replaying the whole inbox.
//!
//! Notifications are sent straight to `org.freedesktop.Notifications` over
//! the user D-Bus socket, and verification codes are stored in the `0600`
//! watcher state file and piped into `wl-copy`, so senders, subjects and
//! codes never appear in `/proc/<pid>/cmdline`.

use crate::accounts::{self, Accounts, Entry};
use crate::config::{self, SignIn};
use crate::liveness;
use crate::mailbox::{MailError, Mailbox, Summary};
use crate::message;
use crate::otp;
use crate::signin;
use crate::settings::Settings;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const PLUGIN_ID: &str = "reavann.omamail";
const INBOX: &str = "INBOX";
pub(crate) const GLYPH: &str = "\u{f01ee}"; // nf-md-email
const CODE_TTL_SECS: u64 = 30 * 60;
const MAX_STORED_CODES: usize = 10;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct SavedCode {
    uid: u32,
    code: String,
    saved_at: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(skip)]
    account: String,
    /// The account the UIDs belong to; a different account starts fresh.
    #[serde(default)]
    email: String,
    uidvalidity: u32,
    last_uid: u32,
    /// Recent (uid, code) pairs for click-to-copy notifications, kept in
    /// this 0600 file so the code never travels in process argv.
    #[serde(default)]
    codes: Vec<SavedCode>,
}

impl State {
    fn prune_codes(&mut self, now: u64) -> bool {
        let before = self.codes.len();
        self.codes.retain(|c| now.saturating_sub(c.saved_at) < CODE_TTL_SECS);
        self.codes.len() != before
    }

    fn remember_code(&mut self, uid: u32, code: String, now: u64) {
        self.prune_codes(now);
        self.codes.retain(|c| c.uid != uid);
        self.codes.push(SavedCode { uid, code, saved_at: now });
        if self.codes.len() > MAX_STORED_CODES {
            self.codes.drain(..self.codes.len() - MAX_STORED_CODES);
        }
    }

    fn code_for(&mut self, uid: u32, now: u64) -> Option<String> {
        self.prune_codes(now);
        self.codes.iter().find(|c| c.uid == uid).map(|c| c.code.clone())
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn load_state(entry: &Entry) -> State {
    let bytes = std::fs::read(accounts::state(&entry.id).join("watch.json")).unwrap_or_default();
    parse_state(&bytes, &entry.id, &entry.account.email)
}

/// The saved state of account `id`, or a fresh one when the file is
/// unreadable or belongs to another address.
fn parse_state(bytes: &[u8], id: &str, email: &str) -> State {
    let mut state: State = serde_json::from_slice::<State>(bytes).ok()
        .filter(|s| s.email == email).unwrap_or_default();
    state.account = id.to_string();
    state
}

fn save_state(state: &State) {
    // Removal takes this same lock. A watcher still finishing an IMAP round
    // must not recreate private state after the account is forgotten.
    let Ok(_lock) = accounts::lock() else { return };
    if Accounts::load().is_ok_and(|a| a.by_id(&state.account).is_some())
        && let Ok(bytes) = serde_json::to_vec(state) {
        let _ = config::write_private(&accounts::state(&state.account).join("watch.json"), &bytes);
    }
}

/// Notification bodies are rendered as markup by the Omarchy shell.
pub(crate) fn markup_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn sender(s: &Summary) -> String {
    s.from
        .first()
        .map(|p| if p.name.is_empty() { p.email.clone() } else { p.name.clone() })
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Unknown sender".into())
}

fn omamail_bin() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
        .unwrap_or_else(|| config::home().join(".local/lib/omamail/omamail").to_string_lossy().into_owned())
}

fn action_argv(cmd: &str, state: &State, uid: u32) -> String {
    serde_json::json!([omamail_bin(), cmd, state.account, state.uidvalidity.to_string(), uid.to_string()]).to_string()
}

/// `text` with every appearance of `code` turned into dots of the same
/// length, also where spaces, hyphens or invisible characters split it
/// ("482 913"), as the code finder reads it.
fn mask_code(text: &str, code: &str) -> String {
    let code: Vec<char> = code.chars().collect();
    let chars: Vec<char> = text.chars().collect();
    let gap = |c: char| c.is_whitespace() || otp::plain_char(c) == '-' || otp::is_invisible(c);
    let same = |a: char, b: char| otp::plain_char(a).eq_ignore_ascii_case(&b);
    // Where the code starting at `i` ends, if it does start there.
    let ends_at = |i: usize| -> Option<usize> {
        let (mut j, mut k) = (i, 0);
        while k < code.len() {
            match chars.get(j) {
                Some(&c) if same(c, code[k]) => k += 1,
                Some(&c) if k > 0 && gap(c) => {}
                _ => return None,
            }
            j += 1;
        }
        Some(j)
    };
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        match ends_at(i).filter(|_| !code.is_empty()) {
            Some(end) => {
                out.extend(std::iter::repeat_n('•', code.len()));
                i = end;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

/// What a plain new-mail notification says (summary, body) and the UID a
/// click opens; nothing when notifications are off. A code that could not
/// get its own notification is still hidden when codes are.
fn plain_note(delivery: &Delivery, mail: &[&Summary]) -> Option<(String, String, Option<u32>)> {
    if !delivery.post {
        return None;
    }
    let hide = |s: &Summary, text: String| match otp::find_code(&s.subject, &[]) {
        Some(code) if !delivery.show_code => mask_code(&text, &code),
        _ => text,
    };
    match mail {
        [] => None,
        [one] => Some((hide(one, sender(one)), markup_escape(&hide(one, one.subject.clone())), Some(one.uid))),
        many => {
            let lines: Vec<String> = many
                .iter()
                .take(3)
                .map(|s| markup_escape(&hide(s, format!("{}: {}", sender(s), s.subject))))
                .collect();
            Some((format!("{} new messages", many.len()), lines.join("\n"), None))
        }
    }
}

fn notify(state: &State, summary: String, body: String, open_uid: Option<u32>) {
    let argv = action_argv("open", state, open_uid.unwrap_or(0));
    let body = format!("{}\n{}", markup_escape(&state.email), body);
    let hints = vec![("omarchy-glyph".to_string(), GLYPH.to_string()), ("omarchy-exec-argv".to_string(), argv)];
    post(summary, body, hints);
}

/// Says that a mail went out but is not in Sent, when no window is there to
/// say it.
pub(crate) fn notify_unfiled(email: &str, error: &str) {
    let body = format!("{}\n{}", markup_escape(email), markup_escape(error));
    let hints = [("omarchy-glyph".to_string(), GLYPH.to_string())];
    let _ = send_notification("Omamail", "Sent, but not kept in Sent", &body, &hints, -1);
}

/// Waits between attempts to post a notification while nobody shows them
/// (the shell restarting): about half a minute in all.
const NOTIFY_RETRIES: [u64; 5] = [1, 2, 4, 8, 15];

/// Posts a notification from its own thread. It is sent again only when it
/// surely did not reach the screen, so it never shows twice.
fn post(summary: String, body: String, hints: Vec<(String, String)>) {
    std::thread::spawn(move || {
        for wait in std::iter::once(0).chain(NOTIFY_RETRIES) {
            std::thread::sleep(Duration::from_secs(wait));
            match send_notification_to(&session_bus_path(), "Omamail", &summary, &body, &hints, -1) {
                Err((_, true)) => continue,
                _ => return,
            }
        }
    });
}

/// A notification whose click copies a code instead of opening the mail.
/// `omarchy-exec-argv` carries only an account ID, UIDVALIDITY and UID;
/// `copy` reads the code from the `0600` state file and pipes it to `wl-copy`.
#[derive(Debug, PartialEq)]
struct CodeNote {
    summary: String,
    body: String,
    uid: u32,
}

fn notify_code(state: &State, note: CodeNote) {
    let argv = action_argv("copy", state, note.uid);
    let hints = vec![("omarchy-glyph".to_string(), GLYPH.to_string()), ("omarchy-exec-argv".to_string(), argv)];
    post(note.summary, note.body, hints);
}

/// The (summary, body) of a code notification. The display name is the
/// sender's to choose ("Your Bank"); the domain shows where the mail really
/// came from. With the code hidden, the body only says there is one to copy,
/// and the code is masked wherever else it appears (most subjects state it).
fn code_note(email: &str, sender: &str, domain: &str, subject: &str, code: &str, show_code: bool) -> (String, String) {
    let lead = if show_code {
        format!("<b>{}</b>  ·  click to copy", markup_escape(code))
    } else {
        "Verification code  ·  click to copy".to_string()
    };
    let hide = |text: &str| if show_code { text.to_string() } else { mask_code(text, code) };
    let body = format!(
        "{}\n{lead}\n{}  ·  {}",
        markup_escape(&hide(email)),
        markup_escape(&hide(domain)),
        markup_escape(&hide(subject))
    );
    (hide(sender), body)
}

/// What the settings allow for one account's new mail right now.
#[derive(Debug, PartialEq, Eq)]
struct Delivery {
    post: bool,
    show_code: bool,
    copy_code: bool,
}

fn delivery(settings: &Settings, email: &str, minutes: u32) -> Delivery {
    let n = &settings.notify;
    let silent = settings.notify_off(email) || in_quiet(n.quiet.on, n.quiet.from, n.quiet.to, minutes);
    Delivery { post: !silent, show_code: n.show_code, copy_code: n.copy_code && !silent }
}

/// Whether `minutes` since midnight falls in the quiet hours; `from` after
/// `to` crosses midnight, and equal ends mean no quiet hours.
fn in_quiet(on: bool, from: u32, to: u32, minutes: u32) -> bool {
    if !on || from == to {
        return false;
    }
    if from < to { (from..to).contains(&minutes) } else { minutes >= from || minutes < to }
}

/// Minutes since local midnight.
fn local_minutes() -> u32 {
    // SAFETY: time accepts a null pointer and then only returns the time.
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    // SAFETY: libc::tm is plain integers (and a pointer that may be null), so all zeros is valid.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers come from live locals; localtime_r is the thread-safe form and writes only to tm.
    if unsafe { libc::localtime_r(&now, &mut tm) }.is_null() {
        return 0;
    }
    (tm.tm_hour.max(0) as u32) * 60 + tm.tm_min.max(0) as u32
}

/// Account-less legacy actions cannot establish ownership. Never fall back
/// to the current account, even if it is the only one remaining.
pub fn click(cmd: &str, args: &[String]) -> i32 {
    let [id, validity, uid] = args else { return 2 };
    let (Ok(validity), Ok(uid)) = (validity.parse::<u32>(), uid.parse::<u32>()) else { return 2 };
    let Ok(lock) = accounts::lock() else { return 1 };
    let Ok(accounts) = Accounts::load() else { return 1 };
    let Some(entry) = accounts.by_id(id) else { return 1 };
    let mut state = load_state(entry);
    if validity == 0 || state.uidvalidity != validity { return 1; }
    if cmd == "open" {
        let payload = serde_json::json!({"account":id,"folder":INBOX,"uid":uid,"uidvalidity":validity}).to_string();
        // The panel revalidates membership. Don't hold its settings lock
        // while synchronously waiting for the shell to open it.
        drop(lock);
        return summon(&payload);
    }
    let Some(code) = state.code_for(uid, now_secs()) else { return 1 };
    if !pipe_to_wl_copy(&code) { return 1; }
    drop(lock);
    let _ = send_notification("omarchy-action", "Code copied", "", &[], 2000);
    0
}

fn summon(payload: &str) -> i32 {
    let shown = Command::new("omarchy-shell").args(["shell", "summon", PLUGIN_ID, payload]).status();
    if shown.is_ok_and(|s| s.success()) { 0 } else { 1 }
}

/// `omamail compose mailto:...`, run for mail links clicked elsewhere. The
/// link only fills in the composer; nothing is sent from here.
pub fn compose(args: &[String]) -> i32 {
    const MAX_LINK: usize = 64 * 1024;
    match args {
        [link] if link.len() <= MAX_LINK && link.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("mailto:")) => {
            summon(&serde_json::json!({"mailto": link}).to_string())
        }
        _ => {
            eprintln!("usage: omamail compose mailto:address");
            2
        }
    }
}

fn pipe_to_wl_copy(code: &str) -> bool {
    let Ok(mut child) = Command::new("wl-copy")
        .arg("--sensitive")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let wrote = child.stdin.take().is_some_and(|mut s| s.write_all(code.as_bytes()).is_ok());
    wrote && child.wait().is_ok_and(|s| s.success())
}

// ---- D-Bus org.freedesktop.Notifications.Notify --------------------------

fn unescape_dbus_val(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn bus_socket_path(address: Option<&str>, runtime_dir: Option<&str>, uid: u32) -> PathBuf {
    if let Some(addr) = address {
        for entry in addr.split(';') {
            let Some(rest) = entry.trim().strip_prefix("unix:") else { continue };
            let mut path = None;
            let mut abstract_sock = false;
            for kv in rest.split(',') {
                if let Some(p) = kv.strip_prefix("path=") {
                    path = Some(unescape_dbus_val(p));
                } else if kv.starts_with("abstract=") {
                    abstract_sock = true;
                }
            }
            if !abstract_sock && let Some(p) = path.filter(|p| !p.is_empty()) {
                return PathBuf::from(p);
            }
        }
    }
    if let Some(dir) = runtime_dir.filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join("bus");
    }
    PathBuf::from(format!("/run/user/{uid}/bus"))
}

fn session_bus_path() -> PathBuf {
    let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let runtime = std::env::var("XDG_RUNTIME_DIR").ok();
    let uid = unsafe { libc::geteuid() };
    bus_socket_path(addr.as_deref(), runtime.as_deref(), uid)
}

fn pad(buf: &mut Vec<u8>, align: usize) {
    while !buf.len().is_multiple_of(align) {
        buf.push(0);
    }
}

fn clean_dbus_str(s: &str) -> Cow<'_, str> {
    if s.contains('\0') { Cow::Owned(s.replace('\0', "")) } else { Cow::Borrowed(s) }
}

fn put_u32(buf: &mut Vec<u8>, v: u32) {
    pad(buf, 4);
    buf.extend_from_slice(&v.to_le_bytes());
}

fn put_i32(buf: &mut Vec<u8>, v: i32) {
    pad(buf, 4);
    buf.extend_from_slice(&v.to_le_bytes());
}

fn put_str(buf: &mut Vec<u8>, s: &str) {
    let s = clean_dbus_str(s);
    put_u32(buf, s.len() as u32);
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
}

fn put_header_str(buf: &mut Vec<u8>, code: u8, kind: u8, value: &str) {
    pad(buf, 8);
    buf.extend_from_slice(&[code, 1, kind, 0]);
    put_str(buf, value);
}

fn put_header_sig(buf: &mut Vec<u8>, sig: &str) {
    pad(buf, 8);
    buf.extend_from_slice(&[8, 1, b'g', 0, sig.len() as u8]);
    buf.extend_from_slice(sig.as_bytes());
    buf.push(0);
}

fn dbus_call(serial: u32, dest: &str, path: &str, iface: &str, member: &str, sig: &str, body: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(128 + body.len());
    msg.extend_from_slice(&[b'l', 1, 0, 1]);
    msg.extend_from_slice(&(body.len() as u32).to_le_bytes());
    msg.extend_from_slice(&serial.to_le_bytes());
    msg.extend_from_slice(&0u32.to_le_bytes());
    let fields_start = msg.len();
    put_header_str(&mut msg, 1, b'o', path);
    put_header_str(&mut msg, 2, b's', iface);
    put_header_str(&mut msg, 3, b's', member);
    put_header_str(&mut msg, 6, b's', dest);
    if !sig.is_empty() {
        put_header_sig(&mut msg, sig);
    }
    let fields_len = (msg.len() - fields_start) as u32;
    msg[12..16].copy_from_slice(&fields_len.to_le_bytes());
    pad(&mut msg, 8);
    msg.extend_from_slice(body);
    msg
}

fn notify_body(app: &str, summary: &str, body_text: &str, hints: &[(String, String)], timeout: i32) -> Vec<u8> {
    let mut b = Vec::with_capacity(256 + summary.len() + body_text.len());
    put_str(&mut b, app);
    put_u32(&mut b, 0); // replaces_id
    put_str(&mut b, ""); // app_icon
    put_str(&mut b, summary);
    put_str(&mut b, body_text);
    put_u32(&mut b, 0); // actions: empty as
    put_u32(&mut b, 0); // hints byte length placeholder
    let hints_len_pos = b.len() - 4;
    pad(&mut b, 8); // DICT_ENTRY alignment
    let hints_start = b.len();
    for (k, v) in hints {
        pad(&mut b, 8);
        put_str(&mut b, k);
        b.extend_from_slice(&[1, b's', 0]);
        put_str(&mut b, v);
    }
    let hints_len = (b.len() - hints_start) as u32;
    b[hints_len_pos..hints_len_pos + 4].copy_from_slice(&hints_len.to_le_bytes());
    put_i32(&mut b, timeout);
    b
}

fn sasl_auth(stream: &mut UnixStream) -> std::io::Result<()> {
    let uid = unsafe { libc::geteuid() }.to_string();
    let hex_uid: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
    stream.write_all(format!("\0AUTH EXTERNAL {hex_uid}\r\n").as_bytes())?;
    let mut line = Vec::with_capacity(64);
    let mut byte = [0u8; 1];
    while line.len() < 512 {
        stream.read_exact(&mut byte)?;
        line.push(byte[0]);
        if line.ends_with(b"\r\n") {
            break;
        }
    }
    if !line.starts_with(b"OK ") {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "dbus auth rejected"));
    }
    stream.write_all(b"BEGIN\r\n")
}

/// Reads up to the reply to our call: true for a method return, false for
/// an error reply.
fn read_reply(stream: &mut UnixStream) -> std::io::Result<bool> {
    for _ in 0..8 {
        let mut head = [0u8; 16];
        stream.read_exact(&mut head)?;
        let msg_type = head[1];
        let (body_len, fields_len) = match head[0] {
            b'l' => (
                u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize,
                u32::from_le_bytes([head[12], head[13], head[14], head[15]]) as usize,
            ),
            b'B' => (
                u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize,
                u32::from_be_bytes([head[12], head[13], head[14], head[15]]) as usize,
            ),
            _ => return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "bad dbus endian")),
        };
        let header_end = (16usize.saturating_add(fields_len).saturating_add(7)) & !7;
        let rest = (header_end - 16).saturating_add(body_len);
        if rest > 64 * 1024 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "dbus reply too large"));
        }
        let mut buf = vec![0u8; rest];
        stream.read_exact(&mut buf)?;
        match msg_type {
            2 => return Ok(true),
            3 => return Ok(false),
            _ => continue,
        }
    }
    Err(std::io::Error::other("no dbus method return"))
}

/// The error carries whether the notification surely was not shown: the
/// failure came before Notify went out, or the bus answered it with an error
/// (no notification daemon yet). After a lost reply it may be on screen.
fn send_notification_to(
    socket: &Path,
    app: &str,
    summary: &str,
    body_text: &str,
    hints: &[(String, String)],
    timeout: i32,
) -> Result<(), (std::io::Error, bool)> {
    let unsent = |e: std::io::Error| (e, true);
    let error_reply = || std::io::Error::other("dbus error reply");
    let mut stream = UnixStream::connect(socket).map_err(unsent)?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    sasl_auth(&mut stream).map_err(unsent)?;

    let hello = dbus_call(1, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "Hello", "", &[]);
    stream.write_all(&hello).map_err(unsent)?;
    if !read_reply(&mut stream).map_err(unsent)? {
        return Err((error_reply(), true));
    }

    let body = notify_body(app, summary, body_text, hints, timeout);
    let notify = dbus_call(
        2,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
        "Notify",
        "susssasa{sv}i",
        &body,
    );
    stream.write_all(&notify).map_err(|e| (e, false))?;
    match read_reply(&mut stream) {
        Ok(true) => Ok(()),
        Ok(false) => Err((error_reply(), true)),
        Err(e) => Err((e, false)),
    }
}

pub(crate) fn send_notification(
    app: &str,
    summary: &str,
    body_text: &str,
    hints: &[(String, String)],
    timeout: i32,
) -> std::io::Result<()> {
    send_notification_to(&session_bus_path(), app, summary, body_text, hints, timeout).map_err(|(e, _)| e)
}

// ---- watcher loop --------------------------------------------------------

const IDLE_TIMEOUT: Duration = Duration::from_secs(9 * 60);
/// At most this many body previews per batch: a burst after a resume must not
/// turn into dozens of fetches.
const MAX_PREVIEWS: usize = 3;
const MAX_CODE_NOTIFICATIONS: usize = 3;
/// How old mail that is already read may be for its code to be announced.
const SEEN_CODE_SECS: u64 = 5 * 60;
/// Retries of a keyring that is not unlocked yet at login.
const KEYRING_TRIES: u32 = 24;
const KEYRING_RETRY: Duration = Duration::from_secs(5);
/// A login refused after earlier ones worked is retried, slowly, for about a
/// day (see `run`).
const AUTH_RETRY_FIRST: Duration = Duration::from_secs(10 * 60);
const AUTH_RETRY_MAX: Duration = Duration::from_secs(60 * 60);
const AUTH_RETRIES: u32 = 30;
/// Online Accounts is asked again sooner: it costs no refused login.
const ONLINE_RETRY_FIRST: Duration = Duration::from_secs(if cfg!(debug_assertions) { 1 } else { 10 });
const ONLINE_RETRY_MAX: Duration = Duration::from_secs(10 * 60);

fn domain_of(s: &Summary) -> String {
    s.from.first().and_then(|p| p.email.rsplit_once('@')).map(|(_, d)| d.to_string()).unwrap_or_default()
}

fn notify_plain(state: &State, delivery: &Delivery, mail: &[&Summary]) {
    if let Some((summary, body, open_uid)) = plain_note(delivery, mail) {
        notify(state, summary, body, open_uid);
    }
}

/// Remembers the codes and returns the notifications to post and the code
/// to put on the clipboard. Codes are kept even when nothing is posted, so
/// a later click (or one on a notification still on screen) can copy them.
fn plan_codes(
    state: &mut State,
    delivery: &Delivery,
    found: &[(&Summary, String)],
    now: u64,
) -> (Vec<CodeNote>, Option<String>) {
    for (s, code) in found {
        state.remember_code(s.uid, code.clone(), now);
    }
    let notes = if delivery.post {
        found
            .iter()
            .map(|(s, code)| {
                let (summary, body) =
                    code_note(&state.email, &sender(s), &domain_of(s), &s.subject, code, delivery.show_code);
                CodeNote { summary, body, uid: s.uid }
            })
            .collect()
    } else {
        Vec::new()
    };
    // One clipboard: the newest code wins.
    let copy = found.last().filter(|_| delivery.copy_code).map(|(_, code)| code.clone());
    (notes, copy)
}

/// Codes go to the 0600 state file before their notification: clicking it
/// reads the code from there.
fn notify_codes(state: &mut State, delivery: &Delivery, found: &[(&Summary, String)]) {
    if found.is_empty() {
        return;
    }
    let (notes, copy) = plan_codes(state, delivery, found, now_secs());
    save_state(state);
    for note in notes {
        notify_code(state, note);
    }
    if let Some(code) = copy {
        pipe_to_wl_copy(&code);
    }
}

/// New mail by what its notification waits for.
#[derive(Default)]
struct Batch<'a> {
    /// The subject already states the code.
    with_code: Vec<(&'a Summary, String)>,
    /// The start of the body has to be read first.
    to_read: Vec<&'a Summary>,
    plain: Vec<&'a Summary>,
}

/// Mail read on the phone or in the window before the server announced it
/// needs no notification, but its code may still be waited for here.
fn sort_batch(new: &[Summary], now: u64) -> Batch<'_> {
    let fresh = |s: &Summary| u64::try_from(s.timestamp).is_ok_and(|at| now.abs_diff(at) < SEEN_CODE_SECS);
    let mut mail: Vec<&Summary> = new.iter().filter(|s| !s.seen || fresh(s)).collect();
    let mut batch = Batch::default();
    // Any subject may hide a code. In a burst only the likely ones are read,
    // so the other mail keeps to one notification.
    let few = mail.len() <= MAX_PREVIEWS;
    // The few places of either kind go to unread mail first, and to the
    // newest: of several codes the last one is the one that works.
    mail.sort_by_key(|s| (s.seen, std::cmp::Reverse(s.uid)));
    for s in mail {
        match otp::stated_code(&s.subject) {
            Some(code) if batch.with_code.len() < MAX_CODE_NOTIFICATIONS => batch.with_code.push((s, code)),
            None if batch.to_read.len() < MAX_PREVIEWS && (few || otp::is_likely(&s.subject)) => batch.to_read.push(s),
            _ if !s.seen => batch.plain.push(s),
            _ => {}
        }
    }
    batch.with_code.sort_by_key(|(s, _)| s.uid);
    batch.to_read.sort_by_key(|s| s.uid);
    batch.plain.sort_by_key(|s| s.uid);
    batch
}

/// Some mail states its code in the subject. Otherwise the start of the body
/// is read, without marking it read. Everything that needs no body is
/// announced first.
fn announce(mailbox: &mut Mailbox, state: &mut State, new: &[Summary]) {
    // Read afresh each time, so a change applies to the next notification.
    let delivery = delivery(&Settings::load(), &state.email, local_minutes());
    let batch = sort_batch(new, now_secs());
    notify_codes(state, &delivery, &batch.with_code);
    notify_plain(state, &delivery, &batch.plain);
    if batch.to_read.is_empty() {
        return;
    }
    let uids: Vec<u32> = batch.to_read.iter().map(|s| s.uid).collect();
    let previews = mailbox.fetch_previews(INBOX, &uids).unwrap_or_default();
    let mut found = Vec::new();
    let mut without = Vec::new();
    for s in batch.to_read {
        let code = match previews.iter().find(|(uid, _)| *uid == s.uid) {
            Some((_, raw)) => message::find_code(&s.subject, raw),
            None => otp::find_code(&s.subject, &[]),
        };
        match code {
            Some(code) => found.push((s, code)),
            None if !s.seen => without.push(s),
            None => {}
        }
    }
    notify_codes(state, &delivery, &found);
    notify_plain(state, &delivery, &without);
}

/// INBOX is still selected right after `poll_new`. A failed count only means
/// the widget keeps its last number.
fn record_unread(mailbox: &mut Mailbox, state: &State, email: &str) {
    if let Ok(n) = mailbox.unseen_in_selected() {
        crate::unread::record(&state.account, email, n);
    }
}

fn check(mailbox: &mut Mailbox, state: &mut State, email: &str) -> Result<(), MailError> {
    if state.prune_codes(now_secs()) {
        save_state(state);
    }
    let baseline = (state.email == email && state.uidvalidity != 0).then_some((state.uidvalidity, state.last_uid));
    let new = mailbox.poll_new(INBOX, baseline)?;
    if baseline.is_none() || new.uidvalidity != state.uidvalidity {
        // First run, or the server renumbered the folder: start from now.
        state.email = email.to_string();
        state.uidvalidity = new.uidvalidity;
        state.last_uid = new.uidnext.saturating_sub(1);
        state.codes.clear();
        save_state(state);
        record_unread(mailbox, state, email);
        return Ok(());
    }
    // Every UID below the SELECT's UIDNEXT existed then and was just fetched
    // (or had already left the inbox): none of them needs looking at again.
    let newest = new.messages.iter().map(|s| s.uid).max().unwrap_or(0);
    let last_uid = state.last_uid.max(newest).max(new.uidnext.saturating_sub(1));
    if last_uid != state.last_uid {
        state.last_uid = last_uid;
        save_state(state);
    }
    record_unread(mailbox, state, email);
    if !new.messages.is_empty() {
        announce(mailbox, state, &new.messages);
    }
    Ok(())
}

/// The keyring may still be locked right after login: give it a while.
fn keyring_password(account: &config::Account) -> Option<String> {
    for attempt in 1..=KEYRING_TRIES {
        if let Ok(Some(password)) = signin::credential(account) {
            return Some(password);
        }
        if attempt < KEYRING_TRIES {
            std::thread::sleep(KEYRING_RETRY);
        }
    }
    None
}

pub fn run() -> i32 {
    let entries = match accounts::lock().and_then(|_lock| Accounts::load()) {
        Ok(a) if !a.accounts.is_empty() => a.accounts,
        Ok(_) => return 2,
        Err(e) => { eprintln!("omamail watch: could not load accounts: {e}"); return 1; }
    };
    liveness::start();
    let workers: Vec<_> = entries.into_iter().map(|e| std::thread::spawn(move || watch_account(e))).collect();
    workers.into_iter().map(|w| w.join().unwrap_or(1)).max().unwrap_or(2)
}

fn watch_account(entry: Entry) -> i32 {
    let mut state = load_state(&entry);
    let account = entry.account;
    let Some(password) = keyring_password(&account) else {
        eprintln!("omamail watch: nothing in the keyring for {}", account.email);
        return 2;
    };
    let email = account.email.clone();
    let mut mailbox = Mailbox::new(account.clone(), password);
    let mut backoff = liveness::Backoff::new(300);
    let mut logged_in = false;
    let mut auth_failures = 0;
    loop {
        let kicks = liveness::kicks();
        let started = Instant::now();
        let result = check(&mut mailbox, &mut state, &email).and_then(|_| {
            logged_in = true;
            auth_failures = 0;
            mailbox.idle(IDLE_TIMEOUT, |wait| liveness::sleep(wait, kicks))
        });
        match result {
            Ok(_) => {
                if let Some(wait) = backoff.after_round(started.elapsed()) {
                    liveness::sleep(wait, kicks);
                }
            }
            // It may be too early after login, or be put right in the
            // desktop's own window, which nobody tells the watcher.
            Err(MailError::Auth(e)) if matches!(account.sign_in, SignIn::Online(_)) => {
                let wait = ONLINE_RETRY_FIRST.saturating_mul(1 << auth_failures.min(8)).min(ONLINE_RETRY_MAX);
                auth_failures += 1;
                eprintln!("omamail watch: {e}; retrying in {}s", wait.as_secs());
                std::thread::sleep(wait);
            }
            Err(MailError::Auth(_)) if !logged_in || auth_failures >= AUTH_RETRIES => {
                eprintln!("omamail watch: {} rejected the stored sign-in", account.service());
                return 3;
            }
            // It worked before: more likely a passing refusal (throttling, a
            // security check) than a revoked password. Retry slowly, with the
            // password as the keyring has it now.
            Err(MailError::Auth(_)) => {
                auth_failures += 1;
                let wait = AUTH_RETRY_FIRST.saturating_mul(1 << (auth_failures - 1).min(3)).min(AUTH_RETRY_MAX);
                eprintln!("omamail watch: {} refused the login; retrying in {} min", account.service(), wait.as_secs() / 60);
                // Not cut short by network changes: refused logins must stay rare.
                std::thread::sleep(wait);
                if let Ok(Some(password)) = signin::credential(&account) {
                    mailbox = Mailbox::new(account.clone(), password);
                }
            }
            Err(e) => {
                let wait = backoff.next(e.is_offline());
                eprintln!("omamail watch: {e}; retrying in {}s", wait.as_secs());
                if liveness::sleep(wait, kicks) {
                    backoff.reset();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn quiet_hours_wrap_midnight() {
        assert!(in_quiet(true, 1320, 450, 1380));
        assert!(in_quiet(true, 1320, 450, 300));
        assert!(!in_quiet(true, 1320, 450, 600));
        assert!(in_quiet(true, 540, 1020, 600));
        assert!(!in_quiet(true, 540, 1020, 1020));
        assert!(!in_quiet(false, 1320, 450, 1380));
        assert!(!in_quiet(true, 600, 600, 600));
    }

    #[test]
    fn delivery_follows_settings() {
        let mut s = Settings::default();
        let d = delivery(&s, "a@x.com", 600);
        assert_eq!(d, Delivery { post: true, show_code: true, copy_code: false });
        s.notify.off = vec!["a@x.com".into()];
        s.notify.copy_code = true;
        assert_eq!(delivery(&s, "A@X.com", 600), Delivery { post: false, show_code: true, copy_code: false });
        assert!(delivery(&s, "b@x.com", 600).copy_code);
        s.notify.off.clear();
        s.notify.quiet = crate::settings::Quiet { on: true, from: 540, to: 1020 };
        assert_eq!(delivery(&s, "a@x.com", 600), Delivery { post: false, show_code: true, copy_code: false });
        assert!(delivery(&s, "a@x.com", 1100).post);
        s.notify.quiet.on = false;
        s.notify.show_code = false;
        assert_eq!(delivery(&s, "a@x.com", 600), Delivery { post: true, show_code: false, copy_code: true });
    }

    fn mail(uid: u32, name: &str, subject: &str) -> Summary {
        Summary {
            uid,
            from: vec![crate::mailbox::Person { name: name.into(), email: "noreply@bank.com".into() }],
            to: Vec::new(),
            subject: subject.into(),
            timestamp: 0,
            seen: false,
            flagged: false,
            attachment: false,
        }
    }

    #[test]
    fn a_code_is_announced_even_when_its_mail_was_already_read() {
        let now = 1_800_000_000;
        let at = |mut m: Summary, ago: i64, seen: bool| {
            (m.timestamp, m.seen) = (now as i64 - ago, seen);
            m
        };
        let uids = |mail: &[&Summary]| mail.iter().map(|s| s.uid).collect::<Vec<_>>();
        let new = [
            at(mail(1, "Bank", "Your code is 482913"), 40, true),
            at(mail(2, "Bank", "Your single-use code"), 40, true),
            at(mail(3, "Bank", "Your code is 551902"), 3600, true),
            at(mail(4, "Bank", "Your single-use code"), 3600, true),
            at(mail(5, "Friend", "Lunch?"), 3600, true),
        ];
        let batch = sort_batch(&new, now);
        assert_eq!(batch.with_code.iter().map(|(s, code)| (s.uid, code.as_str())).collect::<Vec<_>>(), [(1, "482913")]);
        assert_eq!(uids(&batch.to_read), [2]);
        assert!(batch.plain.is_empty(), "mail that was read needs no notification");
    }

    #[test]
    fn any_subject_may_hide_a_code_but_a_burst_is_not_read_through() {
        let uids = |mail: &[&Summary]| mail.iter().map(|s| s.uid).collect::<Vec<_>>();
        let few = [mail(1, "Shop", "Welcome!"), mail(2, "Friend", "Lunch?")];
        let batch = sort_batch(&few, 0);
        assert_eq!((uids(&batch.to_read), uids(&batch.plain)), (vec![1, 2], vec![]));
        let many = [
            mail(1, "Shop", "Welcome!"),
            mail(2, "Friend", "Lunch?"),
            mail(3, "Bank", "Your sign-in link"),
            mail(4, "News", "This week"),
        ];
        let batch = sort_batch(&many, 0);
        assert_eq!((uids(&batch.to_read), uids(&batch.plain)), (vec![3], vec![1, 2, 4]));
    }

    #[test]
    fn in_a_burst_the_newest_unread_codes_come_first() {
        let read = |mut m: Summary| {
            (m.seen, m.timestamp) = (true, 0);
            m
        };
        let new = [
            mail(1, "Bank", "Your code is 111222"),
            mail(2, "Bank", "Your code is 222333"),
            mail(3, "Bank", "Your sign-in code"),
            mail(4, "Bank", "Your code is 444555"),
            mail(5, "Bank", "Your code is 555666"),
            read(mail(6, "Bank", "Your code is 666777")),
        ];
        let batch = sort_batch(&new, 0);
        assert_eq!(batch.with_code.iter().map(|(s, _)| s.uid).collect::<Vec<_>>(), [2, 4, 5]);
        assert_eq!(batch.to_read.iter().map(|s| s.uid).collect::<Vec<_>>(), [3]);
        assert_eq!(batch.plain.iter().map(|s| s.uid).collect::<Vec<_>>(), [1]);
        // Mail that only may have a code takes no place from one that has.
        let new = [
            mail(1, "Bank", "Your code is 111222"),
            mail(2, "Shop", "Verify your address"),
            mail(3, "News", "Confirm your subscription"),
            mail(4, "Forum", "Reset your password"),
        ];
        let batch = sort_batch(&new, 0);
        assert_eq!((batch.with_code.len(), batch.to_read.len(), batch.plain.len()), (1, 3, 0));
    }

    #[test]
    fn a_number_that_only_says_what_the_code_is_for_does_not_replace_the_text() {
        let new = [mail(1, "Host", "Your login code for server 5512")];
        let batch = sort_batch(&new, 0);
        assert!(batch.with_code.is_empty());
        assert_eq!(batch.to_read.len(), 1);
    }

    #[test]
    fn a_hidden_code_shows_nowhere_in_the_notification() {
        for subject in ["Your code is 482913", "Your code is 482 913", "Your code is 482-913", "Code 48\u{200b}2913", "Code ４８２９１３"] {
            let (summary, body) = code_note("me@x.com", "Bank 482913", "bank.com", subject, "482913", false);
            for text in [&summary, &body] {
                let digits: String = text.chars().map(crate::otp::plain_char).filter(char::is_ascii_digit).collect();
                assert!(!digits.contains("482913"), "{subject}: {text}");
                assert!(!text.contains("482"), "{subject}: {text}");
            }
            assert!(body.contains("••••••"), "{body}");
            assert!(body.contains("Verification code"));
        }
        let (_, body) = code_note("me@x.com", "Bank", "bank.com", "Code: aB12cD", "aB12cD", false);
        assert!(!body.contains("aB12cD"), "{body}");
        let (summary, body) = code_note("me@x.com", "Bank", "bank.com", "Your code is 482913", "482913", true);
        assert_eq!(summary, "Bank");
        assert!(body.contains("<b>482913</b>"));
        assert!(body.contains("Your code is 482913"));
    }

    #[test]
    fn codes_are_kept_for_a_click_when_nothing_is_posted() {
        let mut state = State { account: "acct".into(), email: "me@x.com".into(), uidvalidity: 7, ..State::default() };
        let quiet = Delivery { post: false, show_code: true, copy_code: false };
        let m = mail(42, "Bank", "Your code is 482913");
        let (notes, copy) = plan_codes(&mut state, &quiet, &[(&m, "482913".into())], 1000);
        assert!(notes.is_empty());
        assert_eq!(copy, None);
        // What save_state writes, as click("copy", …) reads it back.
        let bytes = serde_json::to_vec(&state).unwrap();
        let mut stored = parse_state(&bytes, "acct", "me@x.com");
        assert_eq!(stored.uidvalidity, 7);
        assert_eq!(stored.code_for(42, 1001).as_deref(), Some("482913"));
        assert_eq!(parse_state(&bytes, "acct", "other@x.com").code_for(42, 1001), None);
    }

    #[test]
    fn posted_codes_follow_show_and_copy() {
        let mut state = State { account: "acct".into(), email: "me@x.com".into(), uidvalidity: 7, ..State::default() };
        let hidden = Delivery { post: true, show_code: false, copy_code: true };
        let (a, b) = (mail(1, "Bank", "Your code is 111222"), mail(2, "Shop", "Code 333444"));
        let (notes, copy) = plan_codes(&mut state, &hidden, &[(&a, "111222".into()), (&b, "333444".into())], 1000);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].uid, 1);
        assert!(!notes[0].body.contains("111222") && !notes[1].body.contains("333444"));
        assert_eq!(copy.as_deref(), Some("333444"), "the newest code wins the clipboard");
        assert_eq!(state.code_for(1, 1000).as_deref(), Some("111222"));
    }

    #[test]
    fn plain_mail_hides_a_code_it_could_not_announce() {
        let hidden = Delivery { post: true, show_code: false, copy_code: false };
        let m = mail(5, "Bank", "Your code is 482913");
        let (_, body, uid) = plain_note(&hidden, &[&m]).unwrap();
        assert_eq!(uid, Some(5));
        assert!(!body.contains("482913"), "{body}");
        let many = [&m, &m];
        let (_, body, uid) = plain_note(&hidden, &many).unwrap();
        assert_eq!(uid, None);
        assert!(!body.contains("482913"), "{body}");
        let shown = Delivery { show_code: true, ..hidden };
        assert!(plain_note(&shown, &[&m]).unwrap().1.contains("482913"));
        assert!(plain_note(&Delivery { post: false, ..shown }, &[&m]).is_none());
    }

    #[test]
    fn escapes_markup_in_subjects() {
        assert_eq!(markup_escape("<b>Sale</b> & more"), "&lt;b&gt;Sale&lt;/b&gt; &amp; more");
    }

    #[test]
    fn parses_session_bus_addresses() {
        assert_eq!(
            bus_socket_path(Some("unix:path=/run/user/1000/bus,guid=0123"), None, 1000),
            PathBuf::from("/run/user/1000/bus")
        );
        assert_eq!(
            bus_socket_path(Some("unix:abstract=/tmp/dbus-1;unix:path=/tmp/bus%201"), None, 1000),
            PathBuf::from("/tmp/bus 1")
        );
        assert_eq!(bus_socket_path(None, Some("/run/user/1000"), 1000), PathBuf::from("/run/user/1000/bus"));
        assert_eq!(bus_socket_path(None, None, 1000), PathBuf::from("/run/user/1000/bus"));
    }

    #[test]
    fn stored_codes_expire_and_cap() {
        let mut s = State::default();
        s.remember_code(1, "111111".into(), 100);
        assert_eq!(s.code_for(1, 100 + CODE_TTL_SECS - 1).as_deref(), Some("111111"));
        assert_eq!(s.code_for(1, 100 + CODE_TTL_SECS), None);
        for i in 0..15 {
            s.remember_code(i, format!("{i:06}"), 5000);
        }
        assert_eq!(s.codes.len(), MAX_STORED_CODES);
        assert_eq!(s.code_for(0, 5000), None);
        assert_eq!(s.code_for(14, 5000).as_deref(), Some("000014"));
    }

    #[test]
    fn retries_only_notifications_that_surely_were_not_shown() {
        let missing = std::env::temp_dir().join(format!("omamail-nobus-{}.sock", std::process::id()));
        assert!(matches!(send_notification_to(&missing, "Omamail", "s", "b", &[], -1), Err((_, true))));

        // The bus takes Notify and then goes silent: it may be on screen.
        let sock = std::env::temp_dir().join(format!("omamail-mute-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut seen = Vec::new();
            let mut b = [0u8; 1];
            while !seen.ends_with(b"BEGIN\r\n") {
                conn.read_exact(&mut b).unwrap();
                seen.push(b[0]);
                if seen.ends_with(b"\r\n") && !seen.ends_with(b"BEGIN\r\n") {
                    conn.write_all(b"OK 0123456789abcdef0123456789abcdef\r\n").unwrap();
                }
            }
            let mut head = [0u8; 16];
            conn.read_exact(&mut head).unwrap();
            let fields_len = u32::from_le_bytes([head[12], head[13], head[14], head[15]]) as usize;
            let rest = ((16 + fields_len + 7) & !7) - 16;
            conn.read_exact(&mut vec![0u8; rest]).unwrap();
            conn.write_all(&[b'l', 2, 1, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]).unwrap();
            // Swallow Notify, never answer; hang up after the client gives up.
            let _ = conn.read_to_end(&mut Vec::new());
        });
        let result = send_notification_to(&sock, "Omamail", "s", "b", &[], -1);
        assert!(matches!(result, Err((_, false))));
        let _ = server.join();
        let _ = std::fs::remove_file(&sock);
    }

    #[test]
    fn sends_notify_over_dbus_wire_protocol() {
        let sock = std::env::temp_dir().join(format!("omamail-dbus-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut auth = Vec::new();
            let mut b = [0u8; 1];
            while !auth.ends_with(b"BEGIN\r\n") {
                conn.read_exact(&mut b).unwrap();
                auth.push(b[0]);
                if auth.ends_with(b"\r\n") && !auth.ends_with(b"BEGIN\r\n") {
                    conn.write_all(b"OK 0123456789abcdef0123456789abcdef\r\n").unwrap();
                }
            }
            assert!(auth.starts_with(b"\0AUTH EXTERNAL "));

            // Read Hello (serial 1) and reply with METHOD_RETURN (type 2).
            let mut head = [0u8; 16];
            conn.read_exact(&mut head).unwrap();
            let fields_len = u32::from_le_bytes([head[12], head[13], head[14], head[15]]) as usize;
            let body_len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
            let rest = ((16 + fields_len + 7) & !7) - 16 + body_len;
            let mut hello_payload = vec![0u8; rest];
            conn.read_exact(&mut hello_payload).unwrap();
            conn.write_all(&[b'l', 2, 1, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]).unwrap();

            // Read Notify (serial 2) and reply with METHOD_RETURN.
            conn.read_exact(&mut head).unwrap();
            let fields_len = u32::from_le_bytes([head[12], head[13], head[14], head[15]]) as usize;
            let body_len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
            let header_rest = ((16 + fields_len + 7) & !7) - 16;
            let mut notify_header = vec![0u8; header_rest];
            let mut notify_body = vec![0u8; body_len];
            conn.read_exact(&mut notify_header).unwrap();
            conn.read_exact(&mut notify_body).unwrap();
            conn.write_all(&[b'l', 2, 1, 1, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0]).unwrap();
            notify_body
        });

        let hints = vec![("omarchy-glyph".to_string(), GLYPH.to_string())];
        send_notification_to(&sock, "Omamail", "Sender Name", "Private Subject", &hints, -1).unwrap();
        let body = server.join().unwrap();
        let _ = std::fs::remove_file(&sock);

        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("Omamail"));
        assert!(text.contains("Sender Name"));
        assert!(text.contains("Private Subject"));
        assert!(text.contains("omarchy-glyph"));
    }
}
