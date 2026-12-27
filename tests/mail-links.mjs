// Run with node --test tests/mail-links.mjs. What a mailto: link puts in the composer.
import test from 'node:test';
import assert from 'node:assert/strict';
import {Fmt, panel, plain, STATUS} from './support/panel.mjs';

const mailto = url => plain(Fmt.mailto(url));

test('a link fills in the fields it names', () => {
  assert.deepEqual(mailto('mailto:ann@example.test'), {to: 'ann@example.test', cc: '', subject: '', body: ''});
  assert.deepEqual(mailto('MAILTO:ann@example.test?Subject=A%20%26%20B&cc=carl@example.test&body=one%0D%0Atwo+2'),
    {to: 'ann@example.test', cc: 'carl@example.test', subject: 'A & B', body: 'one\ntwo+2'});
  assert.deepEqual(mailto('mailto:?to=ann@example.test&to=bo@example.test&subject=x&amp;body=y'),
    {to: 'ann@example.test, bo@example.test', cc: '', subject: 'x', body: 'y'});
  assert.equal(mailto('mailto:list@example.test?subject=unsubscribe').subject, 'unsubscribe');
  assert.equal(mailto('mailto:%22Lee%2C%20Ann%22%20%3Cann@example.test%3E').to, '"Lee, Ann" <ann@example.test>');
});

test('a link cannot add hidden recipients, files or lines to a header', () => {
  assert.deepEqual(mailto('mailto:a@example.test?bcc=spy@example.test&attach=/etc/passwd&attachment=/etc/passwd&from=b@example.test'),
    {to: 'a@example.test', cc: '', subject: '', body: ''});
  assert.equal(mailto('mailto:a@example.test%0D%0ABcc:spy@example.test').to, 'a@example.test Bcc:spy@example.test');
  assert.equal(mailto('mailto:a@example.test?subject=x%0Ay').subject, 'x y');
  assert.equal(mailto('mailto:a@example.test?subject=%E0%A4%A').subject, '%E0%A4%A', 'broken escapes stay as they are');
  assert.equal(mailto('mailto:a@example.test?subject=ab%E2%80%AEc').subject, 'abc', 'no direction tricks');
});

test('a link in a mail opens the composer with all of it', () => {
  const {p} = panel({settings: {signatures: {'a@example.test': 'Rəvan'}}});
  p.openLink('mailto:ann@example.test?subject=Hi&body=Text');
  const c = p.composerLoader.item;
  assert.equal(c.toField.text, 'ann@example.test'); assert.equal(c.subjectField.text, 'Hi');
  assert.equal(c.bodyArea.text, 'Text\n\n-- \nRəvan'); assert.equal(c.dirty, false);
});

test('a link from another program waits until the window knows its account', () => {
  const {p, answer} = panel({backend: null});
  const requests = [];
  p.backend = {session: '', request: (cmd, args, cb) => requests.push({cmd, args, cb})};
  p.open(JSON.stringify({mailto: 'mailto:ann@example.test'}));
  assert.equal(p.draft, null);
  p.start();
  requests[0].cb(true, STATUS);
  assert.equal(p.composerLoader.item.toField.text, 'ann@example.test');
  assert.ok(requests.some(r => r.cmd === 'list'));
});

test('a link does not push out the mail held for this window', () => {
  const {p, answer} = panel({backend: undefined});
  const requests = [];
  p.backend = {session: '', request: (cmd, args, cb) => requests.push({cmd, args: plain(args), cb})};
  const take = cmd => requests.splice(requests.findIndex(r => r.cmd === cmd), 1)[0];
  const held = {owner: 'A', from: 'a@example.test', to: '', cc: '', bcc: '', subject: 'Held', body: 'x', files: [], in_reply_to: '', references: '', attachments: []};
  p.open(JSON.stringify({mailto: 'mailto:ann@example.test'}));
  p.start();
  take('status').cb(true, {...STATUS, held});
  assert.equal(p.draft, null, 'the held one is saved first');
  take('save_draft').cb(true, {folder: 'D', uid: 4, uidvalidity: 1});
  assert.equal(p.composerLoader.item.toField.text, 'ann@example.test');
  // Not saved: it is shown instead of the new one.
  p.draft = null; p.pendingLink = 'mailto:ann@example.test';
  p.start();
  take('status').cb(true, {...STATUS, held});
  take('save_draft').cb(false, 'Network error');
  assert.equal(p.composerLoader.item.subjectField.text, 'Held'); assert.match(p.sendError, /Network error/);
});

test('only mail links are taken from outside', () => {
  const {p} = panel();
  for (const bad of ['https://example.test', 'javascript:1', 5, null, {}]) p.open(JSON.stringify({mailto: bad}));
  assert.equal(p.draft, null);
});
