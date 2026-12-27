//! The backend outlives the window for a while, so opening Omamail again
//! finds Gmail already signed in and the last bodies in memory.
//!
//! The window runs `omamail attach`, which connects to a socket in the
//! user's runtime directory and copies its stdin and stdout over it,
//! starting `omamail serve --linger` first when nothing answers. That
//! backend serves one window at a time (a newer one replaces the old) and
//! exits once the last window has been closed for the linger time chosen
//! in the settings (ten minutes by default), or at once when a window from
//! another version attaches, so an update takes effect.
//!
//! The socket lives in a 0700 directory owned by the user, and every peer
//! is checked to be the same user (SO_PEERCRED), so mail never crosses to
//! another account on the machine.

use super::drafts::Saving;
use super::{Inbox, Out, VERSION, ingest_requests, start_worker};
use crate::liveness;
use crate::settings::Settings;
use serde_json::{Value, json};
use std::io::{BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long `attach` waits for a backend it started.
const START_WAIT: Duration = Duration::from_secs(5);
const HELLO_WAIT: Duration = Duration::from_secs(3);
const HELLO: &str = "omamail-attach";

fn my_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// `$XDG_RUNTIME_DIR/omamail/panel.sock`, once the directory is known to be
/// the user's own and private. None means: do not linger, serve in-process.
fn socket_path() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("omamail");
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    let meta = std::fs::symlink_metadata(&dir).ok()?;
    if !meta.is_dir() || meta.uid() != my_uid() || meta.mode() & 0o077 != 0 {
        return None;
    }
    Some(dir.join("panel.sock"))
}

/// The process on the other end runs as this user.
fn peer_is_me(stream: &UnixStream) -> bool {
    let mut cred = libc::ucred { pid: 0, uid: u32::MAX, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the fd is a live socket owned by `stream`; `cred` and `len`
    // are valid for writes of the sizes given.
    let rc = unsafe {
        libc::getsockopt(
            std::os::fd::AsRawFd::as_raw_fd(stream),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    rc == 0 && cred.uid == my_uid()
}

/// One line, read a byte at a time so nothing after it is consumed.
fn read_line(stream: &mut UnixStream, limit: usize) -> Option<String> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    while line.len() < limit {
        match stream.read(&mut byte) {
            Ok(1) if byte[0] == b'\n' => return String::from_utf8(line).ok(),
            Ok(1) => line.push(byte[0]),
            _ => return None,
        }
    }
    None
}

// ------------------------------------------------------------------ attach

/// `omamail attach`: the window's end. Exits when the window or the
/// backend goes away.
pub fn attach() {
    let stream = if cfg!(feature = "demo") { None } else { socket_path().and_then(|p| connect_or_start(&p)) };
    let Some(stream) = stream else {
        // No private runtime directory (or the demo build): serve here.
        return super::run();
    };
    let Ok(mut from_backend) = stream.try_clone() else { return super::run() };
    std::thread::spawn(move || {
        pump(&mut from_backend, &mut std::io::stdout());
        // The backend went away: the window restarts us.
        std::process::exit(1);
    });
    let mut to_backend = stream;
    pump(&mut std::io::stdin(), &mut to_backend);
    let _ = to_backend.shutdown(Shutdown::Both);
}

/// Copies until either end closes. Plain reads and writes: io::copy would
/// splice between the pipe and the socket, which can sit on data a line
/// at a time conversation needs passed on at once.
fn pump(from: &mut impl Read, to: &mut impl Write) {
    let mut buf = [0u8; 16 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                if to.write_all(&buf[..n]).and_then(|_| to.flush()).is_err() {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

fn connect_or_start(path: &Path) -> Option<UnixStream> {
    for _ in 0..2 {
        match UnixStream::connect(path) {
            Ok(stream) if peer_is_me(&stream) => {
                if let Some(stream) = hello(stream) {
                    return Some(stream);
                }
                // Another version: it is leaving; wait for the socket to go.
                wait_until(|| !path.exists());
            }
            Ok(_) => return None,
            Err(_) => {}
        }
        start_backend()?;
        if let Some(stream) = wait_for(path) {
            return Some(stream);
        }
    }
    None
}

fn hello(mut stream: UnixStream) -> Option<UnixStream> {
    stream.set_read_timeout(Some(HELLO_WAIT)).ok()?;
    writeln!(stream, "{}", json!({"hello": HELLO, "version": VERSION})).ok()?;
    let reply: Value = serde_json::from_str(&read_line(&mut stream, 256)?).ok()?;
    stream.set_read_timeout(None).ok()?;
    (reply["ok"] == true).then_some(stream)
}

fn start_backend() -> Option<()> {
    let exe = std::env::current_exe().ok()?;
    Command::new(exe)
        .args(["serve", "--linger"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Its own process group: closing the window must not end it.
        .process_group(0)
        .spawn()
        .ok()?;
    Some(())
}

fn wait_for(path: &Path) -> Option<UnixStream> {
    let deadline = Instant::now() + START_WAIT;
    while Instant::now() < deadline {
        if let Ok(stream) = UnixStream::connect(path) {
            if !peer_is_me(&stream) {
                return None;
            }
            if let Some(stream) = hello(stream) {
                return Some(stream);
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    None
}

fn wait_until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + START_WAIT;
    while !done() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(30));
    }
}

// ----------------------------------------------------------------- backend

/// How long the backend stays after the last window leaves, read when the
/// window detaches so a changed setting applies to the next wait.
fn linger_wait() -> Duration {
    linger_wait_from(&crate::settings::path())
}

/// Before the first window attaches, the backend waits at least as long as
/// a starting window needs to reach it, whatever the linger setting says.
fn startup_wait(linger: Duration) -> Duration {
    linger.max(START_WAIT)
}

fn linger_wait_from(path: &Path) -> Duration {
    Settings::load_from(path).linger()
}

/// Set by SIGTERM: an update replacing this backend, or the session ending.
static TOLD_TO_END: AtomicBool = AtomicBool::new(false);

extern "C" fn told_to_end(_: libc::c_int) {
    TOLD_TO_END.store(true, Ordering::Release);
}

/// SIGTERM only sets the flag, so that what was being written is saved
/// before the process ends.
fn end_on_request() {
    let handler: extern "C" fn(libc::c_int) = told_to_end;
    // SAFETY: storing to an atomic is safe in a signal handler, and the
    // action is fully set up before it is passed on.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler as usize;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut());
    }
}

/// `omamail serve --linger`, started by `attach`.
pub fn linger() {
    end_on_request();
    let Some(path) = socket_path() else { return };
    let Some(listener) = bind(&path) else { return };
    if listener.set_nonblocking(true).is_err() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    liveness::start();
    let out = Out::new(None);
    let sending = Arc::new(AtomicBool::new(false));
    let tx = start_worker(out.clone(), Arc::clone(&sending), true);
    let leave = |path: &Path| {
        tx.settle(&sending, &out);
        let _ = std::fs::remove_file(path);
        std::process::exit(0);
    };
    let mut client = 0u64;
    let mut current: Option<UnixStream> = None;
    let mut saving = Saving::default();
    // When the last window left; None while one is attached.
    let alone = Arc::new(Mutex::new(Some((Instant::now(), startup_wait(linger_wait())))));
    loop {
        if TOLD_TO_END.load(Ordering::Acquire) {
            leave(&path);
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                if stream.set_nonblocking(false).is_err() || !peer_is_me(&stream) {
                    continue;
                }
                let _ = stream.set_read_timeout(Some(HELLO_WAIT));
                let Some(hello) = read_line(&mut stream, 256).and_then(|l| serde_json::from_str::<Value>(&l).ok())
                else {
                    continue;
                };
                if hello["hello"] != HELLO {
                    continue;
                }
                if hello["version"] != VERSION {
                    // An updated window: make way for its backend.
                    let _ = writeln!(stream, "{}", json!({"ok": false}));
                    drop(stream);
                    leave(&path);
                }
                let _ = stream.set_read_timeout(None);
                let Ok(writer) = stream.try_clone() else { continue };
                if writeln!(stream, "{}", json!({"ok": true})).is_err() {
                    continue;
                }
                client += 1;
                if let Some(old) = current.take() {
                    let _ = old.shutdown(Shutdown::Both);
                }
                out.attach(client, Box::new(writer));
                if let Ok(mut a) = alone.lock() {
                    *a = None;
                }
                if let Ok(reader) = stream.try_clone() {
                    let (tx, out, alone, id) = (tx.clone(), out.clone(), Arc::clone(&alone), client);
                    std::thread::spawn(move || serve_window(reader, id, tx, out, alone));
                }
                current = Some(stream);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                match alone.lock().ok().and_then(|a| *a) {
                    None => saving.reset(),
                    // What was being written is saved before leaving, however
                    // long Gmail stays out of reach; a window opened
                    // meanwhile finds this backend, and the mail.
                    Some((left, wait)) if tx.unsaved() => {
                        if !tx.busy() && !sending.load(Ordering::Acquire) && saving.due(left.elapsed(), wait) {
                            tx.save_held();
                        }
                    }
                    Some((left, wait)) if left.elapsed() >= wait => {
                        leave(&path);
                    }
                    Some(_) => {}
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Binds the socket. A path left by a backend that died is removed; one
/// that still answers belongs to a running backend, and this one leaves.
fn bind(path: &Path) -> Option<UnixListener> {
    match UnixListener::bind(path) {
        Ok(l) => Some(l),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if UnixStream::connect(path).is_ok() {
                return None;
            }
            std::fs::remove_file(path).ok()?;
            UnixListener::bind(path).ok()
        }
        Err(_) => None,
    }
}

/// Reads one window's requests until it closes, then starts the linger
/// clock if no newer window took its place.
fn serve_window(
    stream: UnixStream,
    client: u64,
    tx: Inbox,
    out: Out,
    alone: Arc<Mutex<Option<(Instant, Duration)>>>,
) {
    let replies = out.for_client(client);
    let mut reader = BufReader::new(stream);
    ingest_requests(&mut reader, Some(client), &tx, &replies);
    // `linger()` retains a clone in `current`, so shut the socket down here
    // so `omamail attach` sees EOF immediately after an early exit.
    let _ = reader.get_ref().shutdown(Shutdown::Both);
    out.detach(client);
    let Ok(sink) = out.sink.lock() else { return };
    if sink.client == client
        && let Ok(mut a) = alone.lock()
    {
        *a = Some((Instant::now(), linger_wait()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    #[test]
    fn zero_linger_still_waits_for_the_first_window() {
        assert_eq!(startup_wait(Duration::ZERO), START_WAIT);
        assert_eq!(startup_wait(Duration::from_secs(1800)), Duration::from_secs(1800));
    }

    #[test]
    fn linger_reads_settings() {
        let dir = crate::test_support::TempDir::new();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, r#"{"linger":0}"#).unwrap();
        assert_eq!(linger_wait_from(&file), Duration::ZERO);
        std::fs::write(&file, r#"{"linger":30}"#).unwrap();
        assert_eq!(linger_wait_from(&file), Duration::from_secs(1800));
    }

    #[test]
    fn serve_window_closes_peer_eof_even_when_linger_keeps_a_clone() {
        let (mut peer, server_stream) = UnixStream::pair().unwrap();
        let _kept_clone = server_stream.try_clone().unwrap();
        let writer = server_stream.try_clone().unwrap();
        let out = Out::new(None);
        out.attach(1, Box::new(writer));
        let (tx, _rx) = mpsc::sync_channel(4);
        let inbox = Inbox::new(tx, Arc::new(AtomicUsize::new(0)), 4);
        let alone = Arc::new(Mutex::new(None));

        let handle = std::thread::spawn({
            let out = out.clone();
            let alone = Arc::clone(&alone);
            move || serve_window(server_stream, 1, inbox, out, alone)
        });

        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let huge = format!("{{\"id\":1,\"cmd\":\"{}\"}}\n", "a".repeat(super::super::MAX_REQUEST_BYTES + 8));
        peer.write_all(huge.as_bytes()).unwrap();
        let mut received = String::new();
        peer.read_to_string(&mut received).unwrap();
        let reply: Value = serde_json::from_str(received.lines().next().unwrap()).unwrap();
        assert_eq!(reply["error"], "request too large");
        handle.join().unwrap();
    }
}
