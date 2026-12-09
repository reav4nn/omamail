.pragma library

// The mail view's keys: every action, its label and its default keys. The
// settings file may give an action other keys ("keys": {id: [names]}); an
// empty list leaves it without one. Esc, Enter, the arrows, Ctrl+A and the
// comma are not in here: the panel handles them itself.
//
// A key name is a lowercase letter, a named key (Space, PageUp, PageDown,
// Delete, Backspace, Home, End, Tab) or a character as typed ("#", "?").
// Letters and named keys take an optional "Shift+".
var actions = [
  { id: "next", label: "Next message", keys: ["j"] },
  { id: "prev", label: "Previous message", keys: ["k"] },
  { id: "nextFolder", label: "Next folder", keys: ["Shift+j"] },
  { id: "prevFolder", label: "Previous folder", keys: ["Shift+k"] },
  { id: "scrollDown", label: "Scroll down", keys: ["Space"] },
  { id: "scrollUp", label: "Scroll up", keys: ["Shift+Space"] },
  { id: "pageDown", label: "Page down", keys: ["PageDown"] },
  { id: "pageUp", label: "Page up", keys: ["PageUp"] },
  { id: "search", label: "Search", keys: ["/"] },
  { id: "compose", label: "Compose", keys: ["c"] },
  { id: "reply", label: "Reply", keys: ["r"] },
  { id: "replyAll", label: "Reply to all", keys: ["a"] },
  { id: "forward", label: "Forward", keys: ["f"] },
  { id: "archive", label: "Archive", keys: ["e"] },
  { id: "trash", label: "Delete", keys: ["#", "Delete"] },
  { id: "star", label: "Star", keys: ["s"] },
  { id: "toggleRead", label: "Mark read or unread", keys: ["u"] },
  { id: "mark", label: "Select", keys: ["x"] },
  { id: "loadImages", label: "Load images", keys: ["i"] },
  { id: "undo", label: "Undo", keys: ["z"] },
  { id: "refresh", label: "Refresh", keys: ["Shift+r"] },
  { id: "about", label: "About", keys: ["?"] }
]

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

// The action a pressed key runs, or "". Shift with a key that has no binding
// of its own does what the key does alone (Shift+E archives, as it always has).
function lookup(overrides, name) {
  if (!name) return ""
  var map = effectiveMap(overrides)
  if (Object.prototype.hasOwnProperty.call(map, name)) return map[name]
  if (name.indexOf("Shift+") === 0 && Object.prototype.hasOwnProperty.call(map, name.slice(6))) return map[name.slice(6)]
  return ""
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

function unbound(overrides) {
  return actions.filter(function(a) { return keysFor(overrides, a.id).length === 0 })
    .map(function(a) { return a.id })
}
