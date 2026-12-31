pragma ComponentBehavior: Bound

import QtQuick
import Quickshell
import Quickshell.Io
import qs.Commons as Commons

// One check shared by About and Settings. Neither opening a page nor
// checking for a release changes the daily notification timer.
QtObject {
  id: root

  readonly property string script: Quickshell.env("HOME") + "/.config/omarchy/plugins/reavann.omamail/update.sh"
  required property string runningVersion
  property string result: "idle"
  property string version: ""
  readonly property bool checking: result === "checking"
  readonly property bool available: result === "available"
  readonly property string label: strings.t(available ? "update.review" : checking ? "update.checking"
    : result === "failed" ? "update.retry" : "update.check")
  readonly property string message: available && !version ? strings.t("update.managed")
    : available ? strings.t("update.available").arg(version)
    : result === "mismatch" ? strings.t("update.mismatch")
    : result === "current" ? strings.t("update.current")
    : result === "failed" ? strings.t("update.failed")
    : result === "review" ? strings.t("update.terminal") : ""
  readonly property string hint: strings.t(available ? "update.enterReview" : "update.enterCheck")
  readonly property Commons.Translations strings: Commons.Translations { directory: Qt.resolvedUrl("../i18n") }

  function activate() {
    if (checking) return
    if (available) {
      // The terminal must survive the shell reloading the plugin.
      result = "review"
      var command = ["xdg-terminal-exec", script, "--pause"]
      if (version) command.push("--release", version)
      Quickshell.execDetached(command)
      return
    }
    version = ""
    result = "checking"
    check.code = -1
    check.answer = ""
    check.running = true
  }

  function finish(code, output) {
    if (!checking) return
    var value = output.trim()
    if (code === 0 && (value === "current" || value === "mismatch")) result = value
    else if (code === 0 && value === "managed") result = "available"
    else if (code === 0 && /^[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}$/.test(value)) {
      version = value
      result = "available"
    } else result = "failed"
  }

  readonly property Process check: Process {
    property int code: -1
    property string answer: ""
    command: [root.script, "--check", root.runningVersion]
    stdout: StdioCollector { onStreamFinished: root.check.answer = text }
    onExited: function(exitCode) { code = exitCode }
    // Starting a missing script doesn't emit exited.
    onRunningChanged: if (!running) Qt.callLater(function() { root.finish(root.check.code, root.check.answer) })
  }
}
