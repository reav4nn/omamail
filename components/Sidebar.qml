pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "../Format.js" as Fmt
import "../Keys.js" as KeyTable

Item {
  id: root

  required property var app

  // "Refresh (R)": the key in brackets follows the settings.
  function tip(label, id) {
    var key = KeyTable.shortcut(app.settings.keys, id)
    return key ? label + " (" + key + ")" : label
  }

  property var unread: ({})

  // The account on screen has its own fresh count; the others have the last
  // one of the watch service, like the bar.
  function unreadOf(account) {
    if (account.id !== app.accountId) return unread[account.email.toLowerCase()] || 0
    var inbox = app.folders.find(function(f) { return f.role === "inbox" })
    return inbox ? inbox.unread : 0
  }

  FileView {
    path: (Quickshell.env("XDG_STATE_HOME") || Quickshell.env("HOME") + "/.local/state") + "/omamail/unread.json"
    watchChanges: true
    printErrors: false
    onFileChanged: reload()
    onLoaded: root.unread = Fmt.unreadByAddress(text())
    onLoadFailed: root.unread = ({})
  }

  Column {
    id: header
    anchors.top: parent.top
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.margins: Style.space(12)
    spacing: Style.space(2)

    Text {
      textFormat: Text.PlainText
      text: "Omamail"
      color: Commons.Color.foreground
      font.family: Style.font.family
      renderType: Text.NativeRendering
      font.pixelSize: Style.font.heading
      font.weight: root.app.boldWeight
    }

    Button {
      width: parent.width
      visible: root.app.accounts.length < 2
      leftAlign: true
      text: root.app.email
      tooltipText: "Manage accounts: " + root.app.email
      onClicked: root.app.manageAccounts()
    }

    Item { width: 1; height: Style.space(4); visible: accountList.visible }

    // One line for each account, with the digit that opens it.
    ListView {
      id: accountList
      readonly property string shownId: root.app.switchingTo || root.app.accountId
      x: -Style.space(6)
      width: parent.width + Style.space(12)
      height: Math.min(contentHeight, Style.space(28) * 5.5)
      visible: root.app.accounts.length > 1
      clip: true
      spacing: 1
      model: visible ? root.app.accounts : []
      currentIndex: root.app.accounts.findIndex(function(a) { return a.id === accountList.shownId })
      highlightFollowsCurrentItem: false
      onCurrentIndexChanged: if (currentIndex >= 0) positionViewAtIndex(currentIndex, ListView.Contain)
      boundsBehavior: Flickable.StopAtBounds
      ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

      delegate: RowSurface {
        id: accountRow
        required property var modelData
        required property int index
        readonly property int unread: root.unreadOf(modelData)
        width: ListView.view.width
        height: Style.space(28)
        selected: modelData.id === accountList.shownId
        onClicked: root.app.openAccount(modelData.id)

        Text {
          id: digit
          textFormat: Text.PlainText
          anchors.left: parent.left
          anchors.leftMargin: Style.space(8)
          anchors.verticalCenter: parent.verticalCenter
          width: Style.space(18)
          text: accountRow.index < 9 ? accountRow.index + 1 : ""
          color: accountRow.selected ? Commons.Color.accent : Qt.darker(Commons.Color.foreground, 1.6)
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.caption
        }

        Text {
          textFormat: Text.PlainText
          anchors.left: digit.right
          anchors.leftMargin: Style.space(6)
          anchors.right: accountCount.left
          anchors.rightMargin: Style.space(6)
          anchors.verticalCenter: parent.verticalCenter
          text: accountRow.modelData.email
          elide: Text.ElideMiddle
          color: Commons.Color.foreground
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.body
          font.weight: accountRow.selected ? root.app.boldWeight : Font.Normal
        }

        Text {
          id: accountCount
          textFormat: Text.PlainText
          anchors.right: parent.right
          anchors.rightMargin: Style.space(8)
          anchors.verticalCenter: parent.verticalCenter
          text: accountRow.unread > 0 ? accountRow.unread : ""
          color: Commons.Color.accent
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.caption
          font.weight: root.app.boldWeight
        }
      }
    }

    Item { width: 1; height: Style.space(10) }

    Button {
      width: parent.width
      bordered: true
      leftAlign: true
      iconText: Fmt.icons.compose
      text: "Compose"
      tooltipText: KeyTable.shortcut(root.app.settings.keys, "compose")
      onClicked: root.app.compose("new")
    }
  }

  ListView {
    id: list
    anchors.top: header.bottom
    anchors.topMargin: Style.space(12)
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.bottom: footer.top
    anchors.leftMargin: Style.space(6)
    anchors.rightMargin: Style.space(6)
    clip: true
    spacing: 1
    model: root.app.folders
    boundsBehavior: Flickable.StopAtBounds
    ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

    delegate: RowSurface {
      id: row
      required property var modelData
      required property int index
      width: ListView.view.width
      height: Style.space(28)
      selected: modelData.path === root.app.folder
      onClicked: root.app.selectFolder(modelData.path)

      Text {
        textFormat: Text.PlainText
        id: glyph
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
        anchors.right: count.left
        anchors.rightMargin: Style.space(6)
        anchors.verticalCenter: parent.verticalCenter
        text: row.modelData.name
        elide: Text.ElideRight
        color: Commons.Color.foreground
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.body
        font.weight: row.selected ? root.app.boldWeight : Font.Normal
      }

      Text {
        textFormat: Text.PlainText
        id: count
        anchors.right: parent.right
        anchors.rightMargin: Style.space(8)
        anchors.verticalCenter: parent.verticalCenter
        visible: row.modelData.unread > 0
        text: row.modelData.unread
        color: Commons.Color.accent
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.caption
        font.weight: root.app.boldWeight
      }
    }
  }

  Row {
    id: footer
    anchors.left: parent.left
    anchors.bottom: parent.bottom
    anchors.margins: Style.space(8)
    spacing: Style.space(4)

    Button {
      iconText: Fmt.icons.refresh
      tooltipText: root.tip("Refresh", "refresh")
      onClicked: root.app.refreshAll()
    }

    Button {
      iconText: Fmt.icons.settings
      tooltipText: "Settings (,)"
      onClicked: root.app.openSettings()
    }

    Button {
      iconText: Fmt.icons.logout
      tooltipText: "Manage accounts"
      onClicked: root.app.manageAccounts()
    }

    Button {
      iconText: Fmt.icons.about
      tooltipText: root.tip("About", "about")
      onClicked: root.app.showAbout()
    }
  }
}
