use crate::config::{Account, SignIn};
use crate::signin;
use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::{Credentials, Mechanism};
use lettre::transport::smtp::client::{Tls, TlsParameters, TlsVersion};
use lettre::address::Envelope;
use lettre::{Message, SmtpTransport, Transport};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// Gmail rejects messages over 25 MB, iCloud over 27; base64 adds about a third.
const MAX_ATTACHMENT_BYTES: u64 = 18 * 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Outgoing {
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    pub files: Vec<String>,
    pub in_reply_to: String,
    pub references: String,
    /// Forward the original mail's attachments: (folder, uid) of the source.
    /// A draft being edited is its own source.
    pub forward_folder: String,
    pub forward_uid: u32,
    /// Only the first so many of them; None for all. A draft saved from the
    /// composer holds the originals first, then the files picked there.
    pub forward_take: Option<usize>,
    /// The saved draft this mail came from, to be removed once this one is
    /// sent or saved.
    pub replaces: Option<DraftRef>,
}

/// A draft in the Drafts folder.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct DraftRef {
    pub folder: String,
    pub uid: u32,
    pub uidvalidity: u32,
}

/// A message ready to be stored, and the Message-ID to find it by afterwards.
pub struct BuiltDraft {
    pub raw: Vec<u8>,
    pub message_id: String,
}

type Forwarded = Vec<(String, String, Vec<u8>)>;

/// `<random@sender-domain>`: lettre's default would put this machine's
/// hostname into every sent mail.
fn message_id(email: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let seed = format!("{nanos}-{}-{}-{email}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
    let id: String = Sha256::digest(seed.as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect();
    let domain = email.rsplit('@').next().filter(|d| !d.is_empty()).unwrap_or("omamail.invalid");
    format!("<{id}@{domain}>")
}

/// The recipients as written, one text each. Splits on commas outside
/// quotes so `"Doe, John" <j@x.az>` stays whole.
fn split_recipients(field: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    // Inside quotes, `\"` and `\\` are escapes, as the composer writes them.
    let mut quoted = false;
    let mut escaped = false;
    for ch in field.chars() {
        if escaped {
            escaped = false;
            current.push(ch);
            continue;
        }
        match ch {
            '\\' if quoted => {
                escaped = true;
                current.push(ch);
            }
            '"' => {
                quoted = !quoted;
                current.push(ch);
            }
            ',' | ';' if !quoted => parts.push(std::mem::take(&mut current)),
            _ => current.push(ch),
        }
    }
    parts.push(current);
    parts
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

pub fn parse_recipients(field: &str) -> Result<Vec<Mailbox>, String> {
    split_recipients(field)
        .into_iter()
        .map(|p| p.parse::<Mailbox>().map_err(|_| format!("Not a valid address: {p}")))
        .collect()
}

fn single_line(value: &str, field: &str) -> Result<String, String> {
    if value.contains(['\r', '\n']) {
        return Err(format!("{field} cannot contain line breaks"));
    }
    Ok(value.trim().to_string())
}

/// proof: the password, or the token that stands for it.
fn transport(account: &Account, proof: String, timeout: Duration) -> Result<SmtpTransport, String> {
    crate::tls::install_default_provider();
    let tls = TlsParameters::builder(account.smtp_host.clone())
        .set_min_tls_version(if account.tls12 { TlsVersion::Tlsv12 } else { TlsVersion::Tlsv13 })
        .build_rustls()
        .map_err(|e| e.to_string())?;
    let builder = SmtpTransport::builder_dangerous(&account.smtp_host)
        .port(account.smtp_port)
        // Required: a server that offers no TLS gets neither password nor mail.
        .tls(if account.smtp_starttls { Tls::Required(tls) } else { Tls::Wrapper(tls) })
        .credentials(Credentials::new(account.login().to_string(), proof))
        .timeout(Some(timeout));
    Ok(match account.sign_in {
        SignIn::Password => builder,
        _ => builder.authentication(vec![Mechanism::Xoauth2]),
    }
    .build())
}

/// Signs in and does `act`. A token may be withdrawn before its time is over;
/// then nothing was sent yet, and a new one is tried.
fn signed_in<T>(
    account: &Account,
    password: &str,
    timeout: Duration,
    what: &str,
    act: impl Fn(&SmtpTransport) -> Result<T, lettre::transport::smtp::Error>,
) -> Result<T, String> {
    // The error, and the proof when that was refused.
    let attempt = |last: Option<&str>| {
        let proof = signin::bearer(account, password, last).map_err(|e| (e.to_string(), None))?;
        let transport = transport(account, proof.clone(), timeout).map_err(|e| (e, None))?;
        act(&transport).map_err(|e| (refused(account, &e, what), is_refusal(&e).then_some(proof)))
    };
    match attempt(None) {
        Err((_, Some(proof))) if account.sign_in != SignIn::Password => attempt(Some(&proof)),
        result => result,
    }
    .map_err(|(e, _)| e)
}

/// Whether the server turned the sign-in down. For a token some ask back
/// first, which lettre does not expect.
fn is_refusal(error: &lettre::transport::smtp::Error) -> bool {
    error.status().is_some_and(|code| u16::from(code) == 535)
        || (error.is_client() && error.to_string().contains("does not expect a challenge"))
}

fn refused(account: &Account, error: &lettre::transport::smtp::Error, what: &str) -> String {
    if !is_refusal(error) {
        return format!("{what}: {error}");
    }
    let by = if account.service() == "Gmail" { "Gmail" } else { &account.smtp_host };
    match account.sign_in {
        SignIn::Password => format!("{by} rejected the password"),
        // Such as "SmtpClientAuthentication is disabled for the Tenant".
        _ => format!("{by} did not accept the sign-in: {error}"),
    }
}

/// Signs in to the SMTP server and leaves, so that a mistake in its settings
/// shows at sign-in and not with the first mail.
pub fn check(account: &Account, password: &str) -> Result<(), String> {
    let what = format!("Could not connect to {}", account.smtp_host);
    if signed_in(account, password, Duration::from_secs(20), &what, SmtpTransport::test_connection)? {
        Ok(())
    } else {
        Err(format!("{} does not answer", account.smtp_host))
    }
}

/// Sends a mail and returns it as it is to be kept in Sent, for the servers
/// that do not do that by themselves.
pub fn send(
    account: &Account,
    password: &str,
    out: &Outgoing,
    forwarded: Forwarded,
) -> Result<BuiltDraft, String> {
    let message_id = message_id(&account.email);
    let message = assemble(account, out, forwarded, message_id.clone(), false)?;
    signed_in(account, password, Duration::from_secs(60), "Sending failed", |transport| transport.send(&message))?;
    let mut raw = message.formatted();
    // What was sent does not name them; one's own copy does.
    let hidden: Vec<String> = parse_recipients(&out.bcc)?.into_iter().map(|m| m.email.to_string()).collect();
    if !hidden.is_empty() {
        raw.splice(0..0, format!("Bcc: {}\r\n", hidden.join(",\r\n ")).into_bytes());
    }
    Ok(BuiltDraft { raw, message_id })
}

/// The mail as a draft: it may have no recipient yet, and it keeps its Bcc
/// header, which is how the draft remembers them.
pub fn build_draft(account: &Account, out: &Outgoing, forwarded: Forwarded) -> Result<BuiltDraft, String> {
    let message_id = message_id(&account.email);
    let message = assemble(account, out, forwarded, message_id.clone(), true)?;
    Ok(BuiltDraft { raw: message.formatted(), message_id })
}

/// The same for a draft nobody is there to correct: what cannot be stored as
/// it is must not cost the rest. Text that is no address yet goes on top of
/// the body, and files that cannot be read any more, or are too large
/// together, are left out. The second value says whether all files are in.
pub fn build_draft_leniently(account: &Account, out: &Outgoing, forwarded: Forwarded) -> Result<(BuiltDraft, bool), String> {
    let mut aside = String::new();
    // The note about a Bcc names nobody: everyone who gets the mail could
    // read it, should it be sent from another program.
    let mut keep = |label: Option<&str>, field: &str| {
        let (good, bad): (Vec<_>, Vec<_>) =
            split_recipients(field).into_iter().partition(|p| p.parse::<Mailbox>().is_ok());
        if !bad.is_empty() {
            aside.push_str(&match (label, bad.len()) {
                (Some(label), _) => format!("{label}: {}\n", bad.join(", ")),
                (None, 1) => "(One address was not complete and is left out.)\n".into(),
                (None, n) => format!("({n} addresses were not complete and are left out.)\n"),
            });
        }
        good.join(", ")
    };
    let (to, cc, bcc) = (keep(Some("To"), &out.to), keep(Some("Cc"), &out.cc), keep(None, &out.bcc));
    let plain = |text: &str| text.split(['\r', '\n']).collect::<Vec<_>>().join(" ");
    let mut draft = Outgoing {
        to,
        cc,
        bcc,
        subject: plain(&out.subject),
        body: if aside.is_empty() { out.body.clone() } else { format!("{aside}\n{}", out.body) },
        files: out.files.iter().filter(|f| Path::new(f).is_file()).cloned().collect(),
        in_reply_to: plain(&out.in_reply_to),
        references: plain(&out.references),
        ..Default::default()
    };
    let whole = draft.files.len() == out.files.len();
    build_draft(account, &draft, forwarded).map(|built| (built, whole)).or_else(|_| {
        draft.files.clear();
        Ok((build_draft(account, &draft, vec![])?, false))
    })
}

fn assemble(account: &Account, out: &Outgoing, forwarded: Forwarded, message_id: String, draft: bool) -> Result<Message, String> {
    let to = parse_recipients(&out.to)?;
    let cc = parse_recipients(&out.cc)?;
    let bcc = parse_recipients(&out.bcc)?;
    if !draft && to.is_empty() && cc.is_empty() && bcc.is_empty() {
        return Err("Add at least one recipient".into());
    }
    let from: Mailbox = account.email.parse().map_err(|_| "Your account address is invalid".to_string())?;

    // lettre only generates a Message-ID when asked; replies need one.
    let mut builder = Message::builder()
        .from(from.clone())
        .subject(single_line(&out.subject, "Subject")?)
        .date_now()
        .message_id(Some(message_id));
    if draft {
        // lettre wants an envelope, which a draft never uses.
        let envelope = Envelope::new(Some(from.email.clone()), vec![from.email]).map_err(|e| e.to_string())?;
        builder = builder.envelope(envelope).keep_bcc();
    }
    for m in to {
        builder = builder.to(m);
    }
    for m in cc {
        builder = builder.cc(m);
    }
    for m in bcc {
        builder = builder.bcc(m);
    }
    let in_reply_to = single_line(&out.in_reply_to, "In-Reply-To")?;
    if !in_reply_to.is_empty() {
        builder = builder.in_reply_to(in_reply_to);
    }
    let references = single_line(&out.references, "References")?;
    if !references.is_empty() {
        builder = builder.references(references);
    }

    let mut attachments: Vec<SinglePart> = Vec::new();
    let mut total: u64 = 0;
    for (name, mime, bytes) in forwarded {
        total += bytes.len() as u64;
        let ct = ContentType::parse(&mime).unwrap_or(ContentType::parse("application/octet-stream").unwrap());
        attachments.push(Attachment::new(name).body(bytes, ct));
    }
    for file in &out.files {
        let path = Path::new(file);
        let meta = std::fs::metadata(path).map_err(|e| format!("{file}: {e}"))?;
        if !meta.is_file() {
            return Err(format!("{file} is not a file"));
        }
        total += meta.len();
        if total > MAX_ATTACHMENT_BYTES {
            return Err("Attachments are too large (about 18 MB in total)".into());
        }
        let bytes = std::fs::read(path).map_err(|e| format!("{file}: {e}"))?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "attachment".into());
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let ct = ContentType::parse(mime.as_ref()).unwrap_or(ContentType::parse("application/octet-stream").unwrap());
        attachments.push(Attachment::new(name).body(bytes, ct));
    }
    if total > MAX_ATTACHMENT_BYTES {
        return Err("Attachments are too large (about 18 MB in total)".into());
    }

    let text = SinglePart::plain(out.body.clone());
    let message = if attachments.is_empty() {
        builder.singlepart(text)
    } else {
        let mut mixed = MultiPart::mixed().singlepart(text);
        for a in attachments {
            mixed = mixed.singlepart(a);
        }
        builder.multipart(mixed)
    }
    .map_err(|e| format!("Could not build the message: {e}"))?;

    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_message(account: &Account, out: &Outgoing, forwarded: Forwarded) -> Result<Message, String> {
        assemble(account, out, forwarded, message_id(&account.email), false)
    }

    #[test]
    fn new_replies_and_forwards_use_the_originating_envelope_and_from() {
        for email in ["home@example.test", "work@example.test"] {
            for (reply, forwarded) in [("", 0), ("<previous@example.test>", 0), ("", 42)] {
                let out = Outgoing { to: "recipient@example.test".into(), in_reply_to: reply.into(), forward_uid: forwarded, ..Default::default() };
                let message = build_message(&Account::gmail(email), &out, vec![]).unwrap();
                assert_eq!(message.envelope().from().unwrap().to_string(), email);
                assert!(String::from_utf8(message.formatted()).unwrap().lines().any(|l| l == format!("From: {email}")));
            }
        }
    }


    #[test]
    fn splits_recipients_outside_quotes() {
        let list = parse_recipients(r#""Doe, John" <j@x.az>; a@b.az ,"#).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].email.to_string(), "j@x.az");
        assert_eq!(list[1].email.to_string(), "a@b.az");
        assert!(parse_recipients("not an address").is_err());
        assert!(parse_recipients("a@b.az\r\nBcc: x@y.az").is_err());
    }

    #[test]
    fn escaped_quotes_stay_inside_a_quoted_name() {
        // The composer writes a suggested name with `"` or `,` as
        // `"Doe \", Jr" <j@x.az>`; the escaped quote does not end the name.
        let list = parse_recipients(r#""Doe \", Jr" <j@x.az>, a@b.az"#).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].email.to_string(), "j@x.az");
        assert_eq!(list[0].name.as_deref(), Some(r#"Doe ", Jr"#));
        assert_eq!(list[1].email.to_string(), "a@b.az");
        let list = parse_recipients(r#""Back\\slash, Ann" <ann@x.az>"#).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].email.to_string(), "ann@x.az");
        assert_eq!(list[0].name.as_deref(), Some(r"Back\slash, Ann"));
        let list = parse_recipients(r#""Back\\" <ann@x.az>, a@b.az"#).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name.as_deref(), Some(r"Back\"));
        assert_eq!(list[1].email.to_string(), "a@b.az");
    }

    #[test]
    fn quoted_names_with_specials_are_valid_recipients() {
        // The composer quotes a suggested name holding any of these.
        for (field, name) in [
            (r#""Ali (work)" <a@x.az>"#, "Ali (work)"),
            (r#""[Ext] Bob" <b@x.az>"#, "[Ext] Bob"),
            (r#""Team: Ops" <o@x.az>"#, "Team: Ops"),
            (r#""a\\b" <k@x.az>"#, r"a\b"),
        ] {
            let list = parse_recipients(field).unwrap();
            assert_eq!(list.len(), 1, "{field}");
            assert_eq!(list[0].name.as_deref(), Some(name), "{field}");
        }
        assert!(parse_recipients("Ali (work) <a@x.az>").is_err());
    }

    #[test]
    fn message_ids_are_unique_and_hide_the_hostname() {
        let a = message_id("me@gmail.com");
        let b = message_id("me@gmail.com");
        assert_ne!(a, b);
        assert!(a.starts_with('<') && a.ends_with("@gmail.com>"), "{a}");
    }

    fn to(files: Vec<String>) -> Outgoing {
        Outgoing { to: "recipient@example.test".into(), files, ..Default::default() }
    }

    #[test]
    fn local_files_are_attached_by_name_and_type() {
        let dir = crate::test_support::TempDir::new();
        let path = dir.path().join("report.pdf");
        std::fs::write(&path, b"%PDF-1.4 test").unwrap();
        let out = to(vec![path.to_string_lossy().into_owned()]);
        let message = build_message(&Account::gmail("me@example.test"), &out, vec![]).unwrap();
        let text = String::from_utf8(message.formatted()).unwrap();
        assert!(text.contains("Content-Type: multipart/mixed"), "{text}");
        assert!(text.contains("Content-Type: application/pdf"), "{text}");
        assert!(text.contains("filename=\"report.pdf\""), "{text}");
    }

    #[test]
    fn attachments_over_the_gmail_limit_are_refused() {
        let account = Account::gmail("me@example.test");
        let dir = crate::test_support::TempDir::new();
        let file = |name: &str, len: u64| {
            let path = dir.path().join(name);
            // Sparse: the size is checked before anything is read.
            std::fs::File::create(&path).unwrap().set_len(len).unwrap();
            path.to_string_lossy().into_owned()
        };
        let too_large = |out: &Outgoing, forwarded| {
            build_message(&account, out, forwarded).err().is_some_and(|e| e.contains("too large"))
        };

        let one = file("one.bin", MAX_ATTACHMENT_BYTES + 1);
        assert!(too_large(&to(vec![one]), vec![]));

        // Each fits on its own; together they do not.
        let half = MAX_ATTACHMENT_BYTES / 2 + 1;
        let (a, b) = (file("a.bin", half), file("b.bin", half));
        assert!(too_large(&to(vec![a.clone(), b]), vec![]));

        // Forwarded originals count towards the same limit.
        let original = vec![("old.bin".to_string(), "application/octet-stream".to_string(), vec![0u8; half as usize])];
        assert!(too_large(&to(vec![a]), original));
        let all = vec![("big.bin".to_string(), "application/octet-stream".to_string(), vec![0u8; MAX_ATTACHMENT_BYTES as usize + 1])];
        assert!(too_large(&to(vec![]), all));
    }

    #[test]
    fn missing_files_and_folders_are_not_attached() {
        let account = Account::gmail("me@example.test");
        let dir = crate::test_support::TempDir::new();
        let folder = dir.path().to_string_lossy().into_owned();
        let err = build_message(&account, &to(vec![folder]), vec![]).err().unwrap();
        assert!(err.ends_with("is not a file"), "{err}");
        let gone = dir.path().join("gone.pdf").to_string_lossy().into_owned();
        assert!(build_message(&account, &to(vec![gone.clone()]), vec![]).err().unwrap().starts_with(&gone));
    }

    #[test]
    fn bcc_recipients_get_the_mail_but_stay_out_of_its_headers() {
        let out = Outgoing {
            to: "Ann <ann@example.test>".into(),
            cc: "carl@example.test".into(),
            bcc: "\"Hidden, Person\" <hidden@example.test>, second@example.test".into(),
            subject: "Plans".into(),
            body: "Hi".into(),
            ..Default::default()
        };
        let message = build_message(&Account::gmail("me@example.test"), &out, vec![]).unwrap();
        let mut envelope: Vec<String> = message.envelope().to().iter().map(|a| a.to_string()).collect();
        envelope.sort();
        assert_eq!(envelope, ["ann@example.test", "carl@example.test", "hidden@example.test", "second@example.test"]);
        let text = String::from_utf8(message.formatted()).unwrap();
        let headers = text.split("\r\n\r\n").next().unwrap();
        assert!(headers.lines().any(|l| l == "To: Ann <ann@example.test>"), "{headers}");
        assert!(headers.lines().any(|l| l == "Cc: carl@example.test"), "{headers}");
        for hidden in ["bcc:", "hidden@example.test", "Hidden, Person", "second@example.test"] {
            assert!(!text.to_ascii_lowercase().contains(&hidden.to_ascii_lowercase()), "{hidden} leaked: {text}");
        }

        // Bcc alone is enough to send.
        let only_bcc = Outgoing { bcc: "hidden@example.test".into(), ..Default::default() };
        let message = build_message(&Account::gmail("me@example.test"), &only_bcc, vec![]).unwrap();
        assert_eq!(message.envelope().to().iter().map(|a| a.to_string()).collect::<Vec<_>>(), ["hidden@example.test"]);
        assert!(!String::from_utf8(message.formatted()).unwrap().contains("hidden@example.test"));
    }

    #[test]
    fn a_draft_nobody_can_correct_keeps_everything_typed() {
        let out = Outgoing {
            to: "Ann <ann@example.test>, ley".into(),
            bcc: "carl@".into(),
            subject: "Two\nlines".into(),
            body: "Salam".into(),
            files: vec!["/nonexistent/omamail.pdf".into()],
            ..Default::default()
        };
        let account = Account::gmail("me@example.test");
        assert!(build_draft(&account, &out, vec![]).is_err());
        let (built, whole) = build_draft_leniently(&account, &out, vec![]).unwrap();
        assert!(!whole, "the file is missing");
        let draft = crate::message::draft(&built.raw, "edit", "me@example.test").unwrap();
        assert_eq!(draft.to, "\"Ann\" <ann@example.test>");
        assert_eq!(draft.subject, "Two lines");
        // Not the Bcc: whoever gets the mail could read it.
        assert_eq!(draft.body, "To: ley\n(One address was not complete and is left out.)\n\nSalam");
        assert!(draft.attachments.is_empty());
        assert!(String::from_utf8(built.raw).unwrap().contains(&built.message_id));
    }

    #[test]
    fn header_fields_reject_line_breaks() {
        assert!(single_line("Hi\r\nBcc: x@y.az", "Subject").is_err());
        assert_eq!(single_line(" ok ", "Subject").unwrap(), "ok");
    }

    #[test]
    fn smtp_uses_the_mail_provider_for_every_kind_of_account() {
        let mut account = Account::gmail("me@example.test");
        for (tls12, smtp_starttls) in [(false, false), (true, false), (false, true), (true, true)] {
            (account.tls12, account.smtp_starttls) = (tls12, smtp_starttls);
            assert!(transport(&account, "secret".into(), Duration::from_secs(1)).is_ok());
        }
        let provider = rustls::crypto::CryptoProvider::get_default().expect("default provider");
        assert_eq!(provider.cipher_suites, crate::tls::mail_provider().cipher_suites);
    }
}
