pragma ComponentBehavior: Bound

import QtQuick
import qs.Commons
import qs.Ui

// One of a few choices, shown side by side. Enter or Space takes the next
// one, wrapping round; a click takes the one clicked.
SettingRow {
  id: row

  // [{value, label}], values as strings.
  property var options: []
  property string value: ""

  signal chosen(string value)

  enterHint: "Enter next choice"

  function choose(next) {
    if (next !== value) chosen(next)
  }

  onActivated: {
    if (options.length === 0) return
    var at = -1
    for (var i = 0; i < options.length; i++) if (String(options[i].value) === value) at = i
    choose(String(options[(at + 1) % options.length].value))
  }

  ButtonGroup {
    options: row.options
    value: row.value
    focusable: false
    spacing: Style.space(4)
    fontSize: Style.font.bodySmall
    onChanged: function(next) {
      row.pick()
      row.choose(next)
    }
  }
}
