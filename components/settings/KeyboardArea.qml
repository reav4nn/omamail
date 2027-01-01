pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import ".."
import "../../Keys.js" as KeyTable

// Every mail-view action with the keys that run it. Enter on a row waits
// for a key and makes it the action's only key, taking it from whichever
// action had it; a waits for one more key beside those it has; Backspace or Delete gives the action its default keys
// back; the last row puts every key back.
Item {
  id: root

  required property var app
  property bool hasCursor: false
  property int current: 0
  // Waiting for the key to give the current row.
  property bool capturing: false
  // That key joins the ones the action has, instead of replacing them.
  property bool adding: false
  readonly property int count: KeyTable.actions.length + 1
  readonly property var keys: app.settings.keys
  readonly property string hint: capturing ? adding ? "Press the key to add · Esc cancel" : "Press the new key · Esc cancel"
    : current >= KeyTable.actions.length ? "j/k move · Enter reset every key · h areas · Esc back to mail"
    : "j/k move · Enter change key · a add key · Backspace default · h areas · Esc back to mail"

  signal picked()

  onCurrentChanged: list.positionViewAtIndex(current, ListView.Contain)
  onHasCursorChanged: if (!hasCursor) capturing = false

  function move(step) {
    if (capturing) return
    current = Math.max(0, Math.min(count - 1, current + step))
  }

  function activate() {
    if (current >= KeyTable.actions.length) return resetAll()
    adding = false
    capturing = true
  }

  function addKey() {
    if (current >= KeyTable.actions.length) return
    var action = KeyTable.actions[current]
    if (KeyTable.keysFor(storedKeys(), action.id).length >= KeyTable.maxKeys)
      return app.flash(action.label + " already has " + KeyTable.maxKeys + " keys")
    adding = true
    capturing = true
  }

  function cancel() {
    if (!capturing) return false
    capturing = false
    return true
  }

  function take(event) {
    if (capturing) return capture(event)
    if ((event.key === Qt.Key_Backspace || event.key === Qt.Key_Delete)
        && !(event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier))) {
      resetCurrent()
      return true
    }
    if (["a", "+"].indexOf(KeyTable.pressed({}, event)) >= 0) {
      if (!event.isAutoRepeat) addKey()
      return true
    }
    return false
  }

  function isModifier(key) {
    return [Qt.Key_Shift, Qt.Key_Control, Qt.Key_Alt, Qt.Key_Meta, Qt.Key_Super_L, Qt.Key_Super_R,
      Qt.Key_AltGr, Qt.Key_CapsLock, Qt.Key_NumLock].indexOf(key) >= 0
  }

  // The key pressed while capturing, saved as a US keyboard has it where the
  // layout is in another script, so it works on every layout. A key that cannot be bound keeps the
  // capture open, so the next try needs no second Enter.
  function capture(event) {
    // The a that asked for a key, held down, is not the answer.
    if (isModifier(event.key) || event.isAutoRepeat) return true
    if (event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier)) {
      app.flash("Ctrl, Alt and Super keys cannot be used here")
      return true
    }
    var name = KeyTable.positionName(event) || KeyTable.keyName(event.key, event.text, event.modifiers)
    var reserved = name ? KeyTable.isFixed(name) : (event.key === Qt.Key_Left || event.key === Qt.Key_Right)
    if (reserved || !name) {
      app.flash(reserved ? "That key is reserved" : "That key cannot be used here")
      return true
    }
    capturing = false
    var keys = storedKeys()
    var id = KeyTable.actions[current].id
    var holder = KeyTable.effectiveMap(keys)[name]
    var next = adding ? KeyTable.add(keys, id, name) : KeyTable.assign(keys, id, name)
    if (sameKeys(next, keys)) return true
    app.saveSetting("keys", next, function(ok) {
      if (!ok || !holder || holder === id) return
      var label = KeyTable.action(holder).label
      app.flash(KeyTable.keysFor(next, holder).length === 0 ? "Saved · " + label + " has no key now"
        : "Saved · " + KeyTable.display(name) + " moved from " + label)
    })
    return true
  }

  function resetCurrent() {
    if (current >= KeyTable.actions.length) return
    var action = KeyTable.actions[current]
    var keys = storedKeys()
    var next = KeyTable.reset(keys, action.id)
    if (sameKeys(next, keys)) app.flash(action.label + " already has its default " + (action.keys.length > 1 ? "keys" : "key"))
    else app.saveSetting("keys", next)
  }

  function resetAll() {
    if (sameKeys(storedKeys(), {})) return app.flash("Every key is already the default")
    app.askConfirm("Put every key back to its default? The keys you chose are forgotten.", "Reset", function() {
      app.saveSetting("keys", {})
    })
  }

  // Including a change still being saved, so a quick second one keeps it.
  function storedKeys() {
    return app.pendingOr("keys", app.settings.keys)
  }

  function sameKeys(a, b) {
    var x = KeyTable.copy(a), y = KeyTable.copy(b)
    var ids = Object.keys(x)
    if (ids.length !== Object.keys(y).length) return false
    return ids.every(function(id) { return Array.isArray(y[id]) && KeyTable.sameList(x[id], y[id]) })
  }

  ListView {
    id: list
    anchors.top: parent.top
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.bottom: preview.top
    anchors.bottomMargin: Style.space(12)
    clip: true
    boundsBehavior: Flickable.StopAtBounds
    model: root.count
    ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

    delegate: Column {
      id: entry
      required property int index
      readonly property var action: index < KeyTable.actions.length ? KeyTable.actions[index] : null
      readonly property bool startsGroup: action !== null && (index === 0 || KeyTable.actions[index - 1].group !== action.group)
      readonly property bool onCursor: root.hasCursor && root.current === index
      width: ListView.view.width

      PanelSectionHeader {
        font.weight: root.app.boldWeight
        renderType: Text.NativeRendering
        visible: entry.startsGroup
        leftPadding: Style.space(10)
        topPadding: entry.index === 0 ? Math.ceil(Style.font.caption * 0.15) : Style.space(16)
        bottomPadding: Style.space(4)
        text: entry.action ? entry.action.group : ""
      }

      Loader {
        width: parent.width
        sourceComponent: entry.action ? actionRow : resetRow
      }

      Component {
        id: actionRow

        RowSurface {
          id: row
          readonly property var own: KeyTable.keysFor(root.keys, entry.action.id)
          readonly property var lost: KeyTable.taken(root.keys, entry.action.id)
          readonly property bool changed: Object.prototype.hasOwnProperty.call(KeyTable.copy(root.keys), entry.action.id)
          readonly property bool waiting: root.capturing && root.current === entry.index
          // The keys it has stay in view while one more is asked for.
          readonly property bool replacing: waiting && !root.adding
          height: Style.space(32)
          selected: entry.onCursor
          onClicked: {
            root.capturing = false
            root.current = entry.index
            root.picked()
            root.activate()
          }

          Text {
            textFormat: Text.PlainText
            anchors.left: parent.left
            anchors.leftMargin: Style.space(10)
            anchors.right: keysRow.left
            anchors.rightMargin: Style.space(12)
            anchors.verticalCenter: parent.verticalCenter
            text: entry.action.label
            elide: Text.ElideRight
            color: Commons.Color.foreground
            font.family: Style.font.family
            renderType: Text.NativeRendering
            font.pixelSize: Style.font.body
          }

          Row {
            id: keysRow
            anchors.right: parent.right
            anchors.rightMargin: Style.space(8)
            anchors.verticalCenter: parent.verticalCenter
            spacing: Style.space(6)

            // What Backspace would give back, beside a changed key.
            Text {
              textFormat: Text.PlainText
              anchors.verticalCenter: parent.verticalCenter
              visible: row.changed && !row.waiting
              text: "default " + entry.action.keys.map(KeyTable.display).join(" ")
              color: Qt.darker(Commons.Color.foreground, 1.6)
              font.family: Style.font.family
              renderType: Text.NativeRendering
              font.pixelSize: Style.font.caption
            }

            // A hand-edited file gave this key to two actions.
            Text {
              textFormat: Text.PlainText
              anchors.verticalCenter: parent.verticalCenter
              visible: row.lost.length > 0 && !row.waiting
              text: row.lost.map(function(t) { return KeyTable.display(t.key) + " is on " + KeyTable.action(t.by).label }).join(", ")
              color: Commons.Color.warning
              font.family: Style.font.family
              renderType: Text.NativeRendering
              font.pixelSize: Style.font.caption
            }

            Text {
              textFormat: Text.PlainText
              anchors.verticalCenter: parent.verticalCenter
              visible: row.waiting
              text: "Press a key…"
              color: Commons.Color.accent
              font.family: Style.font.family
              renderType: Text.NativeRendering
              font.pixelSize: Style.font.bodySmall
            }

            Text {
              textFormat: Text.PlainText
              anchors.verticalCenter: parent.verticalCenter
              visible: !row.waiting && row.own.length === 0 && row.lost.length === 0
              text: "No key"
              color: Commons.Color.warning
              font.family: Style.font.family
              renderType: Text.NativeRendering
              font.pixelSize: Style.font.bodySmall
            }

            Repeater {
              model: row.replacing ? [] : row.own

              Rectangle {
                id: chip
                required property var modelData
                anchors.verticalCenter: parent.verticalCenter
                width: Math.max(height, chipText.implicitWidth + Style.space(12))
                height: Style.space(20)
                radius: Style.cornerRadius
                color: Util.alpha(Commons.Color.foreground, 0.08)

                Text {
                  id: chipText
                  textFormat: Text.PlainText
                  anchors.centerIn: parent
                  text: KeyTable.display(chip.modelData)
                  color: Commons.Color.foreground
                  font.family: Style.font.family
                  renderType: Text.NativeRendering
                  font.pixelSize: Style.font.bodySmall
                }
              }
            }

            // The a key for the mouse. Its place is kept on every row, so the
            // keys do not move about under the pointer.
            Rectangle {
              id: plus
              readonly property bool offered: (entry.onCursor || rowHover.hovered) && !row.waiting && row.own.length < KeyTable.maxKeys
              anchors.verticalCenter: parent.verticalCenter
              width: height
              height: Style.space(20)
              radius: Style.cornerRadius
              opacity: offered ? 1 : 0
              color: plusMouse.containsMouse ? Style.hoverFill : "transparent"

              Text {
                textFormat: Text.PlainText
                anchors.centerIn: parent
                text: "+"
                color: Qt.darker(Commons.Color.foreground, 1.3)
                font.family: Style.font.family
                renderType: Text.NativeRendering
                font.pixelSize: Style.font.bodySmall
              }

              MouseArea {
                id: plusMouse
                anchors.fill: parent
                enabled: plus.offered
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: {
                  root.capturing = false
                  root.current = entry.index
                  root.picked()
                  root.addKey()
                }
              }
            }
          }

          HoverHandler { id: rowHover }
        }
      }

      Component {
        id: resetRow

        Item {
          height: resetButton.height + Style.space(20)

          Button {
            id: resetButton
            anchors.left: parent.left
            anchors.bottom: parent.bottom
            text: "Reset all keys"
            hasCursor: entry.onCursor
            onClicked: {
              root.capturing = false
              root.current = entry.index
              root.picked()
              root.resetAll()
            }
          }
        }
      }
    }
  }

  // What the mail view will show for these keys.
  Rectangle {
    id: preview
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.bottom: parent.bottom
    height: previewColumn.implicitHeight + Style.space(20)
    radius: Style.cornerRadius
    color: Util.alpha(Commons.Color.foreground, 0.04)

    Column {
      id: previewColumn
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      anchors.leftMargin: Style.space(10)
      anchors.rightMargin: Style.space(10)
      spacing: Style.space(4)

      Text {
        textFormat: Text.PlainText
        text: "The mail view's hint line"
        color: Qt.darker(Commons.Color.foreground, 1.6)
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.caption
      }

      Text {
        textFormat: Text.PlainText
        width: parent.width
        wrapMode: Text.WordWrap
        // A line break between two entries, never inside one.
        text: KeyTable.hint(root.keys, root.app.accounts.length).split(" · ").map(function(part) { return part.replace(/ /g, "\u00a0") }).join(" · ")
        color: Commons.Color.foreground
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.caption
      }
    }
  }
}
