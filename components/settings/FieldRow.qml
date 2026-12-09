pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui

// A setting typed as text. Enter on the row (or a click) puts the keyboard
// in the field. A one-line field saves on Enter, which also ends the edit
// when the save worked; any field saves when the edit ends (Esc, a click
// elsewhere, leaving the screen). A failed save there puts the stored text
// back; the reason is in the status bar. `idleSave` (ms) also saves after
// that long without typing.
SettingRow {
  id: row

  // The stored text, shown while the field is not being edited.
  property string saved: ""
  property string placeholder: ""
  property bool multiLine: false
  property int fieldWidth: Style.space(220)
  property int maximumLength: 32767
  property int idleSave: 0
  // save(text, done): stores the text, then calls done(ok).
  property var save: function(text, done) { done(false) }
  readonly property Item editor: field.item
  // What the field holds; outlives the field when the row goes away.
  property string typed: ""
  property bool ready: false
  // The text the last save refused: leaving the field does not send it
  // again (Enter does, and says why once more).
  property string refused: ""

  clickActivates: true
  enterHint: "Enter edit"
  editHint: multiLine ? "Saved as you type · Esc done" : "Enter save · Esc done"
  onActivated: {
    if (!editor) return
    editor.forceActiveFocus()
    if (multiLine) editor.cursorPosition = editor.length
    else editor.selectAll()
  }
  onReleaseRequested: if (area) area.takeFocusBack()
  onSavedChanged: if (editor && !editor.activeFocus) editor.text = saved
  Component.onDestruction: if (ready && typed !== saved && typed !== refused) save(typed, function() {})

  function isTab(event) {
    return event.key === Qt.Key_Tab || event.key === Qt.Key_Backtab
  }

  // `ending`: the edit is over (Enter or leaving), so the field shows what
  // was stored, or the old text again if storing failed.
  function commit(ending, after) {
    idle.stop()
    var text = typed
    var leaving = ending && !(editor && editor.activeFocus)
    if (text === saved || (text === refused && leaving)) {
      if (leaving && row.editor) row.editor.text = row.saved
      if (after) after(text === saved)
      return
    }
    save(text, function(ok) {
      row.refused = ok ? "" : text
      if (ending && row.editor && (ok || !row.editor.activeFocus)) row.editor.text = row.saved
      if (after) after(ok)
    })
  }

  Timer {
    id: idle
    interval: Math.max(1, row.idleSave)
    onTriggered: row.commit(false)
  }

  Connections {
    target: row.editor
    function onActiveFocusChanged() {
      if (row.editor.activeFocus) {
        row.hold(true)
      } else {
        row.hold(false)
        row.commit(true)
      }
    }
    function onTextChanged() {
      row.typed = row.editor.text
      if (row.idleSave > 0 && row.editor.activeFocus) idle.restart()
    }
  }

  Loader {
    id: field
    width: row.wide ? parent.width : row.fieldWidth
    sourceComponent: row.multiLine ? boxEditor : lineEditor
    onLoaded: {
      item.text = row.saved
      row.typed = row.saved
      row.ready = true
    }
  }

  Component {
    id: lineEditor

    TextField {
      placeholderText: row.placeholder
      maximumLength: row.maximumLength
      selectByMouse: true
      // Enter is taken here, so it does not also reach the screen and open
      // the field again; Tab would hand the keyboard to whatever field
      // comes next in the window.
      Keys.onPressed: function(event) {
        if (row.isTab(event)) {
          event.accepted = true
        } else if (event.key === Qt.Key_Return || event.key === Qt.Key_Enter) {
          event.accepted = true
          row.commit(true, function(ok) { if (ok && row.area) row.area.takeFocusBack() })
        }
      }
    }
  }

  Component {
    id: boxEditor

    TextArea {
      id: box
      wrapMode: TextArea.Wrap
      textFormat: TextEdit.PlainText
      selectByMouse: true
      color: Commons.Color.foreground
      selectionColor: Style.selectionFill
      selectedTextColor: Commons.Color.foreground
      placeholderText: row.placeholder
      placeholderTextColor: Qt.darker(Commons.Color.foreground, 1.6)
      font.family: Style.font.family
      font.pixelSize: Style.font.body
      padding: Style.space(8)
      // Four lines at least; longer text makes it taller.
      height: Math.max(implicitHeight, font.pixelSize * 1.45 * 4 + topPadding + bottomPadding)
      onLengthChanged: if (length > row.maximumLength) remove(row.maximumLength, length)
      // No tab characters (the stored text drops them) and no jump to the
      // next field.
      Keys.onPressed: function(event) { if (row.isTab(event)) event.accepted = true }
      background: BorderSurface {
        color: Style.controlFill(box.activeFocus, box.hovered, Commons.Color.foreground, Commons.Color.accent)
        borderSpec: Border.controlSpec(box.activeFocus ? "focus" : (box.hovered ? "hover-cursor" : "normal"), Commons.Color.foreground, Commons.Color.accent)
        radius: Style.cornerRadius
      }
    }
  }
}
