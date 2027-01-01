// Run with node --test tests/filing.mjs. Moving mail to a label, reporting
// spam and going to a folder by name.
import test from 'node:test';
import assert from 'node:assert/strict';
import {controller, Fmt, FOLDERS, panel, plain} from './support/panel.mjs';

const ALL = '[Gmail]/All Mail', SPAM = '[Gmail]/Spam', DRAFTS = '[Gmail]/Drafts';
const names = (...args) => plain(Fmt.matchFolders(FOLDERS, ...args)).map(f => f.name);

test('folders are found by the start of a word, whatever the letters', () => {
  assert.deepEqual(names(''), FOLDERS.map(f => f.name));
  assert.deepEqual(names('pro'), ['Projects', 'Work/Projects']);
  assert.deepEqual(names('work pr'), ['Work/Projects']);
  assert.deepEqual(names('seyahet'), ['Səyahət']); assert.deepEqual(names('SƏY'), ['Səyahət']);
  assert.deepEqual(names('jects'), ['Projects', 'Work/Projects']);
  assert.deepEqual(names('s'), ['Starred', 'Sent Mail', 'Spam', 'Səyahət', 'Drafts', 'Trash', 'Projects', 'Work/Projects']);
  assert.deepEqual(names('zzz'), []);
});

test('mail can go to the inbox and to labels only', () => {
  assert.deepEqual(plain(Fmt.labels(FOLDERS, 'INBOX')).map(f => f.name), ['Projects', 'Work/Projects', 'Səyahət']);
  assert.deepEqual(plain(Fmt.labels(FOLDERS, 'Projects')).map(f => f.name), ['Inbox', 'Work/Projects', 'Səyahət']);
});

test('outside Gmail mail can go to the archive too', () => {
  const folders = [{path: 'INBOX', name: 'Inbox', role: 'inbox'}, {path: 'Archive', name: 'Archive', role: 'archive'}, {path: 'Trash', name: 'Trash', role: 'trash'}];
  assert.deepEqual(plain(Fmt.labels(folders, 'INBOX')).map(f => f.name), ['Archive']);
});

test('a folder made for the move joins the list', () => {
  const {p, answer, cmds} = panel();
  p.moveCurrent('all');
  assert.deepEqual(answer('move', true, {undo: 4, copied: false, made: true}).to, 'all');
  assert.equal(p.status, 'Archived · z to undo'); assert.ok(cmds().includes('folders'));
  p.marked = [10]; p.moveCurrent('all');
  answer('folders', true, p.folders); answer('move', true, {undo: 5, copied: false, made: false});
  assert.ok(!cmds().includes('folders'));
});

test('v moves the message to the chosen label, with undo', () => {
  const {p, answer} = panel();
  p.openPicker('move');
  assert.equal(p.pickerMode, 'move');
  p.pickFolder(FOLDERS[7]);
  assert.equal(p.pickerMode, '');
  assert.deepEqual(answer('move', true, {undo: 4, copied: false}), {folder: 'INBOX', uids: [11], path: 'Projects', uidvalidity: 7});
  assert.deepEqual(p.messages.list.map(r => r.uid), [10, 12]);
  assert.equal(p.undoId, 4); assert.match(p.status, /^Moved to Projects · z to undo$/);
});

test('v moves every marked message', () => {
  const {p, answer} = panel();
  p.marked = [10, 12];
  p.openPicker('move'); p.pickFolder(FOLDERS[7]);
  assert.deepEqual(answer('move', true, {undo: 4, copied: false}).uids, [10, 12]);
  assert.match(p.status, /Moved 2 messages to Projects/); assert.deepEqual(p.messages.list.map(r => r.uid), [11]);
});

test('from All Mail the message gets the label and stays', () => {
  const {p, answer} = panel({folder: ALL});
  p.openPicker('move'); p.pickFolder(FOLDERS[7]);
  answer('move', true, {undo: null, copied: true});
  assert.equal(p.messages.count, 3); assert.equal(p.status, 'Added to Projects'); assert.equal(p.undoId, 0);
  p.marked = [10, 12];
  p.openPicker('move'); p.pickFolder(FOLDERS[7]);
  answer('move', true, {undo: null, copied: true});
  assert.equal(p.messages.count, 3); assert.equal(p.status, 'Added 2 messages to Projects'); assert.deepEqual(plain(p.marked), []);
});

test('there is nothing to choose without a message, over a draft or for drafts', () => {
  let {p} = panel({cursor: -1, selectedUid: -1});
  p.openPicker('move'); assert.equal(p.pickerMode, '');
  p.openPicker('go'); assert.equal(p.pickerMode, 'go');
  ({p} = panel({folder: DRAFTS})); p.openPicker('move'); assert.equal(p.pickerMode, '');
  ({p} = panel()); p.compose('new'); p.openPicker('go'); assert.equal(p.pickerMode, '');
  // Saved rows wait for the server's list.
  ({p} = panel({listLive: false})); p.openPicker('move'); assert.equal(p.pickerMode, '');
});

test('g opens a folder', () => {
  const {p, cmds} = panel();
  p.openPicker('go'); p.pickFolder(FOLDERS[8]);
  assert.equal(p.folder, 'Work/Projects'); assert.ok(cmds().includes('list')); assert.ok(!cmds().includes('move'));
});

test('! reports spam, and takes it back in Spam', () => {
  let {p, answer, cmds} = panel();
  p.reportSpam();
  assert.equal(answer('move', true, {undo: 4}).to, 'junk');
  assert.match(p.status, /^Reported as spam/);
  p.marked = [10, 12]; p.reportSpam();
  answer('move', true, {undo: 5}); assert.match(p.status, /^Reported 2 messages as spam/);
  ({p, answer, cmds} = panel({folder: SPAM}));
  p.reportSpam(); assert.equal(answer('move', true, {undo: 4}).to, 'inbox'); assert.match(p.status, /^Moved to Inbox/);
  for (const folder of ['[Gmail]/Sent Mail', DRAFTS, '[Gmail]/Trash']) {
    ({p, cmds} = panel({folder})); p.reportSpam(); assert.deepEqual(cmds(), [], folder);
  }
});

test('the chosen folder stays chosen when the unread counts change', () => {
  const list = names => names.map(name => ({name, path: name}));
  const c = controller('components/FolderPicker.qml', {choices: list(['Inbox', 'Home', 'Work']), activeIndex: 0, activePath: '', app: {}});
  c.step(1); c.step(1);
  c.choices = list(['Inbox', 'Home', 'Work']); c.keepActive();
  assert.equal(c.choices[c.activeIndex].name, 'Work');
  c.choices = list(['Inbox', 'Work']); c.keepActive(); assert.equal(c.activeIndex, 1);
  c.choices = list(['Inbox', 'Home']); c.keepActive(); assert.equal(c.activeIndex, 0, 'gone');
  c.step(1); c.typed(); c.choices = list(['Travel', 'Home']); c.keepActive(); assert.equal(c.activeIndex, 0, 'typing starts from the best match');
});

test('what is moved is what the picker was opened for', () => {
  let {p, cmds} = panel();
  p.marked = [10, 12]; p.openPicker('move'); p.marked = []; p.pickFolder(FOLDERS[7]);
  assert.deepEqual(cmds(), []); assert.match(p.status, /no longer/);
  ({p, cmds} = panel());
  p.openPicker('move'); p.cursor = 0; p.pickFolder(FOLDERS[7]);
  assert.deepEqual(cmds(), []); assert.match(p.status, /no longer/);
});

test('g finds the other accounts too, v does not', () => {
  const {p, answer, cmds} = panel();
  p.openPicker('go');
  assert.equal(p.pickerFolders('').length, FOLDERS.length + 1);
  const [other] = plain(p.pickerFolders('b@ex')); assert.equal(other.name, 'b@example.test');
  assert.deepEqual(plain(p.pickerFolders('a@example')), [], 'not the one that is open');
  p.pickFolder(other); assert.equal(p.switchingTo, 'B'); assert.equal(p.folder, 'INBOX');
  // Refused: everything stays.
  assert.deepEqual(answer('select', false, 'Password rejected'), {account: 'B'});
  assert.equal(p.switchingTo, ''); assert.equal(p.accountId, 'A'); assert.equal(p.status, 'Password rejected');
  p.openPicker('move'); assert.deepEqual(plain(p.pickerFolders('b@ex')), []); p.closePicker();
  // Also when the folders of this account could not be read.
  p.folders = []; p.openPicker('move'); assert.equal(p.pickerMode, '');
  p.openPicker('go'); assert.deepEqual(plain(p.pickerFolders('')).map(f => f.name), ['b@example.test']); p.closePicker();
  p.sending = true; p.openAccountBy(1); assert.deepEqual(cmds(), []); assert.match(p.status, /sending/);
});

test('the sidebar counts unread mail of every account', () => {
  const text = JSON.stringify({v: 1, accounts: [{email: 'B@example.test', unread: 3}, {email: 'a@example.test', unread: 9}, {email: 'c', unread: '4'}, {email: 'd', unread: -1}, null]});
  const s = controller('components/Sidebar.qml', {app: {accountId: 'A', folders: FOLDERS}, unread: Fmt.unreadByAddress(text)});
  assert.equal(s.unreadOf({id: 'B', email: 'b@example.test'}), 3);
  assert.equal(s.unreadOf({id: 'A', email: 'a@example.test'}), 5, 'the open account has its own count');
  assert.equal(s.unreadOf({id: 'C', email: 'c'}), 0);
  s.app.folders = []; assert.equal(s.unreadOf({id: 'A', email: 'a@example.test'}), 0);
  for (const broken of ['', '{', 'null', '{"accounts":{}}']) assert.deepEqual(plain(Fmt.unreadByAddress(broken)), {});
});
