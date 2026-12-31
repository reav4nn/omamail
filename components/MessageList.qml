pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "../Format.js" as Fmt

Item {
  id: root

  required property var app
  property alias searchField: search
  property alias view: list

  readonly property color muted: Qt.darker(Commons.Color.foreground, 1.4)
  readonly property color skeleton: Util.alpha(Commons.Color.foreground, 0.09)
  // Density "compact": shorter rows, with the padding above and below the
  // two lines trimmed.
  readonly property bool compact: app.settings.reading.density === "compact"
  readonly property int trim: compact ? Style.space(4) : 0
  readonly property string syncText: app.syncStage === "connecting" ? "Connecting to " + app.serviceName + "…"
    : app.syncStage === "checking" ? "Checking for new mail…"
    : app.syncStage === "searching" ? "Searching…"
    : app.syncNote
  // Skeleton rows wait a moment, so a quick reply never flashes them.
  property bool skeletonDue: false
  readonly property bool showSkeleton: skeletonDue && app.loadingList && !app.loadingMore && list.count === 0

  Timer {
    interval: 120
    running: root.app.loadingList && list.count === 0
    onRunningChanged: if (!running) root.skeletonDue = false
    onTriggered: root.skeletonDue = true
  }

  TextField {
    id: search
    anchors.top: parent.top
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.margins: Style.space(10)
    placeholderText: Fmt.icons.search + "  Search  (/)"
    onAccepted: root.app.search(text)
    Keys.onEscapePressed: {
      if (text.length > 0) {
        text = ""
        root.app.search("")
      }
      root.app.focusList()
    }
    Keys.onDownPressed: root.app.focusList()
  }

  Text {
    textFormat: Text.PlainText
    id: syncLabel
    anchors.baseline: heading.baseline
    anchors.right: parent.right
    anchors.rightMargin: Style.space(12)
    text: root.syncText
    opacity: root.syncText.length > 0 ? 1 : 0
    Behavior on opacity { NumberAnimation { duration: 220 } }
    color: root.app.syncNote.length > 0 && root.app.syncStage === "" && root.app.freshAbove >= 0 ? Commons.Color.accent : root.muted
    font.family: Style.font.family
    renderType: Text.NativeRendering
    font.pixelSize: Style.font.caption
  }

  Text {
    textFormat: Text.PlainText
    id: heading
    anchors.top: search.bottom
    anchors.topMargin: Style.space(8)
    anchors.left: parent.left
    anchors.leftMargin: Style.space(12)
    anchors.right: syncLabel.left
    anchors.rightMargin: Style.space(8)
    elide: Text.ElideRight
    color: root.muted
    font.family: Style.font.family
    renderType: Text.NativeRendering
    font.pixelSize: Style.font.caption
    text: root.app.query.length > 0
      ? "Results for “" + root.app.query + "” · " + root.app.total
      : root.app.folderName + " · " + root.app.total
  }

  // A short accent segment that runs along under the heading while the
  // list is talking to the server.
  Item {
    id: syncBar
    anchors.top: heading.bottom
    anchors.topMargin: Style.space(5)
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.leftMargin: Style.space(12)
    anchors.rightMargin: Style.space(12)
    height: 2
    clip: true
    readonly property bool active: root.app.loadingList && !root.app.loadingMore
    opacity: active ? 1 : 0
    Behavior on opacity { NumberAnimation { duration: 260 } }

    Rectangle {
      id: runner
      width: syncBar.width * 0.28
      height: parent.height
      radius: 1
      color: Commons.Color.accent
      NumberAnimation on x {
        running: syncBar.opacity > 0
        loops: Animation.Infinite
        from: -runner.width
        to: syncBar.width
        duration: 1100
        easing.type: Easing.InOutQuad
      }
    }
  }

  ListView {
    id: list
    anchors.top: syncBar.bottom
    anchors.topMargin: Style.space(4)
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.bottom: parent.bottom
    anchors.leftMargin: Style.space(6)
    anchors.rightMargin: Style.space(6)
    clip: true
    spacing: 1
    model: root.app.messages
    currentIndex: root.app.cursor
    highlightFollowsCurrentItem: false
    boundsBehavior: Flickable.StopAtBounds
    ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

    onCurrentIndexChanged: if (currentIndex >= 0) positionViewAtIndex(currentIndex, ListView.Contain)
    onAtYEndChanged: if (atYEnd && count > 0) root.app.loadMore()

    delegate: RowSurface {
      id: row
      required property int index
      required property int uid
      required property string fromName
      required property string subject
      required property int timestamp
      required property bool seen
      required property bool flagged
      required property bool attachment

      width: ListView.view.width
      height: root.compact ? Style.space(40) : Style.space(52)
      selected: index === root.app.cursor
      marked: root.app.isMarked(uid)
      markedFill: Util.alpha(Commons.Color.accent, 0.14)
      onClicked: root.app.select(index, true)
      onDoubleClicked: if (root.app.folderRole === "drafts") root.app.compose("edit")

      // Mail that came in with the last check lights up, then settles.
      readonly property bool fresh: root.app.freshAbove >= 0 && uid > root.app.freshAbove
      onFreshChanged: if (fresh) freshFade.restart()
      Component.onCompleted: if (fresh) freshFade.restart()

      Rectangle {
        id: freshTint
        anchors.fill: parent
        radius: parent.radius
        color: Util.alpha(Commons.Color.accent, 0.16)
        opacity: 0
        SequentialAnimation {
          id: freshFade
          NumberAnimation { target: freshTint; property: "opacity"; to: 1; duration: 180 }
          PauseAnimation { duration: 900 }
          NumberAnimation { target: freshTint; property: "opacity"; to: 0; duration: 1400; easing.type: Easing.OutCubic }
        }
      }

      Rectangle {
        id: dot
        anchors.left: parent.left
        anchors.leftMargin: Style.space(7)
        anchors.top: parent.top
        anchors.topMargin: Style.space(14) - root.trim
        width: Style.space(6)
        height: width
        radius: width / 2
        color: Commons.Color.accent
        visible: !row.seen
      }

      Text {
        textFormat: Text.PlainText
        id: date
        anchors.right: parent.right
        anchors.rightMargin: Style.space(10)
        anchors.top: parent.top
        anchors.topMargin: Style.space(8) - root.trim
        text: Fmt.shortDate(row.timestamp)
        color: row.seen ? root.muted : Commons.Color.accent
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.caption
      }

      Text {
        textFormat: Text.PlainText
        anchors.left: parent.left
        anchors.leftMargin: Style.space(20)
        anchors.right: date.left
        anchors.rightMargin: Style.space(8)
        anchors.top: parent.top
        anchors.topMargin: Style.space(7) - root.trim
        text: row.fromName.length > 0 ? row.fromName : "(no sender)"
        elide: Text.ElideRight
        color: Commons.Color.foreground
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.body
        font.weight: !row.seen ? root.app.boldWeight : Font.Normal
      }

      Text {
        textFormat: Text.PlainText
        id: marks
        anchors.right: parent.right
        anchors.rightMargin: Style.space(10)
        anchors.bottom: parent.bottom
        anchors.bottomMargin: Style.space(8) - root.trim
        text: (row.attachment ? Fmt.icons.attachment : "") + (row.flagged ? " " + Fmt.icons.flagged : "")
        color: row.flagged ? Commons.Color.accent : root.muted
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.bodySmall
      }

      Text {
        textFormat: Text.PlainText
        anchors.left: parent.left
        anchors.leftMargin: Style.space(20)
        anchors.right: marks.left
        anchors.rightMargin: Style.space(8)
        anchors.bottom: parent.bottom
        anchors.bottomMargin: Style.space(8) - root.trim
        text: row.subject.length > 0 ? row.subject : "(no subject)"
        elide: Text.ElideRight
        color: row.seen ? root.muted : Commons.Color.foreground
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.bodySmall
      }
    }

    // An older page loading: two placeholder rows where it will appear.
    footer: Column {
      width: ListView.view ? ListView.view.width : 0
      height: root.app.loadingMore ? implicitHeight : 0
      visible: root.app.loadingMore
      spacing: 1
      Repeater {
        model: 2
        SkeletonRow { required property int index; width: parent.width; order: index; tone: root.skeleton; compact: root.compact }
      }
    }
  }

  // The empty list while the first page loads: rows at the real pitch,
  // with bars where the sender, date and subject will be.
  Column {
    anchors.top: list.top
    anchors.left: list.left
    anchors.right: list.right
    spacing: 1
    visible: opacity > 0
    opacity: root.showSkeleton ? 1 : 0
    Behavior on opacity { NumberAnimation { duration: 180 } }
    Repeater {
      model: Math.max(1, Math.ceil(list.height / (root.compact ? Style.space(41) : Style.space(53))))
      SkeletonRow { required property int index; width: parent.width; order: index; tone: root.skeleton; compact: root.compact }
    }
  }

  Text {
    textFormat: Text.PlainText
    anchors.centerIn: list
    visible: !root.app.loadingList && list.count === 0 && !root.showSkeleton
    text: root.app.listError.length > 0 ? root.app.listError : (root.app.query.length > 0 ? "No matches" : "No messages")
    color: root.app.listError.length > 0 ? Commons.Color.urgent : root.muted
    width: list.width - Style.space(24)
    horizontalAlignment: Text.AlignHCenter
    wrapMode: Text.WordWrap
    font.family: Style.font.family
    renderType: Text.NativeRendering
    font.pixelSize: Style.font.bodySmall
  }
}
