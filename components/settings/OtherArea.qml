pragma ComponentBehavior: Bound

import QtQuick
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import ".."
import "../../Format.js" as Fmt

// Where attachments go, how long Omamail stays connected after closing,
// the daily update check, and which accounts the bar counts.
//
// The update check is a systemd user timer, not a setting in the file:
// its switch shows what `systemctl --user is-enabled` says and changes it
// with `enable --now` / `disable --now` (Format.js, timerSteps).
AreaPage {
  id: root

  readonly property var settings: app.settings
  // on | off | missing | unknown (Format.js, timerState)
  property string timer: "unknown"
  // Reading the state, or changing it; the switch waits.
  property bool timerBusy: true
  // A state read is running and has not answered yet.
  property bool timerReading: false
  property var timerQueue: []
  property bool timerWanted: false
  property bool timerFailed: false
  // Say how the change went once the state is read again.
  property bool timerAnnounce: false

  Component.onCompleted: readTimer()

  // Builds on a change still being saved, so a quick second one keeps it.
  function setCounted(email, on) {
    app.saveSetting("bar.hidden", Fmt.withAddress(app.pendingOr("bar.hidden", settings.bar.hidden), email, !on))
  }

  function readTimer() {
    timerReading = true
    timerReader.running = true
  }

  function timerRead(output) {
    if (!timerReading) return
    timerReading = false
    timer = Fmt.timerState(output)
    timerBusy = false
    if (!timerAnnounce) return
    timerAnnounce = false
    if (timerFailed || (timer === "on") !== timerWanted)
      app.flash("Could not turn the update check " + (timerWanted ? "on" : "off"))
    else
      app.flash(timerWanted ? "Daily update check on" : "Daily update check off")
  }

  function setTimer(on) {
    if (timerBusy) return
    if (timer === "missing") {
      app.flash("The update check is not installed. Run install.sh to add it.")
      return
    }
    timerBusy = true
    timerWanted = on
    timerFailed = false
    timerQueue = Fmt.timerSteps(on)
    nextTimerStep()
  }

  // One command after another; the first that fails ends the run. Then
  // the state is read again, whatever happened.
  function nextTimerStep() {
    if (timerQueue.length === 0) {
      timerAnnounce = true
      readTimer()
      return
    }
    timerStep.command = timerQueue[0]
    timerStep.code = -1
    timerQueue = timerQueue.slice(1)
    timerStep.running = true
  }

  function timerStepDone(code) {
    if (code !== 0) {
      timerFailed = true
      timerQueue = []
    }
    nextTimerStep()
  }

  Process {
    id: timerReader
    command: Fmt.timerStateCommand()
    stdout: StdioCollector {
      onStreamFinished: root.timerRead(text)
    }
    // systemctl missing or gone before printing: no answer is "unknown".
    onRunningChanged: if (!running) Qt.callLater(function() { root.timerRead("") })
  }

  // A command that cannot start never exits: its run ends as a failure.
  Process {
    id: timerStep
    property int code: -1
    onExited: function(exitCode) { code = exitCode }
    onRunningChanged: {
      if (running) code = -1
      else Qt.callLater(function() { root.timerStepDone(timerStep.code) })
    }
  }

  FieldRow {
    title: "Downloads folder"
    description: saved === "" ? "Attachments go to your Downloads folder." : "Attachments are saved here."
    saved: root.settings.downloads
    placeholder: "Your Downloads folder"
    fieldWidth: Style.space(260)
    maximumLength: 4096
    // An empty field goes back to the Downloads folder; a folder that does
    // not exist is refused by the backend, which says why.
    save: function(text, done) { root.app.saveSetting("downloads", text.trim(), done) }
  }

  ChoiceRow {
    title: "Stay connected after closing"
    description: value === "0" ? "Omamail signs out of the mail server as soon as the window closes."
      : "Opening the window again within " + value + " minutes skips the wait for the mail server."
    options: [{ value: "0", label: "Off" }, { value: "10", label: "10 minutes" }, { value: "30", label: "30 minutes" }]
    value: String(root.settings.linger)
    onChosen: function(next) { root.app.saveSetting("linger", parseInt(next, 10)) }
  }

  SettingRow {
    id: updateRow
    title: "Omamail " + root.app.version
    description: root.app.updates.message
    enterHint: root.app.updates.hint
    clickActivates: true
    onActivated: root.app.updates.activate()

    UpdateButton {
      updates: root.app.updates
      onClicked: updateRow.pick()
    }
  }

  ToggleRow {
    title: "Daily update check"
    description: root.timer === "missing" ? "Not installed. Run install.sh to add it."
      : root.timer === "unknown" && !root.timerBusy ? "Its state could not be read."
      : "Once a day, looks for a new version and tells you. Nothing installs without you."
    checked: root.timerBusy ? root.timerWanted : root.timer === "on"
    busy: root.timerBusy
    onToggled: function(on) { root.setTimer(on) }
  }

  PanelSectionHeader {
    font.weight: root.app.boldWeight
    renderType: Text.NativeRendering
    leftPadding: Style.space(10)
    topPadding: Style.space(16)
    bottomPadding: Style.space(4)
    text: "Unread count in the bar"
  }

  Repeater {
    model: root.app.accounts

    ToggleRow {
      required property var modelData
      readonly property string email: String(modelData.email || "")
      title: email
      description: checked ? "" : "Not counted in the bar"
      checked: Fmt.accountsWithout([email], root.settings.bar.hidden).length > 0
      onToggled: function(on) { root.setCounted(email, on) }
    }
  }
}
