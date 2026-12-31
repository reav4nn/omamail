pragma ComponentBehavior: Bound

import QtQuick
import qs.Ui
import "../Format.js" as Fmt

Button {
  id: root

  required property var updates
  bordered: true
  iconText: updates.available ? Fmt.icons.download : Fmt.icons.refresh
  iconSpinning: updates.checking
  text: updates.label
  enabled: !updates.checking
  onClicked: updates.activate()
}
