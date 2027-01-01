pragma ComponentBehavior: Bound

import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "../Keys.js" as KeyTable
import "settings"

// The settings screen: the areas on the left, the chosen one on the right,
// each with its name as the title. Controls save themselves (app.saveSetting
// flashes "Saved" in the status bar below).
//
// An area is an Item with `required property var app`, `property bool
// hasCursor` (the keyboard is on the area, not on this list), `property int
// current`, `readonly property int count`, `readonly property string hint`,
// `function move(step)`, `function activate()`, `function cancel()` (true
// when it used the Esc: a capture or an edit ended), `function take(event)`
// (true when it used the key; asked before the screen's own keys while the
// area has the cursor) and `signal picked()` (a click inside it).
Item {
  id: root

  required property var app

  readonly property var areas: [
    { title: "Keyboard", about: "The keys of the mail view. Enter on a row, then press the new key; a adds one more. Backspace gives an action its default key back. Letters of Cyrillic, Greek and other scripts count by their place, so no layout switch is needed." },
    { title: "Reading", about: "How mail reads: the typeface, size and spacing of the text, and the height of the list's rows." },
    { title: "Behaviour", about: "What moving through the list does, when mail counts as read, and remote images." },
    { title: "Notifications", about: "Which accounts tell you about new mail, the hours they keep quiet, and verification codes." },
    { title: "Writing", about: "A signature for each account, added under \"-- \" above any quoted text when you write, reply or forward." },
    { title: "Other", about: "Downloads, staying connected after the window closes, the update check and the bar's count." }
  ]
  property int areaIndex: 0
  // Whether j/k and Enter go to the chosen area or to the list of areas.
  property bool inArea: false
  readonly property string hint: inArea && areaLoader.item ? areaLoader.item.hint
    : areaLoader.item ? "j/k area · l or Tab open · Esc back to mail"
    : "j/k area · Esc back to mail"

  // Every key the panel sees while the screen is shown; false leaves it.
  function route(event) {
    var area = areaLoader.item
    if (event.key === Qt.Key_Escape) {
      if (!(inArea && area && area.cancel())) app.backToMailbox()
      return true
    }
    if (inArea && area && area.take(event)) return true
    if (event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier)) return false
    var name = KeyTable.pressed({}, event)
    switch (event.key) {
    case Qt.Key_Down: name = "j"; break
    case Qt.Key_Up: name = "k"; break
    case Qt.Key_Right: name = "l"; break
    case Qt.Key_Left:
    case Qt.Key_Backtab: name = "h"; break
    case Qt.Key_Tab: name = (event.modifiers & Qt.ShiftModifier) ? "h" : "l"; break
    case Qt.Key_Return:
    case Qt.Key_Enter:
    case Qt.Key_Space: name = "Enter"; break
    }
    switch (name) {
    case "j": stepCursor(1); return true
    case "k": stepCursor(-1); return true
    case "l": enterArea(); return true
    case "h": inArea = false; return true
    case "Enter":
      if (event.isAutoRepeat) return true
      if (inArea && area) area.activate()
      else enterArea()
      return true
    }
    return false
  }

  function stepCursor(step) {
    if (inArea) {
      if (areaLoader.item) areaLoader.item.move(step)
      return
    }
    chooseArea(Math.max(0, Math.min(areas.length - 1, areaIndex + step)))
  }

  function chooseArea(index) {
    if (index < 0 || index >= areas.length) return
    areaIndex = index
    inArea = false
  }

  function enterArea() {
    var area = areaLoader.item
    if (area && area.count > 0) inArea = true
  }

  // ---- the areas -----------------------------------------------------------
  Rectangle {
    id: side
    anchors.top: parent.top
    anchors.bottom: parent.bottom
    anchors.left: parent.left
    width: Style.space(190)
    color: Util.alpha(Commons.Color.foreground, 0.03)

    Text {
      id: heading
      textFormat: Text.PlainText
      anchors.top: parent.top
      anchors.left: parent.left
      anchors.margins: Style.space(12)
      text: "Settings"
      color: Commons.Color.foreground
      font.family: Style.font.family
      renderType: Text.NativeRendering
      font.pixelSize: Style.font.heading
      font.weight: root.app.boldWeight
    }

    Column {
      anchors.top: heading.bottom
      anchors.topMargin: Style.space(14)
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.leftMargin: Style.space(6)
      anchors.rightMargin: Style.space(6)
      spacing: 1

      Repeater {
        model: root.areas

        RowSurface {
          id: areaRow
          required property var modelData
          required property int index
          readonly property bool chosen: index === root.areaIndex
          width: parent.width
          height: Style.space(28)
          // The chosen area is lit while the list has the keyboard and one
          // tone lower once the keyboard is inside the area.
          selected: chosen && !root.inArea
          hasCursor: chosen && root.inArea
          onClicked: root.chooseArea(index)

          Text {
            textFormat: Text.PlainText
            anchors.left: parent.left
            anchors.leftMargin: Style.space(10)
            anchors.right: parent.right
            anchors.rightMargin: Style.space(8)
            anchors.verticalCenter: parent.verticalCenter
            text: areaRow.modelData.title
            elide: Text.ElideRight
            color: Commons.Color.foreground
            font.family: Style.font.family
            renderType: Text.NativeRendering
            font.pixelSize: Style.font.body
            font.weight: areaRow.chosen ? root.app.boldWeight : Font.Normal
          }
        }
      }
    }

    Button {
      anchors.left: parent.left
      anchors.bottom: parent.bottom
      anchors.margins: Style.space(8)
      text: "Back to mail"
      tooltipText: "Esc"
      onClicked: root.app.backToMailbox()
    }
  }

  // ---- the chosen area -----------------------------------------------------
  Item {
    id: page
    anchors.top: parent.top
    anchors.bottom: parent.bottom
    anchors.left: side.right
    anchors.right: parent.right

    Column {
      id: title
      anchors.top: parent.top
      anchors.left: parent.left
      anchors.topMargin: Style.space(20)
      anchors.leftMargin: Style.space(28)
      width: Math.min(page.width - Style.space(56), Style.space(560))
      spacing: Style.space(6)

      Text {
        textFormat: Text.PlainText
        text: root.areas[root.areaIndex].title
        color: Commons.Color.foreground
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.display
        font.weight: root.app.boldWeight
      }

      Text {
        textFormat: Text.PlainText
        width: parent.width
        visible: text.length > 0
        wrapMode: Text.WordWrap
        text: root.areas[root.areaIndex].about
        color: Qt.darker(Commons.Color.foreground, 1.4)
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.bodySmall
      }
    }

    Loader {
      id: areaLoader
      anchors.top: title.bottom
      anchors.topMargin: Style.space(16)
      anchors.bottom: parent.bottom
      anchors.bottomMargin: Style.space(12)
      anchors.left: title.left
      // Reaches past the title's right edge by the rows' inner padding, so
      // the keys line up with the end of the description.
      width: title.width + Style.space(10)
      sourceComponent: [keyboardArea, readingArea, behaviourArea, notificationsArea, writingArea, otherArea][root.areaIndex] || null
    }
  }

  Component {
    id: keyboardArea
    KeyboardArea {
      app: root.app
      hasCursor: root.inArea
      onPicked: root.inArea = true
    }
  }

  Component {
    id: readingArea
    ReadingArea {
      app: root.app
      hasCursor: root.inArea
      onPicked: root.inArea = true
    }
  }

  Component {
    id: behaviourArea
    BehaviourArea {
      app: root.app
      hasCursor: root.inArea
      onPicked: root.inArea = true
    }
  }

  Component {
    id: notificationsArea
    NotificationsArea {
      app: root.app
      hasCursor: root.inArea
      onPicked: root.inArea = true
    }
  }

  Component {
    id: writingArea
    WritingArea {
      app: root.app
      hasCursor: root.inArea
      onPicked: root.inArea = true
    }
  }

  Component {
    id: otherArea
    OtherArea {
      app: root.app
      hasCursor: root.inArea
      onPicked: root.inArea = true
    }
  }
}
