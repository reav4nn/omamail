// Run with node --test tests/settings-screen.mjs. The settings screen's key
// routing (components/Settings.qml) and the Keyboard area's capture flow
// (components/settings/KeyboardArea.qml), driven through their top-level
// functions with fake neighbours.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
import os from 'node:os';
import path from 'node:path';
import {spawnSync} from 'node:child_process';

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

test('a held Enter does not press a row again', () => {
  const {s, area} = screen();
  s.route(ev(Qt.Key_L, 'l'));
  s.route(ev(Qt.Key_Return, '\r')); s.route({...ev(Qt.Key_Return, '\r'), isAutoRepeat: true});
  assert.deepEqual(area.log, [['activate']]);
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
    pendingOr(key, current) { return current; },
    flash(text) { this.flashes.push(text); },
    askConfirm(message, confirmText, action) { this.confirms.push({message, confirmText, action}); },
  };
  const k = controller('components/settings/KeyboardArea.qml', {Qt, KeyTable: K, app, current: 0, capturing: false, adding: false,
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

test('a adds a key beside the ones the action has', () => {
  const {k, app} = keyboard();
  k.current = row('archive');
  assert.equal(k.take(ev(Qt.Key_A, 'a')), true); assert.equal(k.capturing, true);
  k.take({...ev(Qt.Key_A, 'a'), isAutoRepeat:true}); assert.equal(k.capturing, true); assert.deepEqual(app.saves, []);
  k.take(ev(Qt.Key_Q, 'q')); assert.equal(k.capturing, false);
  assert.deepEqual(app.saves.map(s => s.value), [{archive:['e', 'q']}]);
  // Enter after that replaces again.
  k.activate(); k.take(ev(Qt.Key_Q, 'q')); assert.deepEqual(app.saves[1].value, {archive:['q']});
  const full = keyboard({archive:['e', 'q', 'w']});
  full.k.current = row('archive'); full.k.take(ev(0x2b, '+')); assert.equal(full.k.capturing, false);
  assert.deepEqual(full.app.flashes, ['Archive already has 3 keys']);
  full.k.current = full.k.count - 1; full.k.take(ev(Qt.Key_A, 'a')); assert.equal(full.k.capturing, false);
});

test('a key pressed in another script is saved by its place', () => {
  const {k, app} = keyboard(); const at = (nativeScanCode, text) => ({...ev(0, text), nativeScanCode});
  k.current = row('archive'); k.activate(); k.take(at(24, 'й'));
  assert.deepEqual(app.saves[0].value, {archive:['q']});
  k.take(at(38, 'ф')); assert.equal(k.capturing, true); assert.equal(k.adding, true);
  const {s, area} = screen(); s.route(at(46, 'д')); s.route(at(44, 'о'));
  assert.deepEqual(area.log, [['move', 1]]);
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

// ---- helpers of the other areas (Format.js) -----------------------------------
const Fmt = (() => {
  const context = vm.createContext({Qt});
  const source = fs.readFileSync(new URL('../Format.js', import.meta.url), 'utf8').replace(/^\.pragma library$/m, '');
  vm.runInContext(source, context);
  return context;
})();

// ---- saves built on saves not answered yet (Panel.qml) -----------------------
// The real panel's saveSetting and pendingOr, with the transport replaced.
function panel(settings = K.defaultSettings()) {
  const requests = [];
  const p = controller('Panel.qml', {Qt, KeyTable: K, settings, settingsLoaded: true, pendingSettings: {}, settingsSeq: 0,
    markPending: null, status: '', undoId: 0, threadTimer: {stop() {}}, statusTimer: {interval: 0, restart() {}, stop() {}},
    backend: {session: 'one', request: (cmd, args, cb) => requests.push({cmd, args: plain(args), cb})}});
  const saves = () => requests.filter(r => r.cmd === 'set_setting');
  // The backend's answer: the stored settings with that one change.
  const answer = (r, ok = true) => {
    if (!ok) return r.cb(false, 'Could not save');
    const next = plain(p.settings);
    const [head, tail] = r.args.key.split('.');
    if (tail) next[head][tail] = r.args.value; else next[head] = r.args.value;
    r.cb(true, next);
  };
  return {p, saves, answer};
}

test('a second key chosen before the first is saved keeps the first', () => {
  const {p, saves, answer} = panel();
  const k = controller('components/settings/KeyboardArea.qml', {Qt, KeyTable: K, app: p, current: 0, capturing: false, adding: false,
    count: K.actions.length + 1});
  k.current = row('star'); k.activate(); k.take(ev(Qt.Key_Q, 'q'));
  k.current = row('refresh'); k.activate(); k.take(ev(Qt.Key_Z, 'Z', Qt.ShiftModifier));
  assert.deepEqual(saves().map(r => r.args.value), [{star: ['q']}, {star: ['q'], refresh: ['Shift+z']}]);
  // The first reply leaves the newer value pending; the second settles it.
  answer(saves()[0]);
  assert.deepEqual(plain(p.pendingOr('keys', p.settings.keys)), {star: ['q'], refresh: ['Shift+z']});
  answer(saves()[1]);
  assert.deepEqual(plain(p.settings.keys), {star: ['q'], refresh: ['Shift+z']});
  assert.deepEqual(plain(p.pendingSettings), {});
  // Backspace and Reset all read the pending value too.
  k.current = row('star'); k.take(ev(Qt.Key_Backspace));
  assert.deepEqual(saves()[2].args.value, {refresh: ['Shift+z']});
  k.current = row('refresh'); k.take(ev(Qt.Key_Backspace));
  assert.deepEqual(saves()[3].args.value, {});
  const asked = [];
  p.askConfirm = (message, confirmText, action) => asked.push(action);
  k.current = k.count - 1; k.activate();
  assert.equal(asked.length, 0, 'every key is already on its way back to the default');
});

test('a failed save drops its pending value and the stored one shows again', () => {
  const {p, saves, answer} = panel();
  p.saveSetting('notify.off', ['a@x.com']);
  assert.deepEqual(plain(p.pendingOr('notify.off', p.settings.notify.off)), ['a@x.com']);
  let result = null;
  p.saveSetting('bar.hidden', ['a@x.com'], ok => { result = ok; });
  answer(saves()[0], false);
  assert.deepEqual(plain(p.pendingOr('notify.off', p.settings.notify.off)), []);
  assert.deepEqual(plain(p.pendingOr('bar.hidden', p.settings.bar.hidden)), ['a@x.com'], 'other keys stay pending');
  answer(saves()[1]); assert.equal(result, true);
  assert.deepEqual(plain(p.settings.bar.hidden), ['a@x.com'], 'now stored, not pending');
  assert.deepEqual(plain(p.pendingSettings), {});
  // An older failure leaves a newer request pending.
  p.saveSetting('notify.off', ['a@x.com']); p.saveSetting('notify.off', ['a@x.com', 'b@y.com']);
  answer(saves()[2], false);
  assert.deepEqual(plain(p.pendingOr('notify.off', [])), ['a@x.com', 'b@y.com']);
  // A new session forgets requests whose replies will never come.
  Object.assign(p, {listToken: 0, messages: {clear() {}}, openTimer: p.statusTimer, markTimer: p.statusTimer, dropView() {}, setQuery() {}});
  p.resetMailbox();
  assert.deepEqual(plain(p.pendingSettings), {});
});

test('account lists and quiet hours build on the change not answered yet', () => {
  const {p, saves} = panel();
  p.accounts = [{email: 'a@x.com'}, {email: 'b@y.com'}];
  const n = controller('components/settings/NotificationsArea.qml', {Qt, Fmt, app: p,
    get notify() { return p.settings.notify; }, get quiet() { return p.settings.notify.quiet; }});
  n.setNotifies('a@x.com', false); n.setNotifies('b@y.com', false);
  assert.deepEqual(saves().map(r => r.args.value), [['a@x.com'], ['a@x.com', 'b@y.com']]);
  n.saveQuiet({on: true}); n.saveQuiet({from: '23:00'});
  assert.deepEqual(saves()[3].args.value, {on: true, from: '23:00', to: '08:00'});
  const o = controller('components/settings/OtherArea.qml', {Qt, Fmt, app: p, get settings() { return p.settings; }});
  o.setCounted('a@x.com', false); o.setCounted('b@y.com', false); o.setCounted('a@x.com', true);
  assert.deepEqual(saves().slice(4).map(r => r.args.value), [['a@x.com'], ['a@x.com', 'b@y.com'], ['b@y.com']]);
});

test('quiet hours are read as H:MM or HH:MM and nothing else', () => {
  assert.equal(Fmt.parseTime('7:30'), 450);
  assert.equal(Fmt.parseTime('07:30'), 450);
  assert.equal(Fmt.parseTime(' 22:00 '), 1320);
  assert.equal(Fmt.parseTime('0:00'), 0);
  assert.equal(Fmt.parseTime('23:59'), 1439);
  for (const bad of ['25:00', '24:00', '7', '', '7:60', '7:5', '123:00', 'ab:cd', '7:30pm', '-1:30', null, undefined])
    assert.equal(Fmt.parseTime(bad), null, String(bad));
});

test('minutes are written back as HH:MM', () => {
  assert.equal(Fmt.formatTime(0), '00:00');
  assert.equal(Fmt.formatTime(450), '07:30');
  assert.equal(Fmt.formatTime(1439), '23:59');
  assert.equal(Fmt.formatTime(Fmt.parseTime('9:05')), '09:05');
});

test('accountsWithout keeps the accounts not listed, whatever the case', () => {
  const accounts = [{email: 'a@x.com'}, {email: 'B@y.com'}, {email: 'c@z.com'}];
  assert.deepEqual(plain(Fmt.accountsWithout(accounts, ['b@Y.com'])), ['a@x.com', 'c@z.com']);
  assert.deepEqual(plain(Fmt.accountsWithout(accounts, [])), ['a@x.com', 'B@y.com', 'c@z.com']);
  assert.deepEqual(plain(Fmt.accountsWithout(['a@x.com', 'd@w.com'], ['A@X.COM'])), ['d@w.com']);
  assert.deepEqual(plain(Fmt.accountsWithout(null, ['a@x.com'])), []);
  assert.deepEqual(plain(Fmt.accountsWithout(accounts, null)), ['a@x.com', 'B@y.com', 'c@z.com']);
});

test('an address goes into or out of a list without touching the others', () => {
  assert.deepEqual(plain(Fmt.withAddress(['a@x.com'], 'b@y.com', true)), ['a@x.com', 'b@y.com']);
  assert.deepEqual(plain(Fmt.withAddress(['a@x.com'], 'A@x.com', true)), ['a@x.com'], 'already there');
  assert.deepEqual(plain(Fmt.withAddress(['a@x.com', 'gone@old.com'], 'A@X.com', false)), ['gone@old.com']);
  assert.deepEqual(plain(Fmt.withAddress(null, 'a@x.com', true)), ['a@x.com']);
});

test('the font list starts with Default and leaves out symbol and emoji faces', () => {
  const choices = plain(Fmt.fontChoices(['Noto Sans', 'Noto Color Emoji', 'Inter', 'Symbols Nerd Font', 'Inter', 'Noto Sans Symbols2', 'Font Awesome 6 Free', 'D050000L']));
  assert.deepEqual(choices[0], {value: '', label: 'Default'});
  assert.deepEqual(choices.slice(1).map(c => c.value), ['Inter', 'Noto Sans']);
  assert.ok(choices.every(c => c.label === (c.value || 'Default')));
  // A chosen face that the filter would hide stays choosable.
  assert.ok(plain(Fmt.fontChoices(['Inter', 'Noto Color Emoji'], 'Noto Color Emoji')).some(c => c.value === 'Noto Color Emoji'));
});

test('the update check is driven through systemctl, never anything else', () => {
  assert.deepEqual(plain(Fmt.timerStateCommand()), ['systemctl', '--user', 'is-enabled', 'omamail-update-check.timer']);
  assert.deepEqual(plain(Fmt.timerSteps(true)), [['systemctl', '--user', 'enable', '--now', 'omamail-update-check.timer']]);
  const off = plain(Fmt.timerSteps(false));
  assert.equal(off.length, 2);
  // The marker first, so a reinstall leaves the timer off even if disabling fails half way.
  assert.deepEqual(off[0].slice(0, 2), ['sh', '-c']);
  assert.match(off[0][2], /\$\{XDG_STATE_HOME:-\$HOME\/\.local\/state\}\/omamail\/update-timer-enabled/);
  assert.match(off[0][2], /install -Dm600 \/dev\/null/);
  assert.match(off[0][2], /chmod 600/);
  assert.deepEqual(off[1], ['systemctl', '--user', 'disable', '--now', 'omamail-update-check.timer']);
});

test('the marker script makes a private empty file and keeps an existing one', () => {
  const script = Fmt.timerSteps(false)[0][2];
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'omamail-marker-'));
  try {
    const run = env => spawnSync('sh', ['-c', script], {env: {...env, PATH: process.env.PATH}});
    assert.equal(run({XDG_STATE_HOME: dir, HOME: '/nonexistent'}).status, 0);
    const marker = dir + '/omamail/update-timer-enabled';
    assert.equal(fs.statSync(marker).mode & 0o777, 0o600);
    assert.equal(fs.readFileSync(marker, 'utf8'), '');
    fs.chmodSync(marker, 0o644);
    assert.equal(run({XDG_STATE_HOME: dir, HOME: '/nonexistent'}).status, 0);
    assert.equal(fs.statSync(marker).mode & 0o777, 0o600);
    // Without XDG_STATE_HOME it goes under HOME, as install.sh's does.
    assert.equal(run({HOME: dir}).status, 0);
    assert.ok(fs.existsSync(dir + '/.local/state/omamail/update-timer-enabled'));
  } finally {
    fs.rmSync(dir, {recursive: true, force: true});
  }
});

test('the timer state is read from is-enabled', () => {
  assert.equal(Fmt.timerState('enabled\n'), 'on');
  assert.equal(Fmt.timerState('enabled-runtime\n'), 'on');
  assert.equal(Fmt.timerState('disabled\n'), 'off');
  assert.equal(Fmt.timerState('masked\n'), 'off');
  assert.equal(Fmt.timerState('not-found\n'), 'missing');
  assert.equal(Fmt.timerState(''), 'unknown');
});

// ---- the frame of the other areas (components/settings/AreaPage.qml) ---------
function areaPage(rowCount = 3) {
  const log = [];
  const rows = Array.from({length: rowCount}, (_, i) => ({
    name: 'row' + i,
    activated() { log.push(['activated', i]); },
    releaseRequested() { log.push(['release', i]); },
  }));
  const page = controller('components/settings/AreaPage.qml', {Qt, current: 0, stops: rows, count: rows.length, editingRow: null});
  Object.defineProperty(page, 'currentRow', {get() { return rows[page.current] || null; }});
  return {page, rows, log};
}

test('the cursor walks the rows and holds still during an edit', () => {
  const {page, rows} = areaPage();
  page.move(1); page.move(1); page.move(1); assert.equal(page.current, 2);
  page.move(-5); assert.equal(page.current, 0);
  page.editingRow = rows[0]; page.move(1); assert.equal(page.current, 0);
});

test('Enter runs the row under the cursor, not while a row is being edited', () => {
  const {page, rows, log} = areaPage();
  page.current = 1; page.activate();
  page.editingRow = rows[1]; page.activate();
  assert.deepEqual(log, [['activated', 1]]);
});

test('Esc ends an edit first and is left to the screen otherwise', () => {
  const {page, rows, log} = areaPage();
  assert.equal(page.cancel(), false);
  page.editingRow = rows[2];
  assert.equal(page.cancel(), true);
  assert.deepEqual(log, [['release', 2]]);
});

test('during an edit every key that reaches the screen is the field\'s', () => {
  const {page, rows} = areaPage();
  for (const e of [ev(Qt.Key_J, 'j'), ev(Qt.Key_H, 'h'), ev(Qt.Key_Tab, '\t'), ev(Qt.Key_Return, '\r'), ev(Qt.Key_Down)])
    assert.equal(page.take(e), false, 'nothing taken outside an edit');
  page.editingRow = rows[0];
  for (const e of [ev(Qt.Key_J, 'j'), ev(Qt.Key_H, 'h'), ev(Qt.Key_Tab, '\t'), ev(Qt.Key_Return, '\r'), ev(Qt.Key_Down)])
    assert.equal(page.take(e), true);
});
