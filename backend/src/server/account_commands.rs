use super::*;
use crate::accounts::Entry;
use crate::config::SignIn;
use crate::signin::{self, microsoft, online};
use crate::{secret, tls};

/// The servers named at sign-in. Without them, an account saved before keeps
/// its own and a new one is Gmail.
#[derive(serde::Deserialize)]
pub(super) struct Servers {
    imap_host: String,
    imap_port: u16,
    smtp_host: String,
    smtp_port: u16,
    /// Found out when it is not said: only 465 and 587 tell by themselves.
    smtp_starttls: Option<bool>,
    #[serde(default)]
    user: String,
}

impl Servers {
    pub(super) fn asked(req: &Value) -> Result<Option<Self>, Failure> {
        let Some(servers) = req.get("server").filter(|s| s.is_object()) else {
            return Ok(None);
        };
        serde_json::from_value(servers.clone())
            .map(Some)
            .map_err(|_| fail("Enter both servers and their ports"))
    }

    fn ways(&self) -> &'static [bool] {
        match (self.smtp_starttls, self.smtp_port) {
            (Some(true), _) | (None, 25 | 587) => &[true],
            (Some(false), _) | (None, 465) => &[false],
            _ => &[false, true],
        }
    }

    pub(super) fn account(self, email: &str) -> Result<Account, Failure> {
        for (host, port, what) in [(&self.imap_host, self.imap_port, "IMAP"), (&self.smtp_host, self.smtp_port, "SMTP")] {
            if port == 0 || rustls::pki_types::ServerName::try_from(host.as_str()).is_err() {
                return Err(fail(format!("Enter the {what} server and its port, such as mail.example.com and {}", if what == "IMAP" { 993 } else { 465 })));
            }
        }
        if self.user.chars().any(char::is_control) {
            return Err(fail("Enter the user name in one line"));
        }
        Ok(Account {
            email: email.into(),
            imap_host: self.imap_host,
            imap_port: self.imap_port,
            smtp_host: self.smtp_host,
            smtp_port: self.smtp_port,
            smtp_starttls: self.smtp_starttls.unwrap_or(self.smtp_port != 465),
            tls12: false,
            user: self.user,
            sign_in: SignIn::Password,
        })
    }
}

/// A connection that is signed in.
fn sign_in(account: &Account, password: &str) -> Result<Mailbox, MailError> {
    let mut mailbox = Mailbox::new(account.clone(), password.into());
    mailbox.connect()?;
    Ok(mailbox)
}

/// Whether the server knows TLS 1.3, once signed in.
fn connect(account: &Account, password: &str) -> Result<bool, MailError> {
    let mut probe = Mailbox::new(account.clone(), password.into());
    let result = probe.connect();
    probe.close();
    result.map(|()| probe.knows_tls13)
}

/// Signs in to both servers with settings nobody has tried yet. Only here an
/// account may be marked as one that needs TLS 1.2. ways: for STARTTLS or
/// not, the ones to try.
fn try_servers(account: &mut Account, password: &str, ways: &[bool]) -> Result<(), Failure> {
    match connect(account, password) {
        // Gmail has TLS 1.3; anything less is not Gmail.
        Err(MailError::Network(e)) if tls::is_too_old(&e) && account.service() != "Gmail" => {
            account.tls12 = true;
            // The alert may have been forged on the way.
            account.tls12 = !connect(account, password)?;
        }
        result => {
            result?;
        }
    }
    // One password opens both at Gmail.
    if account.service() == "Gmail" {
        return Ok(());
    }
    let mut result = Ok(());
    for starttls in ways {
        account.smtp_starttls = *starttls;
        result = match send::check(account, password) {
            Err(e) if tls::is_too_old(&e) && !account.tls12 => {
                account.tls12 = true;
                send::check(account, password).and_then(|()| {
                    // The alert may have been forged on the way.
                    account.tls12 = false;
                    let strict = send::check(account, password);
                    account.tls12 = strict.as_ref().is_err_and(|e| tls::is_too_old(e));
                    if account.tls12 { Ok(()) } else { strict }
                })
            }
            result => result,
        };
        // The other way is worth a try only after a greeting in plain text.
        if !result.as_ref().is_err_and(|e| e.contains("InvalidContentType")) {
            break;
        }
    }
    result.map_err(fail)
}

/// A sign-in going on in the browser, and what came of it.
#[derive(Default)]
pub(super) struct Visiting {
    stop: AtomicBool,
    done: Mutex<Option<(microsoft::Grant, microsoft::Who)>>,
}

/// What an account signs in with from now on.
struct Proven {
    entry: Entry,
    /// For the keyring; empty when it keeps nothing.
    secret: String,
}

impl Server {
    pub(super) fn active_id(&self) -> &str {
        self.accounts.active.as_deref().unwrap_or("")
    }
    pub(super) fn token(&self) -> String {
        format!("{}:{}", self.boot, self.epoch)
    }
    pub(super) fn status(&self) -> Value {
        let (held, held_saved) = self.inbox.held(self.active_id()).unzip();
        json!({"configured": self.session.is_some() || (cfg!(feature="demo") && self.accounts.selected().is_some()),
            "email": self.accounts.selected().map(|e| &e.account.email), "account": self.active_id(),
            "microsoft": microsoft::ready(),
            "accounts": self.accounts.accounts.iter().map(|e| json!({"id":e.id, "email":e.account.email,
                "sign_in": match e.account.sign_in { SignIn::Password => "password", SignIn::Microsoft => "microsoft", SignIn::Online(_) => "online" },
                "server":{
                "imap_host":e.account.imap_host, "imap_port":e.account.imap_port,
                "smtp_host":e.account.smtp_host, "smtp_port":e.account.smtp_port, "user":e.account.user}})).collect::<Vec<_>>(),
            "session": self.token(), "version":VERSION, "error":self.credential_error,
            "held": held, "held_saved": held_saved.unwrap_or(false)})
    }
    pub(super) fn restore(&mut self) {
        self.credential_error.clear();
        if let Some(e) = self.accounts.selected().cloned() {
            match signin::credential(&e.account) {
                Ok(Some(p)) => {
                    let mailbox = self.parked_mailbox(&e, &p);
                    self.start_session(e.account, p, mailbox);
                }
                Ok(None) => {
                    self.credential_error =
                        "No password in the keyring. Sign in again or choose another account."
                            .into()
                }
                Err(e) => self.credential_error = e,
            }
        }
    }
    /// Starts a sign-in with Microsoft: the window opens the address in the
    /// browser, and hears from the "granted" event when it is over.
    pub(super) fn browse(&mut self, req: &Value) -> Reply {
        self.stop_browsing();
        let hint = str_arg(req, "hint").unwrap_or_default().trim();
        let hint = if hint.parse::<lettre::Address>().is_ok() { hint } else { "" };
        let visit = microsoft::visit(hint).map_err(|e| fail(format!("Could not start the sign-in: {e}")))?;
        let url = visit.url.clone();
        let visiting = Arc::new(Visiting::default());
        self.visiting = Some(Arc::clone(&visiting));
        let (out, session) = (self.out.clone(), self.token());
        std::thread::spawn(move || {
            // Cancelled, or the window that asked is gone.
            let stopped = || visiting.stop.load(Ordering::Acquire) || !out.attached();
            let event = match visit.wait(stopped) {
                Ok(None) => return,
                _ if stopped() => return,
                Ok(Some((grant, who))) => {
                    let email = who.email.clone();
                    *lock(&visiting.done) = Some((grant, who));
                    json!({"event": "granted", "email": email, "session": session})
                }
                Err(e) => json!({"event": "granted", "error": e.to_string(), "session": session}),
            };
            out.emit(&event);
        });
        Ok(json!({"url": url}))
    }

    pub(super) fn stop_browsing(&mut self) {
        if let Some(visiting) = self.visiting.take() {
            visiting.stop.store(true, Ordering::Release);
        }
    }

    /// The Google accounts the desktop knows.
    pub(super) fn online_accounts(&self) -> Reply {
        let found = online::list().map_err(fail)?;
        let accounts: Vec<Value> = found
            .iter()
            .filter_map(|f| f.account.as_ref().map(|a| (f, a)))
            .filter(|(_, account)| account.service() == "Gmail")
            .map(|(f, account)| json!({"id": f.id, "email": account.email, "attention": f.attention}))
            .collect();
        Ok(json!(accounts))
    }

    /// The saved account of this address, or a new one.
    fn entry_for(&self, email: &str) -> Result<Entry, Failure> {
        Ok(match self.accounts.by_email(email) {
            Some(e) => e.clone(),
            None => Entry { id: accounts::nonce().map_err(fail_io)?, account: Account::gmail(email) },
        })
    }

    /// Signs in the way the window asked for, without saving anything yet.
    fn prove(&self, req: &Value) -> Result<Proven, Failure> {
        if let Some(id) = req.get("online").and_then(Value::as_str) {
            let found = online::list().map_err(fail)?.into_iter().find(|f| f.id == id).and_then(|f| f.account);
            let account = found.ok_or_else(|| fail("This account is no longer in Online Accounts"))?;
            let mut entry = self.entry_for(&account.email)?;
            // The keyring and the settings know it by this spelling.
            entry.account = Account { email: entry.account.email, ..account };
            let starttls = entry.account.smtp_starttls;
            try_servers(&mut entry.account, "", &[starttls])?;
            return Ok(Proven { entry, secret: String::new() });
        }
        if req.get("microsoft").and_then(Value::as_bool) == Some(true) {
            let visiting = self.visiting.clone().ok_or_else(|| fail("Sign in with Microsoft first"))?;
            let done = lock(&visiting.done);
            let (grant, who) = done.as_ref().ok_or_else(|| fail("Sign in with Microsoft first"))?;
            let mut entry = self.entry_for(&who.email)?;
            entry.account = Account { email: entry.account.email, ..who.account() };
            let secret = grant.refresh.clone().unwrap_or_default();
            microsoft::remember(&entry.account.email, grant);
            let starttls = entry.account.smtp_starttls;
            try_servers(&mut entry.account, &secret, &[starttls])?;
            return Ok(Proven { entry, secret });
        }
        let email = str_arg(req, "email")?.trim();
        if email.parse::<lettre::Address>().is_err() || email.chars().any(char::is_control) {
            return Err(fail("Enter your full email address"));
        }
        let servers = Servers::asked(req)?;
        // Gmail shows its app passwords in groups of four.
        let secret: String = match servers {
            Some(_) => str_arg(req, "password")?.into(),
            None => str_arg(req, "password")?.split_whitespace().collect(),
        };
        if secret.is_empty() || secret.chars().any(char::is_control) {
            return Err(fail("Enter the password"));
        }
        let mut entry = self.entry_for(email)?;
        match servers {
            Some(servers) => {
                let ways = servers.ways();
                // The keyring knows the password by this spelling.
                entry.account = servers.account(&entry.account.email)?;
                try_servers(&mut entry.account, &secret, ways)?;
            }
            None => {
                entry.account.sign_in = SignIn::Password;
                connect(&entry.account, &secret)?;
            }
        }
        Ok(Proven { entry, secret })
    }

    /// The parked connection of this account, if it still answers and was
    /// made with what the account signs in with now.
    fn parked_mailbox(&mut self, entry: &Entry, password: &str) -> Option<Mailbox> {
        let at = self.parked.iter().position(|p| p.id == entry.id)?;
        let mut parked = self.parked.remove(at);
        // Microsoft's token changes by itself; the connection stays good.
        let same = parked.account == entry.account
            && (entry.account.sign_in == SignIn::Microsoft || parked.password == password);
        if parked.until > Instant::now() && same && parked.mailbox.answers() {
            return Some(parked.mailbox);
        }
        hang_up(parked.mailbox);
        None
    }

    pub(super) fn change_account(&mut self, cmd: &str, req: &Value) -> Reply {
        let mut next = self.accounts.clone();
        if cmd == "remove" {
            let id = str_arg(req, "account")?;
            let entry = next
                .by_id(id)
                .ok_or_else(|| fail("Account no longer exists"))?
                .clone();
            // A slow render may still be writing this account's images.
            for render in self.renders.extract_if(.., |r| r.owner == id) {
                render.job.join()
                    .map_err(|_| fail("Message reader stopped unexpectedly"))?;
            }
            next.remove(id);
            let changed = next.active != self.accounts.active;
            let lock = accounts::lock().map_err(fail_io)?;
            self.accounts
                .commit(&next, || {
                    let email = &entry.account.email;
                    let keeps = !matches!(entry.account.sign_in, SignIn::Online(_));
                    let previous = if keeps { secret::lookup(email)? } else { None };
                    if previous.is_some() {
                        secret::clear(email)?;
                    }
                    if let Err(e) = accounts::clear_local(id) {
                        if let Some(p) = previous {
                            secret::store(email, &p).map_err(|r| format!("{e}; {r}"))?;
                        }
                        return Err(format!("Could not remove local mail data: {e}"));
                    }
                    Ok(())
                })
                .map_err(fail)?;
            self.accounts = next;
            drop(lock);
            self.inbox.forget(id);
            self.unpark(|p| p.id == id);
            signin::forget(&entry.account.email);
            // Best effort: what is left behind only names an address.
            let mut settings = Settings::load();
            let before = settings.clone();
            settings.forget(&entry.account.email);
            if settings != before {
                let _ = settings.save();
            }
            crate::unread::refresh();
            if changed {
                self.end_session();
                self.epoch += 1;
                self.restore();
            }
        } else {
            let (entry, password) = if cmd == "select" {
                let e = next
                    .by_id(str_arg(req, "account")?)
                    .ok_or_else(|| fail("Account no longer exists"))?
                    .clone();
                let p = signin::credential(&e.account)
                    .map_err(fail)?
                    .ok_or_else(|| fail("No password in the keyring. Sign in again for this account."))?;
                (e, p)
            } else {
                let Proven { entry: e, secret } = self.prove(req)?;
                match next.accounts.iter_mut().find(|a| a.id == e.id) {
                    Some(saved) => *saved = e.clone(),
                    None => next.accounts.push(e.clone()),
                }
                (e, secret)
            };
            let mailbox = if cmd == "select" {
                Some(match self.parked_mailbox(&entry, &password) {
                    Some(mailbox) => mailbox,
                    None => sign_in(&entry.account, &password)?,
                })
            } else {
                None
            };
            next.active = Some(entry.id.clone());
            let had_secret = self.accounts.by_id(&entry.id).is_some_and(|e| !matches!(e.account.sign_in, SignIn::Online(_)));
            let lock = accounts::lock().map_err(fail_io)?;
            self.accounts
                .commit(&next, || match (cmd, &entry.account.sign_in) {
                    // A password it had before is of no more use.
                    ("login", SignIn::Online(_)) if had_secret => secret::clear(&entry.account.email),
                    ("login", SignIn::Online(_)) => Ok(()),
                    ("login", _) => secret::store(&entry.account.email, &password),
                    _ => Ok(()),
                })
                .map_err(fail)?;
            let left = std::mem::replace(&mut self.accounts, next).active;
            drop(lock);
            self.stop_browsing();
            match left {
                Some(left) if left != entry.id => self.park_session(left),
                _ => self.end_session(),
            }
            // A new sign-in is not served by a connection from before it.
            self.unpark(|p| p.id == entry.id);
            self.epoch += 1;
            self.credential_error.clear();
            self.start_session(entry.account, password, mailbox);
        }
        if cmd != "select" {
            watcher(if self.accounts.accounts.is_empty() {
                "stop"
            } else {
                "restart"
            });
        }
        Ok(self.status())
    }
}
