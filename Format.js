.pragma library

// Nerd Font (Material Design) glyphs, same family the Omarchy bar uses.
var icons = {
  inbox: "\u{f0687}",
  flagged: "\u{f04ce}",
  starOff: "\u{f04d2}",
  sent: "\u{f048a}",
  drafts: "\u{f03eb}",
  all: "\u{f003c}",
  junk: "\u{f0028}",
  trash: "\u{f01b4}",
  label: "\u{f0315}",
  account: "\u{f0004}",
  compose: "\u{f03eb}",
  reply: "\u{f045a}",
  replyAll: "\u{f045b}",
  forward: "\u{f0496}",
  archive: "\u{f003c}",
  attachment: "\u{f03e2}",
  search: "\u{f0349}",
  refresh: "\u{f0450}",
  unread: "\u{f01ee}",
  read: "\u{f01ef}",
  image: "\u{f02e9}",
  download: "\u{f01da}",
  open: "\u{f03cc}",
  logout: "\u{f0343}",
  about: "\u{f02fd}",
  settings: "\u{f0493}",
  move: "\u{f0252}",
  save: "\u{f0193}",
  close: "\u{f0156}"
}

function folderIcon(role) {
  return icons[role] || icons.label
}

function person(p) {
  if (!p) return ""
  return p.name && p.name.length > 0 ? p.name : (p.email || "")
}

function people(list) {
  if (!list || list.length === 0) return ""
  var out = []
  for (var i = 0; i < list.length; i++) out.push(person(list[i]))
  return out.join(", ")
}

function fullPeople(list) {
  if (!list || list.length === 0) return ""
  var out = []
  for (var i = 0; i < list.length; i++) {
    var p = list[i]
    out.push(p.name && p.name.length > 0 ? p.name + " <" + p.email + ">" : p.email)
  }
  return out.join(", ")
}

// Who wrote a message of a conversation; the user is "Me" in it, and nobody
// else is.
function sender(list, me) {
  if (!list || list.length === 0) return "(no sender)"
  if (me && String(list[0].email).toLowerCase() === String(me).toLowerCase()) return "Me"
  // Wide letters and the Cyrillic and Greek ones that look the same count.
  var name = foldText(visibleText(person(list[0])).normalize("NFKD")).trim().replace(/[\u043c\u03bc]/g, "m").replace(/[\u0435\u03b5]/g, "e")
  return name === "me" ? list[0].email : person(list[0])
}

function shortDate(ts) {
  if (!ts) return ""
  var d = new Date(ts * 1000)
  var now = new Date()
  if (d.toDateString() === now.toDateString()) return Qt.formatTime(d, "HH:mm")
  if (d.getFullYear() === now.getFullYear()) return Qt.formatDate(d, "d MMM")
  return Qt.formatDate(d, "dd.MM.yyyy")
}

function longDate(ts) {
  if (!ts) return ""
  return Qt.formatDateTime(new Date(ts * 1000), "ddd, d MMM yyyy  HH:mm")
}

function size(bytes) {
  if (bytes < 1024) return bytes + " B"
  if (bytes < 1024 * 1024) return Math.round(bytes / 1024) + " KB"
  return (bytes / 1024 / 1024).toFixed(1) + " MB"
}

function cssColor(c) {
  function hex(v) {
    var s = Math.round(v * 255).toString(16)
    return s.length < 2 ? "0" + s : s
  }
  return "#" + hex(c.r) + hex(c.g) + hex(c.b)
}

// Only web and mail links leave the reader; everything else is ignored.
function linkKind(url) {
  var u = String(url || "").toLowerCase()
  if (u.indexOf("https://") === 0 || u.indexOf("http://") === 0) return "web"
  if (u.indexOf("mailto:") === 0) return "mail"
  return ""
}

// Without the characters that take no room or change the direction, tags
// (U+E0000 on) included, and with the blank letters as spaces.
function visibleText(text) {
  return text.replace(/[\u00ad\u061c\u180e\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff\ufff9-\ufffb]|\udb40[\udc00-\udc7f]/g, "")
    .replace(/[\u115f\u1160\u2800\u3164\uffa0]/g, " ")
}

// Text from a link, for a field: no control or invisible characters. Line
// breaks are for the body only, and elsewhere a long gap is one space, or it
// could push what is before it out of the field.
function linkText(value, lines) {
  var text = value
  try { text = decodeURIComponent(value) } catch (e) {}
  text = visibleText(text.replace(/\r\n?/g, "\n"))
  return lines ? text.replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, "")
    : text.replace(/[\s\u0000-\u001f\u007f]+/g, " ").trim()
}

// The bare addresses in the fields given.
function recipients() {
  var found = []
  for (var i = 0; i < arguments.length; i++) {
    var parts = String(arguments[i] || "").match(/(?:"(?:\\.|[^"\\])*"|[^",;])+/g) || []
    for (var j = 0; j < parts.length; j++) {
      var inside = parts[j].match(/<([^<>]*)>\s*$/)
      var address = (inside ? inside[1] : parts[j]).trim()
      if (address.length > 0) found.push(address)
    }
  }
  return found
}

// What a mailto: link puts in the composer. Only what is shown there and
// only text: a link names no Bcc and no files, whatever it says.
function mailto(url) {
  var rest = String(url || "").replace(/^mailto:/i, "").replace(/#.*$/, "")
  var q = rest.indexOf("?")
  var to = [linkText(q < 0 ? rest : rest.substring(0, q))]
  var cc = [], subject = "", body = ""
  var fields = q < 0 ? [] : rest.substring(q + 1).replace(/&amp;/gi, "&").split("&")
  for (var i = 0; i < fields.length; i++) {
    var eq = fields[i].indexOf("=")
    if (eq < 0) continue
    var name = fields[i].substring(0, eq).toLowerCase()
    var value = fields[i].substring(eq + 1)
    if (name === "to") to.push(linkText(value))
    else if (name === "cc") cc.push(linkText(value))
    else if (name === "subject" && !subject) subject = linkText(value)
    else if (name === "body" && !body) body = linkText(value, true)
  }
  function list(items) { return items.filter(function(t) { return t.length > 0 }).join(", ") }
  return { to: list(to), cc: list(cc), subject: subject, body: body }
}

// ---- folders ---------------------------------------------------------------
// Letters without their case and marks, so "seyahet" finds "Səyahət".
function foldText(text) {
  return String(text || "").normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase()
    .replace(/\u0131/g, "i").replace(/\u0259/g, "e")
}

// The folders that have every typed word in their name: first those whose
// name starts with it, then those with a word that does, then the rest.
function matchFolders(folders, query) {
  var words = foldText(query).split(/\s+/).filter(function(w) { return w.length > 0 })
  var found = []
  for (var i = 0; i < folders.length; i++) {
    var name = foldText(folders[i].name)
    var rank = 0
    for (var j = 0; j < words.length && rank >= 0; j++) {
      var at = name.indexOf(words[j])
      if (at < 0) rank = -1
      else if (at > 0) {
        var starts = name.split(/[^a-z0-9\u0080-\uffff]+/).some(function(w) { return w.indexOf(words[j]) === 0 })
        rank = Math.max(rank, starts ? 1 : 2)
      }
    }
    if (rank >= 0) found.push({ folder: folders[i], rank: rank, order: i })
  }
  found.sort(function(a, b) { return a.rank - b.rank || a.order - b.order })
  return found.map(function(f) { return f.folder })
}

// INBOX unread counts by address, from the file the watch service keeps for
// the bar. Anything but a count is left out.
function unreadByAddress(text) {
  var out = {}
  var data
  try { data = JSON.parse(String(text || "")) } catch (e) { return out }
  if (!data || !Array.isArray(data.accounts)) return out
  data.accounts.forEach(function(a) {
    if (a && typeof a.email === "string" && Number.isSafeInteger(a.unread) && a.unread > 0) out[a.email.toLowerCase()] = a.unread
  })
  return out
}

// Where mail can be filed: the inbox, the archive of a service that has one
// as a folder, and the user's own labels.
function labels(folders, except) {
  return folders.filter(function(f) { return (!f.role || f.role === "inbox" || f.role === "archive") && f.path !== except })
}

// ---- reading settings ------------------------------------------------------
// The chosen face when it is installed; else the face the reader always used.
function readingFamilyFor(font, families) {
  var list = families || []
  if (font && list.indexOf(font) >= 0) return font
  return list.indexOf("Noto Sans") >= 0 ? "Noto Sans" : "Sans Serif"
}

// Mail text size as a multiple of the theme's body size.
function readingScale(size) {
  var scales = { s: 1.1, m: 1.25, l: 1.4, xl: 1.6 }
  return scales.hasOwnProperty(size) ? scales[size] : 1.25
}

// Line height of mail text, in percent.
function lineHeight(spacing) {
  var heights = { compact: 135, normal: 150, airy: 170 }
  return heights.hasOwnProperty(spacing) ? heights[spacing] : 150
}

// Whether the open request itself marks the message read.
function markOnOpen(markRead) {
  return markRead === "open"
}

// The signature for an account; addresses match whatever their case.
function signatureFor(signatures, address) {
  if (!signatures || typeof signatures !== "object") return ""
  var want = String(address || "").toLowerCase()
  var keys = Object.keys(signatures)
  for (var i = 0; i < keys.length; i++) {
    if (keys[i].toLowerCase() === want && typeof signatures[keys[i]] === "string") return signatures[keys[i]]
  }
  return ""
}

// The signature goes at the top of the body, above any quoted text.
function withSignature(body, signature) {
  var text = body || ""
  if (!signature) return text
  var block = "\n\n-- \n" + signature
  return text.length > 0 && text.charAt(0) !== "\n" ? block + "\n\n" + text : block + text
}

// ---- settings screen -------------------------------------------------------
// "7:30" or "07:30" to minutes since midnight; null for anything else.
function parseTime(text) {
  var match = /^(\d{1,2}):(\d{2})$/.exec(String(text === null || text === undefined ? "" : text).trim())
  if (!match) return null
  var h = parseInt(match[1], 10), m = parseInt(match[2], 10)
  return h < 24 && m < 60 ? h * 60 + m : null
}

// Minutes since midnight as "HH:MM", the form the settings file keeps.
function formatTime(minutes) {
  var two = function(n) { return (n < 10 ? "0" : "") + n }
  return two(Math.floor(minutes / 60) % 24) + ":" + two(minutes % 60)
}

// The addresses of `list` (accounts or addresses) that `hidden` does not
// name; addresses match whatever their case.
function accountsWithout(list, hidden) {
  var drop = (hidden || []).map(function(e) { return String(e).toLowerCase() })
  var out = []
  for (var i = 0; i < (list || []).length; i++) {
    var item = list[i]
    var email = item && typeof item === "object" ? String(item.email || "") : String(item)
    if (email.length > 0 && drop.indexOf(email.toLowerCase()) < 0) out.push(email)
  }
  return out
}

// `list` with `email` in it (present) or out of it; other entries stay.
function withAddress(list, email, present) {
  var out = accountsWithout(list, [email])
  if (!present) return out
  var all = accountsWithout(list, [])
  return all.length > out.length ? all : out.concat([email])
}

// The reading face choices: "Default" (the reader's own face), then the
// installed families without symbol and emoji faces. The chosen face stays
// listed whatever its name.
function fontChoices(families, chosen) {
  var symbols = /emoji|symbol|dingbat|wingding|webding|awesome|icons|^D050000L$/i
  var seen = {}
  var names = []
  for (var i = 0; i < (families || []).length; i++) {
    var name = String(families[i])
    if (name.length === 0 || seen[name] || (symbols.test(name) && name !== chosen)) continue
    seen[name] = true
    names.push(name)
  }
  names.sort(function(a, b) { return a.toLowerCase() < b.toLowerCase() ? -1 : a.toLowerCase() > b.toLowerCase() ? 1 : 0 })
  return [{ value: "", label: "Default" }].concat(names.map(function(n) { return { value: n, label: n } }))
}

// ---- the daily update check (a systemd user timer) -------------------------
var updateTimer = "omamail-update-check.timer"

function timerStateCommand() {
  return ["systemctl", "--user", "is-enabled", updateTimer]
}

// The commands that turn the timer on or off, run one after another. Turning
// it off first leaves install.sh's marker, so a reinstall keeps it off.
function timerSteps(on) {
  if (on) return [["systemctl", "--user", "enable", "--now", updateTimer]]
  var marker = "m=\"${XDG_STATE_HOME:-$HOME/.local/state}/omamail/update-timer-enabled\"; "
    + "[ -e \"$m\" ] || install -Dm600 /dev/null \"$m\"; chmod 600 \"$m\""
  return [["sh", "-c", marker], ["systemctl", "--user", "disable", "--now", updateTimer]]
}

// What `systemctl --user is-enabled` printed: on, off, missing or unknown.
function timerState(output) {
  var word = String(output || "").trim()
  if (word === "enabled" || word === "enabled-runtime") return "on"
  if (word === "not-found") return "missing"
  return word.length > 0 ? "off" : "unknown"
}
