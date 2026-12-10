pragma ComponentBehavior: Bound

import QtQuick
import qs.Commons
import qs.Commons as Commons

// What moving through the list does, when mail counts as read, and whether
// remote images load by themselves.
AreaPage {
  id: root

  readonly property var settings: app.settings

  ToggleRow {
    title: "Open mail as the cursor moves"
    description: checked ? "The message under the cursor opens as you move."
      : "Moving only moves the cursor. Enter opens the message."
    checked: root.settings.openOnMove
    onToggled: function(on) { root.app.saveSetting("openOnMove", on) }
  }

  ChoiceRow {
    title: "Mark as read"
    description: value === "delay" ? "Only mail still open after 3 seconds."
      : value === "never" ? "Mail stays unread until you mark it."
      : "As soon as the message opens."
    options: [{ value: "open", label: "When opened" }, { value: "delay", label: "After 3 seconds" },
      { value: "never", label: "Never" }]
    value: root.settings.markRead
    onChosen: function(next) { root.app.saveSetting("markRead", next) }
  }

  ToggleRow {
    title: "Always load remote images"
    // Said whether the switch is on or not: this is what turning it on costs.
    description: "Senders can see when you open their mail."
    descriptionColor: checked ? Commons.Color.warning : Qt.darker(Commons.Color.foreground, 1.4)
    checked: root.settings.remoteImages === "always"
    onToggled: function(on) { root.app.saveSetting("remoteImages", on ? "always" : "ask") }
  }
}
