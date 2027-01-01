pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Format.js" as Fmt
import "Keys.js" as KeyTable
import "Providers.js" as Providers
import "components"

// Omamail: a three-pane mail window hosted by omarchy-shell as a panel
// plugin. The shell loads this file on summon and unloads it on hide, so
// nothing (window, backend process, IMAP connections) lingers while closed.
Item {
  id: mailApp

  readonly property string pluginId: "reavann.omamail"

  // ---- host lifecycle ------------------------------------------------------
  property var shell: null
  property bool opened: false
  property bool closingFromHost: false

  function open(payloadJson) {
    closingFromHost = false
    opened = true
    // A close still waiting for the backend is off.
    ++closing
    window.visible = true
    var target = null, link = ""
    try {
      var p = payloadJson ? JSON.parse(String(payloadJson)) : null
      if (p && p.account && p.folder === "INBOX" && p.uidvalidity > 0) target = p
      if (p && typeof p.mailto === "string" && Fmt.linkKind(p.mailto) === "mail") link = p.mailto
    } catch (e) {}
    if (target) {
      if (backend.session) routeTarget(target)
      else pendingTarget = target
    } else if (link) {
      if (backend.session) openMailLink(link)
      else pendingLink = link
    }
    Qt.callLater(focusList)
  }

  // The host unloads the window right after this. The mail being written is
  // with the backend already, up to the last moment's typing.
  function close() {
    if (draft) holdDraft()
    closingFromHost = true
    opened = false
    window.visible = false
    closingFromHost = false
  }

  // Also runs from inside the window's own visibility change: showing it
  // again right there can leave it unmapped while it reports visible, so
  // the window comes back once that handler has returned.
  function requestClose() {
    if (sending || busy || confirming) { Qt.callLater(showWindow); return }
    if (!draftDirty()) {
      if (draft) closeDraft()
      return hideWindow()
    }
    // The backend hands it to the next window, and saves it to Drafts when
    // that takes a while.
    var mine = ++closing
    holdDraft(function(ok) {
      if (mine !== closing) return
      if (ok) return hideWindow()
      Qt.callLater(showWindow)
      askConfirm("This message cannot be kept. Discard it and close Omamail?", "Discard", function() { closeDraft(); hideWindow() })
    })
  }

  function showWindow() {
    if (opened) window.visible = true
  }

  function hideWindow() {
    if (shell && typeof shell.hide === "function") shell.hide(pluginId)
    else close()
  }

  // ---- state ---------------------------------------------------------------
  // Bold in the shell's face, for everything but the mail itself.
  readonly property int boldWeight: boldFace.weight
  BoldWeight { id: boldFace; font.family: Style.font.family }

  // Built by install.sh outside the plugin's git checkout (see there).
  readonly property string backendPath: Quickshell.env("HOME") + "/.local/lib/omamail/omamail"
  readonly property string installScript: decodeURIComponent(String(Qt.resolvedUrl("install.sh")).replace(/^file:\/\//, ""))
  property bool backendReady: false

  // `omarchy plugin add` only clones; the backend is built by install.sh.
  // Without it, say so instead of restarting a missing binary forever.
  Process {
    command: ["test", "-x", mailApp.backendPath]
    running: true
    onExited: function(code) {
      if (code === 0) {
        mailApp.backendReady = true
      } else {
        mailApp.phase = "setup"
      }
    }
  }

  property Backend backend: Backend {
    binary: mailApp.backendReady ? mailApp.backendPath : ""
    onChanged: function(folder) { mailApp.onServerChange(folder) }
    onStage: function(name) { if (mailApp.loadingList || mailApp.loadingView) mailApp.syncStage = name }
    onUnsent: mailApp.onUnsent()
    onUnfiled: function(message) { mailApp.flash("Sent, but no copy could be kept in Sent: " + message) }
    onGranted: function(address, error) { mailApp.onGranted(address, error) }
    onReady: mailApp.start()
    onFailed: function(message) {
      mailApp.busy = false
      mailApp.signInPage = ""; mailApp.grantedFor = ""; mailApp.askingOnline = false
      if (mailApp.sending) mailApp.sendError = "Delivery unknown: the backend stopped. Check Sent before retrying."
      else if (mailApp.saving) mailApp.sendError = "The backend stopped while saving. Check Drafts before saving again."
      mailApp.sending = false
      mailApp.saving = false
      ++mailApp.closing
      mailApp.showWindow()
      mailApp.phase = "loading"
      mailApp.resetMailbox()
      mailApp.flash(message)
    }
  }

  property string phase: "loading"   // loading | setup | signin | accounts | mail | settings
  property string email: ""
  property var accounts: []
  property string accountId: ""
  // The account being opened, until the backend has answered.
  property string switchingTo: ""
  readonly property string serviceName: Providers.serviceName(accounts.find(function(a) { return a.id === accountId }))
  property bool configured: false
  property string loginAddress: ""
  property string signInError: ""
  property bool busy: false
  // Signing in with Microsoft: whether the backend can, the page that is open
  // in the browser meanwhile, and whom it let in.
  property bool microsoft: false
  property string signInPage: ""
  property string signInHint: ""
  property int signInSeq: 0
  property string grantedFor: ""
  // The Google accounts in the desktop's Online Accounts. knownOnline: the ones
  // there when its window was opened to add one; null when nobody waits for it.
  property var onlineAccounts: []
  property var knownOnline: null
  property bool askingOnline: false
  property var pendingTarget: null
  // A mail link from another program, until the account is known.
  property string pendingLink: ""

  property var folders: []
  property string folder: "INBOX"
  readonly property var currentFolder: folderByPath(folder)
  readonly property string folderRole: roleOf(folder)
  readonly property string folderName: currentFolder ? currentFolder.name : folder
  // Of the message the reader's buttons act on: one opened from its
  // conversation is not in the folder listed.
  readonly property string viewRole: view ? roleOf(viewFolder) : folderRole
  readonly property bool canArchive: viewRole === "inbox" || viewRole === ""
  readonly property bool canRestore: viewRole === "trash" || viewRole === "junk"
  readonly property bool canReport: ["trash", "junk", "sent", "drafts"].indexOf(viewRole) < 0

  property ListModel messages: ListModel {}
  property int total: 0
  property bool loadingList: false
  property bool loadingMore: false
  property string listError: ""
  property string query: ""
  // The selection is tracked by UID; `cursor` is only its current row.
  property int selectedUid: -1
  property int cursor: -1
  property int listToken: 0
  property int listValidity: 0
  // False until this session's list reply confirms the mailbox. Saved rows
  // are visible before that, but changing them (star, move) waits until confirmed.
  property bool listLive: false
  property bool refreshPending: false
  // What the list is waiting on ("connecting", "checking", "searching"),
  // and what the last check found ("3 new", "Up to date") for a moment.
  property string syncStage: ""
  property string syncNote: ""
  // Rows with a UID above this arrived with the last check and are
  // highlighted for a moment; -1 when none are.
  property int freshAbove: -1

  property var view: null
  property string viewFolder: ""
  // UIDVALIDITY the open message was fetched under. Later actions send this,
  // not whatever the list learned afterwards.
  property int viewValidity: 0
  property bool loadingView: false
  property string viewError: ""
  property int viewToken: 0
  property bool currentFlagged: false
  // The row being opened, so the reader can show its subject and sender
  // while the body is on its way.
  property var preview: null
  // Bodies the backend holds in memory ("folder:uidvalidity:uid"), newest
  // last: these open without the selection delay.
  property var warm: []

  // The conversation the open message belongs to, in All Mail: {folder,
  // uidvalidity, self, messages, home}. `home` is the message in the folder
  // listed, whose number in All Mail is `self`. Null when it is alone.
  property var conversation: null
  // The message being fetched: {folder, uid, uidvalidity, inThread}, the
  // last for one that was opened from its conversation.
  property var opening: null

  property var draft: null
  property bool sending: false
  property bool saving: false
  // Counts closes and reopens, so a late answer closes nothing.
  property int closing: 0
  property string sendError: ""
  property bool confirming: false
  property var confirmAction: null

  property string status: ""
  property string hoveredLink: ""
  // The backend's id for the last move while it can be undone (z), else 0.
  property int undoId: 0
  // A message to select once the next list reply for `pendingSelectFolder`
  // has it (after an undo).
  property int pendingSelectUid: -1
  property string pendingSelectFolder: ""
  property int pendingSelectValidity: 0
  readonly property UpdateCheck updates: UpdateCheck { runningVersion: mailApp.version }
  property bool aboutOpen: false
  // "move" or "go" while a folder is being chosen (FolderPicker.qml).
  property string pickerMode: ""
  // The message it was opened for; null for the marked ones.
  property var pickerTarget: null
  // UIDs of the rows marked for a bulk action, in the folder shown. Always
  // reassigned, never edited in place, so the rows repaint.
  property var marked: []
  property string version: ""
  // The backend's normalized settings.json; the defaults until it answers.
  property var settings: KeyTable.defaultSettings()
  // Until the backend has answered, an open neither marks the message read
  // nor fetches its images: the user's choice is not known yet.
  property bool settingsLoaded: false
  // {folder, uid}: the open message, unread, that is to be marked read once
  // the settings allow it (later, after a delay, or now they are known).
  property var markPending: null
  // Setting key to {value, seq}: what was last asked to be saved and has
  // no answer yet. A second change made before the answer builds on it
  // (pendingOr), or it would undo the first one.
  property var pendingSettings: ({})
  property int settingsSeq: 0

  // `undo`: offer that move back for as long as the message shows.
  function flash(text, undo) {
    status = text
    undoId = undo || 0
    statusTimer.interval = undoId ? 8000 : 4000
    statusTimer.restart()
  }

  function handleError(message, code) {
    if (code === "auth" || code === "not_configured") {
      if (phase !== "mail" || busy) return
      loginAddress = email
      configured = false
      signInError = message
      phase = "signin"
      return
    }
    flash(message)
  }

  // ---- account -------------------------------------------------------------
  function start() {
    backend.request("status", {}, function(ok, data) {
      if (!ok) { phase = "signin"; signInError = data; return }
      applyAccount(data)
      var target = pendingTarget, link = pendingLink
      pendingTarget = null
      var held = configured && !draft ? data.held : null
      if (held && (target || link)) {
        // The mail kept from the last window makes way for what this one
        // was opened for, once it is safe in Drafts.
        pendingLink = ""
        loadMailbox()
        function kept(ok, error) {
          if (!ok) {
            if (!draft) { restoreDraft(held); sendError = "Not saved: " + error }
            return
          }
          backend.request("hold", { draft: null, composer: held.composer })
          flash("Your draft is in Drafts")
          if (target) routeTarget(target)
          else openMailLink(link)
        }
        return data.held_saved ? kept(true) : backend.request("save_draft", held, kept)
      }
      if (held) restoreDraft(held, data.held_saved)
      if (target && !draft && routeTarget(target, true)) return
      loadMailbox()
      if (target && draft) routeTarget(target)
      else openPendingLink()
    })
  }

  // From another program, once there is an account to write from.
  function openPendingLink() {
    var link = pendingLink
    if (!link || !configured) return
    pendingLink = ""
    openMailLink(link)
  }

  function resetMailbox() {
    openTimer.stop(); statusTimer.stop(); markTimer.stop(); threadTimer.stop()
    ++listToken; dropView(); viewFolder = ""; viewValidity = 0; currentFlagged = false
    messages.clear(); marked = []; folders = []; folder = "INBOX"; setQuery("")
    loadingList = false; loadingMore = false; listError = ""; listValidity = 0; listLive = false
    syncStage = ""; syncNote = ""; freshAbove = -1; preview = null; warm = []
    total = 0; selectedUid = -1; cursor = -1; refreshPending = false
    undoId = 0; pendingSelectUid = -1; pendingSelectFolder = ""; pendingSelectValidity = 0; markPending = null
    pendingSettings = ({})
    status = ""; hoveredLink = ""; aboutOpen = false; pickerMode = ""; confirming = false; confirmAction = null
  }

  function applyAccount(data) {
    if (backend.session !== data.session) resetMailbox()
    backend.session = data.session
    accountId = data.account || ""; accounts = data.accounts; email = data.email || ""
    microsoft = data.microsoft === true; signInPage = ""; grantedFor = ""; knownOnline = null
    // An answer of the session before never comes.
    askingOnline = false
    version = data.version; configured = data.configured; signInError = data.error || ""
    loginAddress = email
    phase = configured ? "mail" : "signin"
    if (configured) {
      pollTimer.restart()
      loadSettings()
    }
  }

  // ---- settings ------------------------------------------------------------
  // A failed read keeps what the window has (the defaults, the first time:
  // 1.5.1's behaviour, as with no settings file).
  function loadSettings() {
    backend.request("settings", {}, function(ok, data) {
      if (ok && data && typeof data === "object") settings = data
      settingsKnown()
    })
  }

  // The first answer decides about a message opened while waiting for it:
  // it is marked as chosen, and its blocked images load if they always do.
  function settingsKnown() {
    if (settingsLoaded) return
    settingsLoaded = true
    scheduleMark()
    if (settings.remoteImages === "always") loadImages()
  }

  // The value a new change to `key` starts from: the one still being saved,
  // else `current` (the stored one).
  function pendingOr(key, current) {
    var p = pendingSettings[key]
    return p ? p.value : current
  }

  function saveSetting(key, value, done) {
    var seq = ++settingsSeq
    var pending = {}
    for (var k in pendingSettings) pending[k] = pendingSettings[k]
    pending[key] = {value: value, seq: seq}
    pendingSettings = pending
    backend.request("set_setting", {key: key, value: value}, function(ok, data) {
      // Only the latest request for a key settles it. A failed one is
      // dropped too, so the stored value shows again.
      if (pendingSettings[key] && pendingSettings[key].seq === seq) {
        var left = {}
        for (var k in pendingSettings) if (k !== key) left[k] = pendingSettings[k]
        pendingSettings = left
      }
      if (ok && data && typeof data === "object") {
        settings = data
        settingsKnown()
        flash("Saved")
      } else {
        ok = false
        flash(typeof data === "string" && data.length > 0 ? data : "Could not save the setting")
      }
      if (done) done(ok)
    })
  }

  // Shown over the mailbox, which stays loaded and keeps refreshing.
  // Keys come to the screen from here, not from the search field.
  function openSettings() {
    if (phase !== "mail" || busy || confirming || draft) return
    aboutOpen = false
    pickerMode = ""
    phase = "settings"
    keySink.forceActiveFocus()
  }

  function mailboxLive() {
    return phase === "mail" || phase === "settings"
  }

  function loadMailbox() {
    if (!configured) return
    loadList(true)
    loadFolders()
  }

  function manageAccounts() {
    if (busy || confirming) return
    if (sending) return flash("Wait for sending to finish")
    signInError = ""; phase = "accounts"
  }

  function backToMailbox() {
    if (busy) return
    phase = configured ? "mail" : "signin"
    loginAddress = email; signInError = ""
  }

  function loginForm(address) {
    loginAddress = address; signInError = ""; phase = "signin"
  }

  // Keep the editor mounted and its text intact until the change succeeds.
  // discard: the draft open belongs to the account that is left.
  function changeAccount(cmd, args, discard, after, onFailure) {
    if (busy || sending || saving || confirming) return
    function run() {
      busy = true; signInError = ""; switchingTo = cmd === "select" ? args.account : ""
      backend.request(cmd, args, function(ok, data) {
        busy = false; switchingTo = ""
        if (!ok) { signInError = data; flash(data); if (onFailure) onFailure(); return }
        if (discard && draft) closeDraft()
        applyAccount(data)
        if (after) after()
        else loadMailbox()
        openPendingLink()
      })
    }
    if (cmd === "remove") {
      var row = accounts.find(function(a) { return a.id === args.account })
      if (!row) return
      askConfirm("Remove " + row.email + " from Omamail? Its saved sign-in and local mail data will be removed."
          + (discard && draft ? " The current draft will be discarded." : ""), "Remove", run)
    } else if (discard) afterDraft("Save this draft and change account?", run, true)
    else run()
  }

  function openAccount(id) {
    if (id === accountId || !accounts.some(function(a) { return a.id === id })) return
    if (sending) return flash("Wait for sending to finish")
    changeAccount("select", {account: id}, true)
  }

  // Round and round, in the order of the list.
  function openAccountBy(step) {
    var at = accounts.findIndex(function(a) { return a.id === accountId })
    if (at >= 0) openAccount(accounts[(at + step + accounts.length) % accounts.length].id)
  }

  function signIn(address, password, server) {
    login(address, {email: address, password: password, server: server})
  }

  function login(address, args) {
    changeAccount("login", args, !!draft && draft.owner !== (accounts.find(function(a) {
      return a.email.toLowerCase() === address.trim().toLowerCase()
    }) || {}).id)
  }

  // Microsoft's page asks for the password, in the browser.
  function browseSignIn(address) {
    if (busy) return
    stopSignIn()
    signInError = ""; signInHint = address
    var seq = signInSeq
    backend.request("browse", {hint: address}, function(ok, data) {
      if (phase !== "signin" || seq !== signInSeq) return
      if (!ok) { signInError = data; return }
      signInPage = data.url
      Qt.openUrlExternally(data.url)
    })
  }

  function onGranted(address, error) {
    if (!signInPage) return
    signInPage = ""; signInError = error
    if (error) return
    grantedFor = address
    // Someone else than asked for, or an account that signs in another way
    // so far: not without a click.
    var same = function(a) { return a.toLowerCase() === address.toLowerCase() }
    var saved = accounts.find(function(a) { return same(a.email) })
    if (signInHint && !same(signInHint) || saved && saved.sign_in !== "microsoft") return
    finishSignIn()
  }

  // Again after a refusal too: what the browser brought stays good.
  function finishSignIn() {
    login(grantedFor, {microsoft: true})
  }

  function stopSignIn() {
    ++signInSeq
    knownOnline = null
    if (!signInPage && !grantedFor) return
    signInPage = ""; grantedFor = ""
    backend.request("stop_browsing", {})
  }

  function lookOnline() {
    if (askingOnline) return
    askingOnline = true
    backend.request("online_accounts", {}, function(ok, found) {
      askingOnline = false
      onlineAccounts = ok ? found : []
      var fresh = knownOnline && phase === "signin" && !busy && onlineAccounts.find(function(a) {
        return !a.attention && knownOnline.indexOf(a.id) < 0
      })
      if (fresh) signInOnline(fresh)
    })
  }

  function signInOnline(account) {
    knownOnline = null
    login(account.email, {online: account.id})
  }

  // The desktop's own window signs in to Google; lookOnline() sees it happen.
  function openOnline() {
    signInError = ""
    var seq = signInSeq
    backend.request("open_online_accounts", {}, function(ok, data) {
      if (phase !== "signin" || seq !== signInSeq) return
      if (!ok) { signInError = data; return }
      knownOnline = onlineAccounts.filter(function(a) { return !a.attention }).map(function(a) { return a.id })
    })
  }

  function routeTarget(target, starting) {
    if (busy || sending || saving || confirming || !accounts.some(function(a) { return a.id === target.account })) return false
    var switching = target.account !== accountId || !configured
    function show() {
      if (target.account !== accountId || !configured) {
        if (starting || switching) loadMailbox()
        return
      }
      phase = "mail"
      showMessage(target.folder, target.uid, true, target.uidvalidity)
      if (starting || switching) loadFolders()
    }
    if (switching) changeAccount("select", {account:target.account}, true, show, starting ? loadMailbox : null)
    else afterDraft("Save this draft and open the notification?", show)
    return true
  }

  // ---- folders -------------------------------------------------------------
  function folderByPath(path) {
    for (var i = 0; i < folders.length; i++) if (folders[i].path === path) return folders[i]
    return null
  }

  function roleOf(path) {
    var f = folderByPath(path)
    return f && f.role ? f.role : ""
  }

  function loadFolders() {
    backend.request("folders", {}, function(ok, data, code) {
      if (!ok) return handleError(data, code)
      folders = data
    })
  }

  function setUnread(path, compute) {
    var next = []
    for (var i = 0; i < folders.length; i++) {
      var f = folders[i]
      if (f.path === path) f = { path: f.path, name: f.name, role: f.role, unread: Math.max(0, compute(f.unread)) }
      next.push(f)
    }
    folders = next
  }

  function adjustUnread(path, delta) {
    setUnread(path, function(n) { return n + delta })
  }

  function selectFolder(path) {
    if (draft) return
    // Re-selecting the open folder refreshes in place. A different folder,
    // or the first paint, starts from the saved headers.
    var keep = path === folder && query.length === 0 && messages.count > 0
    folder = path
    marked = []
    setQuery("")
    dropView()
    loadList(!keep)
  }

  function selectFolderBy(step) {
    if (folders.length === 0) return
    var i = 0
    for (; i < folders.length; i++) if (folders[i].path === folder) break
    var next = (i + step + folders.length) % folders.length
    selectFolder(folders[next].path)
  }

  // ---- message list --------------------------------------------------------
  // In Sent and Drafts every mail is from the user, so those rows show who
  // it is to.
  function flatten(m) {
    var own = ["sent", "drafts"].indexOf(roleOf(folder)) >= 0
    return {
      uid: m.uid,
      fromName: !own ? Fmt.person(m.from[0]) : m.to && m.to.length > 0 ? "To: " + Fmt.people(m.to) : "(no recipient)",
      fromEmail: !own && m.from.length > 0 ? m.from[0].email : "",
      subject: m.subject,
      timestamp: m.timestamp,
      seen: m.seen,
      flagged: m.flagged,
      attachment: m.attachment
    }
  }

  function sameRow(a, b) {
    return a.uid === b.uid && a.seen === b.seen && a.flagged === b.flagged && a.subject === b.subject
      && a.fromName === b.fromName && a.timestamp === b.timestamp && a.attachment === b.attachment
  }

  // A plain copy of a model row, to merge with new rows.
  function rowAt(i) {
    var r = messages.get(i)
    return { uid: r.uid, fromName: r.fromName, fromEmail: r.fromEmail, subject: r.subject,
      timestamp: r.timestamp, seen: r.seen, flagged: r.flagged, attachment: r.attachment }
  }

  // The lowest and highest UID loaded. Rows are shown by date, but pages
  // are fetched by UID, so "older" and "newer" are asked of these.
  function uidRange(rows) {
    var lo = -1, hi = -1
    for (var i = 0; i < rows.length; i++) {
      if (lo < 0 || rows[i].uid < lo) lo = rows[i].uid
      if (rows[i].uid > hi) hi = rows[i].uid
    }
    return { lo: lo, hi: hi }
  }

  function loadedRows() {
    var rows = []
    for (var i = 0; i < messages.count; i++) rows.push(rowAt(i))
    return rows
  }

  // Updates the model in place, so a refresh keeps the scroll position and
  // only repaints rows that changed. Newest first by arrival time, like
  // Gmail: mail moved back into a folder gets a new UID but keeps its date.
  function applyRows(rows) {
    rows.sort(function(a, b) { return b.timestamp - a.timestamp || b.uid - a.uid })
    for (var i = 0; i < rows.length; i++) {
      if (i < messages.count) {
        if (!sameRow(messages.get(i), rows[i])) messages.set(i, rows[i])
      } else {
        messages.append(rows[i])
      }
    }
    if (messages.count > rows.length) messages.remove(rows.length, messages.count - rows.length)
    pruneMarks()
  }

  function syncCursor() {
    cursor = selectedUid >= 0 ? indexOfUid(selectedUid) : -1
  }

  function setQuery(text) {
    query = text
    if (listView() && listView().searchField.text !== text) listView().searchField.text = text
  }

  // reset: a different folder or query. Saved headers paint first, then the
  // server page replaces them. A refresh (reset false) keeps older rows
  // loaded in this session when UIDVALIDITY still matches. quiet: a
  // background refresh, whose failure is not worth a message.
  function loadList(reset, quiet) {
    var token = ++listToken
    var fromServer = false
    if (reset) {
      pendingSelectUid = -1
      marked = []
      messages.clear()
      total = 0
      selectedUid = -1
      cursor = -1
      listValidity = 0
      listLive = false
    }
    loadingMore = false
    // A background refresh keeps a shown error until it succeeds.
    if (!quiet) listError = ""
    loadingList = true
    var searching = query.length > 0
    if (syncStage !== "connecting") syncStage = searching ? "searching" : "checking"
    if (reset && !searching) {
      backend.request("cached", { folder: folder }, function(ok, data) {
        if (token !== listToken || fromServer) return
        if (!ok || !data || !data.messages || data.messages.length === 0) return
        var rows = []
        for (var i = 0; i < data.messages.length; i++) rows.push(flatten(data.messages[i]))
        applyRows(rows)
        total = data.total || rows.length
        if (data.uidvalidity) listValidity = data.uidvalidity
        syncCursor()
      })
    }
    backend.request(searching ? "search" : "list", { folder: folder, query: query }, function(ok, data, code) {
      if (token !== listToken) return
      fromServer = true
      loadingList = false
      syncStage = ""
      runPendingRefresh()
      if (!ok) {
        if (quiet) return
        listError = data
        return handleError(data, code)
      }
      listError = ""
      var rows = []
      for (var i = 0; i < data.messages.length; i++) rows.push(flatten(data.messages[i]))
      // Saved rows are not scrollback. Keep older rows only when this
      // session already confirmed the mailbox, and the new page reaches them.
      var shownValidity = listValidity
      var confirmed = listLive
      var oldest = uidRange(rows).lo
      var overlaps = rows.length > 0 && messages.count > 0 && oldest <= uidRange(loadedRows()).hi
      var sameMailbox = shownValidity !== 0 && data.uidvalidity === shownValidity
      // A rebuilt mailbox reuses UIDs: marks from the old one mean other mail.
      if (shownValidity !== 0 && data.uidvalidity && data.uidvalidity !== shownValidity) marked = []
      var shownHi = messages.count > 0 && sameMailbox && !searching ? uidRange(loadedRows()).hi : -1
      if (!searching && !reset && confirmed && overlaps && sameMailbox) {
        for (var j = 0; j < messages.count; j++) {
          if (messages.get(j).uid < oldest) rows.push(rowAt(j))
        }
      }
      applyRows(rows)
      total = data.total
      if (data.uidvalidity) listValidity = data.uidvalidity
      listLive = true
      syncCursor()
      if (!searching) noteArrivals(rows, shownHi, quiet)
      if (pendingSelectUid >= 0 && !searching) {
        // Only in the mailbox the UID came from: a rebuilt one reuses UIDs.
        var restored = pendingSelectFolder === folder && data.uidvalidity === pendingSelectValidity
          ? indexOfUid(pendingSelectUid) : -1
        pendingSelectUid = -1
        if (restored >= 0) select(restored)
      }
    })
  }

  // Says what the check found. A background check speaks only when mail
  // arrived; a check the user waited for always answers.
  function noteArrivals(rows, shownHi, quiet) {
    var fresh = 0
    if (shownHi >= 0) for (var i = 0; i < rows.length; i++) if (rows[i].uid > shownHi) fresh++
    if (fresh > 0) {
      syncNote = fresh === 1 ? "1 new" : fresh + " new"
      freshAbove = shownHi
    } else if (!quiet) {
      syncNote = "Up to date"
    } else return
    noteTimer.restart()
  }

  function loadMore() {
    if (!listLive || loadingList || query.length > 0 || messages.count === 0 || messages.count >= total) return
    loadingList = true
    loadingMore = true
    syncStage = ""
    var token = ++listToken
    var before = uidRange(loadedRows()).lo
    backend.request("list", { folder: folder, before_uid: before }, function(ok, data, code) {
      if (token !== listToken) return
      loadingList = false
      loadingMore = false
      runPendingRefresh()
      if (!ok) return handleError(data, code)
      if (data.uidvalidity && listValidity !== 0 && data.uidvalidity !== listValidity) {
        return loadList(true)
      }
      var rows = loadedRows()
      for (var i = 0; i < data.messages.length; i++) {
        var m = data.messages[i]
        if (indexOfUid(m.uid) < 0) rows.push(flatten(m))
      }
      applyRows(rows)
      syncCursor()
      total = data.total
    })
  }

  // Closes the reader, and an open still on its way must not reopen it.
  function dropView() {
    ++viewToken
    endConversation()
    loadingView = false
    opening = null
    view = null
    viewError = ""
  }

  function search(text) {
    setQuery(text.trim())
    dropView()
    loadList(true)
    if (query.length > 0) focusList()
  }

  // The IDLE connection reports any change, including our own flag edits:
  // refresh what is cheap (one count, one page), not every folder.
  function onServerChange(changedFolder) {
    if (!mailboxLive()) return
    backend.request("unread", { folder: changedFolder }, function(ok, data) {
      if (ok) setUnread(changedFolder, function() { return data })
    })
    if (folder !== changedFolder || query.length > 0) return
    if (loadingList) refreshPending = true
    else loadList(false)
  }

  // A change that arrived while a page was loading is applied right after.
  function runPendingRefresh() {
    if (!refreshPending) return
    refreshPending = false
    var session = backend.session
    Qt.callLater(function() { if (session === backend.session && mailboxLive() && !mailApp.loadingList && mailApp.query.length === 0) mailApp.loadList(false) })
  }

  function refreshAll() {
    loadFolders()
    loadList(false)
    flash("Refreshed")
  }

  // ---- reading -------------------------------------------------------------
  // explicit: a click, which opens the row whatever the settings say.
  function select(index, explicit) {
    if (index < 0 || index >= messages.count) return
    cursor = index
    selectedUid = messages.get(index).uid
    opening = null
    // Moving alone opens nothing, and the reader closes rather than show a
    // message other than the row the action keys now act on.
    if (!explicit && !settings.openOnMove) {
      openTimer.stop()
      if (!(view && viewFolder === folder && view.uid === selectedUid)) dropView()
      return
    }
    // A body already in memory opens at once; others wait a moment, so
    // skimming with j/k does not fetch every message passed.
    if (isWarm(folder, selectedUid, listValidity)) openCurrent(false)
    else openTimer.restart()
  }

  function moveCursor(step) {
    if (messages.count === 0) return
    var next = cursor < 0 ? 0 : Math.max(0, Math.min(messages.count - 1, cursor + step))
    if (next !== cursor) select(next)
    if (next >= messages.count - 3) loadMore()
  }

  function openCurrent(images) {
    if (cursor < 0 || cursor >= messages.count) return
    openTimer.stop()
    fetchMessage(folder, messages.get(cursor).uid, images === true)
  }

  // From a notification click: show that folder's list with the mail open.
  function showMessage(path, uid, force, validity) {
    openTimer.stop()
    // Do not queue a list or per-folder STATUS requests ahead of the opened mail.
    if (uid) fetchMessage(path, uid, false, validity)
    if (force || path !== folder || messages.count === 0) {
      folder = path
      marked = []
      setQuery("")
      loadList(true)
    }
    if (uid) {
      selectedUid = uid
      syncCursor()
    }
  }

  function rowFor(path, uid) {
    return path === folder ? indexOfUid(uid) : -1
  }

  // UIDVALIDITY to send with an action. An open message keeps the generation
  // it was fetched under; a row uses the list the server just confirmed.
  // Zero means "not confirmed", and the backend then skips the check.
  function generationFor(path, uid) {
    if (view && view.uid === uid && viewFolder === path && viewValidity) return viewValidity
    if (opening && opening.uid === uid && opening.folder === path && opening.uidvalidity) return opening.uidvalidity
    return path === folder ? listValidity : 0
  }

  // Saved rows look final, but archive, trash, and flags must wait until
  // the server list has confirmed them. An open message was fetched live,
  // but its seen and starred state still comes from the row: a toggle
  // (usesFlags) waits even then, or it would flip the saved value.
  // A list that failed is asked for again, or the wait would never end.
  function refuseStaleRow(usesFlags) {
    if (listLive || (view && !usesFlags)) return false
    if (!loadingList) loadList(false)
    flash("Updating the list…")
    return true
  }

  function fetchMessage(path, uid, images, expected) {
    var token = ++viewToken
    loadingView = true
    viewError = ""
    var validity = expected || generationFor(path, uid)
    var before = rowFor(path, uid)
    var inThread = threadIndexOf(path, uid)
    opening = { folder: path, uid: uid, uidvalidity: validity, inThread: inThread >= 0 }
    if (inThread < 0) endConversation()
    if (!images) {
      view = null
      viewValidity = 0
      markPending = null
      markTimer.stop()
      preview = before >= 0 ? { subject: messages.get(before).subject, fromName: messages.get(before).fromName,
        fromEmail: messages.get(before).fromEmail, timestamp: messages.get(before).timestamp }
        : inThread >= 0 ? threadPreview(inThread) : null
    }
    // A saved row may say "seen" for mail marked unread since.
    var unread = before < 0 || !listLive || !messages.get(before).seen
    var mark = unread && settingsLoaded && Fmt.markOnOpen(settings.markRead)
    var withImages = images || (settingsLoaded && settings.remoteImages === "always")
    // The backend never marks an open that fetches images.
    var markSent = mark && !withImages
    backend.request("open", { folder: path, uid: uid, images: withImages, mark: mark, uidvalidity: validity }, function(ok, data, code) {
      if (token !== viewToken) return
      loadingView = false
      opening = null
      syncStage = loadingList ? (syncStage === "connecting" ? "checking" : syncStage) : ""
      if (!ok) {
        preview = null
        viewError = data
        return handleError(data, code)
      }
      view = data
      viewFolder = path
      viewValidity = data.uidvalidity || validity
      preview = null
      if (!images) {
        markWarm(path, viewValidity, [uid])
        prefetchAround(path, uid, viewValidity)
      }
      var index = rowFor(path, uid)
      // Asked again: a message may have left the conversation meanwhile.
      var at = threadIndexOf(path, uid)
      currentFlagged = index >= 0 ? messages.get(index).flagged : at >= 0 ? conversation.messages[at].flagged : false
      if (markSent) setInThread(path, uid, "seen", true)
      if (!conversation && ["trash", "junk", "drafts"].indexOf(roleOf(path)) < 0) threadTimer.restart()
      if (!images && markSent && index >= 0 && !messages.get(index).seen) {
        messages.setProperty(index, "seen", true)
        adjustUnread(path, -1)
      }
      if (!images && unread && !markSent) {
        markPending = { folder: path, uid: uid }
        scheduleMark()
      }
      // Asked for before the settings said "always", which they now do.
      if (!withImages && settingsLoaded && settings.remoteImages === "always") loadImages()
    })
  }

  // Marks the open message read now, after the delay, or never, as the
  // settings say. Waits while they are not known.
  function scheduleMark() {
    if (!markPending || !settingsLoaded) return
    if (settings.markRead === "open") markOpenedMessage()
    else if (settings.markRead === "delay") markTimer.restart()
    else markPending = null
  }

  // Only the message still open: one the reader has left stays unread.
  function markOpenedMessage() {
    var p = markPending
    markPending = null
    if (!p || !view || view.uid !== p.uid || viewFolder !== p.folder) return
    var index = rowFor(p.folder, p.uid)
    if (index >= 0 && listLive && messages.get(index).seen) return
    backend.request("flag", { folder: p.folder, uids: [p.uid], flag: "seen", on: true, uidvalidity: generationFor(p.folder, p.uid) }, function(ok, data, code) {
      if (!ok) return handleError(data, code)
      setInThread(p.folder, p.uid, "seen", true)
      var at = rowFor(p.folder, p.uid)
      if (at >= 0 && !messages.get(at).seen) {
        messages.setProperty(at, "seen", true)
        adjustUnread(p.folder, -1)
      }
    })
  }

  // A manual read or unread toggle wins over a mark still to come.
  function cancelPendingMark(path, uids) {
    if (markPending && markPending.folder === path && uids.indexOf(markPending.uid) >= 0) {
      markPending = null
      markTimer.stop()
    }
  }

  // ---- conversation --------------------------------------------------------
  function endConversation() {
    threadTimer.stop()
    conversation = null
  }

  // Asked for once a message has stayed open for a moment, so passing by
  // with j and k asks for nothing.
  function loadThread() {
    if (!view || conversation || loadingView) return
    var home = { folder: viewFolder, uid: view.uid, uidvalidity: viewValidity }
    var token = viewToken
    backend.request("thread", home, function(ok, data) {
      if (!ok || token !== viewToken || !data || !data.messages || data.messages.length < 2) return
      conversation = { folder: data.folder, uidvalidity: data.uidvalidity, self: data.self, messages: data.messages, home: home }
    })
  }

  function threadIndexOf(path, uid) {
    if (!conversation) return -1
    var home = conversation.home
    if (path === home.folder && uid === home.uid) uid = conversation.self
    else if (path !== conversation.folder) return -1
    for (var i = 0; i < conversation.messages.length; i++) if (conversation.messages[i].uid === uid) return i
    return -1
  }

  // The place of the open message in it, or -1.
  function threadIndex() {
    return view ? threadIndexOf(viewFolder, view.uid) : -1
  }

  function threadPreview(index) {
    var m = conversation.messages[index]
    return { subject: m.subject, fromName: Fmt.person(m.from[0]), fromEmail: m.from.length > 0 ? m.from[0].email : "", timestamp: m.timestamp }
  }

  function setThread(list) {
    var c = conversation
    conversation = { folder: c.folder, uidvalidity: c.uidvalidity, self: c.self, messages: list, home: c.home }
  }

  // `key`, seen or flagged, of a message has become `on`.
  function setInThread(path, uid, key, on) {
    var index = threadIndexOf(path, uid)
    if (index < 0 || conversation.messages[index][key] === on) return
    var list = conversation.messages.slice()
    var m = {}
    for (var k in list[index]) m[k] = list[index][k]
    m[key] = on
    list[index] = m
    setThread(list)
  }

  // The message that is in the folder listed is opened there, so that the
  // actions work on it as they do on its row.
  function openInThread(index) {
    if (!conversation || index < 0 || index >= conversation.messages.length) return
    openTimer.stop()
    var m = conversation.messages[index], home = conversation.home
    if (m.uid === conversation.self) fetchMessage(home.folder, home.uid, false, home.uidvalidity)
    else fetchMessage(conversation.folder, m.uid, false, conversation.uidvalidity)
  }

  function moveInThread(step) {
    var at = threadIndex()
    if (at >= 0) openInThread(at + step)
  }

  // A message of it has moved away. shown: it was open, and the reader goes
  // back to the folder's own, or closes if it was that one.
  function leaveThreadMessage(index, shown) {
    if (conversation.messages[index].uid === conversation.self) {
      if (shown) dropView()
      else endConversation()
      return
    }
    var list = conversation.messages.slice()
    list.splice(index, 1)
    setThread(list)
    for (var i = 0; shown && i < list.length; i++) if (list[i].uid === conversation.self) openInThread(i)
    if (list.length < 2) endConversation()
  }

  function warmKey(path, validity, uid) {
    return path + ":" + validity + ":" + uid
  }

  function isWarm(path, uid, validity) {
    return validity > 0 && warm.indexOf(warmKey(path, validity, uid)) >= 0
  }

  // Mirrors the backend's body cache, which keeps the last six.
  function markWarm(path, validity, uids) {
    if (!validity) return
    var next = warm.slice()
    for (var i = 0; i < uids.length; i++) {
      var key = warmKey(path, validity, uids[i])
      var at = next.indexOf(key)
      if (at >= 0) next.splice(at, 1)
      next.push(key)
    }
    warm = next.slice(Math.max(0, next.length - 6))
  }

  // Reads the next and the previous message ahead, so j and k show them
  // at once. Only for a list the server has confirmed.
  function prefetchAround(path, uid, validity) {
    var index = rowFor(path, uid)
    if (index < 0 || !listLive || !validity || validity !== listValidity) return
    var uids = []
    var around = [index + 1, index - 1]
    for (var i = 0; i < around.length; i++) {
      var n = around[i]
      if (n >= 0 && n < messages.count && !isWarm(path, messages.get(n).uid, validity)) uids.push(messages.get(n).uid)
    }
    if (uids.length === 0) return
    var session = backend.session
    backend.request("prefetch", { folder: path, uids: uids, uidvalidity: validity }, function(ok, data) {
      if (ok && session === backend.session && data && data.length) markWarm(path, validity, data)
    })
  }

  function indexOfUid(uid) {
    for (var i = 0; i < messages.count; i++) if (messages.get(i).uid === uid) return i
    return -1
  }

  // The message actions apply to: the one open in the reader, else the
  // selected row. Never just "whatever row the cursor is on".
  function target() {
    if (view) return { folder: viewFolder, uid: view.uid }
    // Its subject and sender are already shown, and it has no row.
    if (loadingView && opening && opening.inThread) return { folder: opening.folder, uid: opening.uid }
    if (cursor >= 0 && cursor < messages.count) return { folder: folder, uid: messages.get(cursor).uid }
    return null
  }

  function loadImages() {
    if (view && view.remote_images > 0 && !view.images_loaded && !loadingView) {
      flash("Loading images…")
      fetchMessage(viewFolder, view.uid, true)
    }
  }

  // ---- marks (bulk actions) ------------------------------------------------
  function isMarked(uid) {
    return marked.indexOf(uid) >= 0
  }

  // Marks never outlive their rows: whatever a refresh dropped is unmarked.
  function pruneMarks() {
    if (marked.length === 0) return
    var keep = []
    for (var i = 0; i < marked.length; i++) if (indexOfUid(marked[i]) >= 0) keep.push(marked[i])
    if (keep.length !== marked.length) marked = keep
  }

  function toggleMark() {
    if (cursor < 0 || cursor >= messages.count) return
    var uid = messages.get(cursor).uid
    if (isMarked(uid)) marked = marked.filter(function(u) { return u !== uid })
    else marked = marked.concat([uid])
  }

  function markAll() {
    var all = []
    for (var i = 0; i < messages.count; i++) all.push(messages.get(i).uid)
    marked = all
  }

  function clearMarks() {
    if (marked.length > 0) marked = []
  }

  // The marked rows still in the list, with their state when the action began.
  function markedRows() {
    var rows = []
    for (var i = 0; i < marked.length; i++) {
      var index = indexOfUid(marked[i])
      if (index >= 0) rows.push({ uid: marked[i], seen: messages.get(index).seen, flagged: messages.get(index).flagged })
    }
    return rows
  }

  function uidsOf(rows) {
    return rows.map(function(r) { return r.uid })
  }

  function messageCount(n) {
    return n + (n === 1 ? " message" : " messages")
  }

  function bulkSeen(rows) {
    var on = rows.some(function(r) { return !r.seen })
    var path = folder
    backend.request("flag", { folder: path, uids: uidsOf(rows), flag: "seen", on: on, uidvalidity: generationFor(path, rows[0].uid) }, function(ok, data, code) {
      if (!ok) return handleError(data, code)
      var changed = 0
      for (var i = 0; i < rows.length; i++) {
        var index = rowFor(path, rows[i].uid)
        setInThread(path, rows[i].uid, "seen", on)
        if (index >= 0 && messages.get(index).seen !== on) {
          messages.setProperty(index, "seen", on)
          changed++
        }
      }
      if (changed > 0) adjustUnread(path, on ? -changed : changed)
      flash("Marked " + rows.length + (on ? " as read" : " as unread"))
    })
  }

  function bulkStar(rows) {
    var on = !rows.every(function(r) { return r.flagged })
    var path = folder
    backend.request("flag", { folder: path, uids: uidsOf(rows), flag: "flagged", on: on, uidvalidity: generationFor(path, rows[0].uid) }, function(ok, data, code) {
      if (!ok) return handleError(data, code)
      for (var i = 0; i < rows.length; i++) {
        var index = rowFor(path, rows[i].uid)
        if (index >= 0) messages.setProperty(index, "flagged", on)
        setInThread(path, rows[i].uid, "flagged", on)
        if (view && view.uid === rows[i].uid && viewFolder === path) currentFlagged = on
      }
    })
  }

  // What a move is asked for with: a system folder by its role, or one of
  // the user's folders.
  function moveArgs(path, uids, role, label) {
    var args = { folder: path, uids: uids, uidvalidity: generationFor(path, uids[0]) }
    if (label) args.path = label.path
    else args.to = role
    return args
  }

  // What a move says when it is done. n: the messages of a batch, else 0.
  function moveDone(role, label, n, data) {
    var what = n > 0 ? " " + messageCount(n) : ""
    var done = label ? (data && data.copied ? "Added" : "Moved") + what + " to " + label.name
      : role === "trash" ? "Moved" + what + " to Trash" : role === "all" ? "Archived" + what
      : role === "junk" ? "Reported" + what + " as spam" : "Moved" + what + " to Inbox"
    // The first one archived may need a folder for it.
    if (data && data.made) loadFolders()
    var undo = data && data.undo ? data.undo : 0
    flash(undo ? done + " · z to undo" : done, undo)
  }

  function bulkMove(role, rows, label) {
    var path = folder
    var uids = uidsOf(rows)
    backend.request("move", moveArgs(path, uids, role, label), function(ok, data, code) {
      if (!ok) return handleError(data, code)
      if (data && data.copied) {
        marked = marked.filter(function(u) { return uids.indexOf(u) < 0 })
        return moveDone(role, label, rows.length, data)
      }
      var unseen = 0, gone = 0
      var selIndex = selectedUid >= 0 ? indexOfUid(selectedUid) : -1
      var above = 0, lostSelected = false
      for (var k = 0; k < rows.length; k++) {
        var at = rowFor(path, rows[k].uid)
        if (at < 0 || selIndex < 0) continue
        if (at < selIndex) above++
        else if (at === selIndex) lostSelected = true
      }
      for (var i = 0; i < rows.length; i++) {
        if (view && view.uid === rows[i].uid && viewFolder === path) dropView()
        var index = rowFor(path, rows[i].uid)
        if (index < 0) continue
        messages.remove(index)
        gone++
        if (!rows[i].seen) unseen++
        if (selectedUid === rows[i].uid) selectedUid = -1
      }
      total = Math.max(0, total - gone)
      if (unseen > 0) adjustUnread(path, -unseen)
      marked = marked.filter(function(u) { return uids.indexOf(u) < 0 })
      if (lostSelected) select(Math.min(selIndex - above, messages.count - 1))
      else syncCursor()
      moveDone(role, label, rows.length, data)
    })
  }

  function toggleSeen() {
    if (marked.length > 0) {
      var rows = markedRows()
      if (rows.length === 0) { marked = []; return }
      // A refused toggle changes nothing, the mark still to come included.
      if (refuseStaleRow(true)) return
      cancelPendingMark(folder, uidsOf(rows))
      return bulkSeen(rows)
    }
    var t = target()
    if (!t) return
    if (refuseStaleRow(true)) return
    cancelPendingMark(t.folder, [t.uid])
    var i = rowFor(t.folder, t.uid)
    var inThread = i >= 0 ? -1 : threadIndexOf(t.folder, t.uid)
    var on = i >= 0 ? !messages.get(i).seen : inThread >= 0 ? !conversation.messages[inThread].seen : false
    backend.request("flag", { folder: t.folder, uids: [t.uid], flag: "seen", on: on, uidvalidity: generationFor(t.folder, t.uid) }, function(ok, data, code) {
      if (!ok) return handleError(data, code)
      var index = rowFor(t.folder, t.uid)
      setInThread(t.folder, t.uid, "seen", on)
      if (index >= 0 && messages.get(index).seen !== on) {
        messages.setProperty(index, "seen", on)
        adjustUnread(t.folder, on ? -1 : 1)
      }
      flash(on ? "Marked as read" : "Marked as unread")
    })
  }

  function toggleStar() {
    if (marked.length > 0) {
      var rows = markedRows()
      if (rows.length === 0) { marked = []; return }
      if (refuseStaleRow(true)) return
      return bulkStar(rows)
    }
    var t = target()
    if (!t || refuseStaleRow(true)) return
    var i = rowFor(t.folder, t.uid)
    var inThread = i >= 0 ? -1 : threadIndexOf(t.folder, t.uid)
    var on = i >= 0 ? !messages.get(i).flagged : inThread >= 0 ? !conversation.messages[inThread].flagged : !currentFlagged
    backend.request("flag", { folder: t.folder, uids: [t.uid], flag: "flagged", on: on, uidvalidity: generationFor(t.folder, t.uid) }, function(ok, data, code) {
      if (!ok) return handleError(data, code)
      var index = rowFor(t.folder, t.uid)
      if (index >= 0) messages.setProperty(index, "flagged", on)
      setInThread(t.folder, t.uid, "flagged", on)
      if (view && view.uid === t.uid) currentFlagged = on
    })
  }

  // label: one of the user's folders, instead of a role.
  function moveCurrent(role, label) {
    var rows = marked.length > 0 ? markedRows() : []
    if (marked.length > 0 && rows.length === 0) { marked = []; return }
    var t = rows.length > 0 ? { folder: folder, uid: rows[0].uid } : target()
    if (!t) return
    var fromRole = roleOf(t.folder)
    if (role === "all" && fromRole !== "inbox" && fromRole !== "") return
    if (role === "trash" && fromRole === "trash") return
    if (role === "inbox" && fromRole !== "trash" && fromRole !== "junk") return
    if (role === "junk" && ["junk", "trash", "sent", "drafts"].indexOf(fromRole) >= 0) return
    // A marked batch waits for the live list even with a message open.
    if (refuseStaleRow(rows.length > 0)) return
    if (rows.length > 0) return bulkMove(role, rows, label)
    var i = rowFor(t.folder, t.uid)
    var wasUnseen = i >= 0 && !messages.get(i).seen
    backend.request("move", moveArgs(t.folder, [t.uid], role, label), function(ok, data, code) {
      if (!ok) return handleError(data, code)
      if (data && data.copied) return moveDone(role, label, 0, data)
      var index = rowFor(t.folder, t.uid)
      var open = view ? { folder: viewFolder, uid: view.uid } : loadingView && opening ? opening : null
      var shown = !!open && open.uid === t.uid && open.folder === t.folder
      var inThread = index < 0 ? threadIndexOf(t.folder, t.uid) : -1
      if (inThread >= 0) leaveThreadMessage(inThread, shown)
      else if (shown) dropView()
      if (index >= 0) {
        messages.remove(index)
        total = Math.max(0, total - 1)
        if (wasUnseen) adjustUnread(t.folder, -1)
        if (selectedUid === t.uid) {
          selectedUid = -1
          select(Math.min(index, messages.count - 1))
        } else {
          syncCursor()
        }
      }
      moveDone(role, label, 0, data)
    })
  }

  // In Spam it is the way back.
  function reportSpam() {
    var t = marked.length > 0 ? { folder: folder } : target()
    if (t) moveCurrent(roleOf(t.folder) === "junk" ? "inbox" : "junk")
  }

  // ---- choosing a folder ---------------------------------------------------
  function openPicker(mode) {
    if (phase !== "mail" || draft || busy || confirming) return
    if (folders.length === 0 && (mode === "move" || accounts.length < 2)) return
    if (mode === "move") {
      var t = marked.length > 0 ? { folder: folder } : target()
      if (!t || roleOf(t.folder) === "drafts" || refuseStaleRow(marked.length > 0)) return
      pickerTarget = marked.length > 0 ? null : t
    }
    aboutOpen = false
    pickerMode = mode
  }

  function pickerFolders(query) {
    if (pickerMode !== "move") {
      var others = accounts.filter(function(a) { return a.id !== accountId })
      return Fmt.matchFolders(folders.concat(others.map(function(a) {
        return { path: "account/" + a.id, name: a.email, role: "account", account: a.id }
      })), query)
    }
    var t = marked.length > 0 ? { folder: folder } : target()
    return Fmt.matchFolders(Fmt.labels(folders, t ? t.folder : folder), query)
  }

  function closePicker() {
    pickerMode = ""
    focusList()
  }

  function pickFolder(f) {
    var mode = pickerMode
    closePicker()
    if (!f) return
    if (mode === "move") {
      var t = marked.length > 0 ? null : target()
      var same = pickerTarget ? !!t && t.uid === pickerTarget.uid && t.folder === pickerTarget.folder : marked.length > 0
      if (!same) return flash("What you chose is no longer there")
      moveCurrent("", f)
    }
    else if (mode === "go" && f.account) openAccount(f.account)
    else if (mode === "go") selectFolder(f.path)
  }

  // The moved message gets a new UID where it lands, so the list is asked
  // for again rather than patched.
  // Not over the composer: its Esc and Ctrl+Enter shortcuts would still fire.
  function showAbout() {
    if (phase !== "mail" || draft) return
    aboutOpen = true
    keySink.forceActiveFocus()
  }

  function undoLast() {
    if (!undoId) return
    var id = undoId
    flash("Undoing…")
    backend.request("undo", { undo: id }, function(ok, data, code) {
      // "retry": the backend kept the move after a network error.
      if (!ok && code === "retry") return flash(data + " · z to try again", id)
      if (!ok) return handleError(data, code)
      flash("Undone")
      loadFolders()
      // The reader may show it where it no longer is (a copy leaves it there).
      if (!data.copied && view && viewFolder === data.from && data.moved && data.moved.indexOf(view.uid) >= 0) dropView()
      if (data.folder !== folder && data.from !== folder) return
      // Back where it was: select it again, as before it was moved. Search
      // results are only refreshed.
      if (query.length === 0 && data.folder === folder && data.uid && data.uidvalidity) {
        pendingSelectUid = data.uid
        pendingSelectFolder = folder
        pendingSelectValidity = data.uidvalidity
      }
      loadList(false)
    })
  }

  function saveAttachment(index, openAfter) {
    if (!view) return
    backend.request("attachment", { folder: viewFolder, uid: view.uid, index: index, open: openAfter, uidvalidity: generationFor(viewFolder, view.uid) }, function(ok, data, code) {
      if (!ok) return handleError(data, code)
      if (openAfter && !data.opened) flash("Saved " + data.path + " (not opened: this file type could run code)")
      else flash("Saved " + data.path)
    })
  }

  function openLink(link) {
    var kind = Fmt.linkKind(link)
    if (kind === "web") Qt.openUrlExternally(link)
    else if (kind === "mail") openMailLink(link)
  }

  // A mail link, from a message or from another program. It only fills in
  // the composer.
  function openMailLink(link) {
    if (!configured) { pendingLink = link; return }
    if (busy || sending || saving || confirming) return flash("Finish this first, then open the link again")
    afterDraft("Save this draft and write to " + (Fmt.mailto(link).to || "the new address") + "?", function() {
      phase = "mail"
      aboutOpen = false
      pickerMode = ""
      var start = Fmt.mailto(link)
      start.linked = true
      compose("new", start)
    })
  }

  // ---- composing -----------------------------------------------------------
  // Everything the composer starts from. `kind` heads it: new, reply,
  // forward or edit. `replaces` is the saved draft this one goes on with.
  // `composer` tells it apart from others the backend holds.
  function openComposer(d) {
    draft = { composer: d.composer || Date.now() + "-" + Math.floor(Math.random() * 1e9), kind: d.kind || "new", owner: d.owner || accountId, from: d.from || email,
      to: d.to || "", cc: d.cc || "", bcc: d.bcc || "", subject: d.subject || "", body: d.body || "", files: d.files || [],
      in_reply_to: d.in_reply_to || "", references: d.references || "", attachments: d.attachments || [],
      forward_folder: d.forward_folder || "", forward_uid: d.forward_uid || 0, uidvalidity: d.uidvalidity || 0,
      forward_take: d.forward_take === undefined ? null : d.forward_take, replaces: d.replaces || null, restored: d.restored === true,
      linked: d.linked === true }
  }

  // start: what a mail link fills in, for "new". In Drafts, answering a
  // mail means going on with it.
  function compose(mode, start) {
    if (draft) return
    sendError = ""
    // The signature is in the body the draft starts from, so a draft with
    // nothing typed is not taken for a changed one.
    var signature = Fmt.signatureFor(settings.signatures, email)
    if (mode === "new") {
      var d = start || {}
      return openComposer({ linked: d.linked, to: d.to, cc: d.cc, subject: d.subject, body: (d.body || "") + Fmt.withSignature("", signature) })
    }
    var t = view || mode === "edit" || folderRole === "drafts" ? target() : null
    if (!t) return
    if (roleOf(t.folder) === "drafts") mode = "edit"
    else if (mode === "edit") return
    // Its number and mailbox are what the next save replaces.
    if (mode === "edit" && refuseStaleRow()) return
    var validity = generationFor(t.folder, t.uid)
    backend.request("draft", { folder: t.folder, uid: t.uid, mode: mode, uidvalidity: validity }, function(ok, data, code) {
      if (!ok) return handleError(data, code)
      if (phase !== "mail" || draft || busy) return
      data.kind = mode === "reply_all" ? "reply" : mode
      if (mode === "edit") data.replaces = { folder: t.folder, uid: t.uid, uidvalidity: validity }
      else data.body = Fmt.withSignature(data.body, signature)
      if (mode !== "reply" && mode !== "reply_all" && data.attachments.length > 0) {
        data.forward_folder = t.folder; data.forward_uid = t.uid; data.uidvalidity = validity
      }
      openComposer(data)
      if (data.formatted) flash("Omamail writes plain text: saving keeps the words, not the formatting")
    })
  }

  // The mail kept from a window that closed. saved: Drafts has it like this.
  function restoreDraft(held, saved) {
    var d = {}
    for (var k in held) d[k] = held[k]
    d.restored = true
    openComposer(d)
    sendError = held.error ? "Not sent: " + held.error : ""
    flash("Draft restored")
    if (held.replaces) checkRestored(held.replaces, saved)
  }

  // It may have been finished on another device since.
  function checkRestored(ref, saved) {
    var key = draft.composer
    var before = JSON.stringify(composerLoader.item.fields())
    backend.request("draft_there", { draft: ref }, function(ok, there) {
      if (!ok || there || !draft || draft.composer !== key || sending || saving) return
      if (saved && !confirming && JSON.stringify(composerLoader.item.fields()) === before) {
        closeDraft()
        flash("The draft was sent, changed or deleted elsewhere")
      } else {
        sendError = "This draft is no longer in Drafts. It may have been sent from another device."
      }
    })
  }

  function onUnsent() {
    if (draft) return flash("A message could not be sent. It is kept as a draft.")
    backend.request("status", {}, function(ok, data) {
      if (ok && data.held && !draft) restoreDraft(data.held, data.held_saved)
    })
  }

  // Whether there is something in the composer to keep.
  function draftDirty() {
    var composer = composerLoader.item
    return !!draft && !!composer && composer.dirty
  }

  // Empties the composer, whatever is in it.
  function closeDraft() {
    var key = draft.composer
    holdTimer.stop()
    draft = null
    sendError = ""
    backend.request("hold", { draft: null, composer: key })
    Qt.callLater(focusList)
  }

  function draftEdited() {
    if (!sending) holdTimer.start()
  }

  // Leaves a copy of what is being written with the backend, which outlives
  // the window. done(ok), when given, says whether it has it.
  function holdDraft(done) {
    holdTimer.stop()
    var composer = composerLoader.item
    if (!draft || !composer || sending) { if (done) done(false); return }
    var held = composer.dirty ? composer.message() : null
    // One request to the backend is at most 1 MB.
    if (held && JSON.stringify(held).length > 300000) { if (done) done(false); return }
    backend.request("hold", { draft: held, composer: draft.composer }, done)
  }

  // Saves the draft to the account's Drafts. finish: and closes the composer.
  // then(), when given, runs after that. Neither happens when more was typed
  // meanwhile. failed(error) runs when it could not be saved.
  function saveDraft(finish, then, failed) {
    var composer = composerLoader.item
    if (!draft || !composer || saving || sending || busy) return
    if (draft.owner !== accountId) { sendError = "Switch back to the draft’s account before saving"; return }
    var key = draft.composer
    var kept = composer.fields()
    var replaced = composer.replaces
    saving = true
    sendError = ""
    backend.request("save_draft", composer.message(), function(ok, data) {
      saving = false
      if (!draft || draft.composer !== key) return
      if (!ok) {
        sendError = "Not saved: " + data
        if (failed) failed(data)
        return
      }
      composerLoader.item.savedAs(data, kept)
      if (replaced) dropRow(replaced.folder, replaced.uid)
      if (roleOf(folder) === "drafts" && query.length === 0) loadList(false, true)
      var settled = !composerLoader.item.dirty
      if (finish && settled) closeDraft()
      else holdDraft()
      flash("Draft saved")
      if (then && settled) then()
    })
  }

  // Runs `action` with the composer out of the way: at once when nothing
  // was typed, else after the draft is saved, which the user is asked about.
  // keep: the action closes the composer itself, once it has worked.
  function afterDraft(question, action, keep) {
    function go() {
      if (draft && !keep) closeDraft()
      action()
    }
    if (!draftDirty()) return go()
    askConfirm(question, "Save", function() {
      saveDraft(!keep, action, function(error) {
        askConfirm("The draft could not be saved (" + error + "). Discard it?", "Discard", go)
      })
    })
  }

  // The result lands here, not in the composer, so it is reported even if
  // the composer is gone by then.
  function sendDraft(message, sure) {
    if (sending || saving || busy || phase !== "mail" || !draft) return
    // Any page can offer a mail link. One key must not send its words, or
    // to more people than the user saw.
    var to = message.linked ? Fmt.recipients(message.to, message.cc, message.bcc) : []
    if (!sure && (to.length > 1 || (to.length === 1 && !draftDirty()))) {
      askConfirm("Send this mail to " + to.slice(0, 5).join(", ") + (to.length > 5 ? " and " + (to.length - 5) + " more" : "") + "?", "Send",
        function() { sendDraft(message, true) })
      confirmDialog.selectedIndex = 0
      return
    }
    if (draft.owner !== accountId) { sendError = "Switch back to the draft’s account before sending"; return }
    sending = true
    sendError = ""
    holdTimer.stop()
    backend.request("send", message, function(ok, data) {
      sending = false
      if (!ok) {
        sendError = data
        flash("Not sent: " + data)
        holdDraft()
        return
      }
      draft = null
      if (message.replaces) dropRow(message.replaces.folder, message.replaces.uid)
      flash("Sent")
      Qt.callLater(focusList)
    })
  }

  // A draft that is no longer where the list has it.
  function dropRow(path, uid) {
    if (view && view.uid === uid && viewFolder === path) dropView()
    var index = rowFor(path, uid)
    if (index < 0) return
    messages.remove(index)
    total = Math.max(0, total - 1)
    if (selectedUid === uid) selectedUid = -1
    syncCursor()
  }

  function lookupContacts(query, callback) {
    backend.request("contacts", {query: query}, function(ok, data) {
      callback(ok ? data : [])
    })
  }

  // Esc: a changed draft is saved, an unchanged one is dropped.
  function leaveCompose() {
    if (sending) return flash("Still sending…")
    if (saving) return
    if (draftDirty()) saveDraft(true)
    else closeDraft()
  }

  function discardCompose() {
    if (sending) return flash("Still sending…")
    if (saving) return
    var saved = composerLoader.item ? composerLoader.item.replaces : null
    if (saved) {
      askConfirm("Discard this draft? It goes to Trash.", "Discard", function() {
        closeDraft()
        backend.request("move", { folder: saved.folder, uids: [saved.uid], to: "trash", uidvalidity: saved.uidvalidity }, function(ok, data, code) {
          if (!ok) return handleError(data, code)
          dropRow(saved.folder, saved.uid)
          moveDone("trash", null, 0, data)
        })
      })
    } else if (draftDirty()) askConfirm("Discard this message?", "Discard", closeDraft)
    else closeDraft()
  }

  // ---- confirm -------------------------------------------------------------
  function askConfirm(message, confirmText, action) {
    confirmDialog.message = message
    confirmDialog.confirmText = confirmText
    confirmDialog.selectedIndex = 1
    confirmAction = action
    confirming = true
    keySink.forceActiveFocus()
  }

  function finishConfirm(accepted) {
    var action = confirmAction
    confirming = false
    confirmAction = null
    if (accepted && action) action()
    else if (composerLoader.item) composerLoader.item.focusFirst()
    else focusList()
  }

  // ---- focus + keys --------------------------------------------------------
  function listView() {
    return listLoader.item
  }

  function focusList() {
    if (phase === "mail" && !draft) keySink.forceActiveFocus()
  }

  function handleKey(event) {
    if (confirming) return confirmDialog.handleKey(event)
    if (busy) return true
    if (phase === "settings" && settingsLoader.item && settingsLoader.item.route(event)) return true
    if (event.key === Qt.Key_Escape && (phase === "accounts" || phase === "settings")) { backToMailbox(); return true }
    if (pickerMode && phase === "mail") {
      if (event.key === Qt.Key_Escape) closePicker()
      return true
    }
    if (aboutOpen && phase === "mail") {
      var key = KeyTable.pressed({}, event)
      if ((key === "u" || key === "Shift+u") && !event.isAutoRepeat) updates.activate()
      if (["Escape", "?", "Return", "Enter"].indexOf(key) >= 0) aboutOpen = false
      return true
    }
    if (phase !== "mail" || draft) {
      if (event.key === Qt.Key_Escape && phase !== "mail") { requestClose(); return true }
      return false
    }
    if (event.key === Qt.Key_A && (event.modifiers & Qt.ControlModifier) && !(event.modifiers & (Qt.AltModifier | Qt.MetaModifier | Qt.ShiftModifier))) {
      markAll()
      return true
    }
    // Leave Ctrl/Alt/Super combinations to the system and text fields.
    if (event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier)) return false
    switch (event.key) {
    case Qt.Key_Down: moveCursor(1); return true
    case Qt.Key_Up: moveCursor(-1); return true
    case Qt.Key_Return:
    case Qt.Key_Enter:
      if (folderRole === "drafts") compose("edit")
      else openCurrent(false)
      return true
    case Qt.Key_Escape:
      if (marked.length > 0) clearMarks()
      else if (query.length > 0) search("")
      else requestClose()
      return true
    }
    var name = KeyTable.pressed(settings.keys, event)
    if (name === ",") { openSettings(); return true }
    var id = KeyTable.lookup(settings.keys, name)
    var toAccount = !id && accounts.length > 1 && /^[1-9]$/.test(name)
    // A key held down must not run through the accounts.
    if (event.isAutoRepeat && (toAccount || id === "nextAccount" || id === "prevAccount")) return true
    if (!toAccount) return runAction(id)
    if (accounts.length >= Number(name)) openAccount(accounts[Number(name) - 1].id)
    return true
  }

  // An action from Keys.js; false for none.
  function runAction(id) {
    switch (id) {
    case "next": moveCursor(1); break
    case "prev": moveCursor(-1); break
    case "nextFolder": selectFolderBy(1); break
    case "prevFolder": selectFolderBy(-1); break
    case "nextAccount": openAccountBy(1); break
    case "prevAccount": openAccountBy(-1); break
    case "scrollDown":
    case "pageDown":
      if (readerLoader.item) readerLoader.item.scrollBy(300)
      break
    case "scrollUp":
    case "pageUp":
      if (readerLoader.item) readerLoader.item.scrollBy(-300)
      break
    case "search":
      if (listView()) listView().searchField.forceActiveFocus()
      break
    case "compose": compose("new"); break
    case "reply": compose("reply"); break
    case "replyAll": compose("reply_all"); break
    case "forward": compose("forward"); break
    case "archive": moveCurrent("all"); break
    case "trash": moveCurrent("trash"); break
    case "spam": reportSpam(); break
    case "moveTo": openPicker("move"); break
    case "goTo": openPicker("go"); break
    case "threadNext": moveInThread(1); break
    case "threadPrev": moveInThread(-1); break
    case "star": toggleStar(); break
    case "toggleRead": toggleSeen(); break
    case "mark": toggleMark(); break
    case "loadImages": loadImages(); break
    case "undo": undoLast(); break
    case "refresh": refreshAll(); break
    case "about": showAbout(); break
    default: return false
    }
    return true
  }

  Timer {
    id: openTimer
    interval: 180
    onTriggered: mailApp.openCurrent(false)
  }

  // markRead "delay": the time a message has to stay open to count as read.
  Timer {
    id: markTimer
    interval: 3000
    onTriggered: mailApp.markOpenedMessage()
  }

  Timer {
    id: threadTimer
    interval: 350
    onTriggered: mailApp.loadThread()
  }

  // Runs on while typing goes on, so the copy is never older than this.
  Timer {
    id: holdTimer
    interval: 500
    onTriggered: mailApp.holdDraft()
  }

  Timer {
    id: noteTimer
    interval: 3500
    onTriggered: {
      mailApp.syncNote = ""
      mailApp.freshAbove = -1
    }
  }

  Timer {
    id: statusTimer
    interval: 4000
    onTriggered: {
      mailApp.status = ""
      mailApp.undoId = 0
    }
  }

  // Labels get no push from the server (IDLE watches INBOX only), and a
  // missed push must not leave the list stale for long either.
  Timer {
    id: pollTimer
    interval: 3 * 60 * 1000
    repeat: true
    running: mailApp.mailboxLive()
    onTriggered: {
      mailApp.loadFolders()
      if (mailApp.query.length === 0 && !mailApp.loadingList) mailApp.loadList(false, true)
    }
  }


  // ---- window --------------------------------------------------------------
  FloatingWindow {
    id: window
    title: "Omamail"
    color: Commons.Color.background
    implicitWidth: 1180
    implicitHeight: 760
    minimumSize: Qt.size(820, 520)
    visible: false

    onVisibleChanged: {
      if (!visible && !mailApp.closingFromHost) mailApp.requestClose()
    }

    FocusScope {
      id: keyScope
      anchors.fill: parent
      focus: true

      // A plain Item, not a scope: forceActiveFocus() on it really moves
      // focus away from the search field or composer, which calling it on
      // the enclosing FocusScope would not.
      Item {
        id: keySink
        focus: true
        Keys.onPressed: function(event) {
          if (mailApp.handleKey(event)) event.accepted = true
        }
      }

      // Keys a focused child (e.g. the reader after a click) did not use.
      Keys.onPressed: function(event) {
        if (mailApp.handleKey(event)) event.accepted = true
      }

      Text {
        textFormat: Text.PlainText
        anchors.centerIn: parent
        visible: mailApp.phase === "loading"
        text: "Omamail"
        color: Qt.darker(Commons.Color.foreground, 1.6)
        font.family: Style.font.family
        renderType: Text.NativeRendering
        font.pixelSize: Style.font.display
      }

      Column {
        anchors.centerIn: parent
        width: Math.min(parent.width - Style.space(40), Style.space(520))
        visible: mailApp.phase === "setup"
        spacing: Style.space(12)

        Text {
          textFormat: Text.PlainText
          text: "One more step"
          color: Commons.Color.foreground
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.display
          font.weight: mailApp.boldWeight
        }
        Text {
          textFormat: Text.PlainText
          width: parent.width
          wrapMode: Text.WordWrap
          text: "The mail backend is not installed yet. Run this in a terminal, then open Omamail again:"
          color: Qt.darker(Commons.Color.foreground, 1.4)
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.bodySmall
        }
        TextField {
          width: parent.width
          readOnly: true
          selectByMouse: true
          text: mailApp.installScript
        }
      }

      Loader {
        anchors.fill: parent
        active: mailApp.phase === "signin"
        onActiveChanged: if (!active) mailApp.stopSignIn()
        sourceComponent: SignIn { app: mailApp }
      }

      Loader {
        anchors.fill: parent
        active: mailApp.phase === "accounts"
        sourceComponent: Accounts { app: mailApp }
      }

      Loader {
        id: settingsLoader
        anchors.top: parent.top
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottom: statusBar.top
        active: mailApp.phase === "settings"
        sourceComponent: Settings { app: mailApp }
      }

      Item {
        id: mailView
        enabled: !mailApp.busy
        anchors.top: parent.top
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottom: statusBar.top
        visible: mailApp.phase === "mail"

        Sidebar {
          id: sidebar
          app: mailApp
          anchors.top: parent.top
          anchors.bottom: parent.bottom
          anchors.left: parent.left
          width: Style.space(190)
        }

        Rectangle {
          id: sidebarRule
          anchors.left: sidebar.right
          anchors.top: parent.top
          anchors.bottom: parent.bottom
          width: 1
          color: Util.alpha(Commons.Color.foreground, 0.12)
        }

        Loader {
          id: listLoader
          anchors.left: sidebarRule.right
          anchors.top: parent.top
          anchors.bottom: parent.bottom
          width: Math.max(Style.space(300), Math.min(Style.space(380), mailView.width * 0.32))
          active: mailApp.mailboxLive()
          sourceComponent: MessageList { app: mailApp }
        }

        Rectangle {
          id: listRule
          anchors.left: listLoader.right
          anchors.top: parent.top
          anchors.bottom: parent.bottom
          width: 1
          color: Util.alpha(Commons.Color.foreground, 0.12)
        }

        Loader {
          id: readerLoader
          anchors.left: listRule.right
          anchors.right: parent.right
          anchors.top: parent.top
          anchors.bottom: parent.bottom
          active: mailApp.mailboxLive()
          visible: !mailApp.draft
          sourceComponent: Reader { app: mailApp }
        }

        Loader {
          id: composerLoader
          anchors.fill: readerLoader
          active: mailApp.draft !== null
          sourceComponent: Composer { app: mailApp; draft: mailApp.draft }
        }
      }

      Rectangle {
        id: statusBar
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottom: parent.bottom
        // Also under the settings screen: "Saved" and save errors show here.
        readonly property bool shown: mailApp.phase === "mail" || mailApp.phase === "settings"
        height: shown ? Style.space(24) : 0
        visible: shown
        color: Util.alpha(Commons.Color.foreground, 0.03)

        Rectangle {
          anchors.top: parent.top
          width: parent.width
          height: 1
          color: Util.alpha(Commons.Color.foreground, 0.12)
        }

        Text {
          textFormat: Text.PlainText
          id: hints
          anchors.left: parent.left
          anchors.leftMargin: Style.space(12)
          anchors.verticalCenter: parent.verticalCenter
          color: Qt.darker(Commons.Color.foreground, 1.6)
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.caption
          text: mailApp.phase === "settings" ? (settingsLoader.item ? settingsLoader.item.hint : "")
            : mailApp.draft ? "Ctrl+Enter send · Ctrl+S save draft · Tab next field · Esc save and close"
            : KeyTable.hint(mailApp.settings.keys, mailApp.accounts.length)
        }

        Text {
          textFormat: Text.PlainText
          anchors.right: parent.right
          anchors.rightMargin: Style.space(12)
          anchors.left: hints.right
          anchors.leftMargin: Style.space(16)
          anchors.verticalCenter: parent.verticalCenter
          horizontalAlignment: Text.AlignRight
          elide: Text.ElideMiddle
          color: mailApp.hoveredLink.length > 0 ? Commons.Color.accent : Commons.Color.foreground
          font.family: Style.font.family
          renderType: Text.NativeRendering
          font.pixelSize: Style.font.caption
          text: mailApp.hoveredLink.length > 0 ? mailApp.hoveredLink
            : mailApp.status.length > 0 ? mailApp.status
            : mailApp.marked.length > 0 && mailApp.phase === "mail" ? mailApp.marked.length + " selected" : ""

          MouseArea {
            anchors.fill: parent
            enabled: mailApp.undoId > 0
            cursorShape: Qt.PointingHandCursor
            onClicked: mailApp.undoLast()
          }
        }
      }

      About {
        anchors.fill: parent
        app: mailApp
        opened: mailApp.aboutOpen && mailApp.phase === "mail" && !mailApp.draft
        onClosed: {
          mailApp.aboutOpen = false
          mailApp.focusList()
        }
      }

      FolderPicker {
        anchors.fill: parent
        app: mailApp
        opened: mailApp.pickerMode.length > 0 && mailApp.phase === "mail" && !mailApp.draft
      }

      ConfirmDialog {
        id: confirmDialog
        anchors.fill: parent
        opened: mailApp.confirming
        onCanceled: mailApp.finishConfirm(false)
        onConfirmed: mailApp.finishConfirm(true)
      }
    }
  }
}
