// Unread count in the bar. The watch service rewrites unread.json after every
// IMAP wake; this widget only reads that file, so it needs no timer or process.
import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui

BarWidget {
  id: root
  moduleName: "reavann.omamail"
  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  // What the files say. total and accounts follow them until something assigns
  // them directly, as a preview may.
  property string unreadText: ""
  property var hiddenAddresses: []
  readonly property var fileUnread: parseUnread(unreadText, hiddenAddresses)
  property int total: fileUnread.total
  property var accounts: fileUnread.accounts

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  // The settings file is untrusted too: only strings in bar.hidden count, lowercased.
  function parseHidden(text) {
    var data
    try { data = JSON.parse(String(text || "")) } catch (e) { return [] }
    if (!data || typeof data !== "object" || !data.bar || !Array.isArray(data.bar.hidden)) return []
    var out = []
    for (var i = 0; i < data.bar.hidden.length && out.length < 64; i++) {
      var h = data.bar.hidden[i]
      if (typeof h === "string") out.push(h.slice(0, 254).toLowerCase())
    }
    return out
  }

  // The file is untrusted: counts are clamped, the total is recomputed.
  // Hidden addresses (lowercase) are left out of the accounts and the total.
  function parseUnread(text, hidden) {
    var out = {total: 0, accounts: []}
    var data
    try { data = JSON.parse(String(text || "")) } catch (e) { return out }
    if (!data || typeof data !== "object" || !Array.isArray(data.accounts)) return out
    for (var i = 0; i < data.accounts.length && out.accounts.length < 16; i++) {
      var a = data.accounts[i]
      if (!a || typeof a.email !== "string") continue
      var n = (typeof a.unread === "number" && isFinite(a.unread) && Math.floor(a.unread) === a.unread && a.unread > 0) ? a.unread : 0
      if (Array.isArray(hidden) && hidden.indexOf(a.email.toLowerCase()) >= 0) continue
      out.accounts.push({email: a.email.slice(0, 254), unread: n})
      out.total += n
    }
    return out
  }

  function countLabel(total) {
    if (!(total > 0)) return ""
    return total > 99 ? "99+" : String(total)
  }

  function escapeMarkup(s) {
    return String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;")
  }

  function accountLine(template, email, n) {
    return String(template).replace("%2", String(n)).replace("%1", function() { return escapeMarkup(email) })
  }

  readonly property string tooltipLines: {
    if (root.accounts.length === 0) return strings.t("tooltip.none")
    var lines = []
    for (var i = 0; i < root.accounts.length; i++) {
      var a = root.accounts[i]
      lines.push(accountLine(strings.tn("tooltip.account", a.unread), a.email, Commons.I18n.formatNumber(a.unread)))
    }
    return lines.join("\n")
  }

  FileView {
    path: (Quickshell.env("XDG_STATE_HOME") || Quickshell.env("HOME") + "/.local/state") + "/omamail/unread.json"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: root.unreadText = text()
    onLoadFailed: root.unreadText = ""
  }

  // Written by the backend only; a missing or broken file hides nothing.
  FileView {
    path: (Quickshell.env("XDG_CONFIG_HOME") || Quickshell.env("HOME") + "/.config") + "/omamail/settings.json"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: root.hiddenAddresses = root.parseHidden(text())
    onLoadFailed: root.hiddenAddresses = []
  }

  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: "\u{F01EE}" + (root.countLabel(root.total) !== "" ? " " + root.countLabel(root.total) : "")
    tooltipText: root.tooltipLines
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.LeftButton) root.bar.run("omarchy-shell shell toggle reavann.omamail '{}'")
    }
  }
}
