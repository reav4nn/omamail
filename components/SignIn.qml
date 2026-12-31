pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "../Providers.js" as Providers

Item {
  id: root

  required property var app

  // The service chosen when the address said pickedFor: by hand, or for an
  // address that says nothing by itself.
  property string picked: ""
  property string pickedFor: ""
  property bool byHand: false
  // The domain it was chosen by hand for; "" before there is one.
  property string handFor: ""
  readonly property string provider: Providers.choose(emailField.text, picked, pickedFor)
  readonly property var service: Providers.byId(provider)
  readonly property bool other: provider === "other"
  readonly property bool asksUser: Providers.asksUser(provider, emailField.text)
  readonly property string refused: Providers.refused(emailField.text, provider, imapRow.host, root.app.microsoft)
  // Signed in on the service's own page, in the browser.
  readonly property bool browser: service.browser === true
  readonly property bool waiting: root.app.signInPage.length > 0 || !!root.app.knownOnline
  // Another way in to Gmail: what the desktop signed in to.
  readonly property var online: provider !== "gmail" || refused ? [] : root.app.onlineAccounts.filter(function(a) {
    return !root.app.accounts.some(function(s) {
      return s.sign_in === "online" && s.email === a.email && s.email !== root.app.loginAddress
    })
  })
  // The server fields follow the address until something is typed in them,
  // which holds for that domain, or comes from a saved account, which holds
  // for its address, corrected by hand or not. Else a password could go to
  // another account's server.
  property var serversFor: null
  property var userFor: null
  // The address the saved account in the fields has.
  property string loaded: ""

  function focusFirst() {
    if (emailField.text.length === 0 || browser) emailField.forceActiveFocus()
    else passwordField.forceActiveFocus()
  }

  function begin() {
    emailField.text = root.app.loginAddress
    leaveAddress()
  }

  function pick(id) {
    picked = id; pickedFor = Providers.byAddress(emailField.text); byHand = true
    handFor = Providers.domainOf(emailField.text)
    root.app.signInError = ""
    focusFirst()
  }

  function follow() {
    var f = Providers.guess(emailField.text)
    if (serversFor === null) showServers(f)
    if (userFor === null) userField.text = f.user
  }

  function showServers(f) {
    imapRow.host = f.imap; imapRow.port = f.imapPort
    smtpRow.host = f.smtp; smtpRow.port = f.smtpPort
  }

  function serversEdited() { serversFor = loaded || Providers.domainOf(emailField.text) }
  function userEdited() { userFor = loaded || Providers.domainOf(emailField.text) }

  function addressEdited() {
    root.app.signInError = ""
    follow()
  }

  // The address is there: settles which service and servers it gets. True
  // when that changes the form.
  function leaveAddress() {
    var address = emailField.text.trim().toLowerCase(), domain = Providers.domainOf(address)
    if (loaded && address === loaded) return false
    var before = JSON.stringify([provider, fields()])
    loaded = ""
    if (Providers.whole(domain)) {
      if (handFor && handFor !== domain) byHand = false
      handFor = byHand ? domain : ""
    }
    if (serversFor && serversFor !== domain) serversFor = null
    if (userFor && userFor !== domain) userFor = null
    var saved = root.app.accounts.find(function(a) { return a.email.toLowerCase() === address })
    if (saved && !byHand && serversFor === null) {
      loaded = address
      picked = Providers.formFor(saved); pickedFor = Providers.byAddress(address)
      if (saved.server) {
        showServers(Providers.fields(saved)); userField.text = Providers.fields(saved).user
        serversFor = address; userFor = address
      } else follow()
    } else {
      // Not to Gmail unasked: the servers are shown, and Gmail can be chosen.
      if (!byHand) { picked = !Providers.byAddress(address) && Providers.whole(domain) ? "other" : ""; pickedFor = "" }
      follow()
    }
    return JSON.stringify([provider, fields()]) !== before
  }

  function fields() {
    return { imap: imapRow.host, imapPort: imapRow.port, smtp: smtpRow.host, smtpPort: smtpRow.port, user: userField.text }
  }

  function submit() {
    if (root.app.busy || leaveAddress()) return
    var address = emailField.text.trim(), typedIn = fields()
    // Why not is on the screen already.
    if (refused) { root.app.signInError = ""; return }
    var problem = Providers.missing(provider, address, passwordField.text, typedIn)
    if (problem) { root.app.signInError = problem; return }
    if (browser) { root.app.browseSignIn(address); return }
    root.app.signIn(address, Providers.password(provider, passwordField.text, imapRow.host), Providers.server(provider, address, typedIn))
  }

  Component.onCompleted: { begin(); Qt.callLater(focusFirst); root.app.lookOnline() }

  onProviderChanged: root.app.stopSignIn()

  Timer {
    interval: 2000
    repeat: true
    running: !!root.app.knownOnline
    onTriggered: root.app.lookOnline()
  }

  component Label: Text {
    textFormat: Text.PlainText
    width: Style.space(104)
    elide: Text.ElideRight
    color: Qt.darker(Commons.Color.foreground, 1.4)
    font.family: Style.font.family
    renderType: Text.NativeRendering
    font.pixelSize: Style.font.bodySmall
  }

  component Note: Text {
    textFormat: Text.PlainText
    width: parent.width
    wrapMode: Text.WordWrap
    color: Qt.darker(Commons.Color.foreground, 1.4)
    font.family: Style.font.family
    renderType: Text.NativeRendering
    font.pixelSize: Style.font.bodySmall
  }

  component ServerRow: Row {
    id: server
    property alias label: label.text
    property alias host: hostField.text
    property alias port: portField.text
    property alias hint: hostField.placeholderText
    signal edited()
    signal accepted()
    spacing: Style.space(8)

    Label { id: label; anchors.verticalCenter: parent.verticalCenter }
    TextField {
      id: hostField
      width: server.width - label.width - portField.width - 2 * server.spacing
      inputMethodHints: Qt.ImhUrlCharactersOnly | Qt.ImhNoAutoUppercase
      onTextEdited: server.edited()
      onAccepted: server.accepted()
    }
    TextField {
      id: portField
      width: Style.space(72)
      placeholderText: "Port"
      maximumLength: 5
      inputMethodHints: Qt.ImhDigitsOnly
      onTextEdited: server.edited()
      onAccepted: server.accepted()
    }
  }

  Flickable {
    id: flick
    anchors.fill: parent
    contentWidth: width
    contentHeight: column.y + column.height + Style.space(20)
    boundsBehavior: Flickable.StopAtBounds
    ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

    Column {
      id: column
      // From the top, so the services stay put when the form gets longer.
      y: Math.max(Style.space(20), Math.min(flick.height * 0.18, flick.height - height - Style.space(20)))
      anchors.horizontalCenter: parent.horizontalCenter
      width: Math.min(flick.width - Style.space(40), Style.space(520))
      spacing: Style.space(14)

      Text {
        textFormat: Text.PlainText
        text: "Omamail"
        color: Commons.Color.foreground
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.display
        font.weight: root.app.boldWeight
      }

      Flow {
        width: parent.width
        spacing: Style.space(6)

        Repeater {
          model: Providers.list(root.app.microsoft)
          delegate: Button {
            required property var modelData
            bordered: true
            focusable: true
            selected: modelData.id === root.provider && (root.other || !root.refused)
            text: modelData.name
            onClicked: root.pick(modelData.id)
          }
        }
      }

      Text {
        textFormat: Text.PlainText
        width: parent.width
        wrapMode: Text.WordWrap
        color: root.refused ? Commons.Color.foreground : Qt.darker(Commons.Color.foreground, 1.4)
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.bodySmall
        text: root.refused || root.service.help + (root.browser ? " Omamail never sees the password; Microsoft's permission is kept in your system keyring."
          : " The password is stored in your system keyring, never in a file.")
      }

      TextField {
        id: emailField
        width: parent.width
        placeholderText: root.service.address
        inputMethodHints: Qt.ImhEmailCharactersOnly | Qt.ImhNoAutoUppercase
        onTextEdited: root.addressEdited()
        onActiveFocusChanged: if (!activeFocus) root.leaveAddress()
        onAccepted: root.browser ? root.submit() : passwordField.forceActiveFocus()
      }

      TextField {
        id: passwordField
        width: parent.width
        visible: !root.browser
        password: true
        placeholderText: root.service.secret || ""
        onAccepted: root.submit()
      }

      Column {
        width: parent.width
        spacing: Style.space(8)
        visible: root.asksUser

        ServerRow {
          id: imapRow
          width: parent.width
          visible: root.other
          label: "IMAP server"
          hint: "imap.example.com"
          onEdited: root.serversEdited()
          onAccepted: root.submit()
        }

        ServerRow {
          id: smtpRow
          width: parent.width
          visible: root.other
          label: "SMTP server"
          hint: "smtp.example.com"
          onEdited: root.serversEdited()
          onAccepted: root.submit()
        }

        Row {
          width: parent.width
          spacing: Style.space(8)

          Label { id: userLabel; anchors.verticalCenter: parent.verticalCenter; text: root.provider === "icloud" ? "iCloud address" : "User name" }
          TextField {
            id: userField
            width: parent.width - userLabel.width - parent.spacing
            placeholderText: root.provider === "icloud" ? "you@icloud.com" : "Only if it is not the address"
            inputMethodHints: Qt.ImhEmailCharactersOnly | Qt.ImhNoAutoUppercase
            onTextEdited: root.userEdited()
            onAccepted: root.submit()
          }
        }
      }

      Text {
        textFormat: Text.PlainText
        width: parent.width
        visible: root.app.signInError.length > 0
        wrapMode: Text.WordWrap
        color: Commons.Color.urgent
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.bodySmall
        text: root.app.signInError
      }

      Flow {
        width: parent.width
        spacing: Style.space(10)
        visible: root.browser && !root.refused

        Button {
          bordered: true
          focusable: true
          visible: root.app.busy || !root.app.signInPage
          text: root.app.busy ? "Signing in…" : root.app.grantedFor ? "Continue as " + root.app.grantedFor : "Sign in with Microsoft"
          onClicked: if (root.app.grantedFor) root.app.finishSignIn(); else root.submit()
        }

        Button {
          bordered: true
          focusable: true
          visible: root.app.signInPage.length > 0
          text: "Open the page again"
          onClicked: Qt.openUrlExternally(root.app.signInPage)
        }

        Button {
          visible: !root.app.busy && (root.app.signInPage.length > 0 || root.app.grantedFor.length > 0)
          text: "Cancel"
          onClicked: { root.app.signInError = ""; root.app.stopSignIn() }
        }
      }

      Row {
        spacing: Style.space(10)
        visible: !root.browser && !root.refused

        Button {
          bordered: true
          focusable: true
          text: root.app.busy ? "Signing in…" : "Sign in"
          onClicked: root.submit()
        }

        Button {
          visible: !!root.service.link
          text: "Create an app password " + "\u{f03cc}"
          foreground: Commons.Color.accent
          tooltipText: root.service.link ? root.service.link.replace("https://", "") : ""
          onClicked: Qt.openUrlExternally(root.service.link)
        }
      }

      Note {
        visible: root.app.grantedFor.length > 0 && !root.app.busy && !root.app.signInError
        text: "Microsoft signed you in as " + root.app.grantedFor + "." + (root.app.accounts.some(function(a) {
          return a.email.toLowerCase() === root.app.grantedFor.toLowerCase()
        }) ? " Continuing replaces the way this account signs in now." : "")
      }

      Note {
        visible: root.waiting
        text: root.app.signInPage ? "Finish signing in in your browser; Omamail goes on by itself."
          : "Add your Google account in the window that opened; Omamail goes on by itself."
      }

      Note {
        topPadding: Style.space(10)
        visible: google.visible && !root.waiting
        text: "Or without a password: sign in to Google in your desktop's Online Accounts, and Omamail opens your mail with that."
      }

      Flow {
        id: google
        width: parent.width
        spacing: Style.space(10)
        visible: root.provider === "gmail" && !root.refused

        Repeater {
          model: root.app.knownOnline ? [] : root.online
          delegate: Button {
            required property var modelData
            bordered: true
            focusable: true
            text: modelData.attention ? "Sign in to " + modelData.email + " again" : "Use " + modelData.email
            onClicked: if (modelData.attention) root.app.openOnline(); else root.app.signInOnline(modelData)
          }
        }

        Button {
          bordered: true
          focusable: true
          visible: !root.app.knownOnline
          text: "Sign in with Google"
          onClicked: root.app.openOnline()
        }

        Button {
          visible: !!root.app.knownOnline
          text: "Cancel"
          onClicked: root.app.stopSignIn()
        }
      }

      Button {
        visible: root.app.accounts.length > 0
        text: "Saved accounts"
        onClicked: root.app.manageAccounts()
      }
    }
  }
}
