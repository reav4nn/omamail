//! Signing in without a password: with Microsoft in the browser, or with an
//! account the desktop already knows (GNOME Online Accounts, for Google).
//!
//! The mail servers take a token that is good for about an hour. For
//! Microsoft it is fetched with the refresh token, which lives in the
//! keyring where other accounts have their password. Online Accounts keeps
//! its own secrets and hands the token out over D-Bus.

use crate::config::{Account, SignIn};
use crate::{accounts, secret};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Debug, PartialEq)]
pub enum TokenError {
    /// Only signing in again helps.
    Refused(String),
    /// It may work the next time.
    Passing(String),
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TokenError::Refused(e) | TokenError::Passing(e) => f.write_str(e),
        }
    }
}

/// What the keyring has for the account; empty for one that keeps nothing
/// there.
pub fn credential(account: &Account) -> Result<Option<String>, String> {
    match account.sign_in {
        SignIn::Online(_) => Ok(Some(String::new())),
        _ => secret::lookup(&account.email),
    }
}

// ------------------------------------------------------------------ tokens

struct Token {
    access: String,
    until: SystemTime,
    /// The newest refresh token, and the one it all began with, which is what
    /// a mailbox opened earlier still holds.
    refresh: String,
    began: String,
    /// The one the keyring has, as far as this process knows.
    kept: String,
}

/// A token this close to its end is not worth starting a connection with.
const MARGIN: Duration = Duration::from_secs(120);

/// By address. Held while a new one is fetched, so that the window's two
/// connections do not both ask.
fn tokens() -> MutexGuard<'static, HashMap<String, Token>> {
    static TOKENS: LazyLock<Mutex<HashMap<String, Token>>> = LazyLock::new(Mutex::default);
    TOKENS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The token to show the mail servers, other than the one they refused.
pub fn bearer(account: &Account, secret: &str, refused: Option<&str>) -> Result<String, TokenError> {
    match &account.sign_in {
        SignIn::Password => Ok(secret.into()),
        SignIn::Online(id) => online::token(id, refused.is_some()),
        SignIn::Microsoft => {
            let mut tokens = tokens();
            let known = tokens.get(&account.email);
            // Another connection may have replaced the refused one already.
            if let Some(token) = known
                && refused != Some(token.access.as_str())
                && SystemTime::now() + MARGIN < token.until
            {
                return Ok(token.access.clone());
            }
            let (refresh, began, kept) = match known {
                Some(t) if [&t.began, &t.kept, &t.refresh].iter().any(|s| *s == secret) => {
                    (t.refresh.clone(), t.began.clone(), t.kept.clone())
                }
                _ => (secret.to_string(), secret.to_string(), secret.to_string()),
            };
            let grant = microsoft::renew(&refresh)?;
            let access = grant.access.clone();
            let refresh = grant.refresh.unwrap_or(refresh);
            let behind = refresh != kept;
            tokens.insert(account.email.clone(), Token { access: grant.access, until: grant.until, refresh, began, kept });
            drop(tokens);
            if behind {
                // Not waited for: a locked keyring may ask the user first.
                let email = account.email.clone();
                std::thread::spawn(move || keep(&email));
            }
            Ok(access)
        }
    }
}

/// Each refresh token is good for 90 days, and comes with a newer one when
/// used. Only in the place of the one it came from: the account may have been
/// removed or signed in to again meanwhile.
fn keep(email: &str) {
    let Some((kept, newest)) = tokens().get(email).map(|t| (t.kept.clone(), t.refresh.clone())) else { return };
    let ours = || secret::lookup(email).is_ok_and(|there| there.as_deref() == Some(&kept));
    // Before the lock, which nobody may hold while the keyring is locked.
    if !ours() {
        return;
    }
    let Ok(lock) = accounts::lock() else { return };
    let stored = ours() && secret::store(email, &newest).is_ok();
    drop(lock);
    if let Some(token) = tokens().get_mut(email)
        && stored
        && token.kept == kept
    {
        token.kept = newest;
    }
}

pub fn forget(email: &str) {
    tokens().remove(email);
}

fn random() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

// --------------------------------------------------------------- Microsoft

pub mod microsoft {
    use super::*;

    /// Omamail as registered with Microsoft. A program on people's own
    /// computers has no secret to go with it.
    const CLIENT: &str = "";
    const LOGIN: &str = "https://login.microsoftonline.com/common/oauth2/v2.0";
    const SCOPE: &str = "openid email profile offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send";
    /// Where Microsoft keeps personal accounts: Outlook.com, Hotmail.
    const PERSONAL: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
    const BROWSER_WAIT: Duration = Duration::from_secs(15 * 60);

    /// The tests bring their own Microsoft, as "address IMAP-port SMTP-port";
    /// a release build has only the one.
    fn stand_in() -> Option<(String, u16, u16)> {
        let text = std::env::var("OMAMAIL_TEST_MICROSOFT").ok().filter(|_| cfg!(debug_assertions))?;
        let mut parts = text.split(' ');
        Some((parts.next()?.into(), parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
    }

    fn login() -> String {
        stand_in().map_or_else(|| LOGIN.into(), |(login, ..)| login)
    }

    /// Whether this copy of Omamail is registered with Microsoft at all.
    pub fn ready() -> bool {
        !CLIENT.is_empty() || stand_in().is_some()
    }

    /// What Microsoft answers with.
    pub struct Grant {
        pub access: String,
        pub until: SystemTime,
        pub refresh: Option<String>,
        pub who: Option<Who>,
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Who {
        pub email: String,
        /// The name to sign in with, where that is not the address.
        pub user: String,
        pub personal: bool,
    }

    impl Who {
        /// From the ID token. It came straight from Microsoft over TLS, so
        /// its signature needs no check (OpenID Connect Core, 3.1.3.7).
        pub fn read(id_token: &str) -> Option<Self> {
            let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(id_token.split('.').nth(1)?.trim_end_matches('=')).ok()?).ok()?;
            let address = |claim: &str| {
                claims[claim].as_str().map(str::trim).filter(|a| a.parse::<lettre::Address>().is_ok()).map(String::from)
            };
            let name = address("preferred_username");
            let email = address("email").or_else(|| name.clone())?;
            let user = name.filter(|n| !n.eq_ignore_ascii_case(&email)).unwrap_or_default();
            Some(Who { user, personal: claims["tid"] == PERSONAL, email })
        }

        pub fn account(&self) -> Account {
            let account = Account {
                email: self.email.clone(),
                imap_host: "outlook.office365.com".into(),
                imap_port: 993,
                smtp_host: if self.personal { "smtp-mail.outlook.com" } else { "smtp.office365.com" }.into(),
                smtp_port: 587,
                smtp_starttls: true,
                tls12: false,
                user: self.user.clone(),
                sign_in: SignIn::Microsoft,
            };
            match stand_in() {
                Some((_, imap_port, smtp_port)) => {
                    let here = "127.0.0.1".to_string();
                    Account { imap_host: here.clone(), imap_port, smtp_host: here, smtp_port, ..account }
                }
                None => account,
            }
        }
    }

    fn agent() -> ureq::Agent {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(crate::tls::image_provider())
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .https_only(true)
            .timeout_global(Some(Duration::from_secs(20)))
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent("Omamail")
            .build()
            .into()
    }

    fn ask(form: &[(&str, &str)]) -> Result<Grant, TokenError> {
        let passing = |e: &dyn std::fmt::Display| TokenError::Passing(format!("Microsoft could not be reached: {e}"));
        let mut answer = agent()
            .post(format!("{}/token", login()))
            .send_form(form.iter().copied().chain([("client_id", CLIENT), ("scope", SCOPE)]))
            .map_err(|e| passing(&e))?;
        let status = answer.status();
        let text = answer.body_mut().with_config().limit(256 * 1024).read_to_string().map_err(|e| passing(&e))?;
        read(status.as_u16(), &text)
    }

    pub fn read(status: u16, text: &str) -> Result<Grant, TokenError> {
        let value: Value = serde_json::from_str(text).unwrap_or_default();
        if let Some(access) = value["access_token"].as_str().filter(|_| status == 200) {
            return Ok(Grant {
                access: access.into(),
                until: SystemTime::now() + Duration::from_secs(value["expires_in"].as_u64().unwrap_or(0).min(24 * 3600)),
                refresh: value["refresh_token"].as_str().map(String::from),
                who: value["id_token"].as_str().and_then(Who::read),
            });
        }
        // Its first line says what is wrong, the rest is for its developers.
        let why = value["error_description"].as_str().unwrap_or_default().lines().next().unwrap_or_default();
        let why: String = why.chars().filter(|c| !c.is_control()).take(300).collect();
        match value["error"].as_str().filter(|_| status != 429 && status < 500) {
            Some("temporarily_unavailable" | "server_error") | None => {
                Err(TokenError::Passing(format!("Microsoft did not answer as expected ({status}). Try again later.")))
            }
            Some("invalid_grant" | "interaction_required" | "login_required" | "consent_required") => {
                Err(TokenError::Refused(format!("Microsoft asks you to sign in again. {why}").trim().into()))
            }
            Some(error) => Err(TokenError::Refused(format!("Microsoft refused the sign-in: {}", if why.is_empty() { error } else { &why }))),
        }
    }

    pub fn renew(refresh: &str) -> Result<Grant, TokenError> {
        ask(&[("grant_type", "refresh_token"), ("refresh_token", refresh)])
    }

    /// A sign-in the browser is asked for: open `url`, then `wait`.
    pub struct Visit {
        pub url: String,
        listeners: Vec<TcpListener>,
        back: String,
        state: String,
        verifier: String,
    }

    /// hint: the address typed so far, filled in on Microsoft's page.
    pub fn visit(hint: &str) -> std::io::Result<Visit> {
        let first = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = first.local_addr()?.port();
        // The browser may take localhost for either.
        let second = TcpListener::bind((Ipv6Addr::LOCALHOST, port)).ok();
        let listeners: Vec<_> = [Some(first), second].into_iter().flatten().collect();
        for listener in &listeners {
            listener.set_nonblocking(true)?;
        }
        let (state, verifier) = (random()?, random()?);
        let back = format!("http://localhost:{port}");
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut asked = vec![
            ("client_id", CLIENT),
            ("response_type", "code"),
            ("response_mode", "query"),
            ("redirect_uri", &back),
            ("scope", SCOPE),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ];
        // Without an address, one is picked even when the browser knows one.
        asked.push(if hint.is_empty() { ("prompt", "select_account") } else { ("login_hint", hint) });
        let query: Vec<String> = asked.iter().map(|(k, v)| format!("{k}={}", quote(v))).collect();
        Ok(Visit { url: format!("{}/authorize?{}", login(), query.join("&")), listeners, back, state, verifier })
    }

    impl Visit {
        /// Until the browser comes back, or `stopped`, which gives None.
        pub fn wait(&self, stopped: impl Fn() -> bool) -> Result<Option<(Grant, Who)>, TokenError> {
            let end = Instant::now() + BROWSER_WAIT;
            while !stopped() {
                if Instant::now() > end {
                    return Err(TokenError::Refused("Signing in took too long. Try again.".into()));
                }
                let Some(mut stream) = self.listeners.iter().find_map(|l| l.accept().ok()).map(|(stream, _)| stream) else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                match self.answer(&mut stream) {
                    None => {}
                    Some(Err(why)) => return Err(TokenError::Refused(why)),
                    Some(Ok(code)) => {
                        let grant = ask(&[
                            ("grant_type", "authorization_code"),
                            ("code", &code),
                            ("redirect_uri", &self.back),
                            ("code_verifier", &self.verifier),
                        ])?;
                        return match &grant.who {
                            Some(who) if grant.refresh.is_some() => Ok(Some((Grant { who: None, ..grant }, who.clone()))),
                            _ => Err(TokenError::Refused("Microsoft did not say whose account this is.".into())),
                        };
                    }
                }
            }
            Ok(None)
        }

        /// None for a request that is not the browser coming back, such as
        /// one for an icon, or from another program that guesses.
        fn answer(&self, stream: &mut TcpStream) -> Option<Result<String, String>> {
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let end = Instant::now() + Duration::from_secs(4);
            let mut head = Vec::new();
            let mut part = [0u8; 2048];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 32 * 1024 && Instant::now() < end {
                match stream.read(&mut part) {
                    Ok(n) if n > 0 => head.extend_from_slice(&part[..n]),
                    _ => break,
                }
            }
            let head = String::from_utf8_lossy(&head);
            let found = came_back(head.lines().next().unwrap_or_default(), &self.state);
            let (status, words) = match &found {
                None => ("404 Not Found", "Nothing here."),
                Some(Ok(_)) => ("200 OK", "You can close this page and go back to Omamail."),
                Some(Err(_)) => ("200 OK", "Omamail was not let in. You can close this page."),
            };
            let page = format!("<!doctype html><meta charset=utf-8><title>Omamail</title><body style=\"font:16px sans-serif;margin:4em\">{words}");
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}",
                page.len()
            );
            found
        }
    }

    /// The code in the browser's first line, or why there is none.
    pub fn came_back(line: &str, state: &str) -> Option<Result<String, String>> {
        let target = line.strip_prefix("GET /")?.split(' ').next()?;
        let query: HashMap<String, String> = target
            .strip_prefix('?')?
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(k, v)| (k.to_string(), unquote(v)))
            .collect();
        if query.get("state").map(String::as_str) != Some(state) {
            return None;
        }
        if let Some(code) = query.get("code") {
            return Some(Ok(code.clone()));
        }
        let why: String = query.get("error_description").map(|d| d.lines().next().unwrap_or_default()).unwrap_or_default()
            .chars().filter(|c| !c.is_control()).take(300).collect();
        Some(Err(match query.get("error")?.as_str() {
            "access_denied" => "Signing in was cancelled in the browser.".into(),
            error => format!("Microsoft refused the sign-in: {}", if why.is_empty() { error } else { &why }),
        }))
    }

    pub fn quote(text: &str) -> String {
        text.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect()
    }

    pub fn unquote(text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
            out.push(hex.unwrap_or(if bytes[i] == b'+' { b' ' } else { bytes[i] }));
            i += if hex.is_some() { 3 } else { 1 };
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Kept for the login that follows, so that it does not ask again.
    pub fn remember(email: &str, grant: &Grant) {
        let refresh = grant.refresh.clone().unwrap_or_default();
        tokens().insert(email.into(), Token { access: grant.access.clone(), until: grant.until, began: refresh.clone(), kept: refresh.clone(), refresh });
    }
}

// --------------------------------------------------------- Online Accounts

pub mod online {
    use super::*;

    const NAME: &str = "org.gnome.OnlineAccounts";
    const ROOT: &str = "/org/gnome/OnlineAccounts";

    /// A mail account the desktop knows, and how to sign in to it.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Found {
        pub id: String,
        pub attention: bool,
        /// None for one Omamail cannot use: no mail, or a password in it.
        pub account: Option<Account>,
    }

    /// Together, however many questions it takes: the window waits for it.
    const PATIENCE: Duration = Duration::from_secs(12);

    /// The token comes over a pipe, as passwords do.
    fn call(path: &str, interface: &str, method: &str, end: Instant) -> Result<Value, String> {
        let left = end.saturating_duration_since(Instant::now()).as_secs();
        if left == 0 {
            return Err("no answer in time".into());
        }
        let out = Command::new("busctl")
            .args(["--user", "--json=short", &format!("--timeout={left}"), "call", NAME, path, interface, method])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("busctl is not available: {e}"))?;
        if !out.status.success() {
            let words = String::from_utf8_lossy(&out.stderr);
            let words = words.trim().trim_start_matches("Call failed: ");
            return Err(words.chars().filter(|c| !c.is_control()).take(300).collect());
        }
        serde_json::from_slice(&out.stdout).map_err(|_| "Online Accounts gave an unreadable answer".into())
    }

    pub fn list() -> Result<Vec<Found>, String> {
        list_until(Instant::now() + PATIENCE)
    }

    fn list_until(end: Instant) -> Result<Vec<Found>, String> {
        call(ROOT, "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", end).map(|objects| read(&objects))
    }

    pub fn read(objects: &Value) -> Vec<Found> {
        let mut found: Vec<Found> = objects["data"][0]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(path, interfaces)| {
                let of = |interface: &str, key: &str| interfaces[format!("{NAME}.{interface}")][key]["data"].clone();
                let text = |interface: &str, key: &str| of(interface, key).as_str().unwrap_or_default().to_string();
                let yes = |interface: &str, key: &str| of(interface, key) == true;
                let id = path.strip_prefix(ROOT)?.strip_prefix("/Accounts/")?.to_string();
                let usable = interfaces.get(format!("{NAME}.OAuth2Based")).is_some()
                    && !yes("Account", "MailDisabled")
                    && yes("Mail", "ImapSupported")
                    && yes("Mail", "ImapUseSsl")
                    && yes("Mail", "SmtpSupported")
                    && yes("Mail", "SmtpAuthXoauth2")
                    && (yes("Mail", "SmtpUseSsl") || yes("Mail", "SmtpUseTls"));
                let account = usable.then(|| {
                    let (email, user) = (text("Mail", "EmailAddress"), text("Mail", "ImapUserName"));
                    let (imap_host, imap_port) = host(&text("Mail", "ImapHost"), 993);
                    let starttls = !yes("Mail", "SmtpUseSsl");
                    let (smtp_host, smtp_port) = host(&text("Mail", "SmtpHost"), if starttls { 587 } else { 465 });
                    Account {
                        user: if user.eq_ignore_ascii_case(&email) { String::new() } else { user },
                        email,
                        imap_host,
                        imap_port,
                        smtp_host,
                        smtp_port,
                        smtp_starttls: starttls,
                        tls12: false,
                        sign_in: SignIn::Online(id.clone()),
                    }
                });
                Some(Found {
                    attention: yes("Account", "AttentionNeeded"),
                    account: account.filter(|a| a.email.parse::<lettre::Address>().is_ok()),
                    id,
                })
            })
            .collect();
        found.sort_by(|a, b| a.id.cmp(&b.id));
        found
    }

    fn host(text: &str, port: u16) -> (String, u16) {
        match text.rsplit_once(':').map(|(host, port)| (host, port.parse())) {
            Some((host, Ok(port))) => (host.into(), port),
            _ => (text.into(), port),
        }
    }

    pub fn token(id: &str, fresh: bool) -> Result<String, TokenError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(TokenError::Refused("Sign in again".into()));
        }
        let end = Instant::now() + PATIENCE;
        let path = format!("{ROOT}/Accounts/{id}");
        let ask = || {
            let answer = call(&path, &format!("{NAME}.OAuth2Based"), "GetAccessToken", end)?;
            answer["data"][0].as_str().filter(|t| !t.is_empty()).map(String::from).ok_or_else(|| "Online Accounts gave no token".into())
        };
        let ensure = || call(&path, &format!("{NAME}.Account"), "EnsureCredentials", end);
        if fresh {
            // Looks whether the token still works, and gets a new one if not.
            let _ = ensure();
        }
        ask().map_err(|e: String| {
            // Its words do not say whether to give up; its list does.
            let _ = ensure();
            judge(id, &list_until(end), e)
        })
    }

    pub fn judge(id: &str, now: &Result<Vec<Found>, String>, error: String) -> TokenError {
        match now {
            Ok(found) => match found.iter().find(|f| f.id == id) {
                None => TokenError::Refused("This account is no longer in Online Accounts. Sign in again.".into()),
                Some(f) if f.attention => TokenError::Refused("Online Accounts asks you to sign in to this account again.".into()),
                Some(_) => TokenError::Passing(format!("Online Accounts: {error}")),
            },
            Err(_) => TokenError::Passing(format!("Online Accounts does not answer: {error}")),
        }
    }

    /// Opens the desktop's window for these accounts.
    pub fn open() -> Result<(), String> {
        for (program, args) in [("gnome-online-accounts-gtk", &[][..]), ("gnome-control-center", &["online-accounts"][..])] {
            let started = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
            if let Ok(mut child) = started {
                std::thread::spawn(move || child.wait());
                return Ok(());
            }
        }
        Err("Install the package gnome-online-accounts-gtk first, then try again.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::microsoft::{Who, came_back, quote, read, unquote, visit};
    use super::*;
    use serde_json::json;

    fn id_token(claims: Value) -> String {
        format!("e30.{}.sig", URL_SAFE_NO_PAD.encode(claims.to_string()))
    }

    #[test]
    fn a_refused_token_that_was_replaced_meanwhile_is_not_replaced_again() {
        let account = Account { sign_in: SignIn::Microsoft, ..Account::gmail("replaced@example.test") };
        let token = Token {
            access: "second".into(),
            until: SystemTime::now() + Duration::from_secs(3000),
            refresh: "r2".into(),
            began: "r1".into(),
            kept: "r2".into(),
        };
        tokens().insert(account.email.clone(), token);
        assert!(bearer(&account, "r1", Some("first")).is_ok_and(|t| t == "second"));
        assert!(bearer(&account, "r1", None).is_ok_and(|t| t == "second"));
        forget(&account.email);
    }

    #[test]
    fn a_busy_microsoft_does_not_ask_to_sign_in_again() {
        for (status, error) in [(429, "invalid_request"), (500, "unknown_error"), (503, "service_unavailable"), (504, "invalid_grant"), (400, "temporarily_unavailable")] {
            let said = read(status, &json!({"error": error, "error_description": "AADSTS90055: Busy."}).to_string());
            assert!(matches!(said, Err(TokenError::Passing(_))), "{status} {error}");
        }
        assert!(matches!(read(400, r#"{"error":"invalid_grant"}"#), Err(TokenError::Refused(_))));
    }

    #[test]
    fn a_microsoft_account_gets_the_servers_of_its_kind() {
        let personal = "9188040d-6c67-4c5b-b112-36a304b66dad";
        let who = Who::read(&id_token(json!({"tid": personal, "email": "me@outlook.com", "preferred_username": "me@outlook.com"}))).unwrap();
        assert_eq!((who.account().smtp_host.as_str(), who.user.as_str()), ("smtp-mail.outlook.com", ""));
        // At work the name to sign in with can differ from the address.
        let who = Who::read(&id_token(json!({"tid": "contoso", "email": "Me@example.org", "preferred_username": "m123@example.org"}))).unwrap();
        let account = who.account();
        assert_eq!((account.smtp_host.as_str(), account.email.as_str(), account.login()), ("smtp.office365.com", "Me@example.org", "m123@example.org"));
        assert_eq!((account.service(), &account.sign_in), ("Outlook", &SignIn::Microsoft));
        // Without an address of its own, the name is one.
        let who = Who::read(&id_token(json!({"tid": "contoso", "preferred_username": "m@example.org"}))).unwrap();
        assert_eq!((who.email.as_str(), who.user.as_str()), ("m@example.org", ""));
        for broken in ["", "e30.e30.sig", "a.b", "e30.%%%.sig"] {
            assert_eq!(Who::read(broken), None, "{broken}");
        }
        assert_eq!(Who::read(&id_token(json!({"email": "not an address\r\n", "preferred_username": "+994501234567"}))), None);
    }

    #[test]
    fn only_a_refusal_asks_to_sign_in_again() {
        let grant = read(200, r#"{"access_token":"a","expires_in":3600,"refresh_token":"r"}"#).ok().unwrap();
        assert_eq!((grant.access.as_str(), grant.refresh.as_deref()), ("a", Some("r")));
        assert!(grant.until > SystemTime::now() + Duration::from_secs(3500));
        let error = |status, text: &str| read(status, text).err().unwrap();
        for refused in ["invalid_grant", "interaction_required", "consent_required", "invalid_client"] {
            assert!(matches!(error(400, &json!({"error": refused}).to_string()), TokenError::Refused(_)), "{refused}");
        }
        for passing in [(503, r#"{"error":"temporarily_unavailable"}"#), (502, "<html>"), (200, "{}"), (429, "")] {
            assert!(matches!(error(passing.0, passing.1), TokenError::Passing(_)), "{passing:?}");
        }
        let words = error(400, r#"{"error":"invalid_grant","error_description":"AADSTS70000: The grant expired.\r\nTrace ID: 1"}"#).to_string();
        assert!(words.contains("The grant expired.") && !words.contains("Trace"), "{words}");
    }

    #[test]
    fn only_the_browser_coming_back_ends_the_wait() {
        assert_eq!(came_back("GET /?code=a%2Fb+c&state=s HTTP/1.1", "s"), Some(Ok("a/b c".into())));
        for other in ["GET /favicon.ico HTTP/1.1", "GET /?code=x&state=t HTTP/1.1", "GET /?code=x HTTP/1.1", "POST /?code=x&state=s HTTP/1.1", ""] {
            assert_eq!(came_back(other, "s"), None, "{other}");
        }
        let cancelled = came_back("GET /?error=access_denied&error_description=no&state=s HTTP/1.1", "s");
        assert_eq!(cancelled, Some(Err("Signing in was cancelled in the browser.".into())));
        assert!(came_back("GET /?error=server_error&error_description=Bad%0d%0aday&state=s HTTP/1.1", "s").unwrap().unwrap_err().ends_with("Bad"));
        assert_eq!(unquote(&quote("a b/é+%&=")), "a b/é+%&=");
        assert_eq!(unquote("100%&%zz%é"), "100%&%zz%é");
    }

    #[test]
    fn each_visit_has_its_own_secrets() {
        let (a, b) = (visit("me@example.org").unwrap(), visit("").unwrap());
        let of = |url: &str, key: &str| url.split(['?', '&']).find_map(|p| p.strip_prefix(&format!("{key}=")).map(String::from)).unwrap();
        for key in ["state", "code_challenge", "redirect_uri"] {
            assert_ne!(of(&a.url, key), of(&b.url, key), "{key}");
        }
        assert!(of(&a.url, "redirect_uri").starts_with("http%3A%2F%2Flocalhost%3A"));
        assert_eq!(of(&a.url, "login_hint"), "me%40example.org");
        assert_eq!(of(&b.url, "prompt"), "select_account");
        assert_eq!(of(&a.url, "code_challenge_method"), "S256");
    }

    fn online_account(changes: &[(&str, &str, Value)]) -> Value {
        let data = |v: Value| json!({"type": "s", "data": v});
        let mut account = json!({
            "org.gnome.OnlineAccounts.Account": {"MailDisabled": data(json!(false)), "AttentionNeeded": data(json!(false))},
            "org.gnome.OnlineAccounts.OAuth2Based": {},
            "org.gnome.OnlineAccounts.Mail": {
                "EmailAddress": data(json!("me@gmail.com")), "ImapSupported": data(json!(true)), "ImapHost": data(json!("imap.gmail.com")),
                "ImapUseSsl": data(json!(true)), "ImapUserName": data(json!("me@gmail.com")), "SmtpSupported": data(json!(true)),
                "SmtpHost": data(json!("smtp.gmail.com")), "SmtpUseSsl": data(json!(true)), "SmtpAuthXoauth2": data(json!(true)),
            },
        });
        for (interface, key, value) in changes {
            account[format!("org.gnome.OnlineAccounts.{interface}")][key] = data(value.clone());
        }
        json!({"type": "a{oa{sa{sv}}}", "data": [{
            "/org/gnome/OnlineAccounts/Manager": {},
            "/org/gnome/OnlineAccounts/Accounts/account_1_0": account,
        }]})
    }

    #[test]
    fn online_accounts_with_mail_can_be_used() {
        let found = online::read(&online_account(&[]));
        let [one] = &found[..] else { panic!("{found:?}") };
        let account = one.account.clone().unwrap();
        assert_eq!((account.email.as_str(), account.imap_host.as_str(), account.imap_port), ("me@gmail.com", "imap.gmail.com", 993));
        assert_eq!((account.smtp_host.as_str(), account.smtp_port, account.smtp_starttls), ("smtp.gmail.com", 465, false));
        assert_eq!((account.sign_in.clone(), account.service()), (SignIn::Online("account_1_0".into()), "Gmail"));
        let submission = online::read(&online_account(&[
            ("Mail", "SmtpUseSsl", json!(false)), ("Mail", "SmtpUseTls", json!(true)), ("Mail", "SmtpHost", json!("smtp.example.org:2587")),
        ]));
        let account = submission[0].account.clone().unwrap();
        assert_eq!((account.smtp_host.as_str(), account.smtp_port, account.smtp_starttls), ("smtp.example.org", 2587, true));
        for (interface, key, value) in [
            ("Account", "MailDisabled", json!(true)), ("Mail", "ImapSupported", json!(false)), ("Mail", "ImapUseSsl", json!(false)),
            ("Mail", "SmtpUseSsl", json!(false)), ("Mail", "SmtpAuthXoauth2", json!(false)), ("Mail", "EmailAddress", json!("nobody")),
        ] {
            assert_eq!(online::read(&online_account(&[(interface, key, value)]))[0].account, None, "{key}");
        }
        assert!(online::read(&json!({"data": []})).is_empty() && online::read(&Value::Null).is_empty());
    }

    #[test]
    fn a_missing_online_token_is_final_only_when_the_account_is() {
        let error = |now: Result<Vec<online::Found>, String>| online::judge("account_1_0", &now, "timed out".into());
        assert!(matches!(error(Ok(online::read(&online_account(&[])))), TokenError::Passing(_)));
        assert!(matches!(error(Err("no bus".into())), TokenError::Passing(_)));
        assert!(matches!(error(Ok(vec![])), TokenError::Refused(_)));
        assert!(matches!(error(Ok(online::read(&online_account(&[("Account", "AttentionNeeded", json!(true))])))), TokenError::Refused(_)));
        assert!(matches!(online::token("../../evil", false), Err(TokenError::Refused(_))));
    }
}
