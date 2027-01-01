// Run with node --test tests/keys.mjs. Loads Keys.js (the key table and its
// helpers) the way the panel uses it, with Qt's key codes supplied.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const Qt = {
  Key_Space: 0x20, Key_NumberSign: 0x23, Key_Comma: 0x2c, Key_Slash: 0x2f, Key_Question: 0x3f,
  Key_A: 0x41, Key_E: 0x45, Key_J: 0x4a, Key_R: 0x52, Key_U: 0x55, Key_Z: 0x5a,
  Key_Escape: 0x01000000, Key_Tab: 0x01000001, Key_Backtab: 0x01000002, Key_Backspace: 0x01000003,
  Key_Return: 0x01000004, Key_Enter: 0x01000005, Key_Delete: 0x01000007, Key_Home: 0x01000010,
  Key_End: 0x01000011, Key_Left: 0x01000012, Key_Up: 0x01000013, Key_Right: 0x01000014,
  Key_Down: 0x01000015, Key_PageUp: 0x01000016, Key_PageDown: 0x01000017,
  NoModifier: 0, ShiftModifier: 0x02000000, ControlModifier: 0x04000000, AltModifier: 0x08000000,
  MetaModifier: 0x10000000, KeypadModifier: 0x20000000,
};

function loadKeys() {
  const context = vm.createContext({Qt});
  const source = fs.readFileSync(new URL('../Keys.js', import.meta.url), 'utf8').replace(/^\.pragma library$/m, '');
  vm.runInContext(source, context);
  return context;
}

const K = loadKeys();
const plain = v => JSON.parse(JSON.stringify(v));

test('defaults_match_today', () => {
  const map = K.effectiveMap({});
  assert.equal(map.e, 'archive'); assert.equal(map['#'], 'trash'); assert.equal(map.Delete, 'trash');
  assert.equal(map['Shift+r'], 'refresh'); assert.equal(map['?'], 'about'); assert.equal(map['Shift+Space'], 'scrollUp');
  assert.equal(map.j, 'next'); assert.equal(map['Shift+j'], 'nextFolder'); assert.equal(map['/'], 'search');
  assert.deepEqual(plain(K.actions.map(a => a.id)), ['next','prev','nextFolder','prevFolder','nextAccount','prevAccount','scrollDown','scrollUp',
    'pageDown','pageUp','threadNext','threadPrev','goTo','search','compose','reply','replyAll','forward','archive','trash','spam','moveTo','star','toggleRead','mark',
    'loadImages','undo','refresh','about']);
  for (const a of K.actions) assert.match(a.label, /^[A-Z][a-z ]+$/);
  assert.deepEqual(plain(K.unbound({})), []); assert.deepEqual(plain(K.conflicts({})), []);
});

test('key_names', () => {
  assert.equal(K.keyName(Qt.Key_J, 'J', Qt.ShiftModifier), 'Shift+j');
  assert.equal(K.keyName(Qt.Key_J, 'j', 0), 'j');
  assert.equal(K.keyName(Qt.Key_NumberSign, '#', Qt.ShiftModifier), '#');
  assert.equal(K.keyName(Qt.Key_A, 'a', Qt.ControlModifier), null);
  assert.equal(K.keyName(Qt.Key_A, 'a', Qt.AltModifier), null);
  assert.equal(K.keyName(Qt.Key_Delete, '', 0), 'Delete');
  assert.equal(K.keyName(Qt.Key_Space, ' ', Qt.ShiftModifier), 'Shift+Space');
  assert.equal(K.keyName(Qt.Key_PageDown, '', 0), 'PageDown');
  assert.equal(K.keyName(Qt.Key_Backtab, '', Qt.ShiftModifier), 'Shift+Tab');
  assert.equal(K.keyName(Qt.Key_Escape, '\u001b', 0), 'Escape');
  assert.equal(K.keyName(Qt.Key_Down, '', Qt.ShiftModifier), 'Down');
  assert.equal(K.keyName(Qt.Key_Left, '', 0), null);
  assert.equal(K.keyName(Qt.Key_Comma, ',', 0), ',');
  assert.equal(K.keyName(0x01000020, '', Qt.ShiftModifier), null); // Shift alone
});

test('assign_moves_a_taken_key', () => {
  const o = K.assign({}, 'star', 'e');
  assert.deepEqual(plain(o), {star:['e'], archive:[]});
  assert.deepEqual(plain(K.keysFor(o, 'star')), ['e']); assert.deepEqual(plain(K.keysFor(o, 'archive')), []);
  assert.deepEqual(plain(K.unbound(o)), ['archive']);
  assert.equal(K.effectiveMap(o).e, 'star'); assert.equal(K.effectiveMap(o).s, undefined);
  // One of two keys taken: the other stays.
  const t = K.assign({}, 'undo', 'Delete');
  assert.deepEqual(plain(K.keysFor(t, 'trash')), ['#']); assert.deepEqual(plain(K.unbound(t)), []);
});

test('fixed_and_modified_keys_cannot_be_bound', () => {
  for (const name of ['Escape', 'Return', 'Enter', 'Up', 'Down', ',', 'Shift+Up', null, '']) assert.equal(K.isFixed(name), true, String(name));
  for (const name of ['e', 'Shift+e', 'Delete', '#']) assert.equal(K.isFixed(name), false, name);
  const o = {star:['x']};
  assert.equal(K.assign(o, 'archive', 'Escape'), o);
  assert.equal(K.assign(o, 'archive', ','), o);
  assert.equal(K.assign(o, 'nope', 'q'), o);
});

test('reset_restores_defaults', () => {
  const o = K.assign({}, 'star', 'e');
  const r = K.reset(o, 'archive');
  assert.deepEqual(plain(K.keysFor(r, 'archive')), ['e']);
  assert.deepEqual(plain(K.keysFor(r, 'star')), []);
  assert.deepEqual(plain(o), {star:['e'], archive:[]}, 'reset returns a new object');
  // Moving a key back to its own action leaves nothing to store.
  assert.deepEqual(plain(K.reset(K.assign({}, 'star', 'q'), 'star')), {});
});

test('an empty list means no key; a hand-edited file cannot hand one key to two actions', () => {
  assert.deepEqual(plain(K.keysFor({archive:[]}, 'archive')), []);
  assert.equal(K.effectiveMap({archive:[]}).e, undefined);
  // An override wins over another action's default; two overrides on one key is a conflict.
  const o = {star:['e'], undo:['e'], refresh:'x', bogus:['q']};
  assert.equal(K.effectiveMap(o).e, 'star');
  assert.deepEqual(plain(K.conflicts(o)), ['undo']);
  assert.deepEqual(plain(K.keysFor(o, 'refresh')), ['Shift+r']);
  assert.deepEqual(plain(K.unbound(o)), ['archive', 'undo']);
  assert.equal(K.effectiveMap({archive:['Escape']}).Escape, undefined);
  for (const bad of [null, undefined, [], 'x']) assert.equal(K.effectiveMap(bad).e, 'archive');
});

test('lookup lets Shift with an unbound key act as the key alone', () => {
  assert.equal(K.lookup({}, 'Shift+e'), 'archive');
  assert.equal(K.lookup({}, 'Shift+j'), 'nextFolder');
  assert.equal(K.lookup({}, 'Shift+Delete'), 'trash');
  assert.equal(K.lookup({archive:['Shift+e']}, 'e'), '');
  assert.equal(K.lookup({archive:['Shift+e']}, 'Shift+e'), 'archive');
  assert.equal(K.lookup({}, null), ''); assert.equal(K.lookup({}, 'w'), '');
  // Other actions' keys don't matter, nor one more key of its own.
  assert.equal(K.lookup({archive:['e', 'q']}, 'Shift+e'), 'archive');
  assert.equal(K.lookup({star:['q']}, 'Shift+e'), 'archive');
});

test('the Shift fallback stops once the key\'s own action has been changed', () => {
  // e moved to Star: Shift+E is not Star, and not Archive either.
  const moved = K.assign({}, 'star', 'e');
  assert.equal(K.lookup(moved, 'e'), 'star'); assert.equal(K.lookup(moved, 'Shift+e'), '');
  assert.equal(K.lookup({archive:['q']}, 'Shift+e'), '');
  // A key no action had by default never had a Shift meaning.
  assert.equal(K.lookup({star:['w']}, 'Shift+w'), '');
  // Shift+J was Next folder's own key: once that moves, it is not j.
  assert.equal(K.lookup({nextFolder:['n']}, 'Shift+j'), '');
  // A hand-edited file giving e to Star without touching Archive.
  assert.equal(K.lookup({star:['e']}, 'Shift+e'), '');
});

test('key names read as they are typed', () => {
  assert.equal(K.display('Shift+j'), 'J'); assert.equal(K.display('e'), 'e'); assert.equal(K.display('#'), '#');
  assert.equal(K.display('Space'), 'Space'); assert.equal(K.display('Shift+Space'), 'Shift+Space');
  assert.equal(K.display('PageDown'), 'Page Down'); assert.equal(K.display('Shift+Delete'), 'Shift+Delete');
  assert.equal(K.shortcut({}, 'refresh'), 'R'); assert.equal(K.shortcut({}, 'trash'), '#');
  assert.equal(K.shortcut({refresh:[]}, 'refresh'), ''); assert.equal(K.shortcut({}, 'nope'), '');
});

test('the hint lines follow the keys', () => {
  assert.equal(K.hint({}), 'j/k move · J/K folder · / search · c compose · r reply · a all · f forward · e archive · # delete · s star · u unread');
  assert.equal(K.markingHint({}), 'x marks · Ctrl+A marks all · e # ! v s u act on marks');
  assert.equal(K.hint({}, 1), K.hint({})); assert.match(K.hint({}, 2), /· J\/K folder · H\/L account · \/ search ·/);
  const moved = K.assign({}, 'star', 'e');
  assert.equal(K.hint(moved), 'j/k move · J/K folder · / search · c compose · r reply · a all · f forward · # delete · e star · u unread');
  assert.equal(K.markingHint(moved), 'x marks · Ctrl+A marks all · # ! v e u act on marks');
  assert.match(K.hint({prev:[]}), /^j move · /);
  assert.equal(K.markingHint({mark:[], archive:[], trash:[], spam:[], moveTo:[], star:[], toggleRead:[]}), 'Ctrl+A marks all');
});

test('every action belongs to a group, and groups are contiguous', () => {
  const seen = [];
  for (const a of K.actions) {
    assert.ok(a.group, a.id);
    if (seen[seen.length - 1] !== a.group) { assert.ok(!seen.includes(a.group), a.group); seen.push(a.group); }
  }
  assert.deepEqual(seen, ['Moving', 'Writing', 'Acting on mail', 'Window']);
});

test('a key a hand-edited file gives to two actions is reported on the loser', () => {
  assert.deepEqual(plain(K.taken({star:['e'], undo:['e']}, 'undo')), [{key:'e', by:'star'}]);
  assert.deepEqual(plain(K.taken({star:['e'], undo:['e']}, 'star')), []);
  assert.deepEqual(plain(K.taken({star:['e']}, 'archive')), [], 'a default lost to an override is not a conflict');
});

test('default settings match the backend with no file', () => {
  const s = K.defaultSettings();
  assert.deepEqual(plain(s), {v:1,keys:{},reading:{font:'',size:'m',spacing:'normal',density:'comfortable'},
    openOnMove:true,markRead:'open',remoteImages:'ask',
    notify:{off:[],quiet:{on:false,from:'22:00',to:'08:00'},showCode:true,copyCode:false},
    signatures:{},downloads:'',linger:10,bar:{hidden:[]}});
  s.keys.x = 1; assert.deepEqual(plain(K.defaultSettings().keys), {});
});

// ---- other layouts --------------------------------------------------------
// A key as Wayland sends it: the character, and the number of the key.
const typed = (nativeScanCode, text, modifiers = 0, key = 0) => ({key, text, modifiers, nativeScanCode});
const acts = (e, keys = {}) => K.lookup(keys, K.pressed(keys, e));

test('a layout in another script uses the place of the key', () => {
  const S = Qt.ShiftModifier;
  for (const [e, id] of [
    [typed(44, 'о', 0, 0x41e), 'next'], [typed(45, 'л'), 'prev'], [typed(44, 'О', S), 'nextFolder'], [typed(26, 'у'), 'archive'],
    [typed(54, 'с'), 'compose'], [typed(27, 'К', S), 'refresh'], [typed(26, 'У', S), 'archive'],   // Russian
    [typed(44, 'ξ'), 'next'], [typed(44, 'ח'), 'next'], [typed(44, 'ت'), 'next'], [typed(44, 'ㅓ'), 'next'],
    [typed(10, '۱'), ''], [typed(61, 'ظ'), 'search'],
  ]) assert.equal(acts(e), id, e.text);
  assert.equal(K.pressed({}, typed(10, '۱')), '1'); assert.equal(K.pressed({}, typed(59, 'б')), ',');
  assert.equal(K.pressed({}, typed(26, 'У', S)), 'Shift+e');
  // Without a place (an event some tool made up) there is nothing to go by.
  assert.equal(K.pressed({}, typed(undefined, 'о')), 'о');
  assert.equal(K.pressed({}, typed(44, 'о', Qt.ControlModifier)), null);
});

test('the place follows the keys the user chose, and what was typed goes before it', () => {
  assert.equal(acts(typed(24, 'й'), {archive:['q']}), 'archive'); assert.equal(acts(typed(26, 'у'), {archive:['q']}), '');
  // Someone gave the Cyrillic letter itself to another action.
  assert.equal(acts(typed(44, 'о'), {star:['о']}), 'star');
});

test('Latin layouts go by the character alone', () => {
  // Azerbaijani and Russian type № with Shift+3: it must not delete.
  for (const e of [typed(12, '№', Qt.ShiftModifier), typed(12, '§', Qt.ShiftModifier), typed(26, '€'), typed(47, 'ç'), typed(34, 'ö'), typed(48, 'ə')])
    assert.equal(acts(e), '', e.text);
  // AZERTY: the letter typed, not the place.
  assert.equal(acts(typed(24, 'a', 0, Qt.Key_A)), 'replyAll'); assert.equal(acts(typed(47, 'm', 0, 0x4d)), '');
});

test('the dot of the slash key searches unless it has an action', () => {
  assert.equal(acts(typed(61, '.')), 'search'); assert.equal(acts(typed(60, '.')), '');
  assert.equal(acts(typed(61, '.'), {star:['.']}), 'star'); assert.equal(acts(typed(61, '.'), {search:['w']}), '');
});

test('add gives an action one more key, three at most', () => {
  const two = K.add({}, 'archive', 'q');
  assert.deepEqual(plain(two), {archive:['e', 'q']});
  assert.equal(K.lookup(two, 'e'), 'archive'); assert.equal(K.lookup(two, 'q'), 'archive');
  const taken = K.add(two, 'archive', 's');
  assert.deepEqual(plain(taken), {archive:['e', 'q', 's'], star:[]});
  for (const same of [K.add(taken, 'archive', 'w'), K.add(taken, 'archive', 'q'), K.add(taken, 'star', 'Escape'), K.add(taken, 'nope', 'w')]) assert.equal(same, taken);
  // Back to the defaults leaves nothing to store.
  assert.deepEqual(plain(K.add(K.assign({}, 'trash', '#'), 'trash', 'Delete')), {});
  assert.deepEqual(plain(K.add({archive:[]}, 'archive', 'e')), {});
});

// ---- the panel ------------------------------------------------------------
function controller(file, state) {
  const context = vm.createContext(state);
  const source = fs.readFileSync(new URL('../' + file, import.meta.url), 'utf8');
  for (const [fn] of source.matchAll(/^  function \w+\([^\n]*\) \{[\s\S]*?^  \}/gm)) vm.runInContext(fn, context);
  return context;
}

function panel(keys) {
  const calls = [], requests = [], later = [];
  const settings = K.defaultSettings(); settings.keys = keys || {};
  const p = controller('Panel.qml', {Qt: {...Qt, callLater: f => later.push(f)}, KeyTable: K, settings,
    busy:false, confirming:false, sending:false, saving:false, configured:true, phase:'mail', aboutOpen:false, pickerMode:'', draft:null,
    folderRole:'inbox', closing:0, holdTimer:{stop(){}, start(){}}, pendingLink:'',
    settingsLoader:{item:null},
    accounts:[], accountId:'', switchingTo:'',
    marked:[], query:'', status:'', opened:true, email:'a@example.test', loginAddress:'', signInError:'',
    window:{visible:false}, statusTimer:{interval:0, restart(){}, stop(){}}, keySink:{forceActiveFocus(){}},
    confirmDialog:{handleKey:()=>true}, composerLoader:{item:null}, settingsLoaded:false, markPending:null, pendingSettings:{}, settingsSeq:0,
    readerLoader:{item:{scrollBy:n => calls.push(['scroll', n])}},
    listLoader:{item:{searchField:{text:'', forceActiveFocus:() => calls.push(['search'])}}},
    backend:{session:'one', request:(cmd, args, cb) => requests.push({cmd, args, cb})}});
  for (const [name, args] of [['moveCurrent'], ['selectFolderBy'], ['moveCursor'], ['compose'], ['refreshAll'],
    ['toggleStar'], ['toggleSeen'], ['toggleMark'], ['loadImages'], ['undoLast'], ['showAbout'], ['openCurrent'],
    ['markAll'], ['clearMarks'], ['hideWindow'], ['reportSpam'], ['openPicker'], ['moveInThread']])
    p[name] = (...a) => calls.push([name, ...a]);
  return {p, calls, requests, later};
}

const press = (p, key, text, modifiers = 0) => p.handleKey({key, text, modifiers});

test('with no settings every key does what it did before', () => {
  const cases = [
    [Qt.Key_J, 'j', 0, ['moveCursor', 1]], [Qt.Key_J, 'J', Qt.ShiftModifier, ['selectFolderBy', 1]],
    [0x4b, 'K', Qt.ShiftModifier, ['selectFolderBy', -1]], [0x4b, 'k', 0, ['moveCursor', -1]],
    [Qt.Key_Down, '', 0, ['moveCursor', 1]], [Qt.Key_Up, '', 0, ['moveCursor', -1]],
    [Qt.Key_Return, '\r', 0, ['openCurrent', false]], [Qt.Key_Enter, '\r', 0, ['openCurrent', false]],
    [Qt.Key_Space, ' ', 0, ['scroll', 300]], [Qt.Key_Space, ' ', Qt.ShiftModifier, ['scroll', -300]],
    [Qt.Key_PageDown, '', 0, ['scroll', 300]], [Qt.Key_PageUp, '', 0, ['scroll', -300]],
    [Qt.Key_Slash, '/', 0, ['search']], [0x43, 'c', 0, ['compose', 'new']],
    [Qt.Key_R, 'r', 0, ['compose', 'reply']], [Qt.Key_R, 'R', Qt.ShiftModifier, ['refreshAll']],
    [Qt.Key_A, 'a', 0, ['compose', 'reply_all']], [0x46, 'f', 0, ['compose', 'forward']],
    [Qt.Key_E, 'e', 0, ['moveCurrent', 'all']], [Qt.Key_E, 'E', Qt.ShiftModifier, ['moveCurrent', 'all']],
    [Qt.Key_NumberSign, '#', Qt.ShiftModifier, ['moveCurrent', 'trash']], [Qt.Key_Delete, '', 0, ['moveCurrent', 'trash']],
    [0x53, 's', 0, ['toggleStar']], [0x55, 'u', 0, ['toggleSeen']], [0x58, 'x', 0, ['toggleMark']],
    [0x4e, 'n', 0, ['moveInThread', 1]], [0x50, 'p', 0, ['moveInThread', -1]],
    [0x47, 'g', 0, ['openPicker', 'go']], [0x56, 'v', 0, ['openPicker', 'move']], [0x21, '!', Qt.ShiftModifier, ['reportSpam']],
    [0x49, 'i', 0, ['loadImages']], [Qt.Key_Z, 'z', 0, ['undoLast']],
    [Qt.Key_Question, '?', Qt.ShiftModifier, ['showAbout']], [Qt.Key_A, '\u0001', Qt.ControlModifier, ['markAll']],
    [Qt.Key_Escape, '\u001b', 0, ['hideWindow']],
  ];
  for (const [key, text, modifiers, expected] of cases) {
    const {p, calls} = panel();
    assert.equal(press(p, key, text, modifiers), true, text || String(key));
    assert.deepEqual(calls, [expected], text || String(key));
  }
  const {p, calls} = panel();
  assert.equal(press(p, 0x57, 'w', 0), false); assert.equal(press(p, Qt.Key_E, '\u0005', Qt.ControlModifier), false);
  assert.deepEqual(calls, []);
});

test('keys work in Russian, in About too', () => {
  const {p, calls} = panel();
  p.updates = {activate:() => calls.push(['update'])};
  assert.equal(p.handleKey(typed(44, 'о')), true); assert.equal(p.handleKey(typed(61, '.')), true);
  assert.deepEqual(calls, [['moveCursor', 1], ['search']]); calls.length = 0;
  p.aboutOpen = true; p.handleKey(typed(30, 'г')); assert.deepEqual(calls, [['update']]);
  p.handleKey(typed(16, '?', Qt.ShiftModifier)); assert.equal(p.aboutOpen, false);
  p.handleKey(typed(59, 'б')); assert.equal(p.phase, 'settings');
});

test('u in About checks for updates, once for each press', () => {
  const {p, calls} = panel();
  p.aboutOpen = true; p.updates = {activate:() => calls.push(['update'])};
  p.handleKey({key:0x55, text:'u', modifiers:0});
  p.handleKey({key:0x55, text:'u', modifiers:0, isAutoRepeat:true});
  assert.deepEqual(calls, [['update']]); assert.equal(p.aboutOpen, true);
  press(p, 0x55, 'U', Qt.ShiftModifier); press(p, 0x55, '\u0015', Qt.ControlModifier);
  assert.equal(calls.length, 2);
  assert.equal(press(p, Qt.Key_Escape, '\u001b'), true); assert.equal(p.aboutOpen, false);
});

test('a key from the settings replaces the default', () => {
  const {p, calls} = panel({archive:['Shift+e']});
  assert.equal(press(p, Qt.Key_E, 'E', Qt.ShiftModifier), true);
  assert.deepEqual(calls, [['moveCurrent', 'all']]);
  calls.length = 0;
  assert.equal(press(p, Qt.Key_E, 'e', 0), false);
  assert.deepEqual(calls, []);
  const off = panel({trash:[]});
  assert.equal(press(off.p, Qt.Key_Delete, '', 0), false); assert.equal(press(off.p, Qt.Key_NumberSign, '#', 0), false);
  assert.deepEqual(off.calls, []);
});

test('digits and H, L open the other accounts', () => {
  const three = {accounts:['A', 'B', 'C'].map(id => ({id, email:id + '@example.test'})), accountId:'A'};
  const opened = (state, keys, ...presses) => {
    const {p, requests, calls} = panel(keys); Object.assign(p, state);
    for (const e of presses) { p.handleKey({modifiers:0, ...e}); p.busy = false; }
    return [requests.map(r => r.cmd + ' ' + r.args.account), calls];
  };
  const H = {key:0x48, text:'H', modifiers:Qt.ShiftModifier}, L = {key:0x4c, text:'L', modifiers:Qt.ShiftModifier};
  const digit = n => ({key:0x30 + n, text:String(n)});
  assert.deepEqual(opened(three, {}, digit(3), L, H), [['select C', 'select B', 'select C'], []]);
  assert.deepEqual(opened({...three, accountId:'C'}, {}, L), [['select A'], []]);
  // The open one, no such account, a key held down.
  assert.deepEqual(opened(three, {}, digit(1), digit(4), digit(0), {...L, isAutoRepeat:true}, {...digit(2), isAutoRepeat:true}), [[], []]);
  // A digit with an action of its own, and a Persian digit.
  assert.deepEqual(opened(three, {star:['2']}, digit(2)), [[], [['toggleStar']]]);
  assert.deepEqual(opened(three, {}, typed(11, '۲')), [['select B'], []]);
  const one = {accounts:three.accounts.slice(0, 1), accountId:'A'};
  assert.deepEqual(opened(one, {}, digit(1), L), [[], []]);
});

test('in settings, keys go to the settings screen first', () => {
  const {p, calls} = panel(); const routed = [];
  p.openSettings(); assert.equal(p.phase, 'settings');
  p.settingsLoader.item = {route: e => { routed.push(e.key); return e.key !== Qt.Key_Escape; }};
  assert.equal(press(p, Qt.Key_J, 'j', 0), true); assert.equal(press(p, Qt.Key_A, '\u0001', Qt.ControlModifier), true);
  assert.deepEqual(routed, [Qt.Key_J, Qt.Key_A]); assert.deepEqual(calls, []);
  // Whatever the screen leaves, Esc still goes back to mail.
  assert.equal(press(p, Qt.Key_Escape, '\u001b', 0), true); assert.equal(p.phase, 'mail');
});

test('comma opens settings, Esc returns to mail, nothing else acts there', () => {
  const {p, calls} = panel();
  p.marked = [5];
  assert.equal(press(p, Qt.Key_Comma, ',', 0), true); assert.equal(p.phase, 'settings');
  assert.equal(press(p, Qt.Key_E, 'e', 0), false); assert.equal(press(p, Qt.Key_J, 'j', 0), false);
  assert.equal(press(p, Qt.Key_Escape, '\u001b', 0), true);
  assert.equal(p.phase, 'mail'); assert.deepEqual(calls, []); assert.deepEqual(p.marked, [5]);
  // Not over a draft or a dialog.
  p.draft = {}; p.openSettings(); assert.equal(p.phase, 'mail');
  p.draft = null; p.confirming = true; p.openSettings(); assert.equal(p.phase, 'mail');
});

test('settings load after sign-in and a failed load keeps them', () => {
  const {p, requests} = panel();
  Object.assign(p, {accounts:[], accountId:'', version:'', configured:false, pollTimer:{restart(){}}, resetMailbox(){}});
  p.applyAccount({configured:true, session:'one', account:'A', accounts:[], email:'a@example.test'});
  const load = requests.find(r => r.cmd === 'settings'); assert.ok(load);
  const next = K.defaultSettings(); next.linger = 30;
  load.cb(true, next); assert.equal(p.settings.linger, 30);
  p.loadSettings(); requests.pop().cb(false, 'broken'); assert.equal(p.settings.linger, 30);
  requests.length = 0;
  p.applyAccount({configured:false, session:'one', account:'', accounts:[], email:''});
  assert.deepEqual(requests, []);
});

test('saving a setting takes the backend reply or shows its error', () => {
  const {p, requests} = panel(); const results = [];
  p.saveSetting('linger', 30, ok => results.push(ok));
  const save = requests.pop(); assert.equal(save.cmd, 'set_setting'); assert.deepEqual(plain(save.args), {key:'linger', value:30});
  const next = K.defaultSettings(); next.linger = 30;
  save.cb(true, next); assert.equal(p.settings.linger, 30); assert.equal(p.status, 'Saved');
  p.saveSetting('linger', 5, ok => results.push(ok)); requests.pop().cb(false, 'Choose off, 10 or 30 minutes');
  assert.equal(p.settings.linger, 30); assert.equal(p.status, 'Choose off, 10 or 30 minutes');
  assert.deepEqual(results, [true, false]);
  assert.deepEqual(plain(p.pendingSettings), {}, 'answered saves leave nothing pending');
});

test('Enter goes on with a draft, and keys rest while a folder is chosen', () => {
  const {p, calls} = panel();
  p.folderRole = 'drafts';
  press(p, Qt.Key_Return, '\r'); assert.deepEqual(calls, [['compose', 'edit']]);
  calls.length = 0; p.pickerMode = 'go';
  assert.equal(press(p, Qt.Key_E, 'e'), true); assert.deepEqual(calls, []);
  press(p, Qt.Key_Escape, '\u001b'); assert.equal(p.pickerMode, '');
});

test('closing with a mail that cannot be kept shows the window again only after the close handler', () => {
  const {p, later, requests, calls} = panel(); p.draft = {owner:'A', composer:'1'};
  p.composerLoader.item = {dirty:true, message:() => ({body:'x'}), focusFirst(){}};
  p.requestClose(); requests.pop().cb(false, 'no');
  assert.equal(p.window.visible, false); assert.equal(p.confirming, true); assert.equal(later.length, 1);
  later.shift()(); assert.equal(p.window.visible, true);
  // The host closed it meanwhile: stay hidden.
  p.window.visible = false; p.requestClose(); p.opened = false; later.shift()(); assert.equal(p.window.visible, false);
  assert.deepEqual(calls, []);
});
