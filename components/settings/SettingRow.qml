pragma ComponentBehavior: Bound

import QtQuick
import qs.Commons
import qs.Commons as Commons
import ".."

// One row of a settings area: a title and a line about it on the left, the
// control on the right (or under the title, when `wide`). AreaPage finds
// the rows by `cursorStop` and walks them with j/k; Enter or Space on a row
// emits `activated()`.
RowSurface {
  id: row

  readonly property bool cursorStop: true
  // Set by the area (AreaPage.refresh).
  property Item area: null
  readonly property int stopIndex: area ? area.stops.indexOf(row) : -1
  readonly property bool onCursor: area !== null && area.hasCursor && area.current === stopIndex

  property string title: ""
  property string description: ""
  property color descriptionColor: Qt.darker(Commons.Color.foreground, 1.4)
  // What Enter does on this row, for the status bar.
  property string enterHint: "Enter change"
  // The status bar while the row holds the keyboard (a field or list open).
  property string editHint: "Esc done"
  // A click anywhere on the row also runs activated() (switches).
  property bool clickActivates: false
  property bool wide: false
  default property alias control: slot.data

  signal activated()
  // The area wants the keyboard back: close the list, leave the field.
  signal releaseRequested()

  // Moves the area's cursor here and the keyboard into the area; a field
  // being edited in another row is left (and saved).
  function pick() {
    if (!area) return
    if (area.editingRow && area.editingRow !== row) area.endEdit()
    area.current = stopIndex
    area.picked()
  }

  // The row's field or list took the keyboard (true) or gave it back.
  function hold(on) {
    if (!area) return
    if (on) {
      area.editingRow = row
      pick()
    } else if (area.editingRow === row) {
      area.editingRow = null
    }
  }

  width: parent ? parent.width : 0
  height: Math.max(Style.space(36), (wide ? label.height + Style.space(8) + slot.height
    : Math.max(label.height, slot.height)) + Style.space(14))
  // A wide row holds a field of its own fill: one tone step is enough.
  selected: onCursor && !wide
  hasCursor: onCursor && wide
  onClicked: {
    pick()
    if (clickActivates) activated()
  }

  Column {
    id: label
    anchors.left: parent.left
    anchors.leftMargin: Style.space(10)
    anchors.right: row.wide ? parent.right : slot.left
    anchors.rightMargin: row.wide ? Style.space(10) : Style.space(16)
    y: row.wide ? Style.space(7) : Math.round((row.height - height) / 2)
    spacing: Style.space(2)

    Text {
      textFormat: Text.PlainText
      width: parent.width
      text: row.title
      elide: Text.ElideRight
      color: Commons.Color.foreground
      font.family: Style.font.family
      renderType: Text.NativeRendering
      font.pixelSize: Style.font.body
    }

    Text {
      textFormat: Text.PlainText
      width: parent.width
      visible: text.length > 0
      text: row.description
      wrapMode: Text.WordWrap
      color: row.descriptionColor
      font.family: Style.font.family
      renderType: Text.NativeRendering
      font.pixelSize: Style.font.caption
    }
  }

  Item {
    id: slot
    x: row.wide ? Style.space(10) : row.width - width - Style.space(8)
    y: row.wide ? label.y + label.height + Style.space(8) : Math.round((row.height - height) / 2)
    width: row.wide ? row.width - Style.space(20) : childrenRect.width
    height: childrenRect.height
  }
}
