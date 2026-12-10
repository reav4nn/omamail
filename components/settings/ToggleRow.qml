pragma ComponentBehavior: Bound

import QtQuick
import qs.Commons
import qs.Ui

// A setting that is on or off: the whole row is the switch.
SettingRow {
  id: row

  property bool checked: false
  // A change is on its way; further clicks wait for it.
  property bool busy: false

  signal toggled(bool on)

  clickActivates: true
  enterHint: checked ? "Enter turn off" : "Enter turn on"
  onActivated: if (!busy) toggled(!checked)

  ToggleSwitch {
    checked: row.checked
    busy: row.busy
    interactive: false
    opacity: row.busy ? 0.6 : 1
  }
}
