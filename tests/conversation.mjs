// Run with node --test tests/conversation.mjs. The list of the conversation
// a message belongs to, and moving in it.
import test from 'node:test';
import assert from 'node:assert/strict';
import {Fmt, panel, plain} from './support/panel.mjs';

const ALL = '[Gmail]/All Mail';
const from = email => [{name: '', email}];
const message = (uid, seen = true, flagged = false) => ({uid, from: from('ann@example.test'), to: [], subject: 's' + uid, timestamp: uid, seen, flagged, attachment: false});
const THREAD = {folder: ALL, uidvalidity: 5, self: 72, messages: [message(70), message(71, false, true), message(72)]};

function reading(thread = THREAD) {
  const h = panel();
  h.p.openCurrent(false);
  h.answer('open', true, {uid: 11, uidvalidity: 7, remote_images: 0});
  h.requests.length = 0;
  assert.equal(h.p.threadTimer.running, true);
  h.p.threadTimer.running = false;
  h.p.loadThread();
  h.asked = h.answer('thread', true, plain(thread));
  return h;
}

test('the conversation is asked for once the message has stayed open', () => {
  const {p, asked} = reading();
  assert.deepEqual(asked, {folder: 'INBOX', uid: 11, uidvalidity: 7});
  assert.equal(p.conversation.messages.length, 3); assert.equal(p.threadIndex(), 2);
});

test('a message alone in its conversation shows no list', () => {
  const {p} = reading({messages: []});
  assert.equal(p.conversation, null); assert.equal(p.threadIndex(), -1);
  p.moveInThread(1);
});

test('an answer for a message left meanwhile is dropped', () => {
  const h = panel();
  h.p.openCurrent(false); h.answer('open', true, {uid: 11, uidvalidity: 7}); h.p.loadThread();
  h.p.select(2); h.p.openCurrent(false);
  h.answer('thread', true, plain(THREAD));
  assert.equal(h.p.conversation, null);
});

test('n and p go through the conversation and come back to the message in the folder', () => {
  const {p, answer, cmds} = reading();
  p.moveInThread(1); assert.deepEqual(cmds(), [], 'it is the last one');
  p.moveInThread(-1);
  assert.equal(p.preview.subject, 's71');
  assert.deepEqual(answer('open', true, {uid: 71, uidvalidity: 5}), {folder: ALL, uid: 71, images: false, mark: true, uidvalidity: 5});
  assert.equal(p.threadIndex(), 1); assert.equal(p.conversation.messages.length, 3, 'the list stays');
  assert.equal(p.conversation.messages[1].seen, true); assert.equal(p.currentFlagged, true);
  assert.equal(p.folders[0].unread, 5, 'the inbox counts for itself');
  assert.equal(p.threadTimer.running, false, 'and is not asked for again');
  p.moveInThread(1);
  assert.equal(answer('open', true, {uid: 11, uidvalidity: 7}).folder, 'INBOX'); assert.equal(p.threadIndex(), 2);
});

test('actions are for the message shown, and the reader goes back to the folder’s own', () => {
  const {p, answer} = reading();
  p.openInThread(0); answer('open', true, {uid: 70, uidvalidity: 5});
  p.moveCurrent('trash');
  assert.deepEqual(answer('move', true, {undo: 2}), {folder: ALL, uids: [70], to: 'trash', uidvalidity: 5});
  assert.deepEqual(plain(p.conversation.messages.map(m => m.uid)), [71, 72]); assert.equal(p.messages.count, 3);
  assert.equal(answer('open', true, {uid: 11, uidvalidity: 7}).uid, 11);
});

test('another row, and closing the reader, end it', () => {
  let {p} = reading();
  p.select(2); p.openCurrent(false); assert.equal(p.conversation, null);
  ({p} = reading()); p.dropView(); assert.equal(p.conversation, null);
});

test('spam, trash and drafts are not in All Mail', () => {
  for (const folder of ['[Gmail]/Spam', '[Gmail]/Trash', '[Gmail]/Drafts']) {
    const h = panel({folder});
    h.p.fetchMessage(folder, 11, false); h.answer('open', true, {uid: 11, uidvalidity: 7});
    assert.equal(h.p.threadTimer.running, false, folder);
  }
});

test('loading the images of a message keeps the list', () => {
  const {p, answer} = reading();
  p.view = {uid: 11, remote_images: 2, images_loaded: false};
  p.loadImages(); answer('open', true, {uid: 11, uidvalidity: 7});
  assert.equal(p.conversation.messages.length, 3);
});

test('one’s own messages in it are called Me', () => {
  assert.equal(Fmt.sender([{name: 'Ann Lee', email: 'ann@example.test'}], 'me@example.test'), 'Ann Lee');
  assert.equal(Fmt.sender([{name: 'R. H.', email: 'Me@Example.test'}], 'me@example.test'), 'Me');
  assert.equal(Fmt.sender([], 'me@example.test'), '(no sender)');
});

test('its rows follow what is done to the messages', () => {
  const {p, answer} = reading({...THREAD, messages: [message(70), message(71, false, true), message(72, false)]});
  const seen = () => p.conversation.messages.map(m => m.seen);
  p.messages.setProperty(p.cursor, 'seen', false);
  p.markPending = {folder: 'INBOX', uid: 11}; p.markOpenedMessage();
  answer('flag', true, null);
  assert.deepEqual(plain(seen()), [true, false, true], 'read after a while');

  p.openInThread(0); answer('open', true, {uid: 70, uidvalidity: 5});
  p.toggleSeen();
  assert.equal(answer('flag', true, null).on, false); assert.deepEqual(plain(seen()), [false, false, true]);
  p.toggleSeen();
  assert.equal(answer('flag', true, null).on, true, 'and back'); assert.deepEqual(plain(seen()), [true, false, true]);
  p.toggleStar();
  answer('flag', true, null);
  p.openInThread(2); answer('open', true, {uid: 11, uidvalidity: 7});
  p.openInThread(0); answer('open', true, {uid: 70, uidvalidity: 5});
  assert.equal(p.currentFlagged, true, 'the star is still there on coming back');
});

test('marked rows change it too', () => {
  const {p, answer} = reading();
  p.toggleMark(); p.toggleSeen();
  answer('flag', true, null);
  assert.equal(p.conversation.messages[2].seen, p.messages.get(p.cursor).seen);
  p.toggleStar();
  answer('flag', true, null);
  assert.equal(p.conversation.messages[2].flagged, p.messages.get(p.cursor).flagged);
});

test('it is still asked for when the images were loaded before it came', () => {
  const {p, answer} = panel();
  p.openCurrent(false); answer('open', true, {uid: 11, uidvalidity: 7, remote_images: 2, images_loaded: false});
  p.loadImages();
  assert.equal(p.threadTimer.running, false);
  answer('open', true, {uid: 11, uidvalidity: 7, remote_images: 2, images_loaded: true});
  assert.equal(p.threadTimer.running, true);
});

test('a message moved away leaves the list though the reader has gone on', () => {
  const {p, requests, answer} = reading();
  p.openInThread(0); answer('open', true, {uid: 70, uidvalidity: 5});
  p.moveCurrent('trash'); p.moveInThread(1);
  answer('move', true, {undo: 2});
  assert.deepEqual(plain(p.conversation.messages.map(m => m.uid)), [71, 72]);
  assert.deepEqual(requests.map(r => r.args.uid), [71], 'the one gone on to is still opened');
  answer('open', true, {uid: 71, uidvalidity: 5});
  assert.equal(p.view.uid, 71); assert.equal(p.threadIndex(), 0);
});

test('the star is that of the message opened, though the list got shorter meanwhile', () => {
  const {p, answer} = reading({...THREAD, messages: [message(72), message(70), message(71, false, true)]});
  p.openInThread(1); answer('open', true, {uid: 70, uidvalidity: 5});
  p.moveCurrent('trash'); p.moveInThread(1);
  answer('move', true, {undo: 2});
  answer('open', true, {uid: 71, uidvalidity: 5});
  assert.equal(p.currentFlagged, true); assert.equal(p.conversation.messages[1].seen, true);
});

test('the message itself, not on the page loaded, closes when it is moved', () => {
  const {p, answer} = reading();
  p.messages.remove(p.cursor);
  p.moveCurrent('all');
  answer('move', true, {undo: 2});
  assert.equal(p.view, null); assert.equal(p.conversation, null);
});

test('keys are for the message on its way, not for the row behind it', () => {
  const {p, answer, requests} = reading();
  p.moveInThread(-1);
  p.moveCurrent('trash');
  const move = answer('move', true, {undo: 2});
  assert.deepEqual(move, {folder: ALL, uids: [71], to: 'trash', uidvalidity: 5});
  assert.equal(p.messages.count, 3); assert.deepEqual(plain(p.conversation.messages.map(m => m.uid)), [70, 72]);
  assert.equal(requests.at(-1).args.uid, 11, 'back to the folder’s own');
  // Moving on in the list means the row again.
  p.moveInThread(-1); p.select(2);
  assert.deepEqual(plain(p.target()), {folder: 'INBOX', uid: 12});
});

test('a stranger called Me is shown by address', () => {
  for (const name of ['Me', ' me ', 'M\u200be', 'Mé', 'Ме', 'M\u0435', '\u039c\u0395', '\uff2d\uff45'])
    assert.equal(Fmt.sender([{name, email: 'x@example.test'}], 'me@example.test'), 'x@example.test', name);
});

test('the star key on a message still loading goes by its own star', () => {
  const {p, answer} = reading();
  p.moveInThread(-1); p.currentFlagged = false; p.toggleStar();
  assert.equal(answer('flag', true, null).on, false, '71 has one');
});

test('keys stay with the message on its way when the conversation ends', () => {
  const {p, answer} = reading();
  p.messages.remove(p.cursor);
  p.moveCurrent('all'); p.moveInThread(-1);
  answer('move', true, {undo: 2});
  assert.deepEqual(plain(p.target()), {folder: ALL, uid: 71});
});
