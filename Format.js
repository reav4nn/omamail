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

function mailtoAddress(url) {
  var rest = String(url).substring(7)
  var q = rest.indexOf("?")
  if (q >= 0) rest = rest.substring(0, q)
  try { return decodeURIComponent(rest) } catch (e) { return rest }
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
