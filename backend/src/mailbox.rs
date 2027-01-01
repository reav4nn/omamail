use crate::config::{Account, SignIn};
use crate::liveness;
use crate::send::{BuiltDraft, DraftRef};
use crate::signin::{self, TokenError};
use crate::utf7;
use imap::types::{Fetch, Flag, UnsolicitedResponse};
use imap_proto::{MailboxDatum, Response, StatusAttribute};
use mail_parser::{Address, MessageParser};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Session = imap::Session<Stream>;

const HEADER_FETCH: &str =
    "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER.FIELDS (FROM TO SUBJECT DATE CONTENT-TYPE)])";
const RECIPIENT_FETCH: &str = "(UID BODY.PEEK[HEADER.FIELDS (TO CC)]<0.4096>)";
const NETWORK_TIMEOUT: Duration = Duration::from_secs(45);
/// Ending IDLE: the connection is dropped right after (see `idle`), so the
/// DONE reply only needs a short wait, and a dead link must not cost 45 s.
const DONE_TIMEOUT: Duration = Duration::from_secs(5);
/// Starting IDLE. "+ idling" comes within a round trip, but when an untagged
/// line ("* 5 EXISTS") arrives first, imap 2.4 reads on until the timeout.
const IDLE_START_TIMEOUT: Duration = Duration::from_secs(10);
/// Verification-code previews hold back their notification.
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(5);
/// Hard response caps for read-ahead (sizes query + body overhead).
const PREFETCH_SIZES_BYTES: usize = 64 * 1024;
const PREFETCH_OVERHEAD: usize = 64 * 1024;

/// How often to look for new mail where the server cannot tell (no IDLE).
const POLL_EVERY: Duration = Duration::from_secs(60);

/// Sidebar order. Gmail marks its system folders with RFC 6154 special-use
/// attributes; INBOX is matched by name.
const ROLE_ORDER: [&str; 8] = ["inbox", "flagged", "sent", "drafts", "all", "archive", "junk", "trash"];

/// What these folders are called where the server does not mark them, the
/// likeliest name first. The first one is also the name they are made with.
const ROLE_NAMES: [(&str, &[&str]); 5] = [
    ("sent", &["Sent", "Sent Messages", "Sent Items", "Sent Mail", "Отправленные", "Gesendet", "Gönderilmiş Öğeler", "Göndərilənlər"]),
    ("drafts", &["Drafts", "Draft", "Черновики", "Entwürfe", "Taslaklar", "Qaralamalar"]),
    ("archive", &["Archive", "Archives", "Архив", "Archiv", "Arşiv", "Arxiv"]),
    ("junk", &["Junk", "Spam", "Junk E-mail", "Junk Email", "Bulk", "Bulk Mail", "Спам", "Spamverdacht", "Gereksiz"]),
    ("trash", &["Trash", "Deleted", "Deleted Messages", "Deleted Items", "Bin", "Корзина", "Papierkorb", "Çöp Kutusu", "Zibil qutusu"]),
];

/// Shows a token in the place of a password (SASL XOAUTH2). A server that
/// refuses it first tells why, and waits for an empty answer to that.
struct Bearer {
    first: String,
    said: std::cell::Cell<bool>,
}

impl Bearer {
    fn new(user: &str, token: &str) -> Self {
        Bearer { first: format!("user={user}\x01auth=Bearer {token}\x01\x01"), said: false.into() }
    }
}

impl imap::Authenticator for Bearer {
    type Response = String;

    fn process(&self, _challenge: &[u8]) -> String {
        if self.said.replace(true) { String::new() } else { self.first.clone() }
    }
}

fn token_refused(service: &str, words: &str) -> String {
    match service {
        "Outlook" => "Outlook did not let Omamail read this mailbox. In Outlook on the web, open Settings > Mail > Forwarding and IMAP \
                      and turn on IMAP, then sign in again. At work or school the administrator decides."
            .into(),
        _ => format!("{service} did not accept the sign-in from Online Accounts: {}", display_text(without_code(words)).chars().take(200).collect::<String>()),
    }
}

#[derive(Clone, Copy)]
struct ReadBudget {
    plaintext_bytes: usize,
    wire_bytes: usize,
    deadline: Instant,
}

#[derive(Clone, Copy, Default)]
struct BudgetState {
    active: Option<ReadBudget>,
    restore_read: bool,
    restore_write: bool,
}

/// Raw TCP wrapper placed *under* rustls so every TLS record read/write (e.g.
/// fragmented records or NewSessionTicket floods) stays bound by the budget.
struct BudgetedTcp {
    tcp: TcpStream,
    budget: Arc<Mutex<BudgetState>>,
}

impl Read for BudgetedTcp {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut reader = &self.tcp;
        bounded_read(&mut reader, &self.tcp, &self.budget, true, buf)
    }
}

impl Write for BudgetedTcp {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut writer = &self.tcp;
        bounded_write(&mut writer, &self.tcp, &self.budget, buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut writer = &self.tcp;
        bounded_flush(&mut writer, &self.tcp, &self.budget)
    }
}

/// TLS stream whose read timeout never drops to "block forever". imap 2.4
/// clears the timeout only when IDLE ends, right before reading the DONE
/// reply, and the connection is not reused after IDLE: a short timeout there
/// bounds that one read.
pub struct Stream {
    inner: StreamOwned<ClientConnection, BudgetedTcp>,
    socket: TcpStream,
    budget: Arc<Mutex<BudgetState>>,
}

enum TimeoutKind {
    Read,
    Write,
}

fn prepare_timeout(
    socket: &TcpStream,
    budget: &Mutex<BudgetState>,
    kind: TimeoutKind,
) -> std::io::Result<Option<ReadBudget>> {
    let mut guard = budget.lock().unwrap_or_else(|e| e.into_inner());
    let active = guard.active;
    let flag = match kind {
        TimeoutKind::Read => &mut guard.restore_read,
        TimeoutKind::Write => &mut guard.restore_write,
    };
    let set = |d: Duration| match kind {
        TimeoutKind::Read => {
            let _ = socket.set_read_timeout(Some(d));
        }
        TimeoutKind::Write => {
            let _ = socket.set_write_timeout(Some(d));
        }
    };
    match active {
        Some(b) => {
            let now = Instant::now();
            if now >= b.deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "prefetch timed out",
                ));
            }
            set(b.deadline.saturating_duration_since(now).max(Duration::from_millis(1)));
            *flag = true;
            Ok(Some(b))
        }
        None => {
            if *flag {
                set(NETWORK_TIMEOUT);
                *flag = false;
            }
            Ok(None)
        }
    }
}

fn normalize_io_timeout(err: std::io::Error, bounded: bool) -> std::io::Error {
    if bounded && matches!(err.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) {
        std::io::Error::new(std::io::ErrorKind::TimedOut, err)
    } else {
        err
    }
}

fn bounded_read(
    reader: &mut impl Read,
    socket: &TcpStream,
    budget: &Mutex<BudgetState>,
    wire: bool,
    buf: &mut [u8],
) -> std::io::Result<usize> {
    let Some(b) = prepare_timeout(socket, budget, TimeoutKind::Read)? else {
        return reader.read(buf);
    };
    let remaining = if wire { b.wire_bytes } else { b.plaintext_bytes };
    if remaining == 0 && !buf.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "prefetch byte limit exceeded",
        ));
    }
    let cap = buf.len().min(remaining.saturating_add(1));
    let n = reader
        .read(&mut buf[..cap])
        .map_err(|e| normalize_io_timeout(e, true))?;
    if n == 0 {
        return Ok(0);
    }
    let mut guard = budget.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(active) = guard.active.as_mut() {
        let slot = if wire {
            &mut active.wire_bytes
        } else {
            &mut active.plaintext_bytes
        };
        if n > *slot {
            *slot = 0;
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "prefetch byte limit exceeded",
            ));
        }
        *slot -= n;
        if Instant::now() >= active.deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "prefetch timed out",
            ));
        }
    }
    Ok(n)
}

fn bounded_write(
    writer: &mut impl Write,
    socket: &TcpStream,
    budget: &Mutex<BudgetState>,
    buf: &[u8],
) -> std::io::Result<usize> {
    let active = prepare_timeout(socket, budget, TimeoutKind::Write)?;
    let n = writer
        .write(buf)
        .map_err(|e| normalize_io_timeout(e, active.is_some()))?;
    if let Some(b) = active && Instant::now() >= b.deadline {
        return Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "prefetch timed out",
        ));
    }
    Ok(n)
}

fn bounded_flush(
    writer: &mut impl Write,
    socket: &TcpStream,
    budget: &Mutex<BudgetState>,
) -> std::io::Result<()> {
    let active = prepare_timeout(socket, budget, TimeoutKind::Write)?;
    writer
        .flush()
        .map_err(|e| normalize_io_timeout(e, active.is_some()))?;
    if let Some(b) = active && Instant::now() >= b.deadline {
        return Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "prefetch timed out",
        ));
    }
    Ok(())
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        bounded_read(&mut self.inner, &self.socket, &self.budget, false, buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        bounded_write(&mut self.inner, &self.socket, &self.budget, buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        bounded_flush(&mut self.inner, &self.socket, &self.budget)
    }
}

impl imap::extensions::idle::SetReadTimeout for Stream {
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> imap::Result<()> {
        if let Ok(mut guard) = self.budget.lock() {
            guard.restore_read = false;
        }
        self.socket
            .set_read_timeout(timeout.or(Some(DONE_TIMEOUT)))
            .map_err(imap::Error::Io)
    }
}

#[derive(Debug)]
pub enum MailError {
    /// The sign-in was refused, with what to tell the user.
    Auth(String),
    /// No connection could be made at all (name lookup, TCP connect): the
    /// request never reached the server.
    Offline(String),
    Network(String),
    Server(String),
    Gone,
}

impl fmt::Display for MailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MailError::Auth(e) => f.write_str(e),
            MailError::Offline(e) | MailError::Network(e) => write!(f, "Network error: {e}"),
            MailError::Server(e) => write!(f, "Server error: {e}"),
            MailError::Gone => f.write_str("The message no longer exists on the server."),
        }
    }
}

impl From<imap::Error> for MailError {
    fn from(e: imap::Error) -> Self {
        match e {
            imap::Error::No(msg) | imap::Error::Bad(msg) => MailError::Server(msg),
            other => MailError::Network(other.to_string()),
        }
    }
}

impl MailError {
    fn is_connection(&self) -> bool {
        matches!(self, MailError::Offline(_) | MailError::Network(_))
    }

    pub fn is_offline(&self) -> bool {
        matches!(self, MailError::Offline(_))
    }
}

pub type MailResult<T> = Result<T, MailError>;

#[derive(Clone, Debug, Serialize)]
pub struct Folder {
    pub path: String,
    pub name: String,
    pub role: Option<&'static str>,
    pub unread: u32,
}

#[derive(Default)]
struct FolderListing {
    folders: Vec<Folder>,
    delimiter: Option<String>,
    unread: HashMap<String, u32>,
}

impl FolderListing {
    fn add(&mut self, path: &str, delim: &str, flags: Vec<&str>, gmail: bool) {
        let attrs: Vec<_> = flags.iter().map(|a| a.to_ascii_lowercase()).collect();
        if attrs
            .iter()
            .any(|a| a == "\\noselect" || a == "\\nonexistent")
        {
            return;
        }

        let role = if path.eq_ignore_ascii_case("INBOX") {
            Some("inbox")
        } else {
            attrs.iter().find_map(|a| match a.as_str() {
                "\\flagged" => Some("flagged"),
                "\\sent" => Some("sent"),
                "\\drafts" => Some("drafts"),
                "\\all" => Some("all"),
                "\\archive" if !gmail => Some("archive"),
                "\\junk" => Some("junk"),
                "\\trash" => Some("trash"),
                "\\important" => Some("important"),
                _ => None,
            })
        };
        if role == Some("important") {
            return;
        }
        self.delimiter = Some(delim.to_string());
        let mut name = if role == Some("inbox") {
            "Inbox".to_string()
        } else {
            utf7::decode(path)
        };
        // Some servers keep every folder inside the inbox.
        let prefix = format!("{}{delim}", if gmail { "[Gmail]" } else { "INBOX" });
        if let Some(stripped) = name.strip_prefix(&prefix) {
            name = stripped.to_string();
        }
        self.folders.push(Folder {
            path: path.to_string(),
            name,
            role,
            unread: 0,
        });
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    pub uid: u32,
    pub from: Vec<Person>,
    #[serde(default)]
    pub to: Vec<Person>,
    pub subject: String,
    pub timestamp: i64,
    pub seen: bool,
    pub flagged: bool,
    pub attachment: bool,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub messages: Vec<Summary>,
    pub total: u32,
    /// UIDVALIDITY of the selected folder. Zero when this page did not come
    /// from a SELECT. Headers saved under another value are a different
    /// mailbox and must not be mixed into the list.
    pub uidvalidity: u32,
}

/// Sender-controlled text shown next to addresses: drops control and
/// invisible bidi/zero-width characters that could make "<evil@x>" render
/// as something else.
pub fn display_text(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .collect()
}

/// Also the line and paragraph separators: not control characters, but Qt
/// breaks the line at them even in plain text.
pub fn is_format_char(c: char) -> bool {
    matches!(c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{1BCA0}'..='\u{1BCA3}'
        | '\u{1D173}'..='\u{1D17A}' | '\u{E0001}' | '\u{E0020}'..='\u{E007F}')
}

pub fn people(address: Option<&Address>) -> Vec<Person> {
    address
        .map(|a| {
            a.iter()
                .map(|addr| Person {
                    name: display_text(addr.name().unwrap_or_default()),
                    // Shown too, alone when there is no name.
                    email: display_text(addr.address().unwrap_or_default()),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn summary(fetch: &Fetch) -> Option<Summary> {
    let uid = fetch.uid?;
    let header = fetch.header().unwrap_or_default();
    let parsed = MessageParser::new().parse_headers(header);
    let flags = fetch.flags();
    let timestamp = fetch
        .internal_date()
        .map(|d| d.timestamp())
        .or_else(|| {
            parsed
                .as_ref()
                .and_then(|m| m.date())
                .map(|d| d.to_timestamp())
        })
        .unwrap_or(0);
    let (from, to, subject, mixed) = match &parsed {
        Some(m) => (
            people(m.from()),
            people(m.to()),
            display_text(m.subject().unwrap_or_default()),
            m.root_part().headers.iter().any(|h| {
                h.name.as_str().eq_ignore_ascii_case("content-type")
                    && h.value.as_content_type().is_some_and(|ct| {
                        ct.ctype().eq_ignore_ascii_case("multipart")
                            && ct
                                .subtype()
                                .is_some_and(|s| s.eq_ignore_ascii_case("mixed"))
                    })
            }),
        ),
        None => (vec![], vec![], String::new(), false),
    };
    Some(Summary {
        uid,
        from,
        to,
        subject,
        timestamp,
        seen: flags.contains(&Flag::Seen),
        flagged: flags.contains(&Flag::Flagged),
        attachment: mixed,
    })
}

/// The list rows of a HEADER_FETCH reply, newest first. imap 2.4 mixes
/// unsolicited FETCH responses (a flag change made elsewhere, without
/// headers) into the result: they are not rows of their own.
fn listed(fetches: &[Fetch]) -> Vec<Summary> {
    let mut messages: Vec<Summary> = fetches
        .iter()
        .filter(|f| f.header().is_some())
        .filter_map(summary)
        .collect();
    messages.sort_by_key(|m| std::cmp::Reverse(m.uid));
    messages.dedup_by_key(|m| m.uid);
    messages
}

pub fn uid_set(uids: &[u32]) -> MailResult<String> {
    let mut sorted: Vec<u32> = uids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    if sorted.is_empty() || sorted.contains(&0) {
        return Err(MailError::Server("No messages selected".into()));
    }
    Ok(sorted
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(","))
}

/// Line breaks or NUL would end the IMAP command early and start another.
fn quote(value: &str) -> MailResult<String> {
    if value.contains(['\r', '\n', '\0']) {
        return Err(MailError::Server("Invalid characters in name".into()));
    }
    Ok(format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// Parses `* STATUS "name" (UNSEEN 3 UIDNEXT 9)` lines. imap 2.4 routes STATUS
/// data to the unsolicited channel, so the raw response is read instead.
fn status_value(raw: &[u8], key: &str) -> Option<u32> {
    let text = String::from_utf8_lossy(raw);
    let needle = format!("{key} ");
    let line = text.lines().find(|l| l.starts_with("* STATUS"))?;
    let start = line.rfind('(')?;
    let items = &line[start..];
    let pos = items.find(&needle)?;
    items[pos + needle.len()..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .ok()
}

/// Where moved messages landed: the target folder's UIDVALIDITY and the
/// messages' UIDs there.
#[derive(Debug, PartialEq)]
pub struct Moved {
    pub uidvalidity: u32,
    pub uids: Vec<u32>,
}

/// The other messages of one, as Gmail groups them, in All Mail (which has
/// the sent replies too).
#[derive(Debug, Serialize)]
pub struct Conversation {
    pub folder: String,
    pub uidvalidity: u32,
    /// The UID there of the message that was asked about.
    #[serde(rename = "self")]
    pub this: u32,
    /// Oldest first.
    pub messages: Vec<Summary>,
}

/// The number after `key` in the FETCH reply for `uid`, without literals.
/// Other FETCH lines can come first: the server reports flag changes made
/// elsewhere in the reply to any command.
fn fetched_number(raw: &[u8], uid: u32, key: &str) -> Option<u64> {
    let text = String::from_utf8_lossy(raw);
    text.lines()
        .filter(|l| l.starts_with("* ") && l.contains(" FETCH ("))
        .find(|l| fetch_item(l, "UID") == Some(uid.into()))
        .and_then(|l| fetch_item(l, key))
}

/// The number after `key` in one FETCH line: a whole item name, not the end
/// of a longer one, followed by digits.
fn fetch_item(line: &str, key: &str) -> Option<u64> {
    line.match_indices(&format!("{key} "))
        .filter(|(i, _)| line[..*i].ends_with(['(', ' ']))
        .find_map(|(i, _)| {
            let rest = &line[i + key.len() + 1..];
            let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            rest[..end].parse().ok()
        })
}

/// Reads `* OK [COPYUID <validity> <from> <to>]` (RFC 4315) from a MOVE
/// reply. Anything unexpected (no such line, sets of different sizes, a UID
/// that was not asked for) gives None: no undo rather than a wrong one.
fn copy_uid(raw: &[u8], asked: &[u32]) -> Option<Moved> {
    const PREFIX: &str = "* OK [COPYUID ";
    let text = String::from_utf8_lossy(raw);
    let line = text.lines().find(|l| {
        l.get(..PREFIX.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(PREFIX))
    })?;
    let code = &line[PREFIX.len()..];
    let code = &code[..code.find(']')?];
    let mut parts = code.split(' ');
    let uidvalidity: u32 = parts.next()?.parse().ok()?;
    let from = expand_uids(parts.next()?, asked.len())?;
    let to = expand_uids(parts.next()?, asked.len())?;
    let sound = uidvalidity != 0
        && parts.next().is_none()
        && from.len() == to.len()
        && from.iter().all(|u| asked.contains(u));
    sound.then_some(Moved {
        uidvalidity,
        uids: to,
    })
}

/// How to find moved messages in their new folder (see `Mailbox::landing`).
enum Landing {
    /// Their UIDs there, found before the move.
    Known(Moved),
    /// Their marks, and the target's UIDNEXT before the move.
    Above(Vec<Mark>, u32),
    Unknown,
}

/// What tells a message apart in another folder. The Message-ID finds it,
/// but comes from the mail: it repeats, and HEADER search matches
/// substrings. Every copy of the message also keeps its arrival time and
/// size, which a namesake would have to match to the second and the byte.
struct Mark {
    id: String,
    date: i64,
    size: u32,
}

/// Search results checked against a mark; more is not a usable answer.
const MARK_CANDIDATES: usize = 16;

/// A candidate's UID, INTERNALDATE (Unix seconds) and RFC822.SIZE.
type Seen = (u32, i64, u32);

/// The one candidate that matches `mark`, if exactly one does.
fn only_match(seen: &[Seen], mark: &Mark) -> Option<u32> {
    let mut same: Vec<u32> = seen
        .iter()
        .filter(|(_, date, size)| *date == mark.date && *size == mark.size)
        .map(|(uid, _, _)| *uid)
        .collect();
    same.sort_unstable();
    same.dedup();
    match same.as_slice() {
        [uid] => Some(*uid),
        _ => None,
    }
}

/// The Message-ID from a `HEADER.FIELDS (MESSAGE-ID)` fetch. It comes from
/// the mail, so only a plain `<...>` of printable ASCII is used: it goes
/// back to the server in a SEARCH.
fn message_id(header: &[u8]) -> Option<String> {
    const NAME: &str = "message-id:";
    let text = String::from_utf8_lossy(header)
        .replace("\r\n ", " ")
        .replace("\r\n\t", " ");
    let line = text.lines().find(|l| {
        l.get(..NAME.len())
            .is_some_and(|n| n.eq_ignore_ascii_case(NAME))
    })?;
    let value = line[NAME.len()..].trim();
    let plain = (3..=250).contains(&value.len())
        && value.starts_with('<')
        && value.ends_with('>')
        && value
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\');
    plain.then(|| value.to_string())
}

/// The UIDs of a set such as `4:6,9`, or None for a malformed set or one
/// with more than `max` UIDs (a range is never expanded past that).
fn expand_uids(set: &str, max: usize) -> Option<Vec<u32>> {
    let mut uids = Vec::new();
    for part in set.split(',') {
        let (a, b) = match part.split_once(':') {
            Some((a, b)) => (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?),
            None => {
                let n = part.parse::<u32>().ok()?;
                (n, n)
            }
        };
        let (lo, hi) = (a.min(b), a.max(b));
        if lo == 0 || (hi - lo) as usize >= max.saturating_sub(uids.len()) {
            return None;
        }
        uids.extend(lo..=hi);
    }
    Some(uids)
}

/// Only the most recently listed folders need sizes for read-ahead. A UID
/// identifies one immutable message within a folder and UIDVALIDITY.
const SIZE_FOLDERS: usize = 16;
const SIZES_PER_FOLDER: usize = 1024;

struct FolderSizes {
    path: String,
    validity: u32,
    by_uid: HashMap<u32, u32>,
}

/// One IMAP connection. Not shared between threads: each thread owns its own.
pub struct Mailbox {
    account: Account,
    password: String,
    session: Option<Session>,
    selected: Option<String>,
    capabilities: HashSet<String>,
    folders: Option<Vec<Folder>>,
    /// What stands between the names in a folder's path.
    delimiter: String,
    uidvalidity: u32,
    /// Per-folder sender/subject index for substring search (see `search`).
    indexes: HashMap<String, HeaderIndex>,
    sizes: VecDeque<FolderSizes>,
    pub exists: u32,
    pub uidnext: u32,
    /// The server announced new messages (EXISTS) in a reply to some other
    /// command since the last SELECT: IDLE would not report them again.
    arrived: bool,
    /// IDLE starts that failed in a row (see `idle`).
    idle_start_failures: u32,
    /// The connection's socket, registered so a resume or network change can
    /// cut a blocked read short (see liveness.rs).
    tracked: Option<liveness::Tracked>,
    cancel: Option<Arc<liveness::SocketCancel>>,
    /// The address that worked last time, tried first: where IPv6 is
    /// configured but goes nowhere, every reconnect would wait for it.
    preferred: Option<SocketAddr>,
    tls: Option<Arc<ClientConfig>>,
    /// Whether the last connection was over TLS 1.3.
    pub knows_tls13: bool,
    capabilities_known: bool,
    read_budget: Arc<Mutex<BudgetState>>,
}

/// New mail in a folder, from one SELECT (see `poll_new`).
pub struct NewMail {
    pub uidvalidity: u32,
    pub uidnext: u32,
    /// Messages with a UID above the given one, oldest first.
    pub messages: Vec<Summary>,
}

impl Mailbox {
    pub fn new(account: Account, password: String) -> Self {
        Mailbox {
            account,
            password,
            session: None,
            selected: None,
            capabilities: HashSet::new(),
            folders: None,
            delimiter: "/".into(),
            uidvalidity: 0,
            indexes: HashMap::new(),
            sizes: VecDeque::new(),
            exists: 0,
            uidnext: 0,
            arrived: false,
            idle_start_failures: 0,
            tracked: None,
            cancel: None,
            preferred: None,
            tls: None,
            knows_tls13: false,
            capabilities_known: false,
            read_budget: Arc::new(Mutex::new(BudgetState::default())),
        }
    }

    pub fn with_cancel(mut self, cancel: Arc<liveness::SocketCancel>) -> Self {
        self.cancel = Some(cancel);
        self
    }

    fn check_cancel(&self) -> MailResult<()> {
        if let Some(cancel) = &self.cancel {
            cancel.check().map_err(|e| MailError::Offline(e.to_string()))?;
        }
        Ok(())
    }

    pub fn connect(&mut self) -> MailResult<()> {
        let first = self.proof(None)?;
        match self.dial(&first) {
            // A token may be withdrawn before its time is over.
            Err(MailError::Auth(_)) if self.account.sign_in != SignIn::Password => {
                let next = self.proof(Some(&first))?;
                self.dial(&next)
            }
            result => result,
        }
    }

    /// The password, or the token that stands for it.
    fn proof(&self, refused: Option<&str>) -> MailResult<String> {
        signin::bearer(&self.account, &self.password, refused).map_err(|e| match e {
            TokenError::Refused(e) => MailError::Auth(e),
            TokenError::Passing(e) => MailError::Offline(e),
        })
    }

    fn dial(&mut self, proof: &str) -> MailResult<()> {
        self.close();
        self.check_cancel()?;
        let host = self.account.imap_host.clone();
        let mut addrs: Vec<SocketAddr> = (host.as_str(), self.account.imap_port)
            .to_socket_addrs()
            .map_err(|e| MailError::Offline(format!("{host}: {e}")))?
            .collect();
        // The address that worked last, then its family, then the rest.
        let preferred = self.preferred;
        addrs.sort_by_key(|a| {
            (
                Some(*a) != preferred,
                preferred.is_some_and(|p| p.is_ipv4() != a.is_ipv4()),
            )
        });
        // Try every address: a network with broken IPv6 must not cost a
        // full timeout before failing.
        let mut last = MailError::Offline(format!("{host}: no address"));
        let mut tcp = None;
        for addr in &addrs {
            self.check_cancel()?;
            match TcpStream::connect_timeout(addr, Duration::from_secs(10)) {
                Ok(t) => {
                    self.preferred = Some(*addr);
                    tcp = Some(t);
                    break;
                }
                Err(e) => last = MailError::Offline(format!("{host}: {e}")),
            }
        }
        let tcp = tcp.ok_or(last)?;
        tcp.set_read_timeout(Some(NETWORK_TIMEOUT)).ok();
        tcp.set_write_timeout(Some(NETWORK_TIMEOUT)).ok();
        liveness::keep_alive(&tcp);
        let tracked = liveness::Tracked::new(&tcp);
        if let Some(cancel) = &self.cancel {
            let socket = tracked.as_ref()
                .ok_or_else(|| MailError::Offline("Could not track IDLE socket".into()))?;
            cancel.track(socket).map_err(|e| MailError::Offline(e.to_string()))?;
        }
        self.tracked = tracked;
        match self.open_session(&host, tcp, proof) {
            Ok(session) => {
                self.session = Some(session);
                Ok(())
            }
            Err(e) => {
                // Close the registered duplicate too, or the half-open
                // socket lingers until the next attempt.
                self.tracked = None;
                Err(e)
            }
        }
    }

    /// TLS, greeting, LOGIN and (once) CAPABILITY over a fresh connection.
    fn open_session(&mut self, host: &str, mut tcp: TcpStream, proof: &str) -> MailResult<Session> {
        let tls = match &self.tls {
            Some(tls) => Arc::clone(tls),
            None => {
                // Loads the system CA bundle: once per process is enough.
                let tls = crate::tls::mail_client_config(self.account.tls12)
                    .map_err(|e| MailError::Network(e.to_string()))?;
                self.tls = Some(Arc::clone(&tls));
                tls
            }
        };
        let server_name = ServerName::try_from(host)
            .map_err(|e| MailError::Network(format!("Invalid host name {host}: {e}")))?
            .to_owned();
        let mut conn =
            ClientConnection::new(tls, server_name).map_err(|e| MailError::Network(e.to_string()))?;
        conn.complete_io(&mut tcp).map_err(|e| {
            MailError::Network(if e.to_string().contains("InvalidContentType") {
                // A greeting in plain text, as on port 143.
                format!("{host} does not use TLS on port {}. The port for IMAP over TLS is usually 993.", self.account.imap_port)
            } else {
                e.to_string()
            })
        })?;
        if conn.is_handshaking() {
            return Err(MailError::Network("TLS handshake timed out".into()));
        }
        self.knows_tls13 = conn.protocol_version() == Some(rustls::ProtocolVersion::TLSv1_3);
        let budget = Arc::new(Mutex::new(BudgetState::default()));
        self.read_budget = Arc::clone(&budget);
        let socket = tcp
            .try_clone()
            .map_err(|e| MailError::Network(e.to_string()))?;
        let wrapped_tcp = BudgetedTcp {
            tcp,
            budget: Arc::clone(&budget),
        };
        let stream = StreamOwned::new(conn, wrapped_tcp);
        let mut client = imap::Client::new(Stream {
            inner: stream,
            socket,
            budget,
        });
        client.read_greeting()?;
        let signed_in = match self.account.sign_in {
            SignIn::Password => client.login(self.account.imap_login(), proof),
            _ => client.authenticate("XOAUTH2", &Bearer::new(self.account.login(), proof)),
        };
        let mut session = signed_in
            .map_err(|(e, _)| match (e, self.account.service()) {
                (imap::Error::No(msg) | imap::Error::Bad(msg), service)
                    if self.account.sign_in != SignIn::Password && !is_passing(&msg) =>
                {
                    MailError::Auth(token_refused(service, &msg))
                }
                (imap::Error::No(msg) | imap::Error::Bad(msg), "Gmail") if is_auth_failure(&msg) => MailError::Auth(
                    "Gmail rejected the login. Check the address and that you used a 16-character app password.".into(),
                ),
                // Others say what is missing: an app password, IMAP access.
                (imap::Error::No(msg), service) if service != "Gmail" && !is_passing(&msg) => {
                    let words = display_text(without_code(&msg));
                    MailError::Auth(format!("{service} rejected the login: {}", words.chars().take(200).collect::<String>()))
                }
                (other, _) => MailError::from(other),
            })?;
        // The server's capabilities do not change between connections; asking
        // once saves a round trip on every reconnect.
        if !self.capabilities_known {
            let caps = session.capabilities()?;
            self.capabilities = [
                "MOVE", "UIDPLUS", "X-GM-EXT-1", "LITERAL+", "LITERAL-", "IDLE",
                "LIST-STATUS", "SPECIAL-USE",
            ]
            .into_iter()
            .filter(|c| caps.has_str(c))
            .map(String::from)
            .collect();
            // Outlook with IMAP turned off lets one in, and then says "User is
            // authenticated but not connected" to everything.
            if self.account.sign_in == SignIn::Microsoft
                && let Err(imap::Error::Bad(words) | imap::Error::No(words)) = session.examine("INBOX")
                && words.contains("not connected")
            {
                // It also happens for a while to mailboxes that are fine.
                return Err(MailError::Server(token_refused("Outlook", &words)));
            }
            self.capabilities_known = true;
        }
        Ok(session)
    }

    /// Whether a logged-in connection is open. The next command on a closed
    /// one first pays for TCP, TLS and LOGIN.
    pub fn is_connected(&self) -> bool {
        self.session.is_some()
    }

    /// Whether a connection nobody used for a while still answers. One that
    /// does not is dropped.
    pub fn answers(&mut self) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if let Some(t) = &self.tracked {
            t.set_read_timeout(DONE_TIMEOUT);
        }
        if session.noop().is_err() {
            self.poison();
            return false;
        }
        if let Some(t) = &self.tracked {
            t.set_read_timeout(NETWORK_TIMEOUT);
        }
        self.drain_unsolicited();
        true
    }

    pub fn close(&mut self) {
        if let Ok(mut guard) = self.read_budget.lock() {
            *guard = BudgetState::default();
        }
        if let Some(mut s) = self.session.take() {
            // A polite LOGOUT, but not a long wait on a dead connection.
            if let Some(t) = &self.tracked {
                t.set_read_timeout(DONE_TIMEOUT);
            }
            let _ = s.logout();
        }
        self.tracked = None;
        self.selected = None;
        self.sizes.clear();
    }

    /// Drops a connection whose stream can no longer be trusted, without
    /// talking to it: a late reply to a timed-out command would otherwise be
    /// read as the reply to the next one (imap 2.4 asserts on the tag).
    fn poison(&mut self) {
        self.session = None;
        self.tracked = None;
        self.selected = None;
        self.sizes.clear();
        if let Ok(mut b) = self.read_budget.lock() {
            *b = BudgetState::default();
        }
    }

    /// Runs one read-ahead command under a hard byte and time budget, without
    /// opening a connection or retrying on failure. Any error poisons the
    /// session so a partial or late reply cannot corrupt the next command.
    fn with_budget<T>(
        &mut self,
        plaintext_bytes: usize,
        wire_bytes: usize,
        deadline: Instant,
        op: impl FnOnce(&mut Self) -> MailResult<T>,
    ) -> MailResult<T> {
        if self.session.is_none() {
            return Err(MailError::Network("not connected".into()));
        }
        if Instant::now() >= deadline {
            return Err(MailError::Network("prefetch timed out".into()));
        }
        if let Ok(mut guard) = self.read_budget.lock() {
            *guard = BudgetState {
                active: Some(ReadBudget {
                    plaintext_bytes,
                    wire_bytes,
                    deadline,
                }),
                restore_read: false,
                restore_write: false,
            };
        }
        let result = op(self);
        match result {
            Ok(value) => {
                if let Some(t) = &self.tracked {
                    t.set_read_timeout(NETWORK_TIMEOUT);
                    t.set_write_timeout(NETWORK_TIMEOUT);
                    if let Ok(mut guard) = self.read_budget.lock() {
                        *guard = BudgetState::default();
                    }
                } else if let Ok(mut guard) = self.read_budget.lock() {
                    guard.active = None;
                }
                self.drain_unsolicited();
                Ok(value)
            }
            Err(e) => {
                self.poison();
                Err(e)
            }
        }
    }

    /// Clears the unsolicited responses collected during the last command,
    /// remembering whether they announced new messages.
    fn drain_unsolicited(&mut self) {
        let Some(s) = self.session.as_mut() else {
            return;
        };
        let mut arrived = false;
        while let Ok(r) = s.unsolicited_responses.try_recv() {
            arrived |= matches!(
                r,
                UnsolicitedResponse::Exists(_) | UnsolicitedResponse::Recent(_)
            );
        }
        self.arrived |= arrived;
    }

    fn has_capability(&self, name: &str) -> bool {
        self.capabilities.contains(name)
    }

    /// Whether folders are Gmail's labels: one message can be in several,
    /// and is in All Mail as well.
    pub fn is_gmail(&mut self) -> MailResult<bool> {
        if !self.capabilities_known {
            self.run(|_| Ok(()))?;
        }
        Ok(self.has_capability("X-GM-EXT-1"))
    }

    /// Runs `op`, reconnecting once if the server dropped the connection.
    fn run<T>(&mut self, mut op: impl FnMut(&mut Self) -> MailResult<T>) -> MailResult<T> {
        if self.session.is_none() {
            self.connect()?;
        }
        let result = match op(self) {
            Err(e) if e.is_connection() => {
                self.poison();
                self.connect()?;
                op(self)
            }
            other => other,
        };
        if matches!(result, Err(ref e) if e.is_connection()) {
            self.poison();
        }
        self.drain_unsolicited();
        result
    }

    fn session(&mut self) -> MailResult<&mut Session> {
        self.session
            .as_mut()
            .ok_or_else(|| MailError::Network("not connected".into()))
    }

    // ------------------------------------------------------------- folders

    /// LIST-STATUS interleaves folder names and counts. Match them by path,
    /// since status lines need not follow the corresponding name immediately.
    fn folder_listing(&mut self, combined: bool) -> MailResult<FolderListing> {
        let command = if !combined {
            r#"LIST "" "*""#
        } else if self.has_capability("SPECIAL-USE") {
            r#"LIST "" "*" RETURN (SPECIAL-USE STATUS (UNSEEN))"#
        } else {
            r#"LIST "" "*" RETURN (STATUS (UNSEEN))"#
        };
        let raw = match self.session()?.run_command_and_read_response(command) {
            Ok(raw) => raw,
            Err(imap::Error::Parse(_)) if combined => {
                // imap 2.4 may have stopped mid-reply. Let run reconnect and
                // use plain LIST on the new connection.
                self.capabilities.remove("LIST-STATUS");
                return Err(MailError::Network("invalid LIST-STATUS response".into()));
            }
            Err(imap::Error::Bad(words)) if combined => {
                // Not understood, so don't ask again. A NO may pass.
                self.capabilities.remove("LIST-STATUS");
                return Err(MailError::Server(words));
            }
            Err(e) => return Err(e.into()),
        };
        let gmail = self.has_capability("X-GM-EXT-1");
        let mut listing = FolderListing::default();
        let mut rest = raw.as_slice();
        while !rest.is_empty() {
            let (next, response) = imap_proto::parse_response(rest)
                .map_err(|_| MailError::Server("invalid folder listing".into()))?;
            rest = next;
            let Response::MailboxData(data) = response else { continue };
            match data {
                MailboxDatum::Status { mailbox, status } if combined => {
                    for item in status {
                        if let StatusAttribute::Unseen(n) = item {
                            listing.unread.insert(mailbox.to_string(), n);
                        }
                    }
                }
                MailboxDatum::List { flags, delimiter, name } => {
                    listing.add(name, delimiter.unwrap_or("/"), flags, gmail);
                }
                MailboxDatum::Exists(_) | MailboxDatum::Recent(_) => self.arrived = true,
                _ => {}
            }
        }
        Ok(listing)
    }

    pub fn folders(&mut self, with_counts: bool) -> MailResult<Vec<Folder>> {
        self.run(|mb| {
            let gmail = mb.has_capability("X-GM-EXT-1");
            let listing = if with_counts && mb.has_capability("LIST-STATUS") {
                match mb.folder_listing(true) {
                    Ok(list) if !list.folders.is_empty() => {
                        // Without SPECIAL-USE a server can mark virtual folders
                        // only in plain LIST. Gmail may also omit its flags in
                        // RETURN. Confirm roles before showing filing actions.
                        let missing_roles = if gmail {
                            list.folders.iter().any(|f| {
                                f.role.is_none()
                                    && (f.path.starts_with("[Gmail]/") || f.path.starts_with("[GoogleMail]/"))
                            })
                        } else {
                            !mb.has_capability("SPECIAL-USE")
                        };
                        if missing_roles {
                            let mut plain = mb.folder_listing(false)?;
                            plain.unread = list.unread;
                            plain
                        } else {
                            list
                        }
                    }
                    Ok(_) => {
                        mb.capabilities.remove("LIST-STATUS");
                        mb.folder_listing(false)?
                    }
                    Err(MailError::Server(_)) => mb.folder_listing(false)?,
                    Err(e) => return Err(e),
                }
            } else {
                mb.folder_listing(false)?
            };
            let mut found = listing.folders;
            // In Gmail a folder with such a name is a label like any other.
            if !gmail {
                name_roles(&mut found);
            }
            found.sort_by_key(|f| {
                (
                    f.role
                        .and_then(|r| ROLE_ORDER.iter().position(|o| *o == r))
                        .unwrap_or(ROLE_ORDER.len()),
                    f.name.to_lowercase(),
                )
            });
            if with_counts {
                for f in &mut found {
                    if matches!(f.role, Some("inbox") | Some("junk") | None) {
                        if let Some(&count) = listing.unread.get(&f.path) {
                            f.unread = count;
                            continue;
                        }
                        // A missing STATUS is different from zero unread.
                        f.unread = match mb.status(&f.path, "UNSEEN") {
                            Ok(n) => n,
                            Err(MailError::Server(_)) => 0,
                            Err(e) => return Err(e),
                        };
                    }
                }
            }
            mb.folders = Some(found.clone());
            mb.delimiter = listing.delimiter.unwrap_or_else(|| "/".into());
            Ok(found)
        })
    }

    fn status(&mut self, path: &str, key: &str) -> MailResult<u32> {
        let raw = self
            .session()?
            .run_command_and_read_response(format!("STATUS {} ({key})", quote(path)?))?;
        Ok(status_value(&raw, key).unwrap_or(0))
    }

    pub fn unread(&mut self, path: &str) -> MailResult<u32> {
        let path = path.to_string();
        self.run(|mb| mb.status(&path, "UNSEEN"))
    }

    /// Number of unseen messages in the mailbox selected right now.
    pub fn unseen_in_selected(&mut self) -> MailResult<u32> {
        self.run(|mb| Ok(mb.session()?.uid_search("UNSEEN")?.len() as u32))
    }

    /// The To and Cc people of the newest `limit` messages in `path`, for
    /// address suggestions. Nothing is kept: the caller holds them in memory.
    pub fn recent_recipients(&mut self, path: &str, limit: u32) -> MailResult<Vec<Person>> {
        self.run(|mb| {
            mb.select(path, true)?;
            if mb.exists == 0 || limit == 0 {
                return Ok(vec![]);
            }
            let lo = mb.exists.saturating_sub(limit - 1).max(1);
            let fetches = mb.session()?.fetch(format!("{lo}:*"), RECIPIENT_FETCH)?;
            let mut out = vec![];
            for fetch in fetches.iter() {
                if let Some(m) = MessageParser::new().parse_headers(fetch.header().unwrap_or_default()) {
                    out.extend(people(m.to()));
                    out.extend(people(m.cc()));
                }
            }
            Ok(out)
        })
    }

    pub fn folder_by_role(&mut self, role: &str) -> MailResult<Option<String>> {
        if self.folders.is_none() {
            self.folders(false)?;
        }
        Ok(self.folders.as_ref().and_then(|fs| {
            fs.iter()
                .find(|f| f.role == Some(role))
                .map(|f| f.path.clone())
        }))
    }

    /// The folder for this role, made first when the account has none. Not
    /// in Gmail, where a missing one is hidden from mail programs on purpose.
    pub fn folder_for(&mut self, role: &str) -> MailResult<Option<String>> {
        if let Some(path) = self.folder_by_role(role)? {
            return Ok(Some(path));
        }
        let Some((_, names)) = ROLE_NAMES.iter().find(|(r, _)| *r == role) else { return Ok(None) };
        if self.is_gmail()? {
            return Ok(None);
        }
        // Another program may have made it since the folders were read.
        self.folders(false)?;
        if let Some(path) = self.folder_by_role(role)? {
            return Ok(Some(path));
        }
        // Where every folder has to be inside the inbox, the first is refused.
        let mut made = Err(MailError::Gone);
        for path in [names[0].to_string(), format!("INBOX{}{}", self.delimiter, names[0])] {
            let name = quote(&path)?;
            made = self.run(|mb| Ok(mb.session()?.run_command_and_read_response(format!("CREATE {name}"))?));
            match made {
                Ok(_) => {
                    // Other mail programs list only these; it works without.
                    let _ = self.run(|mb| Ok(mb.session()?.run_command_and_read_response(format!("SUBSCRIBE {name}"))?));
                    break;
                }
                Err(MailError::Server(_)) => {
                    // Also when it is there: made just now, but the line was
                    // cut before the server said so.
                    self.folders(false)?;
                    if let Some(path) = self.folder_by_role(role)? {
                        return Ok(Some(path));
                    }
                }
                Err(e) => return Err(e),
            }
        }
        made?;
        self.folders(false)?;
        self.folder_by_role(role)
    }

    fn role_of(&mut self, path: &str) -> MailResult<Option<Option<&'static str>>> {
        if self.folders.is_none() {
            self.folders(false)?;
        }
        Ok(self.folders.as_ref().and_then(|fs| fs.iter().find(|f| f.path == path).map(|f| f.role)))
    }

    /// `path`, if it is a folder mail can be filed in: the inbox, the
    /// archive or one of the user's own labels.
    pub fn label(&mut self, path: &str) -> MailResult<Option<String>> {
        if self.role_of(path)?.is_none() {
            // It may have been made since the folders were read.
            self.folders(false)?;
        }
        Ok(matches!(self.role_of(path)?, Some(None | Some("inbox" | "archive"))).then(|| path.to_string()))
    }

    /// Views, and Gmail's Sent and Drafts: mail is in them for what it is,
    /// and is not moved out.
    pub fn keeps_its_mail(&mut self, path: &str) -> MailResult<bool> {
        let role = self.role_of(path)?.flatten();
        Ok(matches!(role, Some("all" | "flagged")) || (matches!(role, Some("sent" | "drafts")) && self.is_gmail()?))
    }

    fn select(&mut self, path: &str, force: bool) -> MailResult<()> {
        if !force && self.selected.as_deref() == Some(path) {
            return Ok(());
        }
        self.selected = None;
        let mailbox = self.session()?.select(path)?;
        self.exists = mailbox.exists;
        self.uidnext = mailbox.uid_next.unwrap_or(0);
        self.uidvalidity = mailbox.uid_validity.unwrap_or(0);
        self.sizes.retain(|s| s.path != path || s.validity == self.uidvalidity);
        self.selected = Some(path.to_string());
        Ok(())
    }

    // ------------------------------------------------------------- listing

    /// The newest `limit` messages, or the `limit` messages just older than
    /// `before_uid`. Anchoring on a UID instead of an offset keeps "load
    /// more" right when mail is moved away or arrives between pages.
    pub fn page(&mut self, path: &str, before_uid: u32, limit: u32) -> MailResult<Page> {
        self.run(|mb| {
            // Re-select so EXISTS includes mail that arrived since last time.
            mb.select(path, true)?;
            let total = mb.exists;
            let hi = if before_uid == 0 {
                total
            } else {
                // Plain SEARCH answers with the sequence number of that UID.
                let seqs = mb.session()?.search(format!("UID {before_uid}"))?;
                match seqs.into_iter().next() {
                    Some(seq) => seq.saturating_sub(1),
                    None => {
                        // The anchor itself is gone: fall back to UIDs.
                        let mut older: Vec<u32> = mb
                            .session()?
                            .uid_search(format!("UID 1:{}", before_uid.saturating_sub(1).max(1)))?
                            .into_iter()
                            .filter(|u| *u < before_uid)
                            .collect();
                        older.sort_unstable_by(|a, b| b.cmp(a));
                        older.truncate(limit as usize);
                        return Ok(Page {
                            messages: mb.headers_by_uid(&older)?,
                            total,
                            uidvalidity: mb.uidvalidity,
                        });
                    }
                }
            };
            if hi == 0 {
                return Ok(Page {
                    messages: vec![],
                    total,
                    uidvalidity: mb.uidvalidity,
                });
            }
            let lo = hi.saturating_sub(limit - 1).max(1);
            let fetches = mb.session()?.fetch(format!("{lo}:{hi}"), HEADER_FETCH)?;
            mb.remember_sizes(&fetches);
            let messages = listed(&fetches);
            Ok(Page {
                messages,
                total,
                uidvalidity: mb.uidvalidity,
            })
        })
    }

    /// The newest page, built on `saved` (the headers kept on disk) instead
    /// of fetched whole: one flags fetch says which saved rows are still here
    /// and how they are marked, and only mail newer than the saved rows is
    /// fetched in full. None when the saved rows cannot give the same page
    /// (another mailbox generation, or rows gone that older mail must fill).
    pub fn page_since(&mut self, path: &str, saved: &Page, limit: u32) -> MailResult<Option<Page>> {
        self.run(|mb| {
            mb.select(path, true)?;
            if saved.messages.is_empty() || saved.uidvalidity == 0 || saved.uidvalidity != mb.uidvalidity {
                return Ok(None);
            }
            let lo = saved.messages.iter().map(|m| m.uid).min().unwrap_or(0);
            let hi = saved.messages.iter().map(|m| m.uid).max().unwrap_or(0);
            let mut marks: HashMap<u32, (bool, bool)> = HashMap::new();
            let fetches = mb.session()?.uid_fetch(format!("{lo}:{hi}"), "(UID FLAGS RFC822.SIZE)")?;
            mb.remember_sizes(&fetches);
            for f in fetches.iter() {
                if let Some(uid) = f.uid.filter(|u| (lo..=hi).contains(u)) {
                    let flags = f.flags();
                    marks.insert(uid, (flags.contains(&Flag::Seen), flags.contains(&Flag::Flagged)));
                }
            }
            let mut messages = Vec::with_capacity(saved.messages.len() + 8);
            for m in &saved.messages {
                if let Some(&(seen, flagged)) = marks.get(&m.uid) {
                    messages.push(Summary { seen, flagged, ..m.clone() });
                }
            }
            // Mail in the saved range that the saved rows do not have: the
            // rows are not the whole range, so the page is fetched afresh.
            if marks.len() != messages.len() {
                return Ok(None);
            }
            // Much new mail since: the full fetch reads fewer headers.
            if mb.uidnext == 0 || mb.uidnext.saturating_sub(hi + 1) > limit {
                return Ok(None);
            }
            if mb.uidnext > hi + 1 {
                // `N:*` also answers with the highest UID when it is below N.
                let fetches = mb.session()?.uid_fetch(format!("{}:*", hi + 1), HEADER_FETCH)?;
                mb.remember_sizes(&fetches);
                messages.extend(listed(&fetches).into_iter().filter(|m| m.uid > hi));
            }
            messages.sort_by_key(|m| std::cmp::Reverse(m.uid));
            let wanted = (limit as usize).min(mb.exists as usize);
            if messages.len() < wanted {
                return Ok(None);
            }
            messages.truncate(limit as usize);
            Ok(Some(Page { messages, total: mb.exists, uidvalidity: mb.uidvalidity }))
        })
    }

    /// Gmail's search (web syntax, bodies included), or the same in IMAP's
    /// terms, plus a local substring match on sender and subject. Gmail's
    /// IMAP search only matches whole words, so "neuro" alone would never
    /// find "NeuroBridge" there; the web UI does prefix matching that IMAP
    /// does not expose. Other servers index whole words too.
    pub fn search(&mut self, path: &str, query: &str, limit: usize) -> MailResult<Page> {
        let query: String = query
            .replace(['\r', '\n', '\0'], " ")
            .chars()
            .take(500)
            .collect();
        // Gmail answers a blank query with the whole folder.
        if search_terms(&query).is_empty() {
            return Ok(Page {
                messages: vec![],
                total: 0,
                uidvalidity: 0,
            });
        }
        // Operators (from:, has:attachment, -word) are for the server.
        let plain = !query.contains(':') && !query.split_whitespace().any(|w| w.starts_with('-'));
        self.run(|mb| {
            mb.select(path, true)?;
            let criteria = if mb.has_capability("X-GM-EXT-1") {
                format!("CHARSET UTF-8 X-GM-RAW {}", mb.astring(&query)?)
            } else {
                mb.search_criteria(&query)?
            };
            let mut found: HashSet<u32> = mb.session()?.uid_search(criteria)?;
            let words: Vec<String> = fold(&query).split_whitespace().map(String::from).collect();
            if plain && !words.is_empty() {
                mb.update_index(path)?;
                if let Some(index) = mb.indexes.get(path) {
                    found.extend(
                        index
                            .entries
                            .iter()
                            .filter(|(_, hay)| words.iter().all(|w| hay.contains(w.as_str())))
                            .map(|(uid, _)| *uid),
                    );
                }
            }
            let mut uids: Vec<u32> = found.into_iter().collect();
            uids.sort_unstable_by(|a, b| b.cmp(a));
            let total = uids.len() as u32;
            uids.truncate(limit);
            Ok(Page {
                messages: mb.headers_by_uid(&uids)?,
                total,
                uidvalidity: mb.uidvalidity,
            })
        })
    }

    fn search_criteria(&self, query: &str) -> MailResult<String> {
        // Not every server knows the word, and ASCII does without it.
        let mut out = if query.is_ascii() { String::new() } else { "CHARSET UTF-8".to_string() };
        for Term { not, key, value } in search_terms(query) {
            if !out.is_empty() {
                out.push(' ');
            }
            if not {
                out.push_str("NOT ");
            }
            out.push_str(key);
            if let Some(value) = value {
                out.push(' ');
                out.push_str(&self.astring(&value)?);
            }
        }
        Ok(out)
    }

    /// Brings the folder's index up to date: the newest INDEX_LIMIT messages
    /// on first use (or after the server renumbered UIDs), then only mail
    /// with a higher UID. Expects `path` to be selected.
    fn update_index(&mut self, path: &str) -> MailResult<()> {
        if self.exists == 0 {
            self.indexes.remove(path);
            return Ok(());
        }
        let validity = self.uidvalidity;
        // An index with no entries (the folder was empty) is rebuilt, never
        // grown from `1:*`, which would fetch the whole folder.
        let current = self
            .indexes
            .get(path)
            .filter(|i| i.uidvalidity == validity && i.max_uid > 0)
            .map(|i| i.max_uid);
        let fetches = match current {
            Some(max) => self
                .session()?
                .uid_fetch(format!("{}:*", max.saturating_add(1)), INDEX_FETCH)?,
            None => {
                let lo = self.exists.saturating_sub(INDEX_LIMIT as u32 - 1).max(1);
                self.session()?.fetch(format!("{lo}:*"), INDEX_FETCH)?
            }
        };
        let mut fresh: Vec<(u32, String)> = Vec::new();
        let floor = current.unwrap_or(0);
        for f in fetches.iter() {
            // `N:*` also returns the highest UID when it is below N.
            let Some(uid) = f.uid.filter(|u| *u > floor) else {
                continue;
            };
            fresh.push((uid, index_text(f.header().unwrap_or_default())));
        }
        drop(fetches);
        // Mail archived, deleted or moved away keeps its UID nowhere in this
        // folder; drop it so it neither counts nor takes a result slot.
        let index = self.indexes.entry(path.to_string()).or_default();
        if current.is_none() {
            *index = HeaderIndex {
                uidvalidity: validity,
                ..HeaderIndex::default()
            };
        }
        index.entries.extend(fresh);
        index.entries.sort_unstable_by_key(|(uid, _)| *uid);
        if index.entries.len() > INDEX_LIMIT {
            let excess = index.entries.len() - INDEX_LIMIT;
            index.entries.drain(..excess);
        }
        index.max_uid = index.entries.last().map_or(0, |(uid, _)| *uid);
        let oldest = index.entries.first().map(|(uid, _)| *uid);
        if let Some(oldest) = oldest {
            let alive = self.session()?.uid_search(format!("UID {oldest}:*"))?;
            if let Some(index) = self.indexes.get_mut(path) {
                index.entries.retain(|(uid, _)| alive.contains(uid));
            }
        }
        Ok(())
    }

    /// A quoted string for ASCII; otherwise a non-synchronizing literal
    /// (RFC 7888), because quoted strings must be 7-bit and Gmail rejects
    /// "Təbriklər" in one. Callers strip CR/LF first.
    fn astring(&self, value: &str) -> MailResult<String> {
        let literal_ok = self.has_capability("LITERAL+")
            || (self.has_capability("LITERAL-") && value.len() <= 4096);
        if value.is_ascii() || !literal_ok {
            quote(value)
        } else {
            Ok(format!("{{{}+}}\r\n{value}", value.len()))
        }
    }

    fn headers_by_uid(&mut self, uids: &[u32]) -> MailResult<Vec<Summary>> {
        if uids.is_empty() {
            return Ok(vec![]);
        }
        let set = uid_set(uids)?;
        let fetches = self.session()?.uid_fetch(set, HEADER_FETCH)?;
        self.remember_sizes(&fetches);
        Ok(listed(&fetches))
    }

    /// Selects `path` and fetches the headers of messages with a UID above
    /// `since.1`, unless `since.0` is not the folder's UIDVALIDITY (the
    /// numbering changed, or there is no baseline yet). One SELECT answers
    /// "anything new?" and leaves the connection ready for `idle`.
    pub fn poll_new(&mut self, path: &str, since: Option<(u32, u32)>) -> MailResult<NewMail> {
        self.run(|mb| {
            mb.arrived = false;
            mb.select(path, true)?;
            let mut messages = Vec::new();
            // Fetched even when UIDNEXT says nothing is new: it costs one
            // round trip, and a UIDNEXT that lags behind would hide new mail.
            if let Some((_, last_uid)) = since.filter(|(validity, _)| *validity == mb.uidvalidity) {
                let fetches = mb
                    .session()?
                    .uid_fetch(format!("{}:*", last_uid.saturating_add(1)), HEADER_FETCH)?;
                // `N:*` always matches the highest UID, even when it is below
                // N, and imap 2.4 mixes unsolicited FETCH responses (flag
                // changes, without headers) into the result.
                messages = fetches
                    .iter()
                    .filter(|f| f.header().is_some())
                    .filter_map(summary)
                    .filter(|m| m.uid > last_uid)
                    .collect();
                messages.sort_by_key(|m| m.uid);
                messages.dedup_by_key(|m| m.uid);
            }
            Ok(NewMail {
                uidvalidity: mb.uidvalidity,
                uidnext: mb.uidnext,
                messages,
            })
        })
    }

    /// Selects `path` and returns (UIDNEXT, EXISTS): enough to tell whether
    /// mail arrived or left since the last look, before `idle`.
    pub fn counts(&mut self, path: &str) -> MailResult<(u32, u32)> {
        self.run(|mb| {
            mb.arrived = false;
            mb.select(path, true)?;
            Ok((mb.uidnext, mb.exists))
        })
    }

    // ------------------------------------------------------------- messages

    /// That value only if `path` is the folder currently selected. Another
    /// folder can use the same number, so a body cached for `path` must not
    /// be trusted just because the number matches.
    pub fn validity_if_selected(&self, path: &str) -> Option<u32> {
        (self.selected.as_deref() == Some(path) && self.uidvalidity != 0)
            .then_some(self.uidvalidity)
    }

    /// UIDVALIDITY changed means these UIDs now name different messages.
    /// `expected == 0` skips the check (callers that have not learned it yet).
    /// Compares the last SELECT; it does not force another round trip.
    fn reject_reused_uids(&self, expected: u32) -> MailResult<()> {
        if expected != 0 && self.uidvalidity != expected {
            Err(MailError::Server(
                "the mailbox changed, so this was not applied".into(),
            ))
        } else {
            Ok(())
        }
    }

    fn remember_sizes(&mut self, fetches: &[Fetch]) {
        let Some(path) = &self.selected else { return };
        if self.uidvalidity == 0 || fetches.is_empty() {
            return;
        }
        let mut sizes = self.sizes.iter().position(|s| s.path == *path)
            .and_then(|i| self.sizes.remove(i))
            .unwrap_or_else(|| FolderSizes {
                path: path.clone(),
                validity: self.uidvalidity,
                by_uid: HashMap::new(),
            });
        for f in fetches {
            if let (Some(uid), Some(size)) = (f.uid, f.size) {
                if sizes.by_uid.len() >= SIZES_PER_FOLDER && !sizes.by_uid.contains_key(&uid) {
                    sizes.by_uid.clear();
                }
                sizes.by_uid.insert(uid, size);
            }
        }
        self.sizes.push_front(sizes);
        self.sizes.truncate(SIZE_FOLDERS);
    }

    /// The sizes of `uids` in bytes, as the server counts them, bounded by
    /// response bytes and `deadline` for read-ahead.
    pub fn sizes_within(
        &mut self,
        path: &str,
        uids: &[u32],
        expected_validity: u32,
        deadline: Instant,
    ) -> MailResult<HashMap<u32, u32>> {
        self.with_budget(
            PREFETCH_SIZES_BYTES,
            PREFETCH_SIZES_BYTES.saturating_add(PREFETCH_OVERHEAD),
            deadline,
            |mb| {
                mb.select(path, false)?;
                mb.reject_reused_uids(expected_validity)?;
                let cached = mb.sizes.iter().find(|s| s.path == path && s.validity == expected_validity);
                let mut sizes = HashMap::new();
                let mut missing = Vec::new();
                for &uid in uids {
                    if let Some(&size) = cached.and_then(|s| s.by_uid.get(&uid)) {
                        sizes.insert(uid, size);
                    } else {
                        missing.push(uid);
                    }
                }
                if !missing.is_empty() {
                    let fetches = mb.session()?.uid_fetch(uid_set(&missing)?, "(UID RFC822.SIZE)")?;
                    mb.remember_sizes(&fetches);
                    sizes.extend(fetches.iter().filter_map(|f| Some((f.uid?, f.size?))));
                }
                Ok(sizes)
            },
        )
    }

    /// Fetches a body for read-ahead up to `max_bytes`, bounded by both actual
    /// wire bytes and `deadline`. Returns None if the message vanished or grew
    /// past `max_bytes` despite the server's reported size.
    pub fn fetch_raw_bounded(
        &mut self,
        path: &str,
        uid: u32,
        expected_validity: u32,
        max_bytes: u32,
        deadline: Instant,
    ) -> MailResult<Option<Vec<u8>>> {
        let query = format!("(UID FLAGS BODY.PEEK[]<0.{}>)", max_bytes.saturating_add(1));
        let plaintext = (max_bytes as usize).saturating_add(PREFETCH_OVERHEAD);
        let wire = (max_bytes as usize).saturating_add(PREFETCH_OVERHEAD * 2);
        self.with_budget(plaintext, wire, deadline, |mb| {
                mb.select(path, false)?;
                mb.reject_reused_uids(expected_validity)?;
                let fetches = mb.session()?.uid_fetch(uid.to_string(), &query)?;
                let Some(found) = fetches
                    .iter()
                    .find(|f| f.uid == Some(uid) && f.body().is_some())
                else {
                    return Ok(None);
                };
                let raw = found.body().map(<[u8]>::to_vec).unwrap_or_default();
                if raw.len() > max_bytes as usize {
                    return Ok(None);
                }
                Ok(Some(raw))
            },
        )
    }

    pub fn fetch_raw(
        &mut self,
        path: &str,
        uid: u32,
        mark_seen: bool,
        expected_validity: u32,
    ) -> MailResult<Vec<u8>> {
        self.run(|mb| {
            mb.select(path, false)?;
            mb.reject_reused_uids(expected_validity)?;
            let query = if mark_seen {
                "(UID FLAGS BODY[])"
            } else {
                "(UID FLAGS BODY.PEEK[])"
            };
            let fetches = mb.session()?.uid_fetch(uid.to_string(), query)?;
            // BODY[] sets \Seen, and the server may report that as a
            // separate FETCH without the body.
            let found = fetches
                .iter()
                .find(|f| f.uid == Some(uid) && f.body().is_some())
                .ok_or(MailError::Gone)?;
            let raw = found.body().map(<[u8]>::to_vec).ok_or(MailError::Gone)?;
            Ok(raw)
        })
    }

    /// The first 64 KB of each message in the folder `poll_new` selected,
    /// without marking them read: enough to read a verification code out of a
    /// notification-sized mail. Notifications wait on this, so a slow reply
    /// gets PREVIEW_TIMEOUT and no retry.
    pub fn fetch_previews(&mut self, path: &str, uids: &[u32]) -> MailResult<Vec<(u32, Vec<u8>)>> {
        let set = uid_set(uids)?;
        if self.session.is_none() || self.selected.as_deref() != Some(path) {
            return Err(MailError::Network("folder not selected".into()));
        }
        if let Some(t) = &self.tracked {
            t.set_read_timeout(PREVIEW_TIMEOUT);
        }
        let result = self
            .session()?
            .uid_fetch(set, "(UID BODY.PEEK[]<0.65536>)")
            .map(|fetches| {
                fetches
                    .iter()
                    .filter_map(|f| Some((f.uid?, f.body()?.to_vec())))
                    .filter(|(uid, _)| uids.contains(uid))
                    .collect()
            });
        match result {
            Ok(previews) => {
                if let Some(t) = &self.tracked {
                    t.set_read_timeout(NETWORK_TIMEOUT);
                }
                self.drain_unsolicited();
                Ok(previews)
            }
            Err(e) => {
                // A late reply would be read as the answer to the next command.
                self.poison();
                Err(e.into())
            }
        }
    }

    pub fn set_flag(
        &mut self,
        path: &str,
        uids: &[u32],
        flag: &str,
        on: bool,
        expected_validity: u32,
    ) -> MailResult<()> {
        let flag = match flag {
            "seen" => "\\Seen",
            "flagged" => "\\Flagged",
            other => return Err(MailError::Server(format!("Unsupported flag {other}"))),
        };
        let set = uid_set(uids)?;
        self.run(|mb| {
            mb.select(path, false)?;
            mb.reject_reused_uids(expected_validity)?;
            let op = if on { "+FLAGS.SILENT" } else { "-FLAGS.SILENT" };
            mb.session()?.uid_store(&set, format!("{op} ({flag})"))?;
            Ok(())
        })
    }

    /// Moves messages to `dest`, returning where they landed when the
    /// server says (COPYUID, with MOVE only): that is what an undo needs.
    pub fn move_to(
        &mut self,
        path: &str,
        uids: &[u32],
        dest: &str,
        expected_validity: u32,
    ) -> MailResult<Option<Moved>> {
        let set = uid_set(uids)?;
        let target = quote(dest)?;
        let mut by_hand = MoveByHand::default();
        self.run(|mb| {
            mb.select(path, false)?;
            mb.reject_reused_uids(expected_validity)?;
            if mb.has_capability("MOVE") {
                let landing = mb.landing(path, dest, &set, uids, expected_validity)?;
                let raw = mb.move_selected(&set, &target, &mut by_hand)?;
                return Ok(mb.landed(&raw, uids, dest, landing));
            }
            mb.move_selected(&set, &target, &mut by_hand)?;
            Ok(None)
        })
    }

    /// Moves `set` out of the selected folder. The reply is only there with
    /// the MOVE capability.
    fn move_selected(&mut self, set: &str, target: &str, by_hand: &mut MoveByHand) -> MailResult<Vec<u8>> {
        if self.has_capability("MOVE") {
            // imap 2.4's uid_mv drops the reply; COPYUID can be in it, on
            // an untagged OK before the EXPUNGEs (RFC 6851).
            return Ok(self
                .session()?
                .run_command_and_read_response(format!("UID MOVE {set} {target}"))?);
        }
        // uid_copy sends the name as given; "[Gmail]/All Mail" needs quotes.
        if !by_hand.copied {
            self.session()?.uid_copy(set, target)?;
            by_hand.copied = true;
        }
        if self.has_capability("UIDPLUS") {
            self.session()?.uid_store(set, "+FLAGS.SILENT (\\Deleted)")?;
            self.session()?.uid_expunge(set)?;
            return Ok(vec![]);
        }
        // EXPUNGE takes every message with the mark, also those another mail
        // program left there. They lose it meanwhile.
        let ours: HashSet<&str> = set.split(',').collect();
        let marked = self.session()?.uid_search("DELETED")?;
        by_hand.others.extend(marked.into_iter().filter(|uid| !ours.contains(uid.to_string().as_str())));
        let others = uid_set(&by_hand.others).ok();
        if let Some(others) = &others {
            self.session()?.uid_store(others, "-FLAGS.SILENT (\\Deleted)")?;
        }
        let mut done = self.session()?.uid_store(set, "+FLAGS.SILENT (\\Deleted)").map(drop);
        if done.is_ok() {
            done = self.session()?.expunge().map(drop);
        }
        let done = done.map_err(MailError::from);
        // After a cut line all of this is tried again. After a refusal the
        // marks are put back as they were.
        if !done.as_ref().is_err_and(MailError::is_connection) {
            if done.is_err() {
                self.session()?.uid_store(set, "-FLAGS.SILENT (\\Deleted)")?;
            }
            if let Some(others) = &others {
                self.session()?.uid_store(others, "+FLAGS.SILENT (\\Deleted)")?;
            }
        }
        done.map(|()| vec![])
    }

    // -------------------------------------------------------------- drafts

    /// Stores a draft in the Drafts folder and says where it is; its UID is
    /// zero when the server does not show it there yet.
    pub fn save_draft(&mut self, draft: &BuiltDraft) -> MailResult<DraftRef> {
        let folder = self
            .folder_for("drafts")?
            .ok_or_else(|| MailError::Server("This account has no Drafts folder".into()))?;
        let name = append_name(&folder)?;
        let (mut before, mut tried, mut refused) = (None, false, false);
        let result = self.run(|mb| {
            mb.select(&folder, true)?;
            let (validity, next) = *before.get_or_insert((mb.uidvalidity, mb.uidnext));
            let floor = |mb: &Self| if mb.uidvalidity == validity { next } else { 0 };
            // A second try: the line may have been cut after the draft was in.
            let mut found = if tried { mb.new_message(&draft.message_id, floor(mb))? } else { None };
            if found.is_none() {
                tried = true;
                let flags = [Flag::Draft, Flag::Seen];
                if let Err(e) = mb.session()?.append_with_flags(&name, &draft.raw, &flags) {
                    refused = matches!(e, imap::Error::Append);
                    return Err(e.into());
                }
                // It is in: failing to look it up must not store it again.
                found = mb
                    .select(&folder, true)
                    .and_then(|_| mb.new_message(&draft.message_id, floor(mb)))
                    .unwrap_or_else(|e| {
                        if e.is_connection() {
                            mb.poison();
                        }
                        None
                    });
            }
            Ok(DraftRef { folder: folder.clone(), uid: found.unwrap_or(0), uidvalidity: mb.uidvalidity })
        });
        match result {
            // imap 2.4 does not say why; the connection is a new one by now.
            Err(MailError::Network(_)) if refused => Err(MailError::Server("The draft was not accepted".into())),
            other => other,
        }
    }

    /// Puts a copy of a message that was just sent in the Sent folder, unless
    /// the server did so by itself: Gmail always does, some others a moment
    /// after they took the message.
    pub fn keep_sent(&mut self, sent: &BuiltDraft) -> MailResult<()> {
        if self.is_gmail()? {
            return Ok(());
        }
        let folder = self
            .folder_for("sent")?
            .ok_or_else(|| MailError::Server("This account has no Sent folder".into()))?;
        let name = append_name(&folder)?;
        if self.run(|mb| mb.is_among_newest(&folder, &sent.message_id))? {
            return Ok(());
        }
        std::thread::sleep(OWN_COPY_WAIT);
        self.run(|mb| {
            // Looked for in each try: the line may be cut after it was in.
            if !mb.is_among_newest(&folder, &sent.message_id)? {
                mb.session()?.append_with_flags(&name, &sent.raw, &[Flag::Seen])?;
            }
            Ok(())
        })
    }

    /// Whether one of the last messages in `path` has this Message-ID.
    fn is_among_newest(&mut self, path: &str, id: &str) -> MailResult<bool> {
        self.select(path, true)?;
        if self.exists == 0 {
            return Ok(false);
        }
        let lo = self.exists.saturating_sub(19).max(1);
        let fetches = self
            .session()?
            .fetch(format!("{lo}:*"), "(UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)]<0.1024>)")?;
        Ok(fetches.iter().any(|f| f.header().and_then(message_id).as_deref() == Some(id)))
    }

    /// The UID of the message with this Message-ID among those the selected
    /// folder got since its UIDNEXT was `floor`. Not a SEARCH: Gmail's index
    /// may not have a message that has just arrived.
    fn new_message(&mut self, id: &str, floor: u32) -> MailResult<Option<u32>> {
        if self.exists == 0 {
            return Ok(None);
        }
        let floor = floor.max(1);
        let fetches = self.session()?.uid_fetch(
            format!("{floor}:*"),
            "(UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)]<0.1024>)",
        )?;
        Ok(fetches
            .iter()
            .filter(|f| f.header().and_then(message_id).as_deref() == Some(id))
            .filter_map(|f| f.uid)
            .filter(|uid| *uid >= floor)
            .max())
    }

    /// Whether a saved draft is still where it was saved.
    pub fn has_draft(&mut self, draft: &DraftRef) -> MailResult<bool> {
        self.run(|mb| {
            mb.select(&draft.folder, true)?;
            // Not a search: Gmail's index may not have a new message yet.
            Ok(mb.uidvalidity == draft.uidvalidity
                && mb.session()?.uid_fetch(draft.uid.to_string(), "UID")?.iter().any(|f| f.uid == Some(draft.uid)))
        })
    }

    /// Moves a saved draft to Trash. Anything else, in another folder or of
    /// an earlier numbering of this one, is left alone.
    pub fn discard_draft(&mut self, draft: &DraftRef) -> MailResult<()> {
        let drafts = self.folder_by_role("drafts")?;
        if drafts.as_deref() != Some(&draft.folder) || draft.uid == 0 || draft.uidvalidity == 0 {
            return Ok(());
        }
        let Some(trash) = self.folder_for("trash")? else { return Ok(()) };
        let target = quote(&trash)?;
        let mut by_hand = MoveByHand::default();
        self.run(|mb| {
            mb.select(&draft.folder, false)?;
            if mb.uidvalidity == draft.uidvalidity {
                mb.move_selected(&draft.uid.to_string(), &target, &mut by_hand)?;
            }
            Ok(())
        })
    }

    // -------------------------------------------------------- conversation

    /// The conversation `uid` belongs to, at most its newest `limit`
    /// messages, without drafts. None when it is alone in it, gone, or the
    /// server is not Gmail. Marks nothing read.
    pub fn conversation(
        &mut self,
        path: &str,
        uid: u32,
        expected_validity: u32,
        limit: usize,
    ) -> MailResult<Option<Conversation>> {
        let Some(all) = self.folder_by_role("all")? else { return Ok(None) };
        self.run(|mb| {
            if !mb.has_capability("X-GM-EXT-1") {
                return Ok(None);
            }
            mb.select(path, false)?;
            mb.reject_reused_uids(expected_validity)?;
            let raw = mb
                .session()?
                .run_command_and_read_response(format!("UID FETCH {uid} (UID X-GM-THRID X-GM-MSGID)"))?;
            let (Some(thread), Some(message)) = (fetched_number(&raw, uid, "X-GM-THRID"), fetched_number(&raw, uid, "X-GM-MSGID"))
            else {
                return Ok(None);
            };
            mb.select(&all, false)?;
            let mut uids: Vec<u32> = mb.session()?.uid_search(format!("X-GM-THRID {thread}"))?.into_iter().collect();
            if uids.len() < 2 {
                return Ok(None);
            }
            let found = mb.session()?.uid_search(format!("X-GM-MSGID {message}"))?;
            let Some(this) = found.into_iter().find(|u| uids.contains(u)) else { return Ok(None) };
            uids.sort_unstable_by(|a, b| b.cmp(a));
            uids.truncate(limit);
            if !uids.contains(&this) {
                uids.push(this);
            }
            let fetches = mb.session()?.uid_fetch(uid_set(&uids)?, HEADER_FETCH)?;
            mb.remember_sizes(&fetches);
            let mut messages: Vec<Summary> = fetches
                .iter()
                .filter(|f| f.header().is_some() && (f.uid == Some(this) || !f.flags().contains(&Flag::Draft)))
                .filter_map(summary)
                .collect();
            messages.sort_by_key(|m| (m.timestamp, m.uid));
            messages.dedup_by_key(|m| m.uid);
            if messages.len() < 2 {
                return Ok(None);
            }
            Ok(Some(Conversation { folder: all.clone(), uidvalidity: mb.uidvalidity, this, messages }))
        })
    }

    /// Learns, before moving `uids` out of the selected `path`, how to find
    /// them in `dest` afterwards (see `Mark`): in All Mail, which already
    /// holds every message, by finding them there now; elsewhere, among the
    /// messages that arrive with the move. Leaves `path` selected. Lookups
    /// that fail only cost the undo.
    fn landing(
        &mut self,
        path: &str,
        dest: &str,
        set: &str,
        uids: &[u32],
        expected_validity: u32,
    ) -> MailResult<Landing> {
        let marks = match self.marks(set, uids) {
            Ok(marks) if !marks.is_empty() => marks,
            Err(e) if e.is_connection() => return Err(e),
            _ => return Ok(Landing::Unknown),
        };
        let all_mail = self
            .folders
            .as_ref()
            .is_some_and(|fs| fs.iter().any(|f| f.path == dest && f.role == Some("all")));
        let landing = if all_mail {
            match self.find_by_mark(dest, &marks, 0) {
                Ok(Some(moved)) => Landing::Known(moved),
                Ok(None) | Err(MailError::Server(_)) => Landing::Unknown,
                Err(e) => return Err(e),
            }
        } else {
            match self.status(dest, "UIDNEXT") {
                Ok(next) if next > 0 => Landing::Above(marks, next),
                Ok(_) | Err(MailError::Server(_)) => Landing::Unknown,
                Err(e) => return Err(e),
            }
        };
        // The lookup above may have selected `dest`.
        self.select(path, false)?;
        self.reject_reused_uids(expected_validity)?;
        // Still here after the lookup: a match was not a namesake that
        // stood in for them while another client was removing them.
        let present = self.session()?.uid_search(format!("UID {set}"))?;
        if !uids.iter().all(|u| present.contains(u)) {
            return Ok(Landing::Unknown);
        }
        Ok(landing)
    }

    /// The mark of each of `uids` in the selected folder, or an empty list
    /// unless every one has a usable one. Only the first KB of the header is
    /// read: it comes from the mail and may be any size.
    fn marks(&mut self, set: &str, uids: &[u32]) -> MailResult<Vec<Mark>> {
        let fetches = self.session()?.uid_fetch(
            set,
            "(UID INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)]<0.1024>)",
        )?;
        let mut marks: Vec<(u32, Mark)> = fetches
            .iter()
            .filter_map(|f| {
                let uid = f.uid.filter(|u| uids.contains(u))?;
                let mark = Mark {
                    id: message_id(f.header()?)?,
                    date: f.internal_date()?.timestamp(),
                    size: f.size?,
                };
                Some((uid, mark))
            })
            .collect();
        marks.sort_by_key(|(uid, _)| *uid);
        marks.dedup_by_key(|(uid, _)| *uid);
        Ok(if marks.len() == uids.len() {
            marks.into_iter().map(|(_, m)| m).collect()
        } else {
            vec![]
        })
    }

    /// The UIDs in `dest` of the marked messages, if each matches exactly
    /// one message there at or above `floor`.
    fn find_by_mark(
        &mut self,
        dest: &str,
        marks: &[Mark],
        floor: u32,
    ) -> MailResult<Option<Moved>> {
        if marks.is_empty() {
            return Ok(None);
        }
        self.select(dest, true)?;
        let mut uids = Vec::with_capacity(marks.len());
        for mark in marks {
            let found = self
                .session()?
                .uid_search(format!("HEADER Message-ID {}", quote(&mark.id)?))?;
            let mut candidates: Vec<u32> = found.into_iter().filter(|u| *u >= floor).collect();
            // A Message-ID shared this widely is no way to find one message.
            if candidates.is_empty() || candidates.len() > MARK_CANDIDATES {
                return Ok(None);
            }
            candidates.sort_unstable();
            let fetches = self
                .session()?
                .uid_fetch(uid_set(&candidates)?, "(UID INTERNALDATE RFC822.SIZE)")?;
            let seen: Vec<Seen> = fetches
                .iter()
                .filter_map(|f| {
                    let uid = f.uid.filter(|u| candidates.contains(u))?;
                    Some((uid, f.internal_date()?.timestamp(), f.size?))
                })
                .collect();
            match only_match(&seen, mark) {
                Some(uid) => uids.push(uid),
                None => return Ok(None),
            }
        }
        Ok(Some(Moved {
            uidvalidity: self.uidvalidity,
            uids,
        }))
    }

    /// Copies messages to `dest`, returning where they landed when that can
    /// be told, like `move_to`. In Gmail that adds `dest`'s label and leaves
    /// the message where it was.
    pub fn copy_to(
        &mut self,
        path: &str,
        uids: &[u32],
        dest: &str,
        expected_validity: u32,
    ) -> MailResult<Option<Moved>> {
        let set = uid_set(uids)?;
        let target = quote(dest)?;
        self.run(|mb| {
            mb.select(path, false)?;
            mb.reject_reused_uids(expected_validity)?;
            let landing = mb.landing(path, dest, &set, uids, expected_validity)?;
            // uid_copy drops the reply too.
            let raw = mb
                .session()?
                .run_command_and_read_response(format!("UID COPY {set} {target}"))?;
            Ok(mb.landed(&raw, uids, dest, landing))
        })
    }

    /// Where `uids` landed in `dest` after a MOVE or COPY whose untagged
    /// reply was `raw`. They are already there, so a lookup that fails only
    /// means not knowing.
    fn landed(&mut self, raw: &[u8], uids: &[u32], dest: &str, landing: Landing) -> Option<Moved> {
        if let Some(moved) = copy_uid(raw, uids) {
            return Some(moved);
        }
        // Gmail sends COPYUID only on the tagged OK, which imap 2.4 strips.
        let (marks, floor) = match landing {
            Landing::Known(moved) => return Some(moved),
            Landing::Above(marks, floor) => (marks, floor),
            Landing::Unknown => return None,
        };
        match self.find_by_mark(dest, &marks, floor) {
            Ok(found) => found,
            Err(e) => {
                if e.is_connection() {
                    self.poison();
                }
                None
            }
        }
    }

    /// Waits in IDLE on the folder `poll_new` or `counts` just selected, until
    /// the server reports a change (true) or `timeout` passes (false). Returns
    /// true at once when there is nothing to wait on: mail was announced since
    /// the SELECT, or the connection is gone. The caller then looks again.
    ///
    /// No second SELECT between looking and waiting: anything that arrives
    /// after the SELECT is pushed by the server, either in a reply (`arrived`)
    /// or during IDLE.
    ///
    /// Without IDLE, `nap` waits until it is time to look again.
    pub fn idle(&mut self, timeout: Duration, nap: impl FnOnce(Duration) -> bool) -> MailResult<bool> {
        if self.session.is_none() || self.selected.is_none() || std::mem::take(&mut self.arrived) {
            return Ok(true);
        }
        if !self.has_capability("IDLE") {
            nap(poll_every());
            return Ok(false);
        }
        if let Some(t) = &self.tracked {
            t.set_read_timeout(IDLE_START_TIMEOUT);
        }
        let started = self
            .session()?
            .idle()
            .map(|handle| handle.wait_with_timeout(timeout));
        // imap 2.4 sends DONE and reads its reply while dropping the IDLE
        // handle, ignoring errors. If that reply is late, the next command
        // would read it and trip imap's tag assertion, so the connection is
        // never reused after IDLE; the next round starts a fresh one.
        self.poison();
        let outcome = match started {
            Ok(outcome) => {
                self.idle_start_failures = 0;
                outcome
            }
            // Most likely mail arrived just as IDLE started ("* 5 EXISTS"
            // before "+ idling"): look again right away. Twice in a row is a
            // real problem and goes through the caller's backoff.
            Err(e) => {
                self.idle_start_failures += 1;
                return if self.idle_start_failures == 1 {
                    Ok(true)
                } else {
                    Err(e.into())
                };
            }
        };
        match outcome? {
            imap::extensions::idle::WaitOutcome::MailboxChanged => Ok(true),
            imap::extensions::idle::WaitOutcome::TimedOut => Ok(false),
        }
    }
}

/// How far a move without the MOVE command got, for when the line is cut in
/// the middle of it and it is tried again.
#[derive(Default)]
struct MoveByHand {
    copied: bool,
    /// Messages that had the mark for deletion before.
    others: Vec<u32>,
}

/// Gives folders without a mark the role their name stands for, one each.
fn name_roles(folders: &mut [Folder]) {
    for (role, names) in ROLE_NAMES {
        if folders.iter().any(|f| f.role == Some(role)) {
            continue;
        }
        let at = names.iter().find_map(|name| {
            // "arXiv" is a site, not an archive.
            let fits = |f: &Folder| if *name == "Arxiv" { f.name == *name } else { fold(&f.name) == fold(name) };
            folders.iter().position(|f| f.role.is_none() && fits(f))
        });
        if let Some(i) = at {
            folders[i].role = Some(role);
        }
    }
}

/// append_with_flags puts the name in quotes without escaping it.
fn append_name(folder: &str) -> MailResult<String> {
    let quoted = quote(folder)?;
    Ok(quoted[1..quoted.len() - 1].to_string())
}

/// How long a server may take to put a sent message in Sent by itself.
const OWN_COPY_WAIT: Duration = Duration::from_secs(3);

/// Shorter in the tests against a local server (debug builds only).
fn poll_every() -> Duration {
    let set = std::env::var("OMAMAIL_TEST_POLL_MS").ok().filter(|_| cfg!(debug_assertions));
    set.and_then(|ms| ms.parse().ok()).map_or(POLL_EVERY, Duration::from_millis)
}

/// One condition of a search, as IMAP has it.
#[derive(Debug, PartialEq)]
struct Term {
    not: bool,
    key: &'static str,
    value: Option<String>,
}

/// A query in Gmail's syntax in IMAP's terms: every word has to be in the
/// mail, "quoted words" together, a word with a minus must not be. Operators
/// IMAP has no key for are looked for as they are.
fn search_terms(query: &str) -> Vec<Term> {
    let mut words = vec![String::new()];
    let mut quoted = false;
    for c in query.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => words.push(String::new()),
            c => words.last_mut().expect("never empty").push(c),
        }
    }
    let term = |word: String| {
        let (not, word) = match word.strip_prefix('-') {
            Some(rest) => (true, rest.to_string()),
            None => (false, word),
        };
        let (operator, rest) = word.split_once(':').unwrap_or(("", &word));
        let (key, value) = match (operator.to_ascii_lowercase().as_str(), rest) {
            ("from", _) => ("FROM", Some(rest)),
            ("to", _) => ("TO", Some(rest)),
            ("cc", _) => ("CC", Some(rest)),
            ("subject", _) => ("SUBJECT", Some(rest)),
            ("is", "unread") => ("UNSEEN", None),
            ("is", "read") => ("SEEN", None),
            ("is", "starred") => ("FLAGGED", None),
            ("has", "attachment") => ("HEADER Content-Type", Some("multipart/mixed")),
            _ => ("TEXT", Some(word.as_str())),
        };
        (value != Some("")).then(|| Term { not, key, value: value.map(String::from) })
    };
    words.into_iter().filter_map(term).collect()
}

const INDEX_LIMIT: usize = 20_000;
// At most 2 KB of headers per message: subjects and senders come from
// strangers and the index holds up to INDEX_LIMIT of them.
const INDEX_FETCH: &str = "(UID BODY.PEEK[HEADER.FIELDS (FROM SUBJECT)]<0.2048>)";

/// Folded "subject sender-name sender-email", each part capped.
fn index_text(header: &[u8]) -> String {
    let Some(m) = MessageParser::new().parse_headers(header) else {
        return String::new();
    };
    let mut hay: String = m.subject().unwrap_or_default().chars().take(300).collect();
    for p in people(m.from()).into_iter().take(3) {
        hay.push(' ');
        hay.extend(p.name.chars().take(100));
        hay.push(' ');
        hay.extend(p.email.chars().take(254));
    }
    fold(&hay)
}

#[derive(Default)]
struct HeaderIndex {
    uidvalidity: u32,
    max_uid: u32,
    /// (uid, folded "subject sender-name sender-email"), sorted by uid.
    entries: Vec<(u32, String)>,
}

/// Case-insensitive form for matching, Azerbaijani/Turkish aware: "İş" and
/// "iş" match, and the dotless ı matches i.
fn fold(text: &str) -> String {
    text.to_lowercase().replace('\u{307}', "").replace('ı', "i")
}

/// A refusal that may be gone at the next try, whatever the password.
fn is_passing(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    !m.contains("[authenticationfailed]") && [
        "temporar", "try again", "too many", "unavailable", "timed out", "timeout", "in use",
        "[limit]", "rate limit", "maximum number", "[inuse]", "[serverbug]", "internal error",
    ]
    .iter()
    .any(|k| m.contains(k))
}

/// The words after a response code: `[AUTHENTICATIONFAILED] Wrong password`.
fn without_code(message: &str) -> &str {
    let m = message.trim();
    match m.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
        Some((_, words)) if !words.trim().is_empty() => words.trim(),
        _ => m,
    }
}

/// Gmail answers NO for transient trouble too ("Too many simultaneous
/// connections", "Temporary System Problem"); only credential problems
/// should send the user back to the sign-in screen.
fn is_auth_failure(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    [
        "invalid credentials",
        "authenticationfailed",
        "application-specific password",
        "web browser",
        "web login",
        "password",
    ]
    .iter()
    .any(|k| m.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_said_once() {
        use imap::Authenticator;
        let bearer = Bearer::new("me@example.org", "abc");
        assert_eq!(bearer.process(b""), "user=me@example.org\x01auth=Bearer abc\x01\x01");
        // The server's reason for a refusal wants an empty answer.
        assert_eq!(bearer.process(br#"{"status":"400"}"#), "");
        assert!(token_refused("Outlook", "AUTHENTICATE failed.").contains("Forwarding and IMAP"));
        assert!(token_refused("Gmail", "[AUTHENTICATIONFAILED] Invalid credentials").ends_with(": Invalid credentials"));
    }

    #[test]
    fn a_refusal_is_shown_without_its_code() {
        assert_eq!(without_code("[AUTHENTICATIONFAILED] Turn on IMAP first"), "Turn on IMAP first");
        assert_eq!(without_code(" Wrong password "), "Wrong password");
        assert_eq!(without_code("[AUTHENTICATIONFAILED]"), "[AUTHENTICATIONFAILED]");
        assert_eq!(without_code("[broken"), "[broken");
    }

    #[test]
    fn reads_status_items() {
        let raw =
            b"* STATUS \"[Gmail]/Spam\" (UIDNEXT 120 UIDVALIDITY 7 UNSEEN 3)\r\nA1 OK done\r\n";
        assert_eq!(status_value(raw, "UNSEEN"), Some(3));
        assert_eq!(status_value(raw, "UIDNEXT"), Some(120));
        assert_eq!(status_value(raw, "UIDVALIDITY"), Some(7));
        assert_eq!(status_value(b"A1 OK\r\n", "UNSEEN"), None);
    }

    #[test]
    fn status_ignores_numbers_in_mailbox_name() {
        let raw = b"* STATUS \"UNSEEN 99 (x)\" (UNSEEN 2)\r\n";
        assert_eq!(status_value(raw, "UNSEEN"), Some(2));
    }

    #[test]
    fn uid_sets_are_sorted_and_validated() {
        assert_eq!(uid_set(&[5, 1, 5, 3]).unwrap(), "1,3,5");
        assert!(uid_set(&[]).is_err());
        assert!(uid_set(&[0]).is_err());
    }

    #[test]
    fn folding_matches_azerbaijani_case() {
        assert!(fold("İş Təklifi NeuroBridge").contains(&fold("iş")));
        assert!(fold("NeuroBridge.SI").contains("neuro"));
        assert!(fold("Qızıl").contains(&fold("qizil")));
    }

    #[test]
    fn sender_addresses_cannot_hide_their_domain() {
        // Shown as is when there is no display name: the override would
        // draw "ali\u{202E}moc.knab@evil.az" as "aliza.live@bank.com".
        let header = "From: <ali\u{202E}moc.knab@evil.az>\r\n\
                      To: Leyla <leyla\u{200B}@x.az>\r\n\r\n";
        let parsed = MessageParser::new().parse_headers(header.as_bytes()).unwrap();
        let from = people(parsed.from());
        assert_eq!(from[0].email, "alimoc.knab@evil.az");
        assert_eq!(people(parsed.to())[0].email, "leyla@x.az");
    }

    #[test]
    fn invisible_format_characters_are_dropped() {
        // Tag characters spell out hidden ASCII; these and the other
        // format controls render as nothing, like the zero-width space.
        let hidden = "pay\u{E0001}\u{E0041}\u{E007F}\u{206A}\u{206F}\u{1BCA0}\u{1BCA3}\u{1D173}\u{1D17A}pal.com";
        assert_eq!(display_text(hidden), "paypal.com");
        assert_eq!(crate::message::safe_filename("a\u{E0020}b.pdf", "f"), "ab.pdf");
        // Visible text around them stays.
        assert_eq!(display_text("Qızıl \u{2066}x\u{2069} 🙂"), "Qızıl x 🙂");
    }

    #[test]
    fn only_credential_errors_are_auth() {
        assert!(is_auth_failure("Invalid credentials (Failure)"));
        assert!(is_auth_failure("Application-specific password required"));
        assert!(!is_auth_failure(
            "Too many simultaneous connections. (Failure)"
        ));
        assert!(!is_auth_failure(
            "Temporary System Problem. Try again later"
        ));
    }

    #[test]
    fn other_servers_say_why_in_their_own_words() {
        for refused in ["Authentication failed", "LOGIN invalid credentials or IMAP is disabled", "Application password is REQUIRED"] {
            assert!(!is_passing(refused), "{refused}");
        }
        assert!(!is_passing("[AUTHENTICATIONFAILED] Wrong password. Please try again"));
        for passing in ["Too many simultaneous connections", "Service temporarily unavailable", "[LIMIT] LOGIN Rate limit hit",
            "[LIMIT] Maximum number of connections from user+IP exceeded", "[SERVERBUG] Internal error occurred", "[INUSE] Locked"] {
            assert!(is_passing(passing), "{passing}");
        }
    }

    #[test]
    fn a_folder_for_a_site_is_not_the_archive() {
        assert_eq!(named(&[("arXiv", None)])[0].1, None);
        assert_eq!(named(&[("Arxiv", None), ("arXiv", None)])[0].1, Some("archive"));
        assert_eq!(named(&[("ARCHIVE", None)])[0].1, Some("archive"));
    }

    fn named(names: &[(&str, Option<&'static str>)]) -> Vec<(String, Option<&'static str>)> {
        let mut folders: Vec<Folder> = names
            .iter()
            .map(|(name, role)| Folder { path: name.to_string(), name: name.to_string(), role: *role, unread: 0 })
            .collect();
        name_roles(&mut folders);
        folders.into_iter().map(|f| (f.name, f.role)).collect()
    }

    #[test]
    fn folders_the_server_does_not_mark_are_known_by_name() {
        let found = named(&[
            ("Inbox", Some("inbox")),
            ("Sent Messages", None),
            ("ЧЕРНОВИКИ", None),
            ("Deleted Messages", None),
            ("Work/Sent", None),
            ("Projects", None),
        ]);
        let roles: Vec<_> = found.iter().map(|(_, role)| *role).collect();
        assert_eq!(roles, [Some("inbox"), Some("sent"), Some("drafts"), Some("trash"), None, None]);
        // The server's word counts more than a name, and a role is given once.
        let found = named(&[("Trash", None), ("Papierkorb", Some("trash")), ("Spam", None), ("Junk", None)]);
        let roles: Vec<_> = found.iter().map(|(_, role)| *role).collect();
        assert_eq!(roles, [None, Some("trash"), None, Some("junk")]);
    }

    #[test]
    fn a_search_is_put_in_imap_terms() {
        let terms = |query: &str| {
            search_terms(query)
                .into_iter()
                .map(|t| format!("{}{}{}", if t.not { "NOT " } else { "" }, t.key, t.value.map(|v| format!(" {v}")).unwrap_or_default()))
                .collect::<Vec<_>>()
        };
        assert_eq!(terms("invoice may"), ["TEXT invoice", "TEXT may"]);
        assert_eq!(terms("From:leyla subject:\"board meeting\" -draft"), ["FROM leyla", "SUBJECT board meeting", "NOT TEXT draft"]);
        assert_eq!(terms("is:unread has:attachment -is:starred"), ["UNSEEN", "HEADER Content-Type multipart/mixed", "NOT FLAGGED"]);
        assert_eq!(terms("at 12:30"), ["TEXT at", "TEXT 12:30"]);
        assert!(terms("  \"\"  - from: ").is_empty());
        let mb = Mailbox::new(super::Account::gmail("a@b.c"), String::new());
        assert_eq!(mb.search_criteria("say \"a \\ b\"").unwrap(), "TEXT \"say\" TEXT \"a \\\\ b\"");
        assert!(mb.search_criteria("ödəniş").unwrap().starts_with("CHARSET UTF-8 TEXT "));
    }

    #[test]
    fn a_rebuilt_mailbox_does_not_reuse_uids() {
        let mut mb = Mailbox::new(super::Account::gmail("a@b.c"), String::new());
        assert!(mb.reject_reused_uids(0).is_ok());
        mb.uidvalidity = 4;
        assert!(mb.reject_reused_uids(4).is_ok());
        let err = mb.reject_reused_uids(9).unwrap_err();
        assert!(err.to_string().contains("mailbox changed"));
        assert_eq!(mb.validity_if_selected("INBOX"), None);
        mb.selected = Some("INBOX".into());
        assert_eq!(mb.validity_if_selected("INBOX"), Some(4));
        assert_eq!(mb.validity_if_selected("Sent"), None);
    }

    #[test]
    fn reads_where_moved_mail_landed() {
        let raw = b"* OK [COPYUID 7 3,5:6 41:43] (Success)\r\n* 3 EXPUNGE\r\n";
        assert_eq!(
            copy_uid(raw, &[3, 5, 6]),
            Some(Moved {
                uidvalidity: 7,
                uids: vec![41, 42, 43]
            })
        );
        assert_eq!(
            copy_uid(b"* OK [COPYUID 7 4:3 9:8]\r\n", &[3, 4]).map(|m| m.uids),
            Some(vec![8, 9])
        );
    }

    #[test]
    fn a_doubtful_copyuid_offers_no_undo() {
        // No COPYUID at all, or the tagged reply that imap 2.4 strips.
        assert_eq!(copy_uid(b"* 3 EXPUNGE\r\n", &[3]), None);
        // A UID that was not moved, or sets of different sizes.
        assert_eq!(copy_uid(b"* OK [COPYUID 7 4 41]\r\n", &[3]), None);
        assert_eq!(copy_uid(b"* OK [COPYUID 7 3,4 41]\r\n", &[3, 4]), None);
        // A range wider than what was moved is never expanded.
        assert_eq!(copy_uid(b"* OK [COPYUID 7 3 1:4294967295]\r\n", &[3]), None);
        assert_eq!(copy_uid(b"* OK [COPYUID 0 3 41]\r\n", &[3]), None);
        assert_eq!(copy_uid(b"* OK [COPYUID 7 3 x]\r\n", &[3]), None);
    }

    #[test]
    fn a_message_id_match_must_be_the_moved_message() {
        let mark = Mark {
            id: "<a@b>".into(),
            date: 1_700_000_000,
            size: 5120,
        };
        assert_eq!(only_match(&[(41, 1_700_000_000, 5120)], &mark), Some(41));
        // Namesakes: same Message-ID, but another arrival time or size.
        assert_eq!(only_match(&[(7, 1_600_000_000, 5120)], &mark), None);
        assert_eq!(only_match(&[(7, 1_700_000_000, 99)], &mark), None);
        assert_eq!(
            only_match(
                &[(7, 1_600_000_000, 5120), (41, 1_700_000_000, 5120)],
                &mark
            ),
            Some(41)
        );
        // The same FETCH twice (an unsolicited copy) is still one message.
        assert_eq!(
            only_match(
                &[(41, 1_700_000_000, 5120), (41, 1_700_000_000, 5120)],
                &mark
            ),
            Some(41)
        );
        // Two that match exactly cannot be told apart.
        assert_eq!(
            only_match(
                &[(41, 1_700_000_000, 5120), (42, 1_700_000_000, 5120)],
                &mark
            ),
            None
        );
        assert_eq!(only_match(&[], &mark), None);
    }

    #[test]
    fn reads_message_ids_from_mail_safely() {
        assert_eq!(
            message_id(b"Message-ID: <a.1@mail.gmail.com>\r\n\r\n").as_deref(),
            Some("<a.1@mail.gmail.com>")
        );
        // Any case, and folded onto the next line.
        assert_eq!(
            message_id(b"message-id:\r\n <x@y>\r\n").as_deref(),
            Some("<x@y>")
        );
        assert_eq!(message_id(b"\r\n"), None);
        assert_eq!(message_id(b"Message-ID: x@y\r\n"), None);
        // Nothing that could leave the quoted SEARCH string.
        assert_eq!(message_id(b"Message-ID: <a\"b@y>\r\n"), None);
        assert_eq!(message_id(b"Message-ID: <a\\b@y>\r\n"), None);
        assert_eq!(message_id(b"Message-ID: <a b@y>\r\n"), None);
        assert_eq!(message_id("Message-ID: <ə@y>\r\n".as_bytes()), None);
        assert_eq!(message_id("Mə: <x@y>\r\n".as_bytes()), None);
    }

    #[test]
    fn flag_updates_in_a_header_fetch_add_no_rows() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut out = stream.try_clone().unwrap();
            let mut lines = BufReader::new(stream);
            out.write_all(b"* OK ready\r\n").unwrap();
            let mut line = String::new();
            lines.read_line(&mut line).unwrap();
            let tag = line.split(' ').next().unwrap().to_string();
            out.write_all(format!("{tag} OK logged in\r\n").as_bytes()).unwrap();
            line.clear();
            lines.read_line(&mut line).unwrap();
            let tag = line.split(' ').next().unwrap().to_string();
            let header = "From: Ada <ada@example.test>\r\nSubject: Hello\r\n\r\n";
            let row = |seq: u32, uid: u32| {
                format!(
                    "* {seq} FETCH (UID {uid} FLAGS () INTERNALDATE \"01-Jan-2026 10:00:00 +0000\" \
                     BODY[HEADER.FIELDS (FROM TO SUBJECT DATE CONTENT-TYPE)] {{{}}}\r\n{header})\r\n",
                    header.len()
                )
            };
            let reply = format!(
                "{}* 2 FETCH (UID 12 FLAGS (\\Seen))\r\n{}* 1 FETCH (UID 11 FLAGS (\\Seen))\r\n{}{tag} OK done\r\n",
                row(1, 11),
                row(2, 12),
                row(2, 12),
            );
            out.write_all(reply.as_bytes()).unwrap();
        });

        let tcp = TcpStream::connect(addr).unwrap();
        let mut client = imap::Client::new(tcp);
        client.read_greeting().unwrap();
        let mut session = client.login("me@example.test", "secret").map_err(|(e, _)| e).unwrap();
        let fetches = session.fetch("1:2", HEADER_FETCH).unwrap();
        server.join().unwrap();

        let rows = listed(&fetches);
        let shown: Vec<(u32, &str)> = rows.iter().map(|m| (m.uid, m.subject.as_str())).collect();
        assert_eq!(shown, [(12, "Hello"), (11, "Hello")]);
        assert!(rows.iter().all(|m| m.from.len() == 1));
    }

    #[test]
    fn conversation_ids_come_from_the_asked_messages_reply() {
        // Flag changes made elsewhere can arrive first, in any reply.
        let raw = b"* 3 FETCH (FLAGS (\\Seen))\r\n\
            * 5 FETCH (UID 9 FLAGS ())\r\n\
            * 7 FETCH (UID 42 X-GM-THRID 1700000000000000001 X-GM-MSGID 1700000000000000002)\r\n\
            A7 OK Success\r\n";
        assert_eq!(fetched_number(raw, 42, "X-GM-THRID"), Some(1_700_000_000_000_000_001));
        assert_eq!(fetched_number(raw, 42, "X-GM-MSGID"), Some(1_700_000_000_000_000_002));
        // Another message's reply is not this one's.
        let other = b"* 5 FETCH (UID 9 X-GM-THRID 11 X-GM-MSGID 12)\r\n\
            * 7 FETCH (UID 42 X-GM-THRID 21 X-GM-MSGID 22)\r\nA7 OK\r\n";
        assert_eq!(fetched_number(other, 42, "X-GM-THRID"), Some(21));
        assert_eq!(fetched_number(other, 4, "X-GM-THRID"), None);
        assert_eq!(fetched_number(b"A7 OK\r\n", 42, "X-GM-THRID"), None);
        // A keyword spelled like an item is not the item.
        let keyword = b"* 7 FETCH (FLAGS (UID \\Seen) UID 42 X-GM-THRID 31 X-GM-MSGID 32)\r\nA7 OK\r\n";
        assert_eq!(fetched_number(keyword, 42, "X-GM-THRID"), Some(31));
    }

    #[test]
    fn quotes_escape_specials() {
        assert_eq!(quote(r#"a"b\c"#).unwrap(), r#""a\"b\\c""#);
        assert!(quote("INBOX\r\nA1 LOGOUT").is_err());
    }

    #[test]
    fn bounded_read_enforces_byte_limit_deadline_and_restores_timeout() {
        use std::io::ErrorKind;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            // 1) Under limit + restore check + explicit timeout preserved when clean
            let (mut s1, _) = listener.accept().unwrap();
            s1.write_all(b"hello").unwrap();
            std::thread::sleep(Duration::from_millis(30));
            s1.write_all(b"ok").unwrap();
            std::thread::sleep(Duration::from_millis(30));
            s1.write_all(b"!").unwrap();
            drop(s1);

            // 2) Over byte limit: 16 bytes sent while budget allows 10
            let (mut s2, _) = listener.accept().unwrap();
            s2.write_all(b"0123456789abcdef").unwrap();
            drop(s2);

            // 3) Drip feed exceeding total deadline
            let (mut s3, _) = listener.accept().unwrap();
            for _ in 0..12 {
                if s3.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            drop(s3);

            // 4) Stalled socket hitting read timeout
            let (_s4, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_millis(250));
        });

        // 1) Under limit + clearing budget restores NETWORK_TIMEOUT; clean state keeps DONE_TIMEOUT
        let c1 = TcpStream::connect(addr).unwrap();
        let sock1 = c1.try_clone().unwrap();
        let budget1 = Arc::new(Mutex::new(BudgetState {
            active: Some(ReadBudget {
                plaintext_bytes: 10,
                wire_bytes: 10,
                deadline: Instant::now() + Duration::from_secs(2),
            }),
            restore_read: false,
            restore_write: false,
        }));
        let mut tcp1 = BudgetedTcp {
            tcp: c1.try_clone().unwrap(),
            budget: Arc::clone(&budget1),
        };
        let mut buf = [0u8; 64];
        let n = tcp1.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"hello");
        assert!(budget1.lock().unwrap().restore_read);
        assert_eq!(budget1.lock().unwrap().active.unwrap().wire_bytes, 5);
        budget1.lock().unwrap().active = None;
        let n2 = tcp1.read(&mut buf).unwrap();
        assert_eq!(&buf[..n2], b"ok");
        assert!(!budget1.lock().unwrap().restore_read);
        assert_eq!(sock1.read_timeout().unwrap(), Some(NETWORK_TIMEOUT));
        sock1.set_read_timeout(Some(DONE_TIMEOUT)).unwrap();
        let n3 = tcp1.read(&mut buf).unwrap();
        assert_eq!(&buf[..n3], b"!");
        assert_eq!(sock1.read_timeout().unwrap(), Some(DONE_TIMEOUT));

        // 2) Over wire byte limit fails with InvalidData without reading past max_bytes + 1
        let mut c2 = TcpStream::connect(addr).unwrap();
        let budget2 = Arc::new(Mutex::new(BudgetState {
            active: Some(ReadBudget {
                plaintext_bytes: 100,
                wire_bytes: 10,
                deadline: Instant::now() + Duration::from_secs(2),
            }),
            restore_read: false,
            restore_write: false,
        }));
        let mut tcp2 = BudgetedTcp {
            tcp: c2.try_clone().unwrap(),
            budget: Arc::clone(&budget2),
        };
        let err = tcp2.read(&mut buf).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        let mut tail = Vec::new();
        c2.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, b"bcdef");

        // 3) Slow drip feed fails once total deadline expires
        let c3 = TcpStream::connect(addr).unwrap();
        let budget3 = Arc::new(Mutex::new(BudgetState {
            active: Some(ReadBudget {
                plaintext_bytes: 100,
                wire_bytes: 100,
                deadline: Instant::now() + Duration::from_millis(55),
            }),
            restore_read: false,
            restore_write: false,
        }));
        let mut tcp3 = BudgetedTcp {
            tcp: c3,
            budget: Arc::clone(&budget3),
        };
        let mut got_timeout = false;
        for _ in 0..12 {
            match tcp3.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::TimedOut => {
                    got_timeout = true;
                    break;
                }
                Err(e) => panic!("unexpected error: {e}"),
            }
        }
        assert!(got_timeout);

        // 4) Stalled stream fails with TimedOut via socket timeout (and plaintext budget check)
        let c4 = TcpStream::connect(addr).unwrap();
        let sock4 = c4.try_clone().unwrap();
        let budget4 = Arc::new(Mutex::new(BudgetState {
            active: Some(ReadBudget {
                plaintext_bytes: 100,
                wire_bytes: 100,
                deadline: Instant::now() + Duration::from_millis(50),
            }),
            restore_read: false,
            restore_write: false,
        }));
        let err4 = bounded_read(&mut &c4, &sock4, &budget4, false, &mut buf).unwrap_err();
        assert_eq!(err4.kind(), ErrorKind::TimedOut);

        server.join().unwrap();
    }
}
