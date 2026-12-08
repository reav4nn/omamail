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

  // What the file says. total and accounts follow it until something assigns
  // them directly (omarchy agent look --set does).
  property int fileTotal: 0
  property var fileAccounts: []
  property int total: fileTotal
  property var accounts: fileAccounts

  Translations { id: strings; directory: Qt.resolvedUrl("i18n") }

  // The file is untrusted: counts are clamped, the total is recomputed.
  function parseUnread(text) {
    var out = {total: 0, accounts: []}
    var data
    try { data = JSON.parse(String(text || "")) } catch (e) { return out }
    if (!data || typeof data !== "object" || !Array.isArray(data.accounts)) return out
    for (var i = 0; i < data.accounts.length && out.accounts.length < 16; i++) {
      var a = data.accounts[i]
      if (!a || typeof a.email !== "string") continue
      var n = (typeof a.unread === "number" && isFinite(a.unread) && Math.floor(a.unread) === a.unread && a.unread > 0) ? a.unread : 0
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

  function apply(text) {
    var r = parseUnread(text)
    root.fileTotal = r.total
    root.fileAccounts = r.accounts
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
    onLoaded: root.apply(text())
    onLoadFailed: root.apply("")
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
