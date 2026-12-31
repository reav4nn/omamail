pragma ComponentBehavior: Bound

import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "../../Format.js" as Fmt

// Which accounts notify, the hours they keep quiet, and what a
// verification code notification shows and does. The card at the bottom is
// a code notification as it will arrive.
AreaPage {
  id: root

  readonly property var notify: app.settings.notify
  readonly property var quiet: notify.quiet
  readonly property color muted: Qt.darker(Commons.Color.foreground, 1.4)

  // Changes build on one still being saved, so a quick second one keeps it.
  function saveQuiet(change, done) {
    var base = app.pendingOr("notify.quiet", quiet)
    var next = { on: base.on, from: base.from, to: base.to }
    for (var key in change) next[key] = change[key]
    app.saveSetting("notify.quiet", next, done)
  }

  function setNotifies(email, on) {
    app.saveSetting("notify.off", Fmt.withAddress(app.pendingOr("notify.off", notify.off), email, !on))
  }

  // A time typed in a field: stored as HH:MM, or refused with an example.
  function saveTime(key, text, done) {
    var minutes = Fmt.parseTime(text)
    if (minutes === null) {
      app.flash("Write the time as HH:MM, like 07:30")
      done(false)
      return
    }
    var change = {}
    change[key] = Fmt.formatTime(minutes)
    saveQuiet(change, done)
  }

  PanelSectionHeader {
    font.weight: root.app.boldWeight
    renderType: Text.NativeRendering
    leftPadding: Style.space(10)
    bottomPadding: Style.space(4)
    text: "New mail"
  }

  Repeater {
    model: root.app.accounts

    ToggleRow {
      required property var modelData
      readonly property string email: String(modelData.email || "")
      title: email
      description: checked ? "" : "No notifications for this account"
      checked: Fmt.accountsWithout([email], root.notify.off).length > 0
      onToggled: function(on) { root.setNotifies(email, on) }
    }
  }

  PanelSectionHeader {
    font.weight: root.app.boldWeight
    renderType: Text.NativeRendering
    leftPadding: Style.space(10)
    topPadding: Style.space(16)
    bottomPadding: Style.space(4)
    text: "Quiet hours"
  }

  ToggleRow {
    title: "Keep quiet at night"
    description: !checked ? "Notifications come at any hour."
      : root.quiet.from === root.quiet.to ? "From and until are the same time, so nothing is held back."
      : "No notifications from " + root.quiet.from + " until " + root.quiet.to + ". The bar still counts new mail."
    checked: root.quiet.on
    onToggled: function(on) { root.saveQuiet({ on: on }) }
  }

  FieldRow {
    title: "From"
    saved: root.quiet.from
    placeholder: "22:00"
    fieldWidth: Style.space(72)
    maximumLength: 5
    save: function(text, done) { root.saveTime("from", text, done) }
  }

  FieldRow {
    title: "Until"
    saved: root.quiet.to
    placeholder: "08:00"
    fieldWidth: Style.space(72)
    maximumLength: 5
    save: function(text, done) { root.saveTime("to", text, done) }
  }

  PanelSectionHeader {
    font.weight: root.app.boldWeight
    renderType: Text.NativeRendering
    leftPadding: Style.space(10)
    topPadding: Style.space(16)
    bottomPadding: Style.space(4)
    text: "Verification codes"
  }

  ToggleRow {
    title: "Show the code in the notification"
    description: checked ? "" : "The notification only says there is a code and hides it in the subject. A click still copies it."
    checked: root.notify.showCode
    onToggled: function(on) { root.app.saveSetting("notify.showCode", on) }
  }

  ToggleRow {
    title: "Copy the code when it arrives"
    description: checked ? "Copied as the notification shows, without a click. Not during quiet hours."
      : "Click the notification to copy the code."
    checked: root.notify.copyCode
    onToggled: function(on) { root.app.saveSetting("notify.copyCode", on) }
  }

  Item { width: 1; height: Style.space(14) }

  // A code notification as it will arrive (watch.rs, notify_code).
  Rectangle {
    width: parent.width
    height: card.implicitHeight + Style.space(24)
    radius: Style.cornerRadius
    color: Util.alpha(Commons.Color.foreground, 0.04)

    Column {
      id: card
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.top: parent.top
      anchors.margins: Style.space(12)
      spacing: Style.space(3)

      Text {
        textFormat: Text.PlainText
        bottomPadding: Style.space(3)
        text: "A code notification"
        color: Qt.darker(Commons.Color.foreground, 1.6)
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.caption
      }

      Text {
        textFormat: Text.PlainText
        text: "Northwind Bank"
        color: Commons.Color.foreground
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.body
        font.weight: root.app.boldWeight
      }

      Text {
        textFormat: Text.PlainText
        width: parent.width
        elide: Text.ElideRight
        text: root.app.accounts.length > 0 ? String(root.app.accounts[0].email || "") : "you@example.com"
        color: root.muted
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.bodySmall
      }

      Row {

        Text {
          textFormat: Text.PlainText
          text: root.notify.showCode ? "482913" : "Verification code"
          color: Commons.Color.foreground
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.bodySmall
          font.weight: root.notify.showCode ? root.app.boldWeight : Font.Normal
        }

        Text {
          textFormat: Text.PlainText
          text: "  ·  click to copy"
          color: Commons.Color.foreground
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.bodySmall
        }
      }

      Text {
        textFormat: Text.PlainText
        // Most subjects state the code; with it hidden it is masked there too.
        text: "northwind.example  ·  Your sign-in code is " + (root.notify.showCode ? "482913" : "••••••")
        color: root.muted
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.bodySmall
      }

      Text {
        textFormat: Text.PlainText
        visible: root.notify.copyCode
        topPadding: Style.space(4)
        text: "The code is on the clipboard already."
        color: Commons.Color.accent
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.caption
      }
    }
  }

  Item { width: 1; height: Style.space(12) }
}
