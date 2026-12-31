pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "../Format.js" as Fmt
import "../Keys.js" as KeyTable

Item {
  id: root

  required property var app
  readonly property var mail: app.view
  readonly property bool isDraft: app.viewRole === "drafts"
  readonly property color muted: Qt.darker(Commons.Color.foreground, 1.4)
  readonly property color skeleton: Util.alpha(Commons.Color.foreground, 0.09)

  // Reading mode: every mail in one type system, whatever its sender
  // designed. Text in a proportional face (the theme's face is for code
  // and the window around the mail), three sizes, left-aligned, and the
  // small print at the end set small and quiet. Face, size and line
  // spacing come from the settings; the title and the small print keep
  // their place relative to the text.
  readonly property var reading: app.settings.reading
  readonly property string readingFamily: Fmt.readingFamilyFor(reading.font, Qt.fontFamilies())
  readonly property real readingScale: Fmt.readingScale(reading.size)
  readonly property real zoom: readingScale / 1.25
  readonly property int readingSize: Math.round(Style.font.body * readingScale)
  readonly property int titleSize: Math.round(Style.font.body * 1.67 * zoom)
  readonly property int smallSize: Math.max(11, Math.round(Style.font.body * zoom) - 1)
  readonly property int lineHeight: Fmt.lineHeight(reading.spacing)
  // Bold in the reader's face: the title, and bold text in the mail.
  readonly property int boldWeight: boldFace.weight
  BoldWeight { id: boldFace; font.family: root.readingFamily }
  readonly property var preview: app.preview
  // The placeholder waits a moment, so a body already in memory never
  // flashes it.
  property bool placeholderDue: false
  readonly property bool showPlaceholder: placeholderDue && app.loadingView && mail === null

  Timer {
    interval: 90
    running: root.app.loadingView && root.mail === null
    onRunningChanged: if (!running) root.placeholderDue = false
    onTriggered: root.placeholderDue = true
  }

  // A message that arrives fades in and rises a few pixels into place.
  onMailChanged: if (mail !== null) arrive.restart()
  ParallelAnimation {
    id: arrive
    NumberAnimation { target: header; property: "opacity"; from: 0.35; to: 1; duration: 200; easing.type: Easing.OutCubic }
    NumberAnimation { target: body; property: "opacity"; from: 0; to: 1; duration: 260; easing.type: Easing.OutCubic }
    NumberAnimation { target: bodyShift; property: "y"; from: Style.space(6); to: 0; duration: 260; easing.type: Easing.OutCubic }
  }

  // "Archive (e)": the key in brackets follows the settings.
  function tip(label, id) {
    var key = KeyTable.shortcut(app.settings.keys, id)
    return key ? label + " (" + key + ")" : label
  }

  function scrollBy(dy) {
    body.contentY = Math.max(0, Math.min(body.contentHeight - body.height, body.contentY + dy))
  }

  // Theme colors go in as a stylesheet: the sanitizer strips every inline
  // style, so mail always follows the current Omarchy theme.
  // Newsletters wrap most of their text in links, so links get a quiet
  // accent tint instead of full accent + underline; the hover cursor and
  // the URL in the status bar show what is clickable. Links found in plain
  // text mail (class "u") keep an underline, since nothing else marks them.
  readonly property color linkColor: Qt.tint(Commons.Color.foreground, Util.alpha(Commons.Color.accent, 0.55))
  readonly property string css: "<style>"
    + "a { color: " + Fmt.cssColor(linkColor) + "; text-decoration: none; }"
    + " a.u { text-decoration: underline; }"
    + " p { margin-top: 0px; margin-bottom: 10px; line-height: " + lineHeight + "%; }"
    + " div, li { line-height: " + lineHeight + "%; }"
    + " h3 { font-size: " + Math.round(readingSize * 1.3) + "px; margin-top: 4px; margin-bottom: 10px; }"
    + " h4 { font-size: " + readingSize + "px; margin-top: 2px; margin-bottom: 6px; }"
    + " b, strong, th, h3, h4 { font-weight: " + boldWeight + "; }"
    // The one blank the sanitizer leaves between cards and sections: a
    // line of body text tall.
    + " p.gap { margin: 0px; font-size: " + readingSize + "px; line-height: 100%; }"
    // Short capitalised cells ("APP", "NEW"): labels, not text.
    + " .label { color: " + Fmt.cssColor(muted) + "; font-size: " + smallSize + "px; }"
    // Small print: address, legal line, unsubscribe and settings links.
    + " .foot { color: " + Fmt.cssColor(muted) + "; font-size: " + smallSize + "px; }"
    + " .footblock { margin-top: 0px; margin-bottom: 4px; line-height: 135%; }"
    + " p.footgap { margin: 0px; font-size: " + Math.round(smallSize / 2) + "px; line-height: 100%; }"
    + " a.foot { color: " + Fmt.cssColor(Qt.tint(muted, Util.alpha(Commons.Color.accent, 0.35))) + "; }"
    // Code keeps the theme's monospace face.
    + " pre, code, kbd, samp, tt { font-family: '" + Style.font.family + "'; }"
    + " .quote { color: " + Fmt.cssColor(muted) + "; }"
    + " blockquote { color: " + Fmt.cssColor(muted) + "; }</style>"

  Text {
    textFormat: Text.PlainText
    anchors.centerIn: parent
    visible: root.mail === null && !root.app.loadingView
    width: parent.width - Style.space(40)
    horizontalAlignment: Text.AlignHCenter
    wrapMode: Text.WordWrap
    text: root.app.viewError.length > 0 ? root.app.viewError
      : !root.app.settings.openOnMove && root.app.cursor >= 0 ? "Enter to open"
      : "Select a message"
    color: root.app.viewError.length > 0 ? Commons.Color.urgent : root.muted
    font.family: Style.font.family
    renderType: Text.NativeRendering
    font.pixelSize: Style.font.body
  }

  // While the body loads: the subject and sender from the list row, in
  // place, and bars where the recipients, actions and text will be.
  Column {
    id: placeholder
    visible: opacity > 0
    opacity: root.showPlaceholder ? 1 : 0
    Behavior on opacity { NumberAnimation { duration: 160 } }
    anchors.top: parent.top
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.margins: Style.space(16)
    spacing: Style.space(6)

    Text {
      textFormat: Text.PlainText
      visible: root.preview !== null
      width: parent.width
      wrapMode: Text.WordWrap
      maximumLineCount: 3
      elide: Text.ElideRight
      text: root.preview ? (root.preview.subject || "(no subject)") : ""
      color: Commons.Color.foreground
      font.family: root.readingFamily
      font.pixelSize: root.titleSize
      font.weight: root.boldWeight
    }

    Item {
      visible: root.preview !== null
      width: parent.width
      height: previewFrom.implicitHeight

      Text {
        textFormat: Text.PlainText
        id: previewFrom
        anchors.left: parent.left
        anchors.right: previewDate.left
        anchors.rightMargin: Style.space(10)
        elide: Text.ElideRight
        text: root.preview ? (root.preview.fromName || "(no sender)")
          + (root.preview.fromEmail && root.preview.fromEmail !== root.preview.fromName ? " <" + root.preview.fromEmail + ">" : "") : ""
        color: Commons.Color.foreground
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.body
      }

      Text {
        textFormat: Text.PlainText
        id: previewDate
        anchors.right: parent.right
        text: root.preview ? Fmt.longDate(root.preview.timestamp) : ""
        color: root.muted
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.caption
      }
    }

    Column {
      width: parent.width
      spacing: Style.space(12)

      SequentialAnimation on opacity {
        loops: Animation.Infinite
        running: placeholder.visible
        NumberAnimation { from: 1; to: 0.45; duration: 650; easing.type: Easing.InOutSine }
        NumberAnimation { from: 0.45; to: 1; duration: 650; easing.type: Easing.InOutSine }
      }

      // Without a row (opened from a notification) the subject and sender
      // are bars too.
      Rectangle { visible: root.preview === null; width: parent.width * 0.6; height: Style.space(18); radius: height / 2; color: root.skeleton }
      Rectangle { visible: root.preview === null; width: parent.width * 0.4; height: Style.space(11); radius: height / 2; color: root.skeleton }
      Rectangle { width: parent.width * 0.32; height: Style.space(9); radius: height / 2; color: root.skeleton }

      Row {
        spacing: Style.space(8)
        Repeater {
          model: [64, 44, 70]
          Rectangle { required property int modelData; width: Style.space(modelData); height: Style.space(22); radius: Style.cornerRadius; color: root.skeleton }
        }
      }

      Item { width: 1; height: Style.space(6) }

      Repeater {
        model: [0.96, 0.9, 0.98, 0.58, -1, 0.94, 0.86, 0.92, 0.4]
        Item {
          required property real modelData
          width: placeholder.width
          height: modelData < 0 ? Style.space(4) : Style.space(10)
          Rectangle {
            visible: parent.modelData > 0
            width: parent.width * parent.modelData
            height: parent.height
            radius: height / 2
            color: root.skeleton
          }
        }
      }
    }
  }

  Column {
    id: header
    visible: root.mail !== null
    anchors.top: parent.top
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.margins: Style.space(16)
    spacing: Style.space(6)

    Text {
      textFormat: Text.PlainText
      width: parent.width
      wrapMode: Text.WordWrap
      maximumLineCount: 3
      elide: Text.ElideRight
      text: root.mail ? (root.mail.subject || "(no subject)") : ""
      color: Commons.Color.foreground
      font.family: root.readingFamily
      font.pixelSize: root.titleSize
      font.weight: root.boldWeight
    }

    Item {
      width: parent.width
      height: fromText.implicitHeight

      Text {
        textFormat: Text.PlainText
        id: fromText
        anchors.left: parent.left
        anchors.right: dateText.left
        anchors.rightMargin: Style.space(10)
        elide: Text.ElideRight
        text: root.mail ? Fmt.fullPeople(root.mail.from) : ""
        color: Commons.Color.foreground
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.body
      }

      Text {
        textFormat: Text.PlainText
        id: dateText
        anchors.right: parent.right
        text: root.mail ? Fmt.longDate(root.mail.timestamp) : ""
        color: root.muted
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.caption
      }
    }

    Text {
      textFormat: Text.PlainText
      width: parent.width
      elide: Text.ElideRight
      text: root.mail ? "To: " + Fmt.people(root.mail.to)
        + (root.mail.cc.length > 0 ? "   Cc: " + Fmt.people(root.mail.cc) : "") : ""
      color: root.muted
      font.family: Style.font.family
      renderType: Text.NativeRendering
      font.pixelSize: Style.font.caption
    }

    Flow {
      width: parent.width
      spacing: Style.space(2)

      Button { visible: root.isDraft; iconText: Fmt.icons.compose; text: "Edit draft"; tooltipText: "Enter"; onClicked: root.app.compose("edit") }
      Button { visible: !root.isDraft; iconText: Fmt.icons.reply; text: "Reply"; tooltipText: KeyTable.shortcut(root.app.settings.keys, "reply"); onClicked: root.app.compose("reply") }
      Button { visible: !root.isDraft; iconText: Fmt.icons.replyAll; text: "All"; tooltipText: root.tip("Reply all", "replyAll"); onClicked: root.app.compose("reply_all") }
      Button { visible: !root.isDraft; iconText: Fmt.icons.forward; text: "Forward"; tooltipText: KeyTable.shortcut(root.app.settings.keys, "forward"); onClicked: root.app.compose("forward") }
      Item { width: Style.space(10); height: 1 }
      Button {
        visible: root.app.canArchive
        iconText: Fmt.icons.archive
        tooltipText: root.tip("Archive", "archive")
        onClicked: root.app.moveCurrent("all")
      }
      Button {
        visible: root.app.canRestore
        iconText: Fmt.icons.inbox
        tooltipText: root.app.viewRole === "junk" ? root.tip("Not spam", "spam") : "Move to Inbox"
        onClicked: root.app.moveCurrent("inbox")
      }
      Button {
        visible: root.app.canReport
        iconText: Fmt.icons.junk
        tooltipText: root.tip("Report spam", "spam")
        onClicked: root.app.reportSpam()
      }
      Button {
        visible: !root.isDraft
        iconText: Fmt.icons.move
        tooltipText: root.tip("Move to folder", "moveTo")
        onClicked: root.app.openPicker("move")
      }
      Button {
        visible: root.app.viewRole !== "trash"
        iconText: Fmt.icons.trash
        tooltipText: root.tip("Delete", "trash")
        onClicked: root.app.moveCurrent("trash")
      }
      Button {
        iconText: Fmt.icons.unread
        tooltipText: root.tip("Mark unread", "toggleRead")
        onClicked: root.app.toggleSeen()
      }
      Button {
        iconText: root.app.currentFlagged ? Fmt.icons.flagged : Fmt.icons.starOff
        foreground: root.app.currentFlagged ? Commons.Color.accent : Commons.Color.foreground
        tooltipText: root.tip("Star", "star")
        onClicked: root.app.toggleStar()
      }
    }

    BorderSurface {
      visible: root.mail !== null && root.mail.remote_images > 0 && !root.mail.images_loaded
      width: parent.width
      implicitHeight: bannerRow.implicitHeight + Style.space(8)
      color: Util.alpha(Commons.Color.foreground, 0.04)
      radius: Style.cornerRadius
      borderSpec: Border.flat(Util.alpha(Commons.Color.foreground, 0.12), 1)

      Row {
        id: bannerRow
        anchors.verticalCenter: parent.verticalCenter
        anchors.left: parent.left
        anchors.leftMargin: Style.space(10)
        spacing: Style.space(8)

        Text {
          textFormat: Text.PlainText
          anchors.verticalCenter: parent.verticalCenter
          text: Fmt.icons.image + "  " + (root.mail ? root.mail.remote_images : 0) + " remote images blocked"
          color: root.muted
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.caption
        }
        Button {
          text: "Load images"
          tooltipText: KeyTable.shortcut(root.app.settings.keys, "loadImages")
          foreground: Commons.Color.accent
          fontSize: Style.font.caption
          onClicked: root.app.loadImages()
        }
      }
    }

    PanelSeparator { width: parent.width }
  }

  Flickable {
    id: body
    visible: root.mail !== null
    anchors.top: header.bottom
    anchors.topMargin: Style.space(4)
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.bottom: conversation.top
    anchors.leftMargin: Style.space(16)
    anchors.rightMargin: Style.space(8)
    clip: true
    contentWidth: width
    contentHeight: content.implicitHeight + Style.space(16)
    boundsBehavior: Flickable.StopAtBounds
    ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

    // Lines stop at a readable length instead of running across a wide
    // window; the column stays on the left, under the header.
    FontMetrics { id: bodyMetrics; font: content.font }

    TextEdit {
      id: content
      transform: Translate { id: bodyShift }
      width: Math.min(body.width - Style.space(10), bodyMetrics.averageCharacterWidth * 76)
      readOnly: true
      selectByMouse: true
      textFormat: TextEdit.RichText
      wrapMode: TextEdit.Wrap
      color: Commons.Color.foreground
      selectionColor: Style.selectionFill
      selectedTextColor: Commons.Color.foreground
      font.family: root.readingFamily
      font.pixelSize: root.readingSize
      text: root.mail ? root.css + root.mail.html : ""
      onTextChanged: body.contentY = 0
      onLinkActivated: function(link) { root.app.openLink(link) }
      onLinkHovered: function(link) { root.app.hoveredLink = link }

      HoverHandler {
        cursorShape: content.hoveredLink.length > 0 ? Qt.PointingHandCursor : Qt.IBeamCursor
      }
    }
  }

  // The other messages of the conversation. Under the mail, so the text
  // being read stays where it is when the list arrives.
  Column {
    id: conversation
    readonly property var thread: root.app.conversation
    readonly property int current: thread && root.mail ? root.app.threadIndex() : -1
    readonly property bool shown: root.mail !== null && thread !== null
    visible: shown
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.bottom: attachments.top
    anchors.leftMargin: Style.space(12)
    anchors.rightMargin: Style.space(12)
    height: shown ? implicitHeight : 0
    topPadding: Style.space(4)
    spacing: Style.space(4)
    opacity: shown ? 1 : 0
    Behavior on opacity { NumberAnimation { duration: 180 } }

    PanelSeparator { width: parent.width }

    Text {
      textFormat: Text.PlainText
      leftPadding: Style.space(8)
      text: {
        var keys = [KeyTable.shortcut(root.app.settings.keys, "threadNext"), KeyTable.shortcut(root.app.settings.keys, "threadPrev")]
          .filter(function(k) { return k.length > 0 }).join("/")
        return (conversation.thread ? conversation.thread.messages.length : 0) + " in this conversation" + (keys ? " · " + keys : "")
      }
      color: root.muted
      font.family: Style.font.family
      renderType: Text.NativeRendering
      font.pixelSize: Style.font.caption
    }

    ListView {
      id: threadList
      width: parent.width
      height: Math.min(4, count) * Style.space(27)
      clip: true
      spacing: 1
      model: conversation.thread ? conversation.thread.messages : []
      currentIndex: conversation.current
      highlightFollowsCurrentItem: false
      boundsBehavior: Flickable.StopAtBounds
      ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }
      onCurrentIndexChanged: if (currentIndex >= 0) positionViewAtIndex(currentIndex, ListView.Contain)
      onCountChanged: if (currentIndex >= 0) positionViewAtIndex(currentIndex, ListView.Contain)

      delegate: RowSurface {
        id: threadRow
        required property var modelData
        required property int index
        width: ListView.view.width
        height: Style.space(26)
        selected: index === conversation.current
        onClicked: root.app.openInThread(index)

        Text {
          textFormat: Text.PlainText
          anchors.left: parent.left
          anchors.leftMargin: Style.space(8)
          anchors.right: threadDate.left
          anchors.rightMargin: Style.space(8)
          anchors.verticalCenter: parent.verticalCenter
          text: Fmt.sender(threadRow.modelData.from, root.app.email)
          elide: Text.ElideRight
          color: Commons.Color.foreground
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.bodySmall
          font.weight: !threadRow.modelData.seen ? root.app.boldWeight : Font.Normal
        }

        Text {
          id: threadDate
          textFormat: Text.PlainText
          anchors.right: parent.right
          anchors.rightMargin: Style.space(10)
          anchors.verticalCenter: parent.verticalCenter
          text: (threadRow.modelData.attachment ? Fmt.icons.attachment + "  " : "") + Fmt.shortDate(threadRow.modelData.timestamp)
          color: threadRow.modelData.seen ? root.muted : Commons.Color.accent
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.caption
        }
      }
    }
  }

  Flow {
    id: attachments
    visible: root.mail !== null && root.mail.attachments.length > 0
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.bottom: parent.bottom
    anchors.margins: visible ? Style.space(12) : 0
    height: visible ? implicitHeight : 0
    spacing: Style.space(6)

    Repeater {
      model: root.mail ? root.mail.attachments : []

      BorderSurface {
        id: chip
        required property var modelData
        implicitWidth: chipRow.implicitWidth + Style.space(12)
        implicitHeight: chipRow.implicitHeight + Style.space(4)
        color: Util.alpha(Commons.Color.foreground, 0.04)
        radius: Style.cornerRadius
        borderSpec: Border.flat(Util.alpha(Commons.Color.foreground, 0.15), 1)

        Row {
          id: chipRow
          anchors.centerIn: parent
          spacing: Style.space(2)

          Text {
            textFormat: Text.PlainText
            anchors.verticalCenter: parent.verticalCenter
            text: Fmt.icons.attachment + " " + chip.modelData.name + "  " + Fmt.size(chip.modelData.size)
            color: Commons.Color.foreground
            font.family: Style.font.family
            renderType: Text.NativeRendering
            font.pixelSize: Style.font.caption
            elide: Text.ElideMiddle
            width: Math.min(implicitWidth, Style.space(260))
          }
          Button {
            iconText: Fmt.icons.download
            tooltipText: "Save to Downloads"
            verticalPadding: Style.space(2)
            onClicked: root.app.saveAttachment(chip.modelData.index, false)
          }
          Button {
            iconText: Fmt.icons.open
            tooltipText: "Save and open"
            verticalPadding: Style.space(2)
            onClicked: root.app.saveAttachment(chip.modelData.index, true)
          }
        }
      }
    }
  }
}
