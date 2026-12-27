// Run with node --test tests/sign-in.mjs. The sign-in screen's own functions
// over plain fields.
import test from 'node:test';
import assert from 'node:assert/strict';
import {controller, library, panel, plain} from './support/panel.mjs';

const Providers = library('Providers.js');

function screen(app = {}) {
  const field = () => ({text: '', forceActiveFocus() { s.focus = this; }});
  const sent = [];
  const s = controller('components/SignIn.qml', {Providers, picked: '', pickedFor: '', typed: false, focus: null,
    app: {busy: false, loginAddress: '', accounts: [], signInError: '', signIn: (...args) => sent.push(plain(args)), ...app},
    emailField: field(), passwordField: field(), userField: field(), imapRow: {host: '', port: ''}, smtpRow: {host: '', port: ''}});
  s.root = s;
  Object.defineProperty(s, 'provider', {get: () => Providers.choose(s.emailField.text, s.picked, s.pickedFor)});
  Object.defineProperty(s, 'refused', {get: () => Providers.refused(s.emailField.text, s.provider, s.imapRow.host)});
  s.begin();
  return {s, sent, fill(address, password) {
    s.emailField.text = address; s.passwordField.text = password;
    if (!s.typed) s.showFields(Providers.guess(address));
  }};
}

test('a new account: the address alone says which servers', () => {
  const {s, sent, fill} = screen();
  assert.equal(s.provider, 'gmail');
  fill(' me@yahoo.com ', 'abcd efgh ijkl mnop'); s.submit();
  assert.deepEqual(sent, [['me@yahoo.com', 'abcdefghijklmnop', {imap_host: 'imap.mail.yahoo.com', imap_port: 993,
    smtp_host: 'smtp.mail.yahoo.com', smtp_port: 465, smtp_starttls: false, user: ''}]]);
});

test('another service: the servers are guessed, and stay as typed', () => {
  const {s, sent, fill} = screen();
  s.pick('other'); fill('me@example.org', ' two words');
  assert.equal(s.provider, 'other'); assert.equal(s.imapRow.host, 'imap.example.org');
  s.smtpRow.host = 'mail.example.org'; s.smtpRow.port = '587'; s.typed = true;
  fill('you@example.net', ' two words');
  assert.equal(s.smtpRow.host, 'mail.example.org');
  s.submit();
  assert.deepEqual(sent, [['you@example.net', ' two words', {imap_host: 'imap.example.org', imap_port: 993,
    smtp_host: 'mail.example.org', smtp_port: 587, smtp_starttls: true, user: ''}]]);
});

test('what is missing or cannot work is said, and nothing is sent', () => {
  const {s, sent, fill} = screen();
  s.submit(); assert.match(s.app.signInError, /address/);
  fill('me@hotmail.com', 'secret'); s.submit(); assert.match(s.app.signInError, /Microsoft/);
  // Its servers in the fields say the same.
  s.pick('other'); assert.equal(s.app.signInError, ''); s.submit(); assert.match(s.app.signInError, /Microsoft/);
  fill('me@gmail.com', ''); s.submit(); assert.match(s.app.signInError, /app password/);
  s.app.busy = true; s.passwordField.text = 'x'; s.submit();
  assert.equal(sent.length, 0);
});

test('signing in again starts from what is saved', () => {
  const server = {imap_host: 'mail.example.org', imap_port: 1993, smtp_host: 'out.example.org', smtp_port: 587, user: 'me'};
  const accounts = [{id: 'A', email: 'me@example.org', server}, {id: 'B', email: 'work@example.org', server: {...server, imap_host: 'imap.gmail.com'}}];
  let {s, sent} = screen({loginAddress: 'Me@example.org', accounts});
  assert.equal(s.provider, 'other');
  s.passwordField.text = 'secret'; s.submit();
  assert.deepEqual(sent[0][2], {...server, smtp_starttls: true});
  ({s} = screen({loginAddress: 'work@example.org', accounts}));
  assert.equal(s.provider, 'gmail', 'Gmail with an address of one\'s own');
  ({s} = screen({loginAddress: 'new@yandex.ru', accounts}));
  assert.equal(s.provider, 'yandex');
});

test('the panel hands the servers to the backend', () => {
  const {p, answer} = panel({configured: false, phase: 'signin'});
  const server = {imap_host: 'imap.example.org'};
  p.signIn('me@example.org', 'secret', server);
  assert.deepEqual(answer('login', false, 'imap.example.org rejected the login'), {email: 'me@example.org', password: 'secret', server});
  assert.equal(p.signInError, 'imap.example.org rejected the login'); assert.equal(p.busy, false);
});
