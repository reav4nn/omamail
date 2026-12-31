pragma ComponentBehavior: Bound

import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "../../Format.js" as Fmt

// How mail reads: the reader's face, size and line spacing, and how tall
// the list's rows are. The sample at the bottom is set exactly as the
// reader sets mail, and the two rows under it at the list's height.
AreaPage {
  id: root

  readonly property var reading: app.settings.reading
  readonly property var families: Qt.fontFamilies()
  readonly property string family: Fmt.readingFamilyFor(reading.font, families)
  readonly property int textSize: Math.round(Style.font.body * Fmt.readingScale(reading.size))
  readonly property int lineHeight: Fmt.lineHeight(reading.spacing)
  readonly property bool compact: reading.density === "compact"
  readonly property color muted: Qt.darker(Commons.Color.foreground, 1.4)

  function choose(key, value) {
    app.saveSetting(key, value)
  }

  SettingRow {
    id: fontRow
    title: "Typeface"
    description: root.reading.font === "" ? "The reader's own, " + root.family
      : root.family !== root.reading.font ? root.reading.font + " is not installed; showing " + root.family
      : ""
    descriptionColor: root.reading.font !== "" && root.family !== root.reading.font ? Commons.Color.warning : root.muted
    enterHint: "Enter choose a typeface"
    editHint: "Type to search · Enter choose · Esc close"
    onActivated: picker.open()
    onReleaseRequested: picker.close()

    SearchableDropdown {
      id: picker
      width: Style.space(240)
      showLabel: false
      options: Fmt.fontChoices(root.families, root.reading.font)
      value: root.reading.font
      placeholderText: "Search typefaces"
      onChanged: function(next) {
        if (next === root.reading.font) return
        root.app.saveSetting("reading.font", next, function() {
          // The list set its own value; follow the settings again.
          picker.value = Qt.binding(function() { return root.reading.font })
        })
      }
      onPopupOpenChanged: {
        fontRow.hold(popupOpen)
        if (!popupOpen) Qt.callLater(root.takeFocusBack)
      }
    }
  }

  ChoiceRow {
    title: "Text size"
    options: [{ value: "s", label: "Small" }, { value: "m", label: "Normal" },
      { value: "l", label: "Large" }, { value: "xl", label: "Larger" }]
    value: root.reading.size
    onChosen: function(next) { root.choose("reading.size", next) }
  }

  ChoiceRow {
    title: "Line spacing"
    options: [{ value: "compact", label: "Tight" }, { value: "normal", label: "Normal" },
      { value: "airy", label: "Airy" }]
    value: root.reading.spacing
    onChosen: function(next) { root.choose("reading.spacing", next) }
  }

  ChoiceRow {
    title: "Message list"
    description: root.compact ? "Shorter rows, more mail on screen" : "Rows with room around the two lines"
    options: [{ value: "comfortable", label: "Comfortable" }, { value: "compact", label: "Compact" }]
    value: root.reading.density
    onChosen: function(next) { root.choose("reading.density", next) }
  }

  Item { width: 1; height: Style.space(14) }

  // The result, set the way the reader and the list set it.
  Rectangle {
    width: parent.width
    height: sample.implicitHeight + Style.space(24)
    radius: Style.cornerRadius
    color: Util.alpha(Commons.Color.foreground, 0.04)

    Column {
      id: sample
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.top: parent.top
      anchors.margins: Style.space(12)
      spacing: Style.space(6)

      Text {
        textFormat: Text.PlainText
        text: "A message, as the reader shows it"
        color: Qt.darker(Commons.Color.foreground, 1.6)
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.caption
      }

      // Rich text with the reader's own paragraph rules, so the spacing is
      // the reader's to the pixel.
      Text {
        width: parent.width
        textFormat: Text.RichText
        wrapMode: Text.Wrap
        color: Commons.Color.foreground
        font.family: root.family
        font.pixelSize: root.textSize
        text: "<style>p { margin-top: 0px; margin-bottom: 10px; line-height: " + root.lineHeight + "%; }</style>"
          + "<p>Thanks for the notes from Tuesday. I read them on the train this morning, and the part"
          + " about moving the launch to spring makes more sense now that I see the numbers.</p>"
          + "<p>Could we go over the open questions on Friday? Any time after ten works for me.</p>"
      }

      Text {
        textFormat: Text.PlainText
        topPadding: Style.space(4)
        text: "The message list"
        color: Qt.darker(Commons.Color.foreground, 1.6)
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.caption
      }

      Repeater {
        model: [{ from: "Lena Ortiz", subject: "Notes from Tuesday", date: "09:41", seen: false },
          { from: "Ferry timetable", subject: "Winter sailings from 14 December", date: "8 Dec", seen: true }]

        // The list's own row geometry (MessageList.qml) at either density.
        Rectangle {
          id: listRow
          required property var modelData
          readonly property int trim: root.compact ? Style.space(4) : 0
          width: parent.width
          height: root.compact ? Style.space(40) : Style.space(52)
          radius: Style.cornerRadius
          color: Util.alpha(Commons.Color.foreground, 0.03)

          Rectangle {
            x: Style.space(7)
            y: Style.space(14) - listRow.trim
            width: Style.space(6)
            height: width
            radius: width / 2
            color: Commons.Color.accent
            visible: !listRow.modelData.seen
          }

          Text {
            id: when
            textFormat: Text.PlainText
            anchors.right: parent.right
            anchors.rightMargin: Style.space(10)
            y: Style.space(8) - listRow.trim
            text: listRow.modelData.date
            color: listRow.modelData.seen ? root.muted : Commons.Color.accent
            font.family: Style.font.family
            renderType: Text.NativeRendering
            font.pixelSize: Style.font.caption
          }

          Text {
            textFormat: Text.PlainText
            anchors.left: parent.left
            anchors.leftMargin: Style.space(20)
            anchors.right: when.left
            anchors.rightMargin: Style.space(8)
            y: Style.space(7) - listRow.trim
            text: listRow.modelData.from
            elide: Text.ElideRight
            color: Commons.Color.foreground
            font.family: Style.font.family
            renderType: Text.NativeRendering
            font.pixelSize: Style.font.body
            font.weight: !listRow.modelData.seen ? root.app.boldWeight : Font.Normal
          }

          Text {
            textFormat: Text.PlainText
            anchors.left: parent.left
            anchors.leftMargin: Style.space(20)
            anchors.right: parent.right
            anchors.rightMargin: Style.space(10)
            anchors.bottom: parent.bottom
            anchors.bottomMargin: Style.space(8) - listRow.trim
            text: listRow.modelData.subject
            elide: Text.ElideRight
            color: listRow.modelData.seen ? root.muted : Commons.Color.foreground
            font.family: Style.font.family
            renderType: Text.NativeRendering
            font.pixelSize: Style.font.bodySmall
          }
        }
      }
    }
  }

  Item { width: 1; height: Style.space(12) }
}
