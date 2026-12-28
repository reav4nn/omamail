// The panel's own JavaScript with the transport, timers and list model
// replaced, for tests/*.mjs. Nothing is drawn.
import fs from 'node:fs';
import vm from 'node:vm';

const read = file => fs.readFileSync(new URL('../../' + file, import.meta.url), 'utf8');
export const plain = v => JSON.parse(JSON.stringify(v));

export function controller(file, state) {
  const context = vm.createContext(state);
  for (const [fn] of read(file).matchAll(/^  function \w+\([^\n]*\) \{[\s\S]*?^  \}/gm)) vm.runInContext(fn, context);
  return context;
}

export function library(file, extra = {}) {
  const context = vm.createContext(extra);
  vm.runInContext(read(file).replace(/^\.pragma library$/m, ''), context);
  return context;
}

export const Fmt = library('Format.js', {Qt: {}});

export function model(rows) {
  const list = rows.map(r => ({...r}));
  return {
    list,
    get count() { return list.length; },
    get: i => list[i],
    remove(i, n = 1) { list.splice(i, n); },
    setProperty(i, k, v) { list[i][k] = v; },
    set(i, row) { list[i] = {...row}; },
    append(row) { list.push({...row}); },
    clear() { list.length = 0; },
  };
}

export const row = (uid, seen = true) => ({uid, fromName: 'Ann', fromEmail: 'ann@example.test', subject: 's' + uid,
  timestamp: 1000 - uid, seen, flagged: false, attachment: false});

export const FOLDERS = [
  {path: 'INBOX', name: 'Inbox', role: 'inbox', unread: 5},
  {path: '[Gmail]/Starred', name: 'Starred', role: 'flagged', unread: 0},
  {path: '[Gmail]/Sent Mail', name: 'Sent Mail', role: 'sent', unread: 0},
  {path: '[Gmail]/Drafts', name: 'Drafts', role: 'drafts', unread: 0},
  {path: '[Gmail]/All Mail', name: 'All Mail', role: 'all', unread: 0},
  {path: '[Gmail]/Spam', name: 'Spam', role: 'junk', unread: 0},
  {path: '[Gmail]/Trash', name: 'Trash', role: 'trash', unread: 0},
  {path: 'Projects', name: 'Projects', role: null, unread: 1},
  {path: 'Work/Projects', name: 'Work/Projects', role: null, unread: 0},
  {path: 'S&AVk-yahay', name: 'Səyahət', role: null, unread: 0},
];

const timer = () => ({running: false, restart() { this.running = true; }, start() { this.running = true; }, stop() { this.running = false; }});

// A composer as Panel.qml sees it: Composer.qml's functions over plain fields.
export function composer(app, draft) {
  const field = text => ({text, cursorPosition: 0, forceActiveFocus() {}});
  const c = controller('components/Composer.qml', {
    app, draft, Fmt, ready: false, files: [], includeOriginals: true, originals: [], source: null, replaces: null, saved: null,
    showCopies: false, suggestions: [], activeField: null,
    toField: field(''), ccField: field(''), bccField: field(''), subjectField: field(''), bodyArea: field(''),
  });
  c.root = c;
  Object.defineProperty(c, 'dirty', {get: () => c.isDirty()});
  // The QML bindings of the fields.
  c.toField.text = draft.to; c.ccField.text = draft.cc; c.bccField.text = draft.bcc || '';
  c.subjectField.text = draft.subject; c.bodyArea.text = draft.body;
  c.begin();
  return c;
}

export function panel(extra = {}, uids = [10, 11, 12]) {
  const requests = [], later = [], hidden = [];
  let draft = null;
  const p = controller('Panel.qml', {
    busy: false, confirming: false, sending: false, saving: false, configured: true, phase: 'mail', opened: true, closingFromHost: false,
    accounts: [{id: 'A', email: 'a@example.test'}, {id: 'B', email: 'b@example.test'}], accountId: 'A', email: 'a@example.test',
    backend: {session: 'one', request: (cmd, args, cb) => { requests.push({cmd, args: plain(args), cb: cb || (() => {})}); return 1; }},
    pollTimer: timer(), noteTimer: timer(), openTimer: timer(), statusTimer: timer(), markTimer: timer(), holdTimer: timer(), threadTimer: timer(),
    aboutOpen: false, pickerMode: '', pickerTarget: null, opening: null, loadingView: false, messages: model(uids.map(u => row(u))), folders: FOLDERS.map(f => ({...f})),
    folder: 'INBOX', query: '', listToken: 4, viewToken: 3, listValidity: 7, listLive: true, loadingList: false, listError: '',
    view: null, viewFolder: '', viewValidity: 0, viewError: '', preview: null, cursor: 1, selectedUid: uids[1], total: uids.length, marked: [], status: '', undoId: 0,
    currentFlagged: false, warm: [], syncStage: '', syncNote: '', refreshPending: false, pendingSelectUid: -1, pendingTarget: null, pendingLink: '',
    microsoft: true, signInPage: '', signInHint: '', signInSeq: 0, grantedFor: '', onlineAccounts: [], knownOnline: null, askingOnline: false,
    conversation: null, sendError: '', signInError: '', loginAddress: '', confirmAction: null, holdSeq: 0, closing: 0,
    Fmt: Object.assign(Object.create(Fmt), {shortDate: () => ''}),
    Qt: {callLater: f => later.push(f), openUrlExternally: u => hidden.push(u)},
    listLoader: {item: null}, readerLoader: {item: null}, confirmDialog: {}, keySink: {forceActiveFocus() {}}, composerLoader: {item: null}, window: {visible: true},
    settings: {openOnMove: true, markRead: 'open', remoteImages: 'ask', signatures: {}, keys: {}}, settingsLoaded: true, markPending: null, pendingSettings: {},
    shell: null, pluginId: 'x',
    ...extra,
  });
  p.mailApp = p;
  p.shell = {hide: id => hidden.push(id)};
  // The composer lives as long as there is a draft, as its Loader has it.
  Object.defineProperty(p, 'draft', {get: () => draft, set(d) { draft = d; p.composerLoader.item = d ? composer(p, d) : null; }});
  // roleOf and folderRole are bindings in the panel.
  for (const [name, get] of Object.entries({
    folderRole: () => p.roleOf(p.folder),
    folderName: () => (p.folderByPath(p.folder) || {}).name || p.folder,
  })) Object.defineProperty(p, name, {get});
  return {
    p, requests, later, hidden,
    // Takes the next request, which must be `cmd`, and answers it.
    answer(cmd, ok, data, code) {
      const at = requests.findIndex(r => r.cmd === cmd);
      if (at < 0) throw new Error(`no ${cmd} among ${requests.map(r => r.cmd)}`);
      const [r] = requests.splice(at, 1);
      r.cb(ok, data, code);
      return r.args;
    },
    cmds: () => requests.map(r => r.cmd),
  };
}

export const STATUS = {configured: true, accounts: [{id: 'A', email: 'a@example.test'}, {id: 'B', email: 'b@example.test'}],
  email: 'a@example.test', account: 'A', session: 'two', version: '1', held: null};
