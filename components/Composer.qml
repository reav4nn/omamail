pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "../Format.js" as Fmt

Item {
  id: root

  required property var app
  // {to, cc, subject, body, in_reply_to, references, attachments, forward_folder, forward_uid, uidvalidity}
  required property var draft

  property var files: []
  property bool includeOriginals: true
  property bool showCopies: root.draft.cc.length > 0
  readonly property color muted: Qt.darker(Commons.Color.foreground, 1.4)
  readonly property bool dirty: toField.text !== root.draft.to || ccField.text !== root.draft.cc
    || bccField.text.length > 0 || subjectField.text !== root.draft.subject
    || bodyArea.text !== root.draft.body || files.length > 0

  property var suggestions: []
  property int activeIndex: 0
  property int requestSeq: 0
  property string pendingQuery: ""
  property var activeField: null
  property var suggestionsField: null
  property string suggestionsQuery: ""
  readonly property bool suggestionsOpen: suggestions.length > 0

  // The address being typed: text after the last comma or semicolon, without leading spaces.
  function lastToken(text) {
    var comma = Math.max(text.lastIndexOf(","), text.lastIndexOf(";"))
    var rest = text.substring(comma + 1)
    var token = rest.replace(/^\s+/, "")
    return {start: comma + 1 + (rest.length - token.length), token: token}
  }

  function formatPerson(person) {
    if (!person.name) return person.email
    var name = person.name
    // Any RFC 5322 special needs quotes, or the address will not parse when sending.
    if (/[()<>\[\]:;@\\,."]/.test(name)) name = "\"" + name.replace(/[\\"]/g, "\\$&") + "\""
    return name + " <" + person.email + ">"
  }

  function applySuggestion(text, person) {
    return text.substring(0, lastToken(text).start) + formatPerson(person) + ", "
  }

  function closeSuggestions() {
    debounce.stop()
    requestSeq += 1
    suggestions = []
    suggestionsField = null
    suggestionsQuery = ""
    activeIndex = 0
  }

  // The address being typed, or null while the cursor is inside earlier text.
  function typedToken(field) {
    if (field.cursorPosition !== field.text.length || field.preeditText) return null
    return lastToken(field.text).token
  }

  // The backend's rule: the address, the name or a word of it starts with the query.
  function personMatches(person, token) {
    var q = token.trim().toLowerCase()
    var name = (person.name || "").toLowerCase()
    if ((person.email || "").toLowerCase().indexOf(q) === 0 || name.indexOf(q) === 0) return true
    var words = name.split(/\s+/)
    for (var i = 0; i < words.length; i++) if (words[i].indexOf(q) === 0) return true
    return false
  }

  // Replies for anything but the newest request, or for text that has
  // changed since, are dropped.
  function requestSuggestions(field, query) {
    requestSeq += 1
    var mine = requestSeq
    root.app.lookupContacts(query, function(list) {
      if (mine !== requestSeq || field !== activeField || !field.activeFocus || typedToken(field) !== query) return
      suggestions = list.slice(0, 6)
      suggestionsField = field
      suggestionsQuery = query
      activeIndex = 0
    })
  }

  // Every edit drops pending replies and keeps only the people who still
  // match, so Tab or Enter can never pick a result for earlier text.
  function fieldEdited(field) {
    var token = typedToken(field)
    if (token === null || token.length < 2) {
      activeField = field
      closeSuggestions()
      return
    }
    requestSeq += 1
    var kept = []
    if (suggestionsField === field)
      for (var i = 0; i < suggestions.length; i++) if (personMatches(suggestions[i], token)) kept.push(suggestions[i])
    activeField = field
    suggestions = kept
    suggestionsField = kept.length > 0 ? field : null
    suggestionsQuery = kept.length > 0 ? token : ""
    activeIndex = 0
    pendingQuery = token
    debounce.restart()
  }

  // Moving the cursor into earlier text closes the list, so Tab moves on again.
  function cursorMoved(field) {
    if (field === activeField && suggestions.length > 0 && typedToken(field) === null) closeSuggestions()
  }

  function acceptSuggestion(index) {
    var person = suggestions[index]
    var field = activeField
    if (!person || !field || field !== suggestionsField || typedToken(field) !== suggestionsQuery) {
      closeSuggestions()
      return
    }
    field.text = applySuggestion(field.text, person)
    field.cursorPosition = field.text.length
    closeSuggestions()
    field.forceActiveFocus()
  }

  // True when the key was used by the list; false leaves it to the field.
  function handleSuggestionKey(name) {
    if (suggestions.length === 0) return false
    if (name === "down") activeIndex = Math.min(activeIndex + 1, suggestions.length - 1)
    else if (name === "up") activeIndex = Math.max(activeIndex - 1, 0)
    else if (name === "tab" || name === "enter") acceptSuggestion(activeIndex)
    else if (name === "escape") closeSuggestions()
    else return false
    return true
  }

  function fieldKey(event) {
    var names = {}
    names[Qt.Key_Down] = "down"; names[Qt.Key_Up] = "up"; names[Qt.Key_Tab] = "tab"
    names[Qt.Key_Return] = "enter"; names[Qt.Key_Enter] = "enter"; names[Qt.Key_Escape] = "escape"
    if ((event.modifiers & Qt.ControlModifier) === 0 && names[event.key] !== undefined)
      event.accepted = handleSuggestionKey(names[event.key])
  }

  function focusFirst() {
    if (toField.text.length === 0) toField.forceActiveFocus()
    else {
      bodyArea.forceActiveFocus()
      bodyArea.cursorPosition = 0
    }
  }

  function send() {
    var forwarding = root.draft.forward_uid > 0 && includeOriginals
    root.app.sendDraft({
      to: toField.text,
      cc: ccField.text,
      bcc: bccField.text,
      subject: subjectField.text,
      body: bodyArea.text,
      files: files,
      in_reply_to: root.draft.in_reply_to,
      references: root.draft.references,
      forward_folder: forwarding ? root.draft.forward_folder : "",
      forward_uid: forwarding ? root.draft.forward_uid : 0,
      uidvalidity: forwarding ? (root.draft.uidvalidity || 0) : 0
    })
  }

  function removeFile(path) {
    var next = []
    for (var i = 0; i < files.length; i++) if (files[i] !== path) next.push(files[i])
    files = next
  }

  function baseName(path) {
    var i = path.lastIndexOf("/")
    return i >= 0 ? path.substring(i + 1) : path
  }

  Component.onCompleted: Qt.callLater(focusFirst)

  // Shortcuts rather than Keys: the text fields swallow Enter themselves.
  Shortcut {
    sequences: ["Ctrl+Return", "Ctrl+Enter"]
    enabled: root.visible && !root.app.confirming
    onActivated: root.send()
  }
  Shortcut {
    sequence: "Escape"
    // While the list is open, Esc goes to the focused field and closes only the list.
    enabled: root.visible && !root.app.confirming && !root.suggestionsOpen
    onActivated: root.app.discardCompose()
  }

  Timer {
    id: debounce
    interval: 150
    onTriggered: if (root.activeField) root.requestSuggestions(root.activeField, root.pendingQuery)
  }

  // zenity is a GTK file chooser; it prints one path per line.
  Process {
    id: picker
    command: ["zenity", "--file-selection", "--multiple", "--separator=\n", "--title=Attach files"]
    stdout: StdioCollector {
      onStreamFinished: {
        var lines = String(text || "").split("\n")
        var next = root.files.slice()
        for (var i = 0; i < lines.length; i++) {
          var p = lines[i].trim()
          if (p.length > 0 && next.indexOf(p) === -1) next.push(p)
        }
        root.files = next
      }
    }
  }

  Column {
    id: fields
    anchors.top: parent.top
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.margins: Style.space(16)
    spacing: Style.space(6)

    Text {
      textFormat: Text.PlainText
      text: root.draft.forward_uid > 0 ? "Forward" : (root.draft.in_reply_to.length > 0 ? "Reply" : "New message")
      color: Commons.Color.foreground
      font.family: Style.font.family
      font.pixelSize: Style.font.heading
      font.bold: true
    }

    Text {
      width: parent.width
      elide: Text.ElideMiddle
      textFormat: Text.PlainText
      text: "From: " + root.draft.from
      color: Commons.Color.foreground
      font.family: Style.font.family
      font.pixelSize: Style.font.bodySmall
    }

    Row {
      width: parent.width
      spacing: Style.space(6)
      TextField {
        id: toField
        onTextEdited: root.fieldEdited(toField)
        onActiveFocusChanged: if (!activeFocus && root.activeField === toField) root.closeSuggestions()
        onCursorPositionChanged: root.cursorMoved(toField)
        Keys.onPressed: function(event) { root.fieldKey(event) }
        width: parent.width - copiesButton.width - parent.spacing
        placeholderText: "To"
        text: root.draft.to
        KeyNavigation.tab: root.showCopies ? ccField : subjectField
      }
      Button {
        id: copiesButton
        text: "Cc/Bcc"
        selected: root.showCopies
        onClicked: root.showCopies = !root.showCopies
      }
    }

    TextField {
      id: ccField
      onTextEdited: root.fieldEdited(ccField)
      onActiveFocusChanged: if (!activeFocus && root.activeField === ccField) root.closeSuggestions()
      onCursorPositionChanged: root.cursorMoved(ccField)
      Keys.onPressed: function(event) { root.fieldKey(event) }
      visible: root.showCopies
      width: parent.width
      placeholderText: "Cc"
      text: root.draft.cc
      KeyNavigation.tab: bccField
    }

    TextField {
      id: bccField
      onTextEdited: root.fieldEdited(bccField)
      onActiveFocusChanged: if (!activeFocus && root.activeField === bccField) root.closeSuggestions()
      onCursorPositionChanged: root.cursorMoved(bccField)
      Keys.onPressed: function(event) { root.fieldKey(event) }
      visible: root.showCopies
      width: parent.width
      placeholderText: "Bcc"
      KeyNavigation.tab: subjectField
    }

    TextField {
      id: subjectField
      width: parent.width
      placeholderText: "Subject"
      text: root.draft.subject
      KeyNavigation.tab: bodyArea
    }
  }

  Rectangle {
    id: suggestionList
    z: 10
    visible: root.suggestionsOpen && root.activeField !== null
    readonly property var anchorPoint: root.activeField && root.showCopies !== undefined // re-evaluates when Cc/Bcc shifts the layout
      ? root.activeField.mapToItem(root, 0, root.activeField.height) : Qt.point(0, 0)
    x: anchorPoint.x
    y: anchorPoint.y + Style.space(2)
    width: root.activeField ? root.activeField.width : 0
    height: rows.height + Style.space(8)
    radius: Style.cornerRadius
    color: Qt.tint(Commons.Color.background, Util.alpha(Commons.Color.foreground, 0.08))

    Column {
      id: rows
      x: Style.space(4)
      y: Style.space(4)
      width: parent.width - Style.space(8)

      Repeater {
        model: root.suggestions
        RowSurface {
          required property var modelData
          required property int index
          width: rows.width
          height: personText.implicitHeight + Style.space(10)
          hasCursor: index === root.activeIndex
          onClicked: root.acceptSuggestion(index)

          Row {
            id: personText
            anchors.verticalCenter: parent.verticalCenter
            x: Style.space(8)
            width: parent.width - Style.space(16)
            spacing: Style.space(8)
            Text {
              visible: modelData.name.length > 0
              width: Math.min(implicitWidth, parent.width * 0.6)
              elide: Text.ElideRight
              textFormat: Text.PlainText
              text: modelData.name
              color: Commons.Color.foreground
              font.family: Style.font.family
              font.pixelSize: Style.font.body
            }
            Text {
              width: Math.min(implicitWidth, parent.width)
              elide: Text.ElideRight
              textFormat: Text.PlainText
              text: modelData.email
              color: root.muted
              font.family: Style.font.family
              font.pixelSize: Style.font.bodySmall
            }
          }
        }
      }
    }
  }

  ScrollView {
    id: bodyScroll
    anchors.top: fields.bottom
    anchors.topMargin: Style.space(8)
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.bottom: footer.top
    anchors.leftMargin: Style.space(16)
    anchors.rightMargin: Style.space(16)
    anchors.bottomMargin: Style.space(8)
    ScrollBar.horizontal.policy: ScrollBar.AlwaysOff

    TextArea {
      id: bodyArea
      text: root.draft.body
      wrapMode: TextArea.Wrap
      textFormat: TextEdit.PlainText
      color: Commons.Color.foreground
      selectionColor: Style.selectionFill
      selectedTextColor: Commons.Color.foreground
      placeholderText: "Write your message…"
      placeholderTextColor: root.muted
      font.family: Style.font.family
      font.pixelSize: Style.font.body
      padding: Style.space(10)
      background: BorderSurface {
        color: Style.controlFill(bodyArea.activeFocus, bodyArea.hovered, Commons.Color.foreground, Commons.Color.accent)
        borderSpec: Border.controlSpec(bodyArea.activeFocus ? "focus" : (bodyArea.hovered ? "hover-cursor" : "normal"), Commons.Color.foreground, Commons.Color.accent)
        radius: Style.cornerRadius
      }
    }
  }

  Column {
    id: footer
    anchors.left: parent.left
    anchors.right: parent.right
    anchors.bottom: parent.bottom
    anchors.margins: Style.space(16)
    spacing: Style.space(8)

    Flow {
      width: parent.width
      spacing: Style.space(6)
      visible: root.files.length > 0 || (root.draft.forward_uid > 0 && root.draft.attachments.length > 0)

      Button {
        visible: root.draft.forward_uid > 0 && root.draft.attachments.length > 0
        iconText: Fmt.icons.attachment
        text: root.draft.attachments.length + " original attachment" + (root.draft.attachments.length > 1 ? "s" : "")
        selected: root.includeOriginals
        tooltipText: root.includeOriginals ? "Included. Click to leave out" : "Left out. Click to include"
        onClicked: root.includeOriginals = !root.includeOriginals
      }

      Repeater {
        model: root.files
        Button {
          required property string modelData
          iconText: Fmt.icons.close
          text: root.baseName(modelData)
          tooltipText: modelData
          onClicked: root.removeFile(modelData)
        }
      }
    }

    Text {
      textFormat: Text.PlainText
      width: parent.width
      visible: root.app.sendError.length > 0
      wrapMode: Text.WordWrap
      text: root.app.sendError
      color: Commons.Color.urgent
      font.family: Style.font.family
      font.pixelSize: Style.font.bodySmall
    }

    Row {
      spacing: Style.space(8)

      Button {
        bordered: true
        iconText: Fmt.icons.sent
        text: root.app.sending ? "Sending…" : "Send"
        foreground: Commons.Color.accent
        tooltipText: "Ctrl+Enter"
        onClicked: root.send()
      }
      Button {
        iconText: Fmt.icons.attachment
        text: "Attach"
        onClicked: if (!picker.running) picker.running = true
      }
      Button {
        iconText: Fmt.icons.trash
        text: "Discard"
        tooltipText: "Esc"
        onClicked: root.app.discardCompose()
      }
    }
  }
}
