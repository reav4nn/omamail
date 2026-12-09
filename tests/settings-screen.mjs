// Run with node --test tests/settings-screen.mjs. The settings screen's key
// routing (components/Settings.qml) and the Keyboard area's capture flow
// (components/settings/KeyboardArea.qml), driven through their top-level
// functions with fake neighbours.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const Qt = {
  Key_Space: 0x20, Key_NumberSign: 0x23, Key_Comma: 0x2c, Key_Slash: 0x2f, Key_Question: 0x3f,
  Key_A: 0x41, Key_E: 0x45, Key_H: 0x48, Key_J: 0x4a, Key_K: 0x4b, Key_L: 0x4c, Key_Q: 0x51, Key_R: 0x52, Key_Z: 0x5a,
  Key_Escape: 0x01000000, Key_Tab: 0x01000001, Key_Backtab: 0x01000002, Key_Backspace: 0x01000003,
  Key_Return: 0x01000004, Key_Enter: 0x01000005, Key_Delete: 0x01000007, Key_Home: 0x01000010,
  Key_End: 0x01000011, Key_Left: 0x01000012, Key_Up: 0x01000013, Key_Right: 0x01000014,
  Key_Down: 0x01000015, Key_PageUp: 0x01000016, Key_PageDown: 0x01000017,
  Key_Shift: 0x01000020, Key_Control: 0x01000021, Key_Meta: 0x01000022, Key_Alt: 0x01000023,
  Key_CapsLock: 0x01000024, Key_Super_L: 0x01000053, Key_Super_R: 0x01000054, Key_AltGr: 0x01001103,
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

function controller(file, state) {
  const context = vm.createContext(state);
  const source = fs.readFileSync(new URL('../' + file, import.meta.url), 'utf8');
  for (const [fn] of source.matchAll(/^  function \w+\([^\n]*\) \{[\s\S]*?^  \}/gm)) vm.runInContext(fn, context);
  return context;
}

const ev = (key, text = '', modifiers = 0) => ({key, text, modifiers});

// ---- the screen -------------------------------------------------------------
function fakeArea(count = 4) {
  const log = [];
  return {
    log, current: 0, count, capturing: false, taken: [],
    move(step) { log.push(['move', step]); },
    activate() { log.push(['activate']); },
    cancel() { log.push(['cancel']); const was = this.capturing; this.capturing = false; return was; },
    take(event) { if (this.capturing) { this.taken.push(event.key); return true; } return false; },
  };
}

function screen(area = fakeArea()) {
  const app = {left: 0, backToMailbox() { this.left++; }};
  const s = controller('components/Settings.qml', {Qt, KeyTable: K, app, areaIndex: 0, inArea: false,
    areas: [{title:'Keyboard'}, {title:'Reading'}, {title:'Behaviour'}, {title:'Notifications'}, {title:'Writing'}, {title:'Other'}],
    areaLoader: {item: area}});
  return {s, app, area};
}

test('l and Tab go into the area, h and Shift+Tab come back', () => {
  for (const [into, back] of [[ev(Qt.Key_L, 'l'), ev(Qt.Key_H, 'h')],
    [ev(Qt.Key_Tab, '\t'), ev(Qt.Key_Backtab, '', Qt.ShiftModifier)],
    [ev(Qt.Key_Right), ev(Qt.Key_Left)]]) {
    const {s} = screen();
    assert.equal(s.route(into), true); assert.equal(s.inArea, true);
    assert.equal(s.route(back), true); assert.equal(s.inArea, false);
  }
  const {s} = screen();
  s.route(ev(Qt.Key_Tab, '\t')); s.route(ev(Qt.Key_Tab, '', Qt.ShiftModifier)); assert.equal(s.inArea, false);
});

test('j and k move on the side that has the cursor', () => {
  const {s, area} = screen();
  assert.equal(s.route(ev(Qt.Key_J, 'j')), true); assert.equal(s.areaIndex, 1);
  s.route(ev(Qt.Key_Down)); assert.equal(s.areaIndex, 2);
  s.route(ev(Qt.Key_K, 'k')); s.route(ev(Qt.Key_Up)); s.route(ev(Qt.Key_Up)); assert.equal(s.areaIndex, 0, 'stops at the top');
  for (let i = 0; i < 9; i++) s.route(ev(Qt.Key_J, 'j'));
  assert.equal(s.areaIndex, 5, 'stops at the bottom');
  s.areaIndex = 0; s.route(ev(Qt.Key_L, 'l'));
  s.route(ev(Qt.Key_J, 'j')); s.route(ev(Qt.Key_K, 'k')); s.route(ev(Qt.Key_Down));
  assert.deepEqual(area.log, [['move', 1], ['move', -1], ['move', 1]]); assert.equal(s.areaIndex, 0);
});

test('Enter opens the area from the list and changes the row inside it', () => {
  const {s, area} = screen();
  s.route(ev(Qt.Key_Return, '\r')); assert.equal(s.inArea, true); assert.deepEqual(area.log, []);
  s.route(ev(Qt.Key_Return, '\r')); s.route(ev(Qt.Key_Space, ' ')); s.route(ev(Qt.Key_Enter, '\r'));
  assert.deepEqual(area.log, [['activate'], ['activate'], ['activate']]);
});

test('an area with nothing in it cannot be entered', () => {
  const {s} = screen(null);
  s.areaLoader.item = null;
  assert.equal(s.route(ev(Qt.Key_L, 'l')), true); assert.equal(s.inArea, false);
  s.route(ev(Qt.Key_Return, '\r')); assert.equal(s.inArea, false);
  const empty = screen(fakeArea(0)).s; empty.route(ev(Qt.Key_Tab, '\t')); assert.equal(empty.inArea, false);
});

test('Esc asks the area first, then leaves to mail', () => {
  const {s, app, area} = screen();
  s.route(ev(Qt.Key_L, 'l')); area.capturing = true;
  assert.equal(s.route(ev(Qt.Key_Escape, '\u001b')), true);
  assert.equal(app.left, 0); assert.equal(area.capturing, false); assert.equal(s.inArea, true);
  assert.equal(s.route(ev(Qt.Key_Escape, '\u001b')), true); assert.equal(app.left, 1);
  // From the list the area is not asked.
  const list = screen(); list.s.route(ev(Qt.Key_Escape, '\u001b'));
  assert.deepEqual(list.area.log, []); assert.equal(list.app.left, 1);
});

test('while the area takes keys, they do not move anything', () => {
  const {s, area} = screen();
  s.route(ev(Qt.Key_L, 'l')); area.capturing = true;
  for (const e of [ev(Qt.Key_J, 'j'), ev(Qt.Key_H, 'h'), ev(Qt.Key_Tab, '\t'), ev(Qt.Key_Q, 'q', Qt.ControlModifier)])
    assert.equal(s.route(e), true);
  assert.deepEqual(area.taken, [Qt.Key_J, Qt.Key_H, Qt.Key_Tab, Qt.Key_Q]);
  assert.deepEqual(area.log, []); assert.equal(s.inArea, true);
});

test('choosing an area puts the cursor back on the list', () => {
  const {s} = screen();
  s.route(ev(Qt.Key_L, 'l'));
  s.chooseArea(3); assert.equal(s.areaIndex, 3); assert.equal(s.inArea, false);
  s.chooseArea(9); assert.equal(s.areaIndex, 3);
});

// ---- the Keyboard area ------------------------------------------------------
function keyboard(keys = {}) {
  const app = {
    settings: {...K.defaultSettings(), keys}, saves: [], flashes: [], confirms: [],
    saveSetting(key, value, done) { this.saves.push({key, value: plain(value), done}); },
    flash(text) { this.flashes.push(text); },
    askConfirm(message, confirmText, action) { this.confirms.push({message, confirmText, action}); },
  };
  const k = controller('components/settings/KeyboardArea.qml', {Qt, KeyTable: K, app, current: 0, capturing: false,
    count: K.actions.length + 1});
  return {k, app};
}

const row = id => K.actions.findIndex(a => a.id === id);

test('Enter starts capture and the next key becomes the action\'s only key', () => {
  const {k, app} = keyboard();
  k.current = row('star');
  k.activate(); assert.equal(k.capturing, true);
  assert.equal(k.take(ev(Qt.Key_Q, 'q')), true);
  assert.equal(k.capturing, false);
  assert.deepEqual(app.saves.map(s => [s.key, s.value]), [['keys', {star:['q']}]]);
  // Shift and Delete are keys like any other here.
  k.current = row('undo'); k.activate(); k.take(ev(Qt.Key_Delete));
  assert.deepEqual(app.saves[1].value, plain(K.assign({}, 'undo', 'Delete')));
  k.current = row('refresh'); k.activate(); k.take(ev(Qt.Key_Q, 'Q', Qt.ShiftModifier));
  assert.deepEqual(app.saves[2].value, {refresh:['Shift+q']});
});

test('a reserved key keeps the capture open and says so', () => {
  const {k, app} = keyboard();
  k.current = row('star'); k.activate();
  for (const e of [ev(Qt.Key_Return, '\r'), ev(Qt.Key_Comma, ','), ev(Qt.Key_Up), ev(Qt.Key_Left), ev(Qt.Key_Down, '', Qt.ShiftModifier)]) {
    assert.equal(k.take(e), true);
    assert.equal(k.capturing, true);
  }
  assert.deepEqual(app.flashes, Array(5).fill('That key is reserved'));
  k.take(ev(Qt.Key_Q, '\u0011', Qt.ControlModifier));
  assert.equal(app.flashes.at(-1), 'Ctrl, Alt and Super keys cannot be used here'); assert.equal(k.capturing, true);
  assert.deepEqual(app.saves, []);
});

test('a modifier pressed on its own waits for the key that follows', () => {
  const {k, app} = keyboard();
  k.current = row('star'); k.activate();
  for (const key of [Qt.Key_Shift, Qt.Key_Control, Qt.Key_Alt, Qt.Key_Meta, Qt.Key_Super_L, Qt.Key_CapsLock, Qt.Key_AltGr])
    assert.equal(k.take(ev(key, '', key === Qt.Key_Shift ? Qt.ShiftModifier : 0)), true);
  assert.equal(k.capturing, true); assert.deepEqual(app.flashes, []); assert.deepEqual(app.saves, []);
});

test('Esc leaves capture without a change', () => {
  const {k, app} = keyboard();
  assert.equal(k.cancel(), false);
  k.activate(); assert.equal(k.cancel(), true); assert.equal(k.capturing, false);
  assert.deepEqual(app.saves, []);
});

test('taking a key from another action says which one lost it', () => {
  const {k, app} = keyboard();
  k.current = row('star'); k.activate(); k.take(ev(Qt.Key_E, 'e'));
  assert.deepEqual(app.saves[0].value, {star:['e'], archive:[]});
  app.saves[0].done(true); assert.equal(app.flashes.at(-1), 'Saved · Archive has no key now');
  // Only one of two keys taken: the other action keeps one.
  k.current = row('undo'); k.activate(); k.take(ev(Qt.Key_NumberSign, '#', Qt.ShiftModifier));
  app.saves[1].done(true); assert.equal(app.flashes.at(-1), 'Saved · # moved from Delete');
  // A failed save leaves the backend's message alone.
  const before = app.flashes.length; app.saves[1].done(false); assert.equal(app.flashes.length, before);
});

test('the key an action already has changes nothing', () => {
  const {k, app} = keyboard();
  k.current = row('archive'); k.activate(); k.take(ev(Qt.Key_E, 'e'));
  assert.equal(k.capturing, false); assert.deepEqual(app.saves, []);
});

test('Backspace or Delete on a row puts its default keys back', () => {
  const {k, app} = keyboard({star:['e'], archive:[]});
  k.current = row('archive');
  assert.equal(k.take(ev(Qt.Key_Backspace)), true);
  assert.deepEqual(app.saves[0].value, {star:[]});
  k.current = row('star'); k.take(ev(Qt.Key_Delete));
  assert.deepEqual(app.saves[1].value, {archive:[]});
  // Already the default: nothing to save.
  k.current = row('undo'); k.take(ev(Qt.Key_Backspace));
  assert.equal(app.saves.length, 2); assert.equal(app.flashes.at(-1), 'Undo already has its default key');
});

test('other keys outside capture are left to the screen', () => {
  const {k} = keyboard();
  for (const e of [ev(Qt.Key_J, 'j'), ev(Qt.Key_Return, '\r'), ev(Qt.Key_Tab, '\t'), ev(Qt.Key_Delete, '', Qt.ControlModifier)])
    assert.equal(k.take(e), false);
});

test('Reset all asks first and then clears every change', () => {
  const {k, app} = keyboard({star:['e'], archive:[]});
  k.current = k.count - 1; k.activate();
  assert.equal(k.capturing, false); assert.equal(app.confirms.length, 1);
  assert.match(app.confirms[0].message, /default/); assert.equal(app.confirms[0].confirmText, 'Reset');
  assert.deepEqual(app.saves, []);
  app.confirms[0].action(); assert.deepEqual(app.saves.map(s => [s.key, s.value]), [['keys', {}]]);
  // Nothing changed: nothing to ask.
  const fresh = keyboard(); fresh.k.current = fresh.k.count - 1; fresh.k.activate();
  assert.deepEqual(fresh.app.confirms, []); assert.equal(fresh.app.flashes.at(-1), 'Every key is already the default');
});

test('the cursor stays on the rows and holds still while capturing', () => {
  const {k} = keyboard();
  k.move(-1); assert.equal(k.current, 0);
  k.move(100); assert.equal(k.current, k.count - 1);
  k.current = 2; k.activate(); k.move(1); assert.equal(k.current, 2);
});
