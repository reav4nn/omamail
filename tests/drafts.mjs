// Run with node --test tests/drafts.mjs. Saving, holding, restoring and
// editing drafts, with Panel.qml's and Composer.qml's own JS.
import test from 'node:test';
import assert from 'node:assert/strict';
import {panel, plain, STATUS} from './support/panel.mjs';

const DRAFTS = '[Gmail]/Drafts';
const REF = {folder: DRAFTS, uid: 40, uidvalidity: 9};

function writing(body = 'Salam') {
  const h = panel();
  h.p.compose('new');
  h.c = h.p.composerLoader.item;
  h.c.toField.text = 'ann@example.test';
  h.c.bodyArea.text = body;
  return h;
}

test('Ctrl+S saves the draft and goes on writing', () => {
  const {p, c, answer, cmds} = writing();
  assert.equal(c.dirty, true);
  p.saveDraft();
  p.saveDraft();
  assert.deepEqual(cmds(), ['save_draft'], 'one save at a time');
  const args = answer('save_draft', true, REF);
  assert.equal(args.to, 'ann@example.test'); assert.equal(args.body, 'Salam'); assert.equal(args.replaces, null);
  assert.equal(c.dirty, false); assert.ok(p.draft); assert.match(p.status, /Draft saved/);
  // The next save replaces that one.
  c.bodyArea.text = 'Salam!';
  p.saveDraft();
  assert.deepEqual(answer('save_draft', true, {...REF, uid: 41}).replaces, REF);
  assert.equal(plain(c.replaces).uid, 41);
});

test('what is typed while a save is on its way is not taken for saved', () => {
  const {p, c, answer} = writing();
  p.leaveCompose();
  c.bodyArea.text = 'Salam, one more thing';
  answer('save_draft', true, REF);
  assert.ok(p.draft, 'the composer stays');
  assert.equal(c.dirty, true);
});

test('Esc saves a changed draft and closes it, and drops an unchanged one', () => {
  const {p, answer, cmds} = writing();
  p.leaveCompose();
  assert.ok(p.draft, 'until it is saved');
  answer('save_draft', true, REF);
  assert.equal(p.draft, null);
  assert.equal(answer('hold', true, null).draft, null);
  p.compose('new');
  p.leaveCompose();
  assert.equal(p.draft, null); assert.ok(!cmds().includes('save_draft'));
});

test('a draft that could not be saved stays open', () => {
  const {p, answer} = writing();
  p.leaveCompose();
  answer('save_draft', false, 'Not a valid address: ann');
  assert.ok(p.draft); assert.match(p.sendError, /Not saved.*Not a valid address/);
});

test('Discard asks before it drops what was typed', () => {
  const {p, cmds} = writing();
  p.discardCompose();
  assert.equal(p.confirming, true);
  p.finishConfirm(false); assert.ok(p.draft);
  p.discardCompose(); p.finishConfirm(true);
  assert.equal(p.draft, null); assert.deepEqual(cmds(), ['hold']);
});

test('discarding a saved draft moves it to Trash, with undo', () => {
  const {p, answer} = writing();
  p.saveDraft(); answer('save_draft', true, REF);
  p.discardCompose();
  assert.equal(p.confirming, true); p.finishConfirm(true);
  assert.equal(p.draft, null);
  const args = answer('move', true, {undo: 3});
  assert.deepEqual(args, {folder: DRAFTS, uids: [40], to: 'trash', uidvalidity: 9});
  assert.equal(p.undoId, 3);
});

test('the backend holds what is being written', () => {
  const {p, c, answer} = writing();
  c.files = ['/tmp/a.pdf'];
  c.edited();
  assert.equal(p.holdTimer.running, true);
  p.holdDraft();
  const {draft} = answer('hold', true, null);
  assert.equal(draft.owner, 'A'); assert.equal(draft.to, 'ann@example.test'); assert.deepEqual(draft.files, ['/tmp/a.pdf']);
  // Saved, there is nothing to hold.
  p.saveDraft(); answer('save_draft', true, REF);
  assert.equal(answer('hold', true, null).draft, null);
});

test('typing without a pause is still held, half a second behind', () => {
  const {p, c} = writing();
  let started = 0;
  p.holdTimer = {running: false, start() { if (!this.running) { this.running = true; started++; } }, restart() { throw new Error('would never fire while typing'); }, stop() { this.running = false; }};
  c.edited(); c.edited(); c.edited();
  assert.equal(started, 1);
});

test('closing the window keeps the mail without asking', () => {
  const {p, answer, hidden} = writing();
  p.requestClose();
  assert.equal(p.confirming, false);
  assert.deepEqual(hidden, [], 'not before the backend has it');
  assert.equal(answer('hold', true, null).draft.body, 'Salam');
  assert.deepEqual(hidden, ['x']);
});

test('a mail that cannot be held is asked about, as before', () => {
  const {p, answer, hidden, later} = writing();
  p.requestClose();
  answer('hold', false, 'The mail backend is not ready');
  assert.equal(p.confirming, true); assert.ok(p.draft); assert.deepEqual(hidden, []);
  p.window.visible = false; later.forEach(f => f()); assert.equal(p.window.visible, true);
  // Too long for one request line.
  const big = writing('x'.repeat(900_000));
  big.p.requestClose();
  assert.equal(big.p.confirming, true); assert.deepEqual(big.cmds(), []);
});

test('opening the window again while it closes keeps it open', () => {
  const {p, answer, hidden} = writing();
  p.focusList = () => {};
  p.requestClose();
  p.open('');
  answer('hold', true, null);
  assert.deepEqual(hidden, []); assert.ok(p.draft);
});

test('an unchanged composer closes with the window', () => {
  const {p, hidden, cmds} = panel();
  p.compose('new'); p.requestClose();
  assert.deepEqual(hidden, ['x']); assert.ok(!cmds().includes('save_draft'));
});

const HELD = {owner: 'A', from: 'a@example.test', kind: 'reply', to: 'ann@example.test', cc: '', bcc: 'c@example.test', subject: 'Re: Hi', body: 'Salam',
  files: ['/tmp/a.pdf'], in_reply_to: '<x@y>', references: '<x@y>', attachments: ['old.pdf'], forward_folder: DRAFTS, forward_uid: 40, uidvalidity: 9,
  forward_take: 1, replaces: REF};

test('the next window goes on with the held mail', () => {
  const {p, answer, cmds} = panel();
  p.start();
  answer('status', true, {...STATUS, held: HELD});
  const c = p.composerLoader.item;
  assert.equal(c.toField.text, 'ann@example.test'); assert.equal(c.bccField.text, 'c@example.test'); assert.equal(c.showCopies, true);
  assert.deepEqual(plain(c.files), ['/tmp/a.pdf']); assert.equal(c.dirty, true); assert.match(p.status, /restored/i);
  assert.ok(cmds().includes('list'), 'the mailbox loads behind it');
  const m = plain(c.message());
  for (const key of ['in_reply_to', 'references', 'forward_folder', 'forward_uid', 'uidvalidity', 'forward_take', 'replaces']) assert.deepEqual(m[key], HELD[key], key);
  assert.equal(c.title(), 'Reply');
});

test('a mail that failed after its window closed says so', () => {
  const {p, answer} = panel();
  p.onUnsent();
  answer('status', true, {...STATUS, session: 'one', held: {...HELD, error: 'Gmail refused it'}});
  assert.match(p.sendError, /Not sent: Gmail refused it/); assert.ok(p.draft);
  // Not over a mail being written.
  const busy = writing();
  busy.p.onUnsent();
  assert.deepEqual(busy.cmds(), []);
});

test('a notification opens its message and the held mail goes to Drafts', () => {
  const {p, answer, cmds} = panel();
  p.pendingTarget = {account: 'A', folder: 'INBOX', uid: 42, uidvalidity: 7};
  p.start();
  answer('status', true, {...STATUS, held: HELD});
  assert.equal(p.draft, null);
  assert.deepEqual(answer('save_draft', true, REF).replaces, REF);
  assert.equal(answer('hold', true, null).draft, null);
  assert.ok(cmds().includes('open'));
});

test('a draft in Drafts is edited, with what it was saved with', () => {
  const {p, answer} = panel({folder: DRAFTS, listValidity: 9});
  p.compose('edit');
  const args = answer('draft', true, {to: 'ann@example.test', cc: 'c@example.test', bcc: '', subject: 'Hi', body: 'Salam', in_reply_to: '', references: '',
    attachments: ['a.pdf', 'b.pdf']});
  assert.deepEqual(args, {folder: DRAFTS, uid: 11, mode: 'edit', uidvalidity: 9});
  const c = p.composerLoader.item;
  assert.equal(c.title(), 'Draft'); assert.equal(c.dirty, false); assert.equal(c.bodyArea.text, 'Salam', 'no second signature');
  const ref = {folder: DRAFTS, uid: 11, uidvalidity: 9};
  let m = plain(c.message());
  assert.deepEqual(m.replaces, ref); assert.equal(m.forward_uid, 11); assert.equal(m.forward_folder, DRAFTS); assert.equal(m.uidvalidity, 9);
  // Saved again with one more file: the new version is the source of the
  // first two only, or the third would be there twice.
  c.files = ['/tmp/c.pdf'];
  p.saveDraft();
  answer('save_draft', true, {...ref, uid: 20});
  m = plain(c.message());
  assert.deepEqual(m.replaces, {...ref, uid: 20}); assert.equal(m.forward_uid, 20); assert.equal(m.forward_take, 2); assert.deepEqual(m.files, ['/tmp/c.pdf']);
  // Saved without them, they are gone.
  c.includeOriginals = false;
  p.saveDraft();
  assert.equal(answer('save_draft', true, {...ref, uid: 21}).forward_uid, 0);
  assert.deepEqual(plain(c.originals), []);
});

test('r in Drafts goes on writing instead of answering oneself', () => {
  const {p, requests} = panel({folder: DRAFTS, listValidity: 9});
  p.view = {uid: 11}; p.viewFolder = DRAFTS; p.viewValidity = 9;
  p.compose('reply');
  assert.equal(requests[0].args.mode, 'edit');
});

test('a draft with formatting says that only its text is kept', () => {
  const {p, answer} = panel({folder: DRAFTS, listValidity: 9});
  p.compose('edit');
  answer('draft', true, {to: '', cc: '', bcc: '', subject: '', body: 'x', in_reply_to: '', references: '', attachments: [], formatted: true});
  assert.match(p.status, /plain text/i);
});

test('sending a saved draft takes it off the Drafts list', () => {
  const {p, answer, cmds} = panel({folder: DRAFTS, listValidity: 9});
  p.compose('edit');
  answer('draft', true, {to: 'ann@example.test', cc: '', bcc: '', subject: 'Hi', body: 'x', in_reply_to: '', references: '', attachments: []});
  p.composerLoader.item.send();
  assert.equal(p.sending, true);
  const args = answer('send', true, null);
  assert.equal(args.replaces.uid, 11); assert.equal(args.forward_uid, 0, 'no files to bring along');
  assert.equal(p.draft, null); assert.deepEqual(p.messages.list.map(r => r.uid), [10, 12]); assert.equal(p.total, 2);
  assert.ok(!cmds().includes('save_draft'));
});

test('a mail that was not sent is held again', () => {
  const {p, c, answer} = writing();
  c.send();
  c.edited();
  assert.equal(p.holdTimer.running, false, 'the backend has it while it is on its way');
  answer('send', false, 'Gmail refused it');
  assert.equal(p.sendError, 'Gmail refused it');
  assert.equal(answer('hold', true, null).draft.body, 'Salam');
});

test('another account, a notification and a mail link each save the draft first', () => {
  for (const [go, next] of [
    [p => p.changeAccount('select', {account: 'B'}, true), 'select'],
    [p => p.routeTarget({account: 'A', folder: 'INBOX', uid: 42, uidvalidity: 7}), 'open'],
    [p => p.openMailLink('mailto:new@example.test'), null],
  ]) {
    const {p, answer, cmds} = writing();
    go(p);
    assert.equal(p.confirming, true); assert.equal(p.confirmDialog.confirmText, 'Save');
    p.finishConfirm(false);
    assert.equal(p.composerLoader.item.bodyArea.text, 'Salam'); assert.deepEqual(cmds(), []);
    go(p); p.finishConfirm(true);
    answer('save_draft', true, REF);
    if (next) assert.ok(cmds().includes(next), next);
    else assert.equal(p.composerLoader.item.toField.text, 'new@example.test');
  }
});

test('a failed account change leaves the saved draft open', () => {
  const {p, answer} = writing();
  p.changeAccount('select', {account: 'B'}, true); p.finishConfirm(true);
  answer('save_draft', true, REF);
  assert.ok(p.draft, 'until the change has worked');
  answer('select', false, 'Password rejected');
  assert.equal(p.composerLoader.item.bodyArea.text, 'Salam');
  p.changeAccount('select', {account: 'B'}, true);
  assert.equal(p.confirming, false, 'nothing new to save');
  answer('select', true, {...STATUS, account: 'B', email: 'b@example.test'});
  assert.equal(p.draft, null);
});

test('a draft that cannot be saved can still be given up', () => {
  const {p, answer, cmds} = writing();
  p.changeAccount('select', {account: 'B'}, true);
  p.finishConfirm(true);
  answer('save_draft', false, 'Network error');
  assert.equal(p.confirming, true); assert.equal(p.confirmDialog.confirmText, 'Discard'); assert.match(p.confirmDialog.message, /could not be saved/);
  p.finishConfirm(false); assert.ok(p.draft); assert.ok(!cmds().includes('select'));
  p.changeAccount('select', {account: 'B'}, true); p.finishConfirm(true); answer('save_draft', false, 'Network error'); p.finishConfirm(true);
  assert.ok(cmds().includes('select'));
});

test('Sent and Drafts list who a mail is to', () => {
  const m = {uid: 1, from: [{name: 'Me', email: 'a@example.test'}], to: [{name: 'Ann', email: 'ann@example.test'}, {name: '', email: 'bo@example.test'}], subject: 's'};
  for (const folder of [DRAFTS, '[Gmail]/Sent Mail']) {
    const {p} = panel({folder});
    assert.equal(p.flatten(m).fromName, 'To: Ann, bo@example.test'); assert.equal(p.flatten(m).fromEmail, '');
    assert.equal(p.flatten({...m, to: []}).fromName, '(no recipient)');
    assert.equal(p.flatten({...m, to: undefined}).fromName, '(no recipient)', 'saved by an older version');
  }
  const {p} = panel();
  assert.equal(p.flatten(m).fromName, 'Me'); assert.equal(p.flatten(m).fromEmail, 'a@example.test');
});

test('a restored mail that was finished elsewhere is not offered again', () => {
  const restored = saved => {
    const h = panel();
    h.p.start(); h.answer('status', true, {...STATUS, held: HELD, held_saved: saved});
    return h;
  };
  let {p, answer, cmds} = restored(true);
  assert.deepEqual(answer('draft_there', true, false).draft, REF);
  assert.equal(p.draft, null); assert.match(p.status, /elsewhere/); assert.equal(answer('hold', true, null).draft, null);

  ({p, answer} = restored(true));
  answer('draft_there', true, true); assert.ok(p.draft); assert.equal(p.sendError, '');
  ({p, answer} = restored(true));
  answer('draft_there', false, 'offline'); assert.ok(p.draft); assert.equal(p.sendError, '');

  // What Drafts never had is not thrown away.
  ({p, answer} = restored(false));
  answer('draft_there', true, false); assert.ok(p.draft); assert.match(p.sendError, /no longer in Drafts/);
  ({p, answer} = restored(true));
  p.composerLoader.item.bodyArea.text = 'more'; answer('draft_there', true, false); assert.ok(p.draft); assert.match(p.sendError, /no longer in Drafts/);

  // Nor taken away under a question about it.
  ({p, answer} = restored(true));
  p.discardCompose(); answer('draft_there', true, false); assert.ok(p.draft); assert.equal(p.confirming, true);

  const fresh = panel();
  fresh.p.start(); fresh.answer('status', true, {...STATUS, held: {...HELD, replaces: null}, held_saved: false});
  assert.ok(!fresh.cmds().includes('draft_there'));
});

test('a held mail that is in Drafts is not saved there again for a notification', () => {
  const {p, answer, cmds} = panel();
  p.pendingTarget = {account: 'A', folder: 'INBOX', uid: 42, uidvalidity: 7};
  p.start();
  answer('status', true, {...STATUS, held: HELD, held_saved: true});
  assert.ok(!cmds().includes('save_draft')); assert.equal(answer('hold', true, null).draft, null);
  assert.equal(p.draft, null); assert.match(p.status, /in Drafts/); assert.ok(cmds().includes('open'));
});
