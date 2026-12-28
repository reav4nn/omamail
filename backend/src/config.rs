use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const IMAGE_CACHE_BYTES: u64 = 32 * 1024 * 1024;
pub const IMAGE_CACHE_FILES: usize = 500;

fn xdg(var: &str, fallback: &str) -> PathBuf {
    let base = std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(fallback));
    base.join("omamail")
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}

pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state")
}

pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache")
}

/// Creates `dir` under the cache, with the cache root readable only by the
/// user: it holds images from private mail.
pub fn private_cache(sub: &str) -> std::io::Result<PathBuf> {
    ensure_private_dir(&cache_dir(), sub)
}

pub fn ensure_private_dir(root: &Path, sub: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)?;
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    let dir = root.join(sub);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    Ok(dir)
}

/// Refreshes a cached file's modification time so eviction keeps recent items.
pub fn touch(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Removes the oldest regular files across `dirs` (excluding `keep` and
/// in-flight `.tmp.` writes) until total size and count fit their limits.
pub fn prune_cache(
    dirs: &[&Path],
    keep: &HashSet<PathBuf>,
    max_bytes: u64,
    max_files: usize,
) {
    static PRUNE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = PRUNE.lock().unwrap_or_else(|e| e.into_inner());

    let mut total_bytes = 0u64;
    let mut total_files = 0usize;
    let mut entries: Vec<(SystemTime, PathBuf, u64)> = Vec::new();

    for dir in dirs {
        let Ok(read) = fs::read_dir(dir) else { continue };
        for entry in read.flatten() {
            let path = entry.path();
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.contains(".tmp."))
            {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else { continue };
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total_bytes = total_bytes.saturating_add(len);
            total_files += 1;
            entries.push((modified, path, len));
        }
    }

    if total_bytes <= max_bytes && total_files <= max_files {
        return;
    }

    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (_, path, len) in entries {
        if total_bytes <= max_bytes && total_files <= max_files {
            break;
        }
        if keep.contains(&path) {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => {
                total_bytes = total_bytes.saturating_sub(len);
                total_files = total_files.saturating_sub(1);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                total_bytes = total_bytes.saturating_sub(len);
                total_files = total_files.saturating_sub(1);
            }
            Err(_) => {}
        }
    }
}

pub fn prune_account_images(account: &str, keep: &HashSet<PathBuf>) {
    let base = cache_dir().join("accounts").join(account);
    let inline = base.join("inline");
    let images = base.join("images");
    prune_cache(&[&inline, &images], keep, IMAGE_CACHE_BYTES, IMAGE_CACHE_FILES);
}

pub fn download_dir() -> PathBuf {
    std::env::var_os("XDG_DOWNLOAD_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join("Downloads"))
}

/// How an account proves who it is to its servers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SignIn {
    /// A password in the keyring.
    #[default]
    Password,
    /// Through the browser; the keyring has the refresh token.
    Microsoft,
    /// Tokens from the desktop's Online Accounts, by the account's name there.
    Online(String),
}

impl SignIn {
    fn is_password(&self) -> bool {
        *self == SignIn::Password
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub email: String,
    #[serde(default = "default_imap_host")]
    pub imap_host: String,
    #[serde(default = "default_imap_port")]
    pub imap_port: u16,
    #[serde(default = "default_smtp_host")]
    pub smtp_host: String,
    #[serde(default = "default_smtp_port")]
    pub smtp_port: u16,
    /// The SMTP port starts in plain text and switches to TLS (587) before
    /// anything else is said; without it, TLS comes first (465).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub smtp_starttls: bool,
    /// Its servers do not know TLS 1.3, found at sign-in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tls12: bool,
    /// The name to sign in with, where that is not the address.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    #[serde(default, skip_serializing_if = "SignIn::is_password")]
    pub sign_in: SignIn,
}

fn default_imap_host() -> String {
    "imap.gmail.com".into()
}
fn default_imap_port() -> u16 {
    993
}
fn default_smtp_host() -> String {
    "smtp.gmail.com".into()
}
fn default_smtp_port() -> u16 {
    465
}

impl Account {
    pub fn gmail(email: &str) -> Self {
        Account {
            email: email.to_string(),
            imap_host: default_imap_host(),
            imap_port: default_imap_port(),
            smtp_host: default_smtp_host(),
            smtp_port: default_smtp_port(),
            smtp_starttls: false,
            tls12: false,
            user: String::new(),
            sign_in: SignIn::Password,
        }
    }

    /// Who is signed in to, for messages.
    pub fn service(&self) -> &str {
        match self.sign_in {
            SignIn::Microsoft => "Outlook",
            _ if self.imap_host == default_imap_host() => "Gmail",
            _ => &self.imap_host,
        }
    }

    pub fn login(&self) -> &str {
        if self.user.is_empty() { &self.email } else { &self.user }
    }

    /// Apple's IMAP server takes the name before the @, its SMTP server the
    /// whole address (support.apple.com/102525).
    pub fn imap_login(&self) -> &str {
        match self.login().split_once('@') {
            Some((name, _)) if self.imap_host == "imap.mail.me.com" => name,
            _ => self.login(),
        }
    }
}

/// Atomic write, readable only by the user.
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    // Unique per writer: two threads may cache the same image at once.
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp.{}.{n}", std::process::id()));
    // A leftover temp file would keep its old mode; start from scratch.
    let _ = fs::remove_file(&tmp);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let written = file.write_all(data).and_then(|()| file.sync_all());
    drop(file);
    let written = written.and_then(|()| fs::rename(&tmp, path));
    // A failed write or rename must not leave private data in a file that
    // sign-out never removes. Preserve the original error if cleanup fails.
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn an_account_signs_in_as_its_server_wants() {
        let mut account = Account::gmail("me@icloud.com");
        assert_eq!((account.imap_login(), account.login()), ("me@icloud.com", "me@icloud.com"));
        account.imap_host = "imap.mail.me.com".into();
        assert_eq!((account.imap_login(), account.login()), ("me", "me@icloud.com"));
        account.email = "me@example.org".into();
        account.user = "apple@icloud.com".into();
        assert_eq!((account.imap_login(), account.login()), ("apple", "apple@icloud.com"));
        account.imap_host = "imap.example.org".into();
        assert_eq!(account.imap_login(), "apple@icloud.com");
    }

    #[test]
    fn how_an_account_signs_in_is_kept_only_when_it_is_no_password() {
        let mut account = Account::gmail("me@gmail.com");
        assert!(!serde_json::to_string(&account).unwrap().contains("sign_in"));
        for (sign_in, written) in [(SignIn::Microsoft, r#""microsoft""#), (SignIn::Online("account_1".into()), r#"{"online":"account_1"}"#)] {
            account.sign_in = sign_in;
            let text = serde_json::to_string(&account).unwrap();
            assert!(text.contains(&format!(r#""sign_in":{written}"#)), "{text}");
            assert_eq!(serde_json::from_str::<Account>(&text).unwrap(), account);
        }
        assert_eq!(serde_json::from_str::<Account>(r#"{"email":"me@gmail.com"}"#).unwrap(), Account::gmail("me@gmail.com"));
    }

    #[test]
    fn a_failed_private_write_preserves_the_target_and_leaves_no_temp_file() {
        let dir = TempDir::new();
        let path = dir.path().join("watch.json");
        fs::create_dir(&path).unwrap();
        let previous = path.join("previous");
        fs::write(&previous, b"previous contents").unwrap();

        // Renaming a file over a non-empty directory fails after data is written.
        let err = write_private(&path, b"synthetic private data").unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::EISDIR));
        assert_eq!(fs::read(&previous).unwrap(), b"previous contents");
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        assert_eq!(names, ["watch.json"]);
    }

    #[test]
    fn a_successful_private_write_replaces_the_target_with_private_permissions() {
        let dir = TempDir::new();
        let path = dir.path().join("watch.json");
        fs::write(&path, b"old").unwrap();
        write_private(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn prune_cache_evicts_oldest_unkept_files_within_byte_and_file_caps() {
        use std::time::Duration;

        let dir = TempDir::new();
        let a = dir.path().join("inline");
        let b = dir.path().join("images");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();

        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let write_aged = |path: PathBuf, data: &[u8], age_secs: u64| -> PathBuf {
            let mut f = fs::File::create(&path).unwrap();
            f.write_all(data).unwrap();
            f.set_modified(t0 + Duration::from_secs(age_secs)).unwrap();
            path
        };

        let kept_oldest = write_aged(a.join("keep.png"), &[1; 6], 1);
        let evicted_old = write_aged(b.join("old.png"), &[2; 6], 2);
        let evicted_mid = write_aged(a.join("mid.png"), &[3; 6], 3);
        let kept_recent = write_aged(b.join("recent.png"), &[4; 6], 4);
        let tmp_inflight = write_aged(a.join("active.tmp.1.0"), &[5; 20], 0);

        // Keep protects `kept_oldest`; `tmp_inflight` is untouched; caps allow 12 bytes / 2 files.
        let keep = HashSet::from([kept_oldest.clone()]);
        prune_cache(&[&a, &b], &keep, 12, 3);

        assert!(kept_oldest.exists());
        assert!(!evicted_old.exists());
        assert!(!evicted_mid.exists());
        assert!(kept_recent.exists());
        assert!(tmp_inflight.exists());

        // Touching a file makes it newer than `extra` so only `kept_recent` survives at cap 1.
        let extra = write_aged(a.join("extra.png"), &[6; 6], 5);
        touch(&kept_recent);
        prune_cache(&[&a, &b], &HashSet::new(), 100, 1);
        assert!(!kept_oldest.exists());
        assert!(!extra.exists());
        assert!(kept_recent.exists());
    }
}
