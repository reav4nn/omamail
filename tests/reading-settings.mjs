// Run with node --test tests/reading-settings.mjs. The reading helpers in
// Format.js, and Panel.qml's own JS for opening, marking and composing with
// the transport, timers and list model replaced (not a visual test).
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

function load(file, globals = {}) {
  const context = vm.createContext(globals);
  const source = fs.readFileSync(new URL('../' + file, import.meta.url), 'utf8').replace(/^\.pragma library$/m, '');
  vm.runInContext(source, context);
  return context;
}

const Fmt = load('Format.js', {Qt: {}});
const K = load('Keys.js', {Qt: {}});

test('missing_font_falls_back', () => {
  assert.equal(Fmt.readingFamilyFor('Gone', ['Noto Sans', 'Inter']), 'Noto Sans');
  assert.equal(Fmt.readingFamilyFor('Inter', ['Noto Sans', 'Inter']), 'Inter');
  assert.equal(Fmt.readingFamilyFor('', ['Inter']), 'Sans Serif');
  assert.equal(Fmt.readingFamilyFor('', ['Noto Sans']), 'Noto Sans');
});

test('signature_goes_above_quoted_text', () => {
  assert.equal(Fmt.withSignature('', 'R'), '\n\n-- \nR');
  assert.equal(Fmt.withSignature('\n\nOn X wrote:\n> hi', 'R'), '\n\n-- \nR\n\nOn X wrote:\n> hi');
  assert.equal(Fmt.withSignature('\n\nOn X wrote:\n> hi', ''), '\n\nOn X wrote:\n> hi');
  assert.equal(Fmt.withSignature('', ''), '');
  // The account's address is matched whatever its case.
  assert.equal(Fmt.signatureFor({'A@Example.test': 'R'}, 'a@example.test'), 'R');
  assert.equal(Fmt.signatureFor({'b@example.test': 'R'}, 'a@example.test'), '');
  assert.equal(Fmt.signatureFor(null, 'a@example.test'), '');
});

test('reading scale, line height and marking follow the setting', () => {
  assert.deepEqual(['s', 'm', 'l', 'xl'].map(Fmt.readingScale), [1.1, 1.25, 1.4, 1.6]);
  assert.equal(Fmt.readingScale('huge'), 1.25);
  assert.deepEqual(['compact', 'normal', 'airy'].map(Fmt.lineHeight), [135, 150, 170]);
  assert.equal(Fmt.lineHeight('x'), 150);
  assert.equal(Fmt.markOnOpen('open'), true);
  assert.equal(Fmt.markOnOpen('delay'), false);
  assert.equal(Fmt.markOnOpen('never'), false);
});

// ---- the panel ------------------------------------------------------------
function controller(file, state) {
  const context = vm.createContext(state);
  const source = fs.readFileSync(new URL('../' + file, import.meta.url), 'utf8');
  for (const [fn] of source.matchAll(/^  function \w+\([^\n]*\) \{[\s\S]*?^  \}/gm)) vm.runInContext(fn, context);
  return context;
}

function model(rows) {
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

function row(uid, seen) {
  return {uid, fromName:'n', fromEmail:'n@example.test', subject:'s'+uid, timestamp:1000-uid, seen, flagged:false, attachment:false};
}

function timer() {
  return {running:false, restart() { this.running = true; }, stop() { this.running = false; }};
}

function wire(change = {}, extra = {}) {
  const requests = [];
  const settings = K.defaultSettings();
  Object.assign(settings, change);
  const p = controller('Panel.qml', {busy:false, confirming:false, sending:false, configured:true, phase:'mail',
    accounts:[{id:'A',email:'a@example.test'}], accountId:'A', email:'a@example.test', draft:null, sendError:'', saving:false, pickerMode:'', conversation:null, opening:null, threadTimer:timer(),
    backend:{session:'one', request:(cmd, args, cb) => requests.push({cmd, args, cb})},
    settings, settingsLoaded:true, markPending:null, pendingSettings:{}, settingsSeq:0, markTimer:timer(), openTimer:timer(),
    pollTimer:{restart(){}}, noteTimer:{restart(){},stop(){}}, statusTimer:{stop(){},restart(){}}, aboutOpen:false,
    messages:model([row(5, false), row(6, false), row(7, true)]),
    folders:[{path:'INBOX',name:'Inbox',role:'inbox',unread:2}], folder:'INBOX', query:'', listToken:4, viewToken:3,
    listValidity:1, listLive:true, loadingList:false, loadingView:false, viewError:'', preview:null,
    view:null, viewFolder:'', viewValidity:0, cursor:0, selectedUid:5, total:3, marked:[], status:'', undoId:0,
    currentFlagged:false, warm:[], syncStage:'', refreshPending:false, pendingSelectUid:-1,
    Fmt, KeyTable:K, Qt:{callLater(){}}, listLoader:{item:null}, keySink:{forceActiveFocus(){}},
    ...extra});
  p.mailApp = p;
  const sent = cmd => requests.filter(r => r.cmd === cmd);
  const reply = (r, data) => r.cb(true, {uid:r.args.uid, uidvalidity:1, html:'', attachments:[], ...data});
  return {p, requests, sent, reply};
}

test('marking on open stays as before by default', () => {
  const {p, sent, reply} = wire();
  p.openCurrent(false);
  const open = sent('open')[0];
  assert.equal(open.args.mark, true); assert.equal(open.args.images, false);
  reply(open);
  assert.equal(p.messages.get(0).seen, true); assert.equal(p.folders[0].unread, 1);
  assert.equal(sent('flag').length, 0); assert.equal(p.markTimer.running, false);
});

test('delay_marks_only_the_message_still_open', () => {
  const {p, sent, reply} = wire({markRead:'delay'});
  p.openCurrent(false);
  assert.equal(sent('open')[0].args.mark, false);
  reply(sent('open')[0]);
  assert.equal(p.messages.get(0).seen, false); assert.equal(p.markTimer.running, true);
  p.markOpenedMessage();
  const flag = sent('flag');
  assert.equal(flag.length, 1);
  assert.deepEqual({...flag[0].args, uids:[...flag[0].args.uids]}, {folder:'INBOX', uids:[5], flag:'seen', on:true, uidvalidity:1});
  flag[0].cb(true, null);
  assert.equal(p.messages.get(0).seen, true); assert.equal(p.folders[0].unread, 1);

  // The view moved on to 6 before the timer fired: 5 stays unread.
  const moved = wire({markRead:'delay'});
  moved.p.openCurrent(false); moved.reply(moved.sent('open')[0]);
  moved.p.cursor = 2; moved.p.openCurrent(false); moved.reply(moved.sent('open')[1]);
  assert.equal(moved.p.view.uid, 7);
  moved.p.markOpenedMessage();
  assert.equal(moved.sent('flag').length, 0); assert.equal(moved.p.messages.get(0).seen, false);

  // Archived meanwhile: nothing is open any more.
  const gone = wire({markRead:'delay'});
  gone.p.openCurrent(false); gone.reply(gone.sent('open')[0]);
  gone.p.dropView(); gone.p.markOpenedMessage();
  assert.equal(gone.sent('flag').length, 0);
});

test('a manual u before the delay cancels it for that message', () => {
  const {p, sent, reply} = wire({markRead:'delay'});
  p.openCurrent(false); reply(sent('open')[0]);
  p.toggleSeen();
  assert.equal(p.markTimer.running, false);
  assert.equal(sent('flag').length, 1);
  assert.equal(sent('flag')[0].args.on, true);
  sent('flag')[0].cb(true, null);
  p.markOpenedMessage();
  assert.equal(sent('flag').length, 1);
});

test('a u refused while the list updates leaves the delayed mark alone', () => {
  for (const bulk of [false, true]) {
    const {p, sent, reply} = wire({markRead:'delay'});
    p.openCurrent(false); reply(sent('open')[0]);
    assert.equal(p.markTimer.running, true);
    // The list is being read again: the row's seen state is not known.
    p.listLive = false; p.loadingList = true;
    if (bulk) p.marked = [5];
    p.toggleSeen();
    assert.equal(sent('flag').length, 0, String(bulk));
    assert.equal(p.status, 'Updating the list…');
    assert.equal(p.markTimer.running, true, String(bulk));
    assert.deepEqual({...p.markPending}, {folder:'INBOX', uid:5});
    p.markOpenedMessage();
    assert.equal(sent('flag').length, 1, String(bulk));
  }
});

test('never leaves opened mail unread', () => {
  const {p, sent, reply} = wire({markRead:'never'});
  p.openCurrent(false); reply(sent('open')[0]);
  assert.equal(sent('open')[0].args.mark, false);
  assert.equal(p.markTimer.running, false); p.markOpenedMessage();
  assert.equal(sent('flag').length, 0); assert.equal(p.messages.get(0).seen, false);
});

test('no_open_on_move', () => {
  const {p, sent} = wire({openOnMove:false});
  p.view = {uid:5}; p.viewFolder = 'INBOX';
  p.moveCursor(1);
  assert.equal(p.cursor, 1); assert.equal(p.selectedUid, 6);
  assert.equal(sent('open').length, 0); assert.equal(p.openTimer.running, false);
  assert.equal(p.view, null);
  // Actions now act on the cursor row.
  assert.deepEqual({...p.target()}, {folder:'INBOX', uid:6});
  // Enter opens it.
  p.openCurrent(false);
  assert.equal(sent('open').length, 1); assert.equal(sent('open')[0].args.uid, 6);
  // A view of the row the cursor lands on stays.
  const same = wire({openOnMove:false});
  same.p.view = {uid:6}; same.p.viewFolder = 'INBOX';
  same.p.moveCursor(1);
  assert.equal(same.p.view.uid, 6);
  // A click still opens.
  const click = wire({openOnMove:false});
  click.p.select(1, true);
  assert.equal(click.p.openTimer.running, true);
  // With the default, moving opens as before.
  const def = wire();
  def.p.moveCursor(1);
  assert.equal(def.p.openTimer.running, true);
});

test('always_images', () => {
  const {p, sent, reply} = wire({remoteImages:'always'});
  p.openCurrent(false);
  const open = sent('open')[0];
  assert.equal(open.args.images, true);
  assert.equal(p.view, null, 'a fresh open, not an image reload');
  // The backend does not mark an open that fetches images, so the panel does.
  reply(open, {images_loaded:true});
  assert.equal(sent('flag').length, 1); assert.equal(sent('flag')[0].args.uids[0], 5);
  sent('flag')[0].cb(true, null);
  assert.equal(p.messages.get(0).seen, true); assert.equal(p.folders[0].unread, 1);
  // Ask: as before.
  const ask = wire();
  ask.p.openCurrent(false);
  assert.equal(ask.sent('open')[0].args.images, false);
});

test('an open before the settings arrive waits for them to mark or load images', () => {
  for (const [markRead, flags, running] of [['open', 1, false], ['delay', 0, true], ['never', 0, false]]) {
    const {p, sent, reply} = wire({}, {settingsLoaded:false});
    p.showMessage('INBOX', 5, false, 1);
    const open = sent('open')[0];
    assert.equal(open.args.mark, false, markRead); assert.equal(open.args.images, false, markRead);
    reply(open);
    assert.equal(sent('flag').length, 0); assert.equal(p.messages.get(0).seen, false);
    p.loadSettings();
    const next = K.defaultSettings(); next.markRead = markRead; next.remoteImages = 'always';
    sent('settings')[0].cb(true, next);
    assert.equal(sent('flag').length, flags, markRead); assert.equal(p.markTimer.running, running, markRead);
    // A later load does not mark again.
    p.loadSettings(); sent('settings')[1].cb(true, next);
    assert.equal(sent('flag').length, flags, markRead);
  }
  // The settings came first: the open carries the choice itself.
  const {p, sent} = wire({}, {settingsLoaded:false});
  p.loadSettings(); sent('settings')[0].cb(true, K.defaultSettings());
  p.openCurrent(false);
  assert.equal(sent('open')[0].args.mark, true);
});

test('images blocked before the settings arrived load once they say always', () => {
  // The message came first.
  const {p, sent, reply} = wire({}, {settingsLoaded:false});
  p.showMessage('INBOX', 5, false, 1);
  reply(sent('open')[0], {remote_images:2, images_loaded:false});
  p.loadSettings();
  sent('settings')[0].cb(true, {...K.defaultSettings(), remoteImages:'always', markRead:'never'});
  assert.equal(sent('open').length, 2);
  assert.equal(sent('open')[1].args.images, true); assert.equal(sent('open')[1].args.uid, 5);
  reply(sent('open')[1], {remote_images:2, images_loaded:true});
  assert.equal(p.view.images_loaded, true);
  // A later answer loads nothing again.
  p.loadSettings(); sent('settings')[1].cb(true, {...K.defaultSettings(), remoteImages:'always'});
  assert.equal(sent('open').length, 2);

  // The settings came while the message was still on its way.
  const late = wire({}, {settingsLoaded:false});
  late.p.showMessage('INBOX', 5, false, 1);
  late.p.loadSettings();
  late.sent('settings')[0].cb(true, {...K.defaultSettings(), remoteImages:'always'});
  assert.equal(late.sent('open').length, 1);
  late.reply(late.sent('open')[0], {remote_images:2, images_loaded:false});
  assert.equal(late.sent('open').length, 2); assert.equal(late.sent('open')[1].args.images, true);

  // Ask, or nothing blocked: nothing more is fetched.
  for (const [choice, blocked] of [['ask', 2], ['always', 0]]) {
    const w = wire({}, {settingsLoaded:false});
    w.p.showMessage('INBOX', 5, false, 1);
    w.reply(w.sent('open')[0], {remote_images:blocked, images_loaded:false});
    w.p.loadSettings(); w.sent('settings')[0].cb(true, {...K.defaultSettings(), remoteImages:choice});
    assert.equal(w.sent('open').length, 1, choice);
  }
});

test('the signature of the sending account goes into the draft', () => {
  const {p, sent} = wire({signatures:{'A@Example.test':'Rəvan'}});
  p.compose('new', {to:'x@example.test'});
  assert.equal(p.draft.body, '\n\n-- \nRəvan'); assert.equal(p.draft.to, 'x@example.test');
  for (const mode of ['reply', 'reply_all', 'forward']) {
    const w = wire({signatures:{'a@example.test':'R'}});
    w.p.view = {uid:5}; w.p.viewFolder = 'INBOX';
    w.p.compose(mode);
    w.sent('draft')[0].cb(true, {to:'', cc:'', subject:'Re: s', body:'\n\nOn X wrote:\n> hi', in_reply_to:'', references:'', attachments:[]});
    assert.equal(w.p.draft.body, '\n\n-- \nR\n\nOn X wrote:\n> hi', mode);
  }
  const none = wire();
  none.p.compose('new');
  assert.equal(none.p.draft.body, '');
});
