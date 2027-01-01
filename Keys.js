.pragma library

// The mail view's keys: every action, its label and its default keys. The
// settings file may give an action other keys ("keys": {id: [names]}); an
// empty list leaves it without one. Esc, Enter, the arrows, Ctrl+A and the
// comma are not in here: the panel handles them itself, like 1 to 9, which
// open an account while no action has them.
//
// A key name is a lowercase letter, a named key (Space, PageUp, PageDown,
// Delete, Backspace, Home, End, Tab) or a character as typed ("#", "?").
// Letters and named keys take an optional "Shift+". `group` heads the
// action's section on the settings screen.
var actions = [
  { id: "next", label: "Next message", keys: ["j"], group: "Moving" },
  { id: "prev", label: "Previous message", keys: ["k"], group: "Moving" },
  { id: "nextFolder", label: "Next folder", keys: ["Shift+j"], group: "Moving" },
  { id: "prevFolder", label: "Previous folder", keys: ["Shift+k"], group: "Moving" },
  { id: "nextAccount", label: "Next account", keys: ["Shift+l"], group: "Moving" },
  { id: "prevAccount", label: "Previous account", keys: ["Shift+h"], group: "Moving" },
  { id: "scrollDown", label: "Scroll down", keys: ["Space"], group: "Moving" },
  { id: "scrollUp", label: "Scroll up", keys: ["Shift+Space"], group: "Moving" },
  { id: "pageDown", label: "Page down", keys: ["PageDown"], group: "Moving" },
  { id: "pageUp", label: "Page up", keys: ["PageUp"], group: "Moving" },
  { id: "threadNext", label: "Next in conversation", keys: ["n"], group: "Moving" },
  { id: "threadPrev", label: "Previous in conversation", keys: ["p"], group: "Moving" },
  { id: "goTo", label: "Go to folder", keys: ["g"], group: "Moving" },
  { id: "search", label: "Search", keys: ["/"], group: "Moving" },
  { id: "compose", label: "Compose", keys: ["c"], group: "Writing" },
  { id: "reply", label: "Reply", keys: ["r"], group: "Writing" },
  { id: "replyAll", label: "Reply to all", keys: ["a"], group: "Writing" },
  { id: "forward", label: "Forward", keys: ["f"], group: "Writing" },
  { id: "archive", label: "Archive", keys: ["e"], group: "Acting on mail" },
  { id: "trash", label: "Delete", keys: ["#", "Delete"], group: "Acting on mail" },
  { id: "spam", label: "Report spam", keys: ["!"], group: "Acting on mail" },
  { id: "moveTo", label: "Move to folder", keys: ["v"], group: "Acting on mail" },
  { id: "star", label: "Star", keys: ["s"], group: "Acting on mail" },
  { id: "toggleRead", label: "Mark read or unread", keys: ["u"], group: "Acting on mail" },
  { id: "mark", label: "Select", keys: ["x"], group: "Acting on mail" },
  { id: "loadImages", label: "Load images", keys: ["i"], group: "Acting on mail" },
  { id: "undo", label: "Undo", keys: ["z"], group: "Acting on mail" },
  { id: "refresh", label: "Refresh", keys: ["Shift+r"], group: "Window" },
  { id: "about", label: "About", keys: ["?"], group: "Window" }
]

// As many as the backend stores (settings.rs).
var maxKeys = 3

var fixed = ["Escape", "Return", "Enter", "Up", "Down", "Left", "Right", ","]

// What the backend returns when there is no settings file.
function defaultSettings() {
  return {
    v: 1,
    keys: {},
    reading: { font: "", size: "m", spacing: "normal", density: "comfortable" },
    openOnMove: true,
    markRead: "open",
    remoteImages: "ask",
    notify: { off: [], quiet: { on: false, from: "22:00", to: "08:00" }, showCode: true, copyCode: false },
    signatures: {},
    downloads: "",
    linger: 10,
    bar: { hidden: [] }
  }
}

function action(id) {
  for (var i = 0; i < actions.length; i++) if (actions[i].id === id) return actions[i]
  return null
}

// The name of a pressed key, or null for one that cannot be bound (with
// Ctrl, Alt or Super, a modifier alone, Left/Right, unprintable text).
function keyName(key, text, modifiers) {
  if (modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier)) return null
  var shift = (modifiers & Qt.ShiftModifier) ? "Shift+" : ""
  if (key >= Qt.Key_A && key <= Qt.Key_Z) return shift + String.fromCharCode(key).toLowerCase()
  switch (key) {
  case Qt.Key_Escape: return "Escape"
  case Qt.Key_Return: return "Return"
  case Qt.Key_Enter: return "Enter"
  case Qt.Key_Up: return "Up"
  case Qt.Key_Down: return "Down"
  case Qt.Key_Left:
  case Qt.Key_Right: return null
  case Qt.Key_Backtab: return "Shift+Tab"
  case Qt.Key_Tab: return shift + "Tab"
  case Qt.Key_Space: return shift + "Space"
  case Qt.Key_PageUp: return shift + "PageUp"
  case Qt.Key_PageDown: return shift + "PageDown"
  case Qt.Key_Delete: return shift + "Delete"
  case Qt.Key_Backspace: return shift + "Backspace"
  case Qt.Key_Home: return shift + "Home"
  case Qt.Key_End: return shift + "End"
  }
  var chars = Array.from(String(text || ""))
  if (chars.length !== 1 || /[\s\u0000-\u001f\u007f]/.test(chars[0])) return null
  return chars[0]
}

// What a US keyboard types with each key, by the number Wayland gives the
// key (evdev's plus 8): a letter, or the characters without and with Shift.
var usKeys = {
  10: "1!", 11: "2@", 12: "3#", 13: "4$", 14: "5%", 15: "6^", 16: "7&", 17: "8*", 18: "9(", 19: "0)", 20: "-_", 21: "=+",
  24: "q", 25: "w", 26: "e", 27: "r", 28: "t", 29: "y", 30: "u", 31: "i", 32: "o", 33: "p", 34: "[{", 35: "]}",
  38: "a", 39: "s", 40: "d", 41: "f", 42: "g", 43: "h", 44: "j", 45: "k", 46: "l", 47: ";:", 48: "'\"", 49: "`~", 51: "\\|",
  52: "z", 53: "x", 54: "c", 55: "v", 56: "b", 57: "n", 58: "m", 59: ",<", 60: ".>", 61: "/?"
}
var slashKey = 61

// Greek, Cyrillic, Hebrew, Arabic and everything after them. Not Latin
// letters with marks, nor the signs Latin layouts have too (№ € “): on
// those layouts the character typed is the only thing to go by.
function isForeign(text) {
  var c = String(text || "").charCodeAt(0)
  return c >= 0x370 && (c < 0x1e00 || c > 0x2bff)
}

// The name a key has on a US keyboard, when what it typed is in another
// script; null otherwise.
function positionName(event) {
  if (event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier)) return null
  var on = usKeys[event.nativeScanCode]
  if (!on || !isForeign(event.text)) return null
  var shift = (event.modifiers & Qt.ShiftModifier) !== 0
  return on.length === 1 ? (shift ? "Shift+" : "") + on : on.charAt(shift ? 1 : 0)
}

// The name of a pressed key on any layout. What was typed comes first, if it
// does something; else the key's place counts, so j is the same key in
// Russian. Many layouts type a dot with the slash key: unless the dot has an
// action, it searches.
function pressed(overrides, event) {
  var name = keyName(event.key, event.text, event.modifiers)
  if (name && (isFixed(name) || lookup(overrides, name))) return name
  if (name === "." && event.nativeScanCode === slashKey) return "/"
  return positionName(event) || name
}

// Keys the panel keeps for itself (and keys with no name).
function isFixed(name) {
  if (!name) return true
  return fixed.indexOf(String(name).replace(/^Shift\+/, "")) >= 0
}

function isOverride(overrides, id) {
  return !!overrides && typeof overrides === "object" && !Array.isArray(overrides)
    && Object.prototype.hasOwnProperty.call(overrides, id) && Array.isArray(overrides[id])
}

// The keys an action asks for: its own list from the file, else its defaults.
function wanted(overrides, id) {
  var list = isOverride(overrides, id) ? overrides[id] : action(id).keys
  return list.filter(function(k) { return typeof k === "string" && !isFixed(k) })
}

// key name -> action id. Keys set in the file come first, so a key moved to
// another action by hand is taken from its default owner.
function effectiveMap(overrides) {
  var map = Object.create(null)
  function claim(own) {
    for (var i = 0; i < actions.length; i++) {
      var id = actions[i].id
      if (isOverride(overrides, id) !== own) continue
      var keys = wanted(overrides, id)
      for (var j = 0; j < keys.length; j++)
        if (!Object.prototype.hasOwnProperty.call(map, keys[j])) map[keys[j]] = id
    }
  }
  claim(true)
  claim(false)
  return map
}

// The keys that run this action now.
function keysFor(overrides, id) {
  if (!action(id)) return []
  var map = effectiveMap(overrides)
  return wanted(overrides, id).filter(function(k) { return map[k] === id })
}

// The action that has this key by default, or null.
function defaultOwner(name) {
  for (var i = 0; i < actions.length; i++) if (actions[i].keys.indexOf(name) >= 0) return actions[i]
  return null
}

// The action a pressed key runs, or "". Shift with a key that has no binding
// of its own does what the key does alone (Shift+E archives, as it always
// has), but only while that key is still with its default action: once it is
// not, Shift+key does nothing until it is bound itself.
function lookup(overrides, name) {
  if (!name) return ""
  var map = effectiveMap(overrides)
  if (Object.prototype.hasOwnProperty.call(map, name)) return map[name]
  if (name.indexOf("Shift+") !== 0 || defaultOwner(name)) return ""
  var owner = defaultOwner(name.slice(6))
  if (!owner || map[name.slice(6)] !== owner.id) return ""
  return owner.id
}

// A key name as people read it: Shift+j is "J".
function display(name) {
  var shift = name.indexOf("Shift+") === 0
  var base = shift ? name.slice(6) : name
  if (/^[a-z]$/.test(base)) return shift ? base.toUpperCase() : base
  var words = { PageUp: "Page Up", PageDown: "Page Down" }
  return (shift ? "Shift+" : "") + (words[base] || base)
}

// The first key of an action as people read it, or "" when it has none.
function shortcut(overrides, id) {
  var keys = keysFor(overrides, id)
  return keys.length > 0 ? display(keys[0]) : ""
}

// Words after the keys in the mail view's hint line; an action without a
// key drops out of it, and so do the accounts while there is only one.
var hints = [
  [["next", "prev"], "move"], [["nextFolder", "prevFolder"], "folder"], [["prevAccount", "nextAccount"], "account"], [["search"], "search"],
  [["compose"], "compose"], [["reply"], "reply"], [["replyAll"], "all"], [["forward"], "forward"],
  [["archive"], "archive"], [["trash"], "delete"], [["star"], "star"], [["toggleRead"], "unread"]
]

function hint(overrides, accounts) {
  var parts = []
  for (var i = 0; i < hints.length; i++) {
    if (hints[i][1] === "account" && !(accounts > 1)) continue
    var keys = hints[i][0].map(function(id) { return shortcut(overrides, id) }).filter(function(k) { return k })
    if (keys.length > 0) parts.push(keys.join("/") + " " + hints[i][1])
  }
  return parts.join(" · ")
}

// The About card's line on marking.
function markingHint(overrides) {
  var mark = shortcut(overrides, "mark")
  var acts = ["archive", "trash", "spam", "moveTo", "star", "toggleRead"].map(function(id) { return shortcut(overrides, id) })
    .filter(function(k) { return k })
  var parts = []
  if (mark) parts.push(mark + " marks")
  parts.push("Ctrl+A marks all")
  if (acts.length > 0) parts.push(acts.join(" ") + " act on marks")
  return parts.join(" · ")
}

function copy(overrides) {
  var out = {}
  if (!overrides || typeof overrides !== "object" || Array.isArray(overrides)) return out
  for (var id in overrides)
    if (Object.prototype.hasOwnProperty.call(overrides, id) && Array.isArray(overrides[id])) out[id] = overrides[id].slice()
  return out
}

function sameList(a, b) {
  return a.length === b.length && a.every(function(k, i) { return k === b[i] })
}

// Takes `names` away from every action but `except`, then forgets lists
// that are back to their defaults.
function release(overrides, names, except) {
  var out = copy(overrides)
  for (var i = 0; i < actions.length; i++) {
    var id = actions[i].id
    if (id === except) continue
    var keys = keysFor(overrides, id)
    var kept = keys.filter(function(k) { return names.indexOf(k) < 0 })
    if (kept.length !== keys.length) out[id] = kept
  }
  return out
}

function tidy(overrides) {
  for (var i = 0; i < actions.length; i++) {
    var a = actions[i]
    if (isOverride(overrides, a.id) && sameList(overrides[a.id], a.keys)) delete overrides[a.id]
  }
  return overrides
}

// Gives `name` to action `id` as its only key; any other action holding it
// loses it (and may be left with no key). Fixed keys and unknown actions
// change nothing.
function assign(overrides, id, name) {
  if (!action(id) || isFixed(name)) return overrides
  var out = release(overrides, [name], id)
  out[id] = [name]
  return tidy(out)
}

// Gives the action one more key, taking it from any other action.
function add(overrides, id, name) {
  if (!action(id) || isFixed(name)) return overrides
  var own = keysFor(overrides, id)
  if (own.length >= maxKeys || own.indexOf(name) >= 0) return overrides
  var out = release(overrides, [name], id)
  out[id] = own.concat([name])
  return tidy(out)
}

// Gives the action its default keys back, taking them from whoever has them.
function reset(overrides, id) {
  if (!action(id)) return overrides
  var out = release(overrides, action(id).keys, id)
  delete out[id]
  return tidy(out)
}

// Actions set in the file whose key another action already holds.
function conflicts(overrides) {
  var map = effectiveMap(overrides)
  return actions.filter(function(a) {
    return isOverride(overrides, a.id) && wanted(overrides, a.id).some(function(k) { return map[k] !== a.id })
  }).map(function(a) { return a.id })
}

// The keys a file gives this action that another action holds:
// [{key, by}], for actions set in the file.
function taken(overrides, id) {
  if (!action(id) || !isOverride(overrides, id)) return []
  var map = effectiveMap(overrides)
  return wanted(overrides, id).filter(function(k) { return map[k] !== id })
    .map(function(k) { return { key: k, by: map[k] } })
}

function unbound(overrides) {
  return actions.filter(function(a) { return keysFor(overrides, a.id).length === 0 })
    .map(function(a) { return a.id })
}
