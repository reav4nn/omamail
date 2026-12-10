pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import qs.Commons

// What every area but Keyboard is built on: a scrolling column of section
// headers, SettingRows and previews. The rows are the cursor's stops, in
// the order they show; this implements Settings.qml's area interface over
// them. While a row holds the keyboard (a text field or the font list),
// every key that reaches the screen is the row's: j/k, h and Tab do not
// move, and Esc ends the edit first.
Item {
  id: root

  required property var app
  property bool hasCursor: false
  property int current: 0
  // The SettingRows, top to bottom.
  property var stops: []
  readonly property int count: stops.length
  // The row whose field or list has the keyboard; null for none.
  property Item editingRow: null
  readonly property Item currentRow: current >= 0 && current < stops.length ? stops[current] : null
  readonly property string hint: editingRow ? editingRow.editHint
    : currentRow ? "j/k move · " + currentRow.enterHint + " · h areas · Esc back to mail"
    : "h areas · Esc back to mail"
  default property alias content: column.data

  signal picked()

  onHasCursorChanged: if (!hasCursor) endEdit()
  onCurrentChanged: reveal()
  onCountChanged: if (current >= count) current = Math.max(0, count - 1)
  Component.onCompleted: refresh()

  function move(step) {
    if (editingRow) return
    current = Math.max(0, Math.min(count - 1, current + step))
  }

  function activate() {
    if (!editingRow && currentRow) currentRow.activated()
  }

  function cancel() {
    if (!editingRow) return false
    endEdit()
    return true
  }

  // A field took the typing already; what it leaves (Enter, Tab, arrows at
  // its ends, Esc is cancel's) must not reach the screen's own keys.
  function take(event) {
    return editingRow !== null
  }

  function endEdit() {
    if (editingRow) editingRow.releaseRequested()
  }

  // The keyboard back on the screen, out of any field here.
  function takeFocusBack() {
    root.forceActiveFocus()
  }

  function refresh() {
    var rows = []
    for (var i = 0; i < column.children.length; i++) {
      var child = column.children[i]
      if (child.cursorStop !== true) continue
      child.area = root
      rows.push(child)
    }
    stops = rows
  }

  // Scrolls the cursor's row into view.
  function reveal() {
    var row = currentRow
    if (!row) return
    var top = row.y - Style.space(8)
    var bottom = row.y + row.height + Style.space(8)
    if (top < flick.contentY) flick.contentY = Math.max(0, top)
    else if (bottom > flick.contentY + flick.height)
      flick.contentY = Math.min(Math.max(0, column.height - flick.height), bottom - flick.height)
  }

  Flickable {
    id: flick
    anchors.fill: parent
    contentWidth: width
    contentHeight: column.height
    clip: true
    boundsBehavior: Flickable.StopAtBounds
    ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

    // A click on no row ends an edit, as one on another row does.
    MouseArea {
      width: flick.width
      height: Math.max(column.height, flick.height)
      onClicked: root.endEdit()
    }

    Column {
      id: column
      width: flick.width
      spacing: 1
      onChildrenChanged: root.refresh()
    }
  }
}
