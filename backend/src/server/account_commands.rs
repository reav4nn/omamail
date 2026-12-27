use super::*;
use crate::accounts::Entry;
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
        })
    }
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
            "accounts": self.accounts.accounts.iter().map(|e| json!({"id":e.id, "email":e.account.email, "server":{
                "imap_host":e.account.imap_host, "imap_port":e.account.imap_port,
                "smtp_host":e.account.smtp_host, "smtp_port":e.account.smtp_port, "user":e.account.user}})).collect::<Vec<_>>(),
            "session": self.token(), "version":VERSION, "error":self.credential_error,
            "held": held, "held_saved": held_saved.unwrap_or(false)})
    }
    pub(super) fn restore(&mut self) {
        self.credential_error.clear();
        if let Some(e) = self.accounts.selected() {
            match secret::lookup(&e.account.email) {
                Ok(Some(p)) => self.start_session(e.account.clone(), p),
                Ok(None) => {
                    self.credential_error =
                        "No password in the keyring. Sign in again or choose another account."
                            .into()
                }
                Err(e) => self.credential_error = e,
            }
        }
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
            for (_, job) in self.images.extract_if(.., |(owner, _)| owner == id) {
                job.join()
                    .map_err(|_| fail("Image worker stopped unexpectedly"))?;
            }
            next.remove(id);
            let changed = next.active != self.accounts.active;
            let lock = accounts::lock().map_err(fail_io)?;
            self.accounts
                .commit(&next, || {
                    let email = &entry.account.email;
                    let previous = secret::lookup(email)?;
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
                let p = secret::lookup(&e.account.email)
                    .map_err(fail)?
                    .ok_or_else(|| fail("No password in the keyring. Sign in again for this account."))?;
                (e, p)
            } else {
                let email = str_arg(req, "email")?.trim();
                if email.parse::<lettre::Address>().is_err() || email.chars().any(char::is_control)
                {
                    return Err(fail("Enter your full email address"));
                }
                let servers = Servers::asked(req)?;
                // Gmail shows its app passwords in groups of four.
                let p: String = match servers {
                    Some(_) => str_arg(req, "password")?.into(),
                    None => str_arg(req, "password")?.split_whitespace().collect(),
                };
                if p.is_empty() || p.chars().any(char::is_control) {
                    return Err(fail("Enter the password"));
                }
                let mut e = match next.by_email(email) {
                    Some(e) => e.clone(),
                    None => Entry {
                        id: accounts::nonce().map_err(fail_io)?,
                        account: Account::gmail(email),
                    },
                };
                match servers {
                    Some(servers) => {
                        // The keyring knows the password by this spelling.
                        let ways = servers.ways();
                        e.account = servers.account(&e.account.email)?;
                        try_servers(&mut e.account, &p, ways)?;
                    }
                    None => {
                        connect(&e.account, &p)?;
                    }
                }
                match next.accounts.iter_mut().find(|a| a.id == e.id) {
                    Some(saved) => *saved = e.clone(),
                    None => next.accounts.push(e.clone()),
                }
                (e, p)
            };
            if cmd == "select" {
                connect(&entry.account, &password)?;
            }
            next.active = Some(entry.id.clone());
            let lock = accounts::lock().map_err(fail_io)?;
            self.accounts
                .commit(&next, || {
                    if cmd == "login" {
                        secret::store(&entry.account.email, &password)
                    } else {
                        Ok(())
                    }
                })
                .map_err(fail)?;
            self.accounts = next;
            drop(lock);
            self.end_session();
            self.epoch += 1;
            self.credential_error.clear();
            self.start_session(entry.account, password);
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
