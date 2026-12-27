// Run with node --test tests/sign-in.mjs. The sign-in screen's own functions
// over plain fields.
import test from 'node:test';
import assert from 'node:assert/strict';
import {controller, library, panel, plain} from './support/panel.mjs';

const Providers = library('Providers.js');

function screen(app = {}) {
  const field = () => ({text: '', forceActiveFocus() { s.focus = this; }});
  const sent = [];
  const s = controller('components/SignIn.qml', {Providers, picked: '', pickedFor: '', focus: null,
    byHand: false, handFor: '', serversFor: null, userFor: null, loaded: '',
    app: {busy: false, loginAddress: '', accounts: [], signInError: '', signIn: (...args) => sent.push(plain(args)), ...app},
    emailField: field(), passwordField: field(), userField: field(), imapRow: {host: '', port: ''}, smtpRow: {host: '', port: ''}});
  s.root = s;
  Object.defineProperty(s, 'provider', {get: () => Providers.choose(s.emailField.text, s.picked, s.pickedFor)});
  Object.defineProperty(s, 'refused', {get: () => Providers.refused(s.emailField.text, s.provider, s.imapRow.host)});
  s.begin();
  return {s, sent,
    // As typed, one key after the other, and left with Enter.
    address(text) {
      for (let n = 0; n <= text.length; n++) { s.emailField.text = text.slice(0, n); s.addressEdited(); }
      s.leaveAddress();
    },
    password(text) { s.passwordField.text = text; },
    hosts: () => [s.provider, s.imapRow.host, s.smtpRow.host, s.userField.text]};
}

const OWN = {imap_host: 'mail.example.org', imap_port: 1993, smtp_host: 'out.example.org', smtp_port: 587, user: 'me'};
const GMAIL = {imap_host: 'imap.gmail.com', imap_port: 993, smtp_host: 'smtp.gmail.com', smtp_port: 465, user: ''};
const ACCOUNTS = [{id: 'A', email: 'me@example.org', server: OWN}, {id: 'B', email: 'me@work.example', server: GMAIL}, {id: 'C', email: 'me@gmail.com', server: GMAIL}];

test('a new account: the address alone says which servers', () => {
  const {s, sent, address, password} = screen();
  assert.equal(s.provider, 'gmail');
  address(' me@yahoo.com '); password('abcd efgh ijkl mnop'); s.submit();
  assert.deepEqual(sent, [['me@yahoo.com', 'abcdefghijklmnop', {imap_host: 'imap.mail.yahoo.com', imap_port: 993,
    smtp_host: 'smtp.mail.yahoo.com', smtp_port: 465, user: ''}]]);
});

test('an address of one\'s own is not taken to Gmail unasked', () => {
  let {s, sent, address, password} = screen();
  // Undecided while it is typed, so the form does not jump about.
  s.emailField.text = 'me@company.or'; s.addressEdited(); assert.equal(s.provider, 'gmail');
  address('me@company.org');
  assert.equal(s.provider, 'other'); assert.equal(s.imapRow.host, 'imap.company.org');
  password('secret'); s.submit(); assert.equal(sent[0][2].imap_host, 'imap.company.org');
  // Pasted and sent without leaving the field: shown first.
  ({s, sent} = screen());
  s.emailField.text = 'me@company.org'; s.addressEdited(); s.passwordField.text = 'secret';
  s.submit(); assert.equal(sent.length, 0); assert.equal(s.provider, 'other');
  s.submit(); assert.equal(sent.length, 1);
  // Google Workspace: chosen by hand, before or after.
  ({s, sent, address, password} = screen());
  s.pick('gmail'); address('me@company.org'); assert.equal(s.provider, 'gmail');
  ({s, sent, address, password} = screen());
  address('me@company.org'); s.pick('gmail'); password('abcd efgh ijkl mnop'); s.submit();
  assert.equal(sent[0][2].imap_host, 'imap.gmail.com');
});

test('another service: the servers are guessed, and stay as typed for that domain', () => {
  const {s, sent, address, password, hosts} = screen();
  address('me@example.org');
  s.smtpRow.host = 'mail.example.org'; s.smtpRow.port = '587'; s.serversEdited();
  address('you@example.org'); password(' two words'); s.submit();
  assert.deepEqual(sent, [['you@example.org', ' two words', {imap_host: 'imap.example.org', imap_port: 993,
    smtp_host: 'mail.example.org', smtp_port: 587, user: ''}]]);
  // Another domain is another server.
  address('me@gmx.de'); assert.deepEqual(hosts(), ['other', 'imap.gmx.net', 'mail.gmx.net', '']);
});

test('servers typed before the address are kept', () => {
  const {s, address, hosts} = screen();
  s.pick('other'); s.imapRow.host = 'mx.example.net'; s.serversEdited();
  address('me@company.org'); assert.equal(hosts()[1], 'mx.example.net');
});

test('what is missing or cannot work is said, and nothing is sent', () => {
  const {s, sent, address, password} = screen();
  s.submit(); assert.match(s.app.signInError, /address/);
  address('me@hotmail.com'); assert.equal(s.app.signInError, '', 'of the address before');
  password('secret'); s.submit(); assert.match(s.app.signInError, /Microsoft/);
  // Its servers in the fields say the same.
  s.pick('other'); assert.equal(s.app.signInError, ''); s.submit(); assert.match(s.app.signInError, /Microsoft/);
  address('me@gmail.com'); password(''); s.submit(); assert.match(s.app.signInError, /app password/);
  s.app.busy = true; password('x'); s.submit();
  assert.equal(sent.length, 0);
});

test('signing in again starts from what is saved', () => {
  let {s, sent, password} = screen({loginAddress: 'Me@example.org', accounts: ACCOUNTS});
  assert.equal(s.provider, 'other');
  password('secret'); s.submit(); assert.deepEqual(sent[0][2], OWN);
  ({s} = screen({loginAddress: 'me@work.example', accounts: ACCOUNTS}));
  assert.equal(s.provider, 'gmail', 'Gmail with an address of one\'s own');
  ({s} = screen({loginAddress: 'new@yandex.ru', accounts: ACCOUNTS}));
  assert.equal(s.provider, 'yandex');
  // A name Fastmail does not know from the address.
  const alias = {...OWN, imap_host: 'imap.fastmail.com', imap_port: 993, smtp_host: 'smtp.fastmail.com', smtp_port: 465, user: 'me@fastmail.com'};
  ({s, sent, password} = screen({loginAddress: 'alias@fastmail.com', accounts: [{id: 'A', email: 'alias@fastmail.com', server: alias}]}));
  password('abcd efgh'); s.submit(); assert.deepEqual(sent[0].slice(1), ['abcdefgh', alias]);
});

test('an address typed over a saved one does not go to the saved servers', () => {
  let {address, hosts} = screen({loginAddress: 'me@gmail.com', accounts: ACCOUNTS});
  address('a@gmx.de'); assert.deepEqual(hosts(), ['other', 'imap.gmx.net', 'mail.gmx.net', '']);
  ({address, hosts} = screen({loginAddress: 'me@example.org', accounts: ACCOUNTS}));
  address('boss@company.org'); assert.deepEqual(hosts(), ['other', 'imap.company.org', 'smtp.company.org', '']);
  ({address, hosts} = screen({loginAddress: 'me@work.example', accounts: ACCOUNTS}));
  address('boss@company.org'); assert.deepEqual(hosts().slice(0, 2), ['other', 'imap.company.org']);
  // The same servers, but someone else there.
  ({address, hosts} = screen({loginAddress: 'me@example.org', accounts: ACCOUNTS}));
  address('boss@example.org'); assert.equal(hosts()[3], '');
  // An iCloud address typed for one domain says nothing about the next.
  const other = screen();
  other.s.pick('icloud'); other.address('me@company.org'); other.s.userField.text = 'me@icloud.com'; other.s.userEdited();
  other.address('hans@gmx.de'); assert.deepEqual(other.hosts(), ['other', 'imap.gmx.net', 'mail.gmx.net', '']);
});

test('each saved address has its own servers, also next to another of its domain', () => {
  const two = [ACCOUNTS[0], {id: 'D', email: 'bob@example.org', server: {...OWN, imap_host: 'mx.b.example', user: 'bob7'}}];
  let {s, address, hosts} = screen({loginAddress: 'me@example.org', accounts: two});
  address('bob@example.org'); assert.deepEqual([hosts()[1], hosts()[3]], ['mx.b.example', 'bob7']);
  address('bo@example.org'); address('me@example.org'); assert.deepEqual([hosts()[1], hosts()[3]], ['mail.example.org', 'me']);
  // A server corrected by hand is kept for the address it was corrected for.
  s.imapRow.host = 'new.example.org'; s.serversEdited(); s.leaveAddress(); assert.equal(hosts()[1], 'new.example.org');
  s.userField.text = 'me2'; s.userEdited(); s.leaveAddress(); assert.equal(hosts()[3], 'me2');
  address('bob@example.org'); assert.deepEqual([hosts()[1], hosts()[3]], ['mx.b.example', 'bob7']);
});

test('a service chosen for one domain is not kept for the next', () => {
  const {s, address} = screen();
  address('me@work.example'); s.pick('gmail'); address('you@work.example'); assert.equal(s.provider, 'gmail');
  address('me@home.example'); assert.equal(s.provider, 'other');
  // Chosen first, it goes with the first address.
  const first = screen();
  first.s.pick('gmail'); first.address('me@work.example'); assert.equal(first.s.provider, 'gmail');
  first.address('me@home.example'); assert.equal(first.s.provider, 'other');
});

test('adding a saved address again finds its servers', () => {
  let {s, sent, address, password} = screen({accounts: ACCOUNTS});
  address('ME@example.org'); password('secret'); s.submit(); assert.deepEqual(sent[0][2], OWN);
  ({s, address} = screen({accounts: ACCOUNTS}));
  address('me@work.example'); assert.equal(s.provider, 'gmail');
  // Unless another service was chosen for it.
  ({s, address} = screen({accounts: ACCOUNTS}));
  s.pick('icloud'); address('me@example.org'); assert.equal(s.provider, 'icloud');
});

test('the panel hands the servers to the backend', () => {
  const {p, answer} = panel({configured: false, phase: 'signin'});
  const server = {imap_host: 'imap.example.org'};
  p.signIn('me@example.org', 'secret', server);
  assert.deepEqual(answer('login', false, 'imap.example.org rejected the login'), {email: 'me@example.org', password: 'secret', server});
  assert.equal(p.signInError, 'imap.example.org rejected the login'); assert.equal(p.busy, false);
});
