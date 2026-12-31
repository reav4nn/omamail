pragma ComponentBehavior: Bound

import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "../Format.js" as Fmt
import "../Keys.js" as KeyTable

// Who made Omamail, where it lives, and which build is running.
// Built like the shell's ConfirmDialog: a card over a scrim.
Item {
  id: root

  required property var app
  property bool opened: false

  readonly property string repo: "https://github.com/reav4nn/omamail"
  readonly property var rows: [
    { label: "Version", value: root.app.version.length > 0 ? root.app.version : "unknown" },
    { label: "Author", value: "Ravan Hajizada" },
    { label: "Source", value: "github.com/reav4nn/omamail", link: root.repo },
    { label: "Issues", value: "Report a bug or ask for a feature", link: root.repo + "/issues" },
    { label: "Plugin", value: root.app.pluginId },
    { label: "License", value: "MIT" },
    { label: "Account", value: root.app.email },
    { label: "Marking", value: KeyTable.markingHint(root.app.settings.keys) },
    { label: "Settings", value: ", opens settings, where every key can be changed" }
  ]

  signal closed()

  visible: opened

  Rectangle {
    anchors.fill: parent
    color: Util.alpha(Commons.Color.background, 0.7)

    MouseArea { anchors.fill: parent; onClicked: root.closed() }

    BorderSurface {
      id: card
      width: Math.min(parent.width - Style.space(32), Style.space(440))
      height: card.contentTopInset + card.contentBottomInset + content.implicitHeight
      anchors.centerIn: parent
      color: Commons.Color.background
      borderSpec: Border.flat(Commons.Color.accent, Style.normalBorderWidth)
      padding: Style.space(20)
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
        spacing: Style.space(14)

        Row {
          id: titleRow
          width: parent.width
          spacing: Style.space(14)

          Image {
            id: logo
            width: Style.space(48)
            height: width
            source: Qt.resolvedUrl("../share/omamail.svg")
            sourceSize: Qt.size(width * 2, height * 2)
            smooth: false
          }

          Column {
            anchors.verticalCenter: parent.verticalCenter
            width: titleRow.width - logo.width - titleRow.spacing
            spacing: Style.space(2)

            Text {
              textFormat: Text.PlainText
              text: "Omamail"
              color: Commons.Color.foreground
              font.family: Style.font.family
              renderType: Text.NativeRendering
              font.pixelSize: Style.font.display
              font.weight: root.app.boldWeight
            }

            Text {
              textFormat: Text.PlainText
              width: parent.width
              wrapMode: Text.WordWrap
              text: "A light, keyboard-driven mail client for the Omarchy shell."
              color: Qt.darker(Commons.Color.foreground, 1.4)
              font.family: Style.font.family
              renderType: Text.NativeRendering
              font.pixelSize: Style.font.caption
            }
          }
        }

        Column {
          width: parent.width
          spacing: Style.space(6)

          Repeater {
            model: root.rows

            Row {
              id: row
              required property var modelData
              width: parent.width
              spacing: Style.space(12)
              visible: modelData.value.length > 0

              Text {
                textFormat: Text.PlainText
                width: Style.space(70)
                text: row.modelData.label
                color: Qt.darker(Commons.Color.foreground, 1.6)
                font.family: Style.font.family
                renderType: Text.NativeRendering
                font.pixelSize: Style.font.bodySmall
              }

              Text {
                textFormat: Text.PlainText
                width: parent.width - Style.space(82)
                text: row.modelData.value
                wrapMode: Text.Wrap
                color: row.modelData.link ? Commons.Color.accent : Commons.Color.foreground
                font.family: Style.font.family
                renderType: Text.NativeRendering
                font.pixelSize: Style.font.bodySmall
                font.underline: link.containsMouse

                MouseArea {
                  id: link
                  anchors.fill: parent
                  enabled: !!row.modelData.link
                  hoverEnabled: true
                  cursorShape: Qt.PointingHandCursor
                  onClicked: Qt.openUrlExternally(row.modelData.link)
                  onContainsMouseChanged: root.app.hoveredLink = containsMouse ? row.modelData.link : ""
                }
              }
            }
          }
        }

        Text {
          textFormat: Text.PlainText
          width: parent.width
          text: root.app.updates.message
          visible: text.length > 0
          wrapMode: Text.WordWrap
          color: root.app.updates.available ? Commons.Color.accent : Commons.Color.foreground
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.bodySmall
        }

        Item {
          width: parent.width
          height: closeButton.height

          UpdateButton {
            updates: root.app.updates
            width: Math.min(implicitWidth, parent.width - closeButton.width - Style.space(10))
            tooltipText: text + " (u)"
          }

          Button {
            id: closeButton
            anchors.right: parent.right
            bordered: true
            iconText: Fmt.icons.close
            text: "Close"
            tooltipText: "Esc"
            onClicked: root.closed()
          }
        }
      }
    }
  }
}
