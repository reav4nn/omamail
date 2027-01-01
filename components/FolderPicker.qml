pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "../Format.js" as Fmt

// Choosing a folder by typing a few letters of its name, to move mail there
// or to open it; the other accounts can be opened here too. A card over a scrim, like the About card.
Item {
  id: root

  required property var app
  property bool opened: false
  readonly property bool moving: root.app.pickerMode === "move"
  readonly property var choices: root.opened ? root.app.pickerFolders(field.text) : []
  property int activeIndex: 0
  // The folder chosen with the arrow keys, if any: `choices` is made anew
  // whenever an unread count changes.
  property string activePath: ""
  readonly property color muted: Qt.darker(Commons.Color.foreground, 1.6)

  function step(by) {
    if (choices.length === 0) return
    activeIndex = (activeIndex + by + choices.length) % choices.length
    activePath = choices[activeIndex].path
  }

  function typed() {
    activePath = ""
  }

  function showActive() {
    list.positionViewAtIndex(activeIndex, ListView.Contain)
  }

  function keepActive() {
    var at = 0
    for (var i = 0; i < choices.length; i++) if (choices[i].path === activePath) at = i
    activeIndex = at
  }

  function handleKey(event) {
    switch (event.key) {
    case Qt.Key_Down:
    case Qt.Key_Tab: step(1); break
    case Qt.Key_Up:
    case Qt.Key_Backtab: step(-1); break
    case Qt.Key_Return:
    case Qt.Key_Enter:
      if (choices.length > 0) root.app.pickFolder(choices[activeIndex])
      break
    case Qt.Key_Escape: root.app.closePicker(); break
    default: return false
    }
    return true
  }

  visible: opened
  onOpenedChanged: {
    if (!opened) return
    field.text = ""
    typed()
    keepActive()
    field.forceActiveFocus()
  }
  // The list goes back to its top with the new rows.
  onChoicesChanged: { keepActive(); Qt.callLater(showActive) }

  Rectangle {
    anchors.fill: parent
    color: Util.alpha(Commons.Color.background, 0.7)

    MouseArea { anchors.fill: parent; onClicked: root.app.closePicker() }

    BorderSurface {
      id: card
      width: Math.min(parent.width - Style.space(32), Style.space(380))
      height: card.contentTopInset + card.contentBottomInset + content.implicitHeight
      anchors.horizontalCenter: parent.horizontalCenter
      // From the top, so it does not jump about as the list gets shorter.
      y: Math.max(Style.space(16), parent.height * 0.18)
      color: Commons.Color.background
      borderSpec: Border.flat(Commons.Color.accent, Style.normalBorderWidth)
      padding: Style.space(12)
      radius: Style.cornerRadius

      MouseArea { anchors.fill: parent; onClicked: {} }

      Column {
        id: content
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.topMargin: card.contentTopInset
        anchors.leftMargin: card.contentLeftInset
        anchors.rightMargin: card.contentRightInset
        spacing: Style.space(8)

        TextField {
          id: field
          width: parent.width
          placeholderText: root.moving
            ? "Move " + (root.app.marked.length > 0 ? root.app.messageCount(root.app.marked.length) + " " : "") + "to…"
            : "Go to…"
          onTextEdited: { root.typed(); root.keepActive() }
          Keys.onPressed: function(event) { if (root.handleKey(event)) event.accepted = true }
        }

        ListView {
          id: list
          width: parent.width
          height: Math.min(8, count) * Style.space(29)
          visible: count > 0
          clip: true
          spacing: 1
          model: root.choices
          currentIndex: root.activeIndex
          highlightFollowsCurrentItem: false
          boundsBehavior: Flickable.StopAtBounds
          ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
          onCurrentIndexChanged: if (currentIndex >= 0) positionViewAtIndex(currentIndex, ListView.Contain)

          delegate: RowSurface {
            id: row
            required property var modelData
            required property int index
            width: ListView.view.width
            height: Style.space(28)
            selected: index === root.activeIndex
            onClicked: root.app.pickFolder(modelData)

            Text {
              id: glyph
              textFormat: Text.PlainText
              anchors.left: parent.left
              anchors.leftMargin: Style.space(8)
              anchors.verticalCenter: parent.verticalCenter
              width: Style.space(18)
              text: Fmt.folderIcon(row.modelData.role)
              color: row.selected ? Commons.Color.accent : Qt.darker(Commons.Color.foreground, 1.2)
              font.family: Style.font.family
              renderType: Text.NativeRendering
              font.pixelSize: Style.font.icon
            }

            Text {
              textFormat: Text.PlainText
              anchors.left: glyph.right
              anchors.leftMargin: Style.space(6)
              anchors.right: parent.right
              anchors.rightMargin: Style.space(8)
              anchors.verticalCenter: parent.verticalCenter
              text: row.modelData.name
              elide: Text.ElideMiddle
              color: Commons.Color.foreground
              font.family: Style.font.family
              renderType: Text.NativeRendering
              font.pixelSize: Style.font.body
            }
          }
        }

        Text {
          textFormat: Text.PlainText
          width: parent.width
          text: root.choices.length > 0 ? (root.moving ? "Enter moves · Esc closes" : "Enter opens · Esc closes")
            : root.moving && field.text.length === 0 ? "No folders to move to yet. They are made on your mail service's site."
            : !root.moving && root.app.accounts.length > 1 ? "No folder or account with that name"
            : "No folder with that name"
          color: root.muted
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.caption
        }
      }
    }
  }
}
