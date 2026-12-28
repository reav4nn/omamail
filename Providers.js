.pragma library

// The mail services one can sign in to, in the order of the sign-in screen.
// domains, ends: the addresses that belong to the service (ends: a pattern
// for those with a country at the end). port: of outgoing mail. secret: what the password field asks
// for. link: the page that makes app passwords. browser: one signs in on the
// service's own page, without a password here.
//
// "other" is any IMAP server; its fields are filled from OTHERS or guessed.
var COUNTRY = "(com|[a-z]{2}|com?\\.[a-z]{2})"

var MICROSOFT = "(outlook|hotmail|live|msn)\\." + COUNTRY

var LIST = [
  { id: "gmail", name: "Gmail", domains: ["gmail.com", "googlemail.com"],
    imap: "imap.gmail.com", smtp: "smtp.gmail.com", port: 465,
    address: "you@gmail.com", secret: "16-character app password",
    help: "Sign in with your Gmail address and an app password. Google gives app passwords to accounts with 2-Step Verification.",
    link: "https://myaccount.google.com/apppasswords" },
  { id: "outlook", name: "Outlook", domains: ["outlook.com", "hotmail.com", "live.com", "msn.com"], ends: MICROSOFT,
    imap: "outlook.office365.com", smtp: "smtp-mail.outlook.com", port: 587, browser: true,
    address: "you@outlook.com",
    help: "Outlook.com, Hotmail and Microsoft 365: sign in on Microsoft's own page in your browser. At Outlook.com, first let devices and apps use IMAP, under Settings > Mail > Forwarding and IMAP." },
  { id: "icloud", name: "iCloud", domains: ["icloud.com", "me.com", "mac.com"],
    imap: "imap.mail.me.com", smtp: "smtp.mail.me.com", port: 587,
    address: "you@icloud.com", secret: "App-specific password",
    help: "Sign in with your iCloud Mail address and an app-specific password. Apple gives them to accounts with two-factor authentication.",
    link: "https://account.apple.com/account/manage" },
  { id: "yahoo", name: "Yahoo", domains: ["yahoo.com", "ymail.com", "rocketmail.com", "myyahoo.com"], ends: "yahoo\\." + COUNTRY,
    imap: "imap.mail.yahoo.com", smtp: "smtp.mail.yahoo.com", port: 465,
    address: "you@yahoo.com", secret: "App password",
    help: "Sign in with your Yahoo address and an app password. Yahoo makes them on the Security page of your account.",
    link: "https://login.yahoo.com/account/security" },
  { id: "fastmail", name: "Fastmail", domains: ["fastmail.com"], ends: "fastmail\\.(net|org|" + COUNTRY.slice(1),
    imap: "imap.fastmail.com", smtp: "smtp.fastmail.com", port: 465,
    address: "you@fastmail.com", secret: "App password",
    help: "Sign in with your Fastmail address and an app password that may use IMAP and SMTP.",
    link: "https://app.fastmail.com/settings/security" },
  { id: "yandex", name: "Yandex", domains: ["yandex.com", "ya.ru", "narod.ru"], ends: "yandex\\." + COUNTRY,
    imap: "imap.yandex.com", smtp: "smtp.yandex.com", port: 465,
    address: "you@yandex.com", secret: "App password",
    help: "Sign in with your Yandex address and an app password for mail. First allow IMAP under Email clients in the settings of Yandex Mail.",
    link: "https://id.yandex.com/security/app-passwords" },
  { id: "mailru", name: "Mail.ru", domains: ["mail.ru", "bk.ru", "inbox.ru", "list.ru", "internet.ru"],
    imap: "imap.mail.ru", smtp: "smtp.mail.ru", port: 465,
    address: "you@mail.ru", secret: "Password for external apps",
    help: "Sign in with your Mail.ru address and a password for external apps. Mail.ru lets mail programs in only with its paid Mail Space plan.",
    link: "https://account.mail.ru/user/2-step-auth/passwords/" },
  { id: "other", name: "Other",
    address: "you@example.com", secret: "Password or app password",
    help: "Any mail service with IMAP; its help pages name the servers. If your own domain's mail is at Gmail or another service above, choose that one." }
]

// Services whose servers are not imap. and smtp. at their own domain, or that
// sign in with the name before the @ (name).
var OTHERS = [
  { domains: ["aol.com", "aim.com"], imap: "imap.aol.com", smtp: "smtp.aol.com" },
  { domains: ["yahoo.co.jp"], imap: "imap.mail.yahoo.co.jp", smtp: "smtp.mail.yahoo.co.jp" },
  { domains: ["gmx.com", "gmx.us", "gmx.co.uk", "gmx.fr", "gmx.es", "gmx.it", "gmx.ca"], imap: "imap.gmx.com", smtp: "mail.gmx.com" },
  { domains: ["gmx.net", "gmx.de", "gmx.at", "gmx.ch", "gmx.eu"], imap: "imap.gmx.net", smtp: "mail.gmx.net" },
  { domains: ["web.de"], imap: "imap.web.de", smtp: "smtp.web.de", name: true },
  { domains: ["zohomail.com"], imap: "imap.zoho.com", smtp: "smtp.zoho.com" },
  { domains: ["zohomail.eu"], imap: "imap.zoho.eu", smtp: "smtp.zoho.eu" },
  { domains: ["posteo.de", "posteo.net", "posteo.eu"], imap: "posteo.de", smtp: "posteo.de" },
  { domains: ["free.fr"], imap: "imap.free.fr", smtp: "smtp.free.fr", name: true },
  { domains: ["laposte.net"], imap: "imap.laposte.net", smtp: "smtp.laposte.net", name: true },
  { domains: ["wanadoo.fr"], imap: "imap.orange.fr", smtp: "smtp.orange.fr" },
  { domains: ["libero.it"], imap: "imapmail.libero.it", smtp: "smtp.libero.it" },
  { domains: ["t-online.de", "magenta.de"], imap: "secureimap.t-online.de", smtp: "securesmtp.t-online.de" },
  { domains: ["email.cz", "post.cz"], imap: "imap.seznam.cz", smtp: "smtp.seznam.cz" },
  { domains: ["wp.pl"], imap: "imap.wp.pl", smtp: "smtp.wp.pl", name: true },
  { domains: ["o2.pl", "tlen.pl"], imap: "poczta.o2.pl", smtp: "poczta.o2.pl", name: true }
]

// Services that let no mail program in with a password. instead: the service
// of the list that does it another way.
var REFUSED = [
  { addresses: MICROSOFT, hosts: "outlook.com|office365.com|hotmail.com|live.com", instead: "outlook",
    why: "Microsoft no longer lets mail programs sign in with a password, so Outlook.com, Hotmail and Microsoft 365 accounts cannot be added." },
  { addresses: "proton\\.me|protonmail\\.(com|ch)|pm\\.me", hosts: "proton.me|protonmail.com|protonmail.ch|pm.me",
    why: "Proton Mail keeps mail encrypted for its own apps and has no IMAP server, so it cannot be added." },
  { addresses: "tuta\\.(com|io)|tutanota\\.(com|de)|tutamail\\.com|keemail\\.me", hosts: "tuta.com|tuta.io|tutanota.com|tutanota.de|tutamail.com|keemail.me",
    why: "Tuta keeps mail encrypted for its own apps and has no IMAP server, so it cannot be added." }
]

function domainOf(address) {
  var parts = String(address || "").trim().toLowerCase().split("@")
  return parts.length === 2 && parts[0].length > 0 ? parts[1] : ""
}

function matches(pattern, text) {
  return new RegExp("^(" + pattern + ")$").test(text)
}

function byId(id) {
  for (var i = 0; i < LIST.length; i++) if (LIST[i].id === id) return LIST[i]
  return LIST[0]
}

// Whether a whole domain is there: example.org, not exam.
function whole(domain) {
  return /^[^.\s]+(\.[^.\s]+)+$/.test(domain)
}

function known(domain) {
  for (var i = 0; i < OTHERS.length; i++) if (OTHERS[i].domains.indexOf(domain) >= 0) return OTHERS[i]
  return null
}

// The service an address belongs to; "" when its domain does not say.
function byAddress(address) {
  var domain = domainOf(address)
  for (var i = 0; i < LIST.length; i++) {
    var p = LIST[i]
    // Yahoo Japan is another company.
    if (p.domains && p.domains.indexOf(domain) >= 0 || p.ends && domain !== "yahoo.co.jp" && matches(p.ends, domain)) return p.id
  }
  return known(domain) ? "other" : ""
}

// picked: the service chosen by hand, when the address said pickedFor. An
// address that says something else since then wins.
function choose(address, picked, pickedFor) {
  var says = byAddress(address)
  return says && says !== pickedFor ? says : picked || says || "gmail"
}

// The server fields for an address, to be corrected by hand.
function guess(address) {
  var domain = domainOf(address), says = byAddress(address)
  var entry = known(domain) || (says && says !== "other" ? byId(says) : null)
  var none = !whole(domain)
  return {
    imap: none ? "" : entry ? entry.imap : "imap." + domain, imapPort: "993",
    smtp: none ? "" : entry ? entry.smtp : "smtp." + domain, smtpPort: String(entry && entry.port || 465),
    user: entry && entry.name === true ? String(address).trim().split("@")[0] : ""
  }
}

// iCloud Mail with an address of one's own still signs in with Apple's, and
// Fastmail with the one the account was made with.
function asksUser(id, address) {
  return id === "other" || (id === "icloud" || id === "fastmail") && whole(domainOf(address)) && byAddress(address) !== id
}

function port(text) {
  var n = /^\d{1,5}$/.test(String(text).trim()) ? parseInt(text, 10) : 0
  return n <= 65535 ? n : 0
}

// What the backend signs in with. fields: as guess() has them.
function server(id, address, fields) {
  var p = byId(id), other = id === "other"
  var user = asksUser(id, address) && fields ? fields.user.trim() : ""
  return {
    imap_host: other ? fields.imap.trim() : p.imap, imap_port: other ? port(fields.imapPort) : 993,
    smtp_host: other ? fields.smtp.trim() : p.smtp, smtp_port: other ? port(fields.smtpPort) : p.port,
    user: user.toLowerCase() === String(address).trim().toLowerCase() ? "" : user
  }
}

// App passwords are shown in groups; the spaces are not part of them.
function password(id, text, imap) {
  var host = String(imap || "").trim().toLowerCase()
  var app = id !== "other" || host === "imap.aol.com" || LIST.some(function(p) { return p.imap === host })
  return app ? text.replace(/\s+/g, "") : text
}

// What still has to be filled in; "" when nothing is.
function missing(id, address, secret, fields) {
  if (byId(id).browser) return ""
  if (!domainOf(address)) return "Enter your full email address"
  if (id === "icloud" && asksUser(id, address) && !domainOf(fields.user)) return "Enter your iCloud address too"
  if (id === "other" && !(fields.imap.trim() && port(fields.imapPort))) return "Enter the IMAP server and its port, usually 993"
  if (id === "other" && !(fields.smtp.trim() && port(fields.smtpPort))) return "Enter the SMTP server and its port, usually 465 or 587"
  if (!password(id, secret)) return id === "other" ? "Enter the password" : "Enter the app password"
  return ""
}

// The services to choose from. browser: whether the backend can sign in there.
function list(browser) {
  return LIST.filter(function(p) { return browser || !p.browser })
}

// Why this account cannot be added; "" when it can be tried.
function refused(address, id, host, browser) {
  var domain = domainOf(address), typed = String(host || "").trim().toLowerCase()
  var found = REFUSED.find(function(r) {
    return id !== "other" ? matches(r.addresses, domain) || r.instead === id
      : r.hosts.split("|").some(function(h) { return typed === h || typed.endsWith("." + h) })
  })
  if (!found || !(found.instead && browser)) return found ? found.why : ""
  return found.instead === id ? "" : "Microsoft lets mail programs in only through its own sign-in page: choose Outlook."
}

// The service a saved account was added as.
function ofAccount(account) {
  if (!account) return ""
  if (account.sign_in === "microsoft") return "outlook"
  if (!account.server) return "gmail"
  for (var i = 0; i < LIST.length; i++) if (LIST[i].imap === account.server.imap_host) return LIST[i].id
  return "other"
}

// The service to show the account as when it signs in again: "other" when
// something in it is not as the service has it, so that nothing gets lost.
function formFor(account) {
  var id = ofAccount(account), saved = account.server
  if (!saved || id === "other" || account.sign_in && account.sign_in !== "password") return id
  var usual = server(id, account.email, { user: saved.user || "" })
  return usual.imap_port === saved.imap_port && usual.smtp_host === saved.smtp_host && usual.smtp_port === saved.smtp_port
    && usual.user === (saved.user || "") ? id : "other"
}

function fields(account) {
  var s = account.server
  return { imap: s.imap_host, imapPort: String(s.imap_port), smtp: s.smtp_host, smtpPort: String(s.smtp_port), user: s.user || "" }
}

function serviceName(account) {
  var id = ofAccount(account)
  return !id ? "the mail server" : id === "other" ? account.server.imap_host : byId(id).name
}
