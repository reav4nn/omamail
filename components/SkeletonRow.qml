import QtQuick
import qs.Commons

// A message row's shape with flat bars in place of its text, used while
// the list loads. Rows breathe one after another, top to bottom.
Item {
  id: root

  property int order: 0
  property color tone: "transparent"
  // Matches the list's density setting.
  property bool compact: false
  readonly property int trim: compact ? Style.space(4) : 0
  // Bar lengths vary a little from row to row, like real senders and subjects.
  readonly property real nameShare: [0.42, 0.3, 0.52, 0.36, 0.46, 0.28][order % 6]
  readonly property real subjectShare: [0.74, 0.62, 0.8, 0.55, 0.68, 0.77][order % 6]

  height: compact ? Style.space(40) : Style.space(52)

  SequentialAnimation on opacity {
    loops: Animation.Infinite
    running: root.visible
    PauseAnimation { duration: (root.order % 8) * 70 }
    NumberAnimation { from: 1; to: 0.45; duration: 650; easing.type: Easing.InOutSine }
    NumberAnimation { from: 0.45; to: 1; duration: 650; easing.type: Easing.InOutSine }
    PauseAnimation { duration: Math.max(0, 7 - root.order % 8) * 70 }
  }

  Rectangle {
    x: Style.space(20)
    y: Style.space(10) - root.trim
    width: (root.width - Style.space(90)) * root.nameShare
    height: Style.space(11)
    radius: height / 2
    color: root.tone
  }

  Rectangle {
    anchors.right: parent.right
    anchors.rightMargin: Style.space(10)
    y: Style.space(11) - root.trim
    width: Style.space(34)
    height: Style.space(9)
    radius: height / 2
    color: root.tone
  }

  Rectangle {
    x: Style.space(20)
    anchors.bottom: parent.bottom
    anchors.bottomMargin: Style.space(11) - root.trim
    width: (root.width - Style.space(60)) * root.subjectShare
    height: Style.space(9)
    radius: height / 2
    color: root.tone
  }
}
