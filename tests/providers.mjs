// Providers.js: which service an address belongs to and what its sign-in needs.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { library, plain } from './support/panel.mjs';

const P = library('Providers.js');

test('an address of a known service picks that service', () => {
  for (const [address, id] of [['a@gmail.com', 'gmail'], ['a@googlemail.com', 'gmail'], [' A@iCloud.com ', 'icloud'], ['a@me.com', 'icloud'],
    ['a@yahoo.co.uk', 'yahoo'], ['a@yahoo.com', 'yahoo'], ['a@ymail.com', 'yahoo'], ['a@fastmail.com', 'fastmail'], ['a@fastmail.net', 'fastmail'], ['a@fastmail.co.uk', 'fastmail'], ['a@yandex.ru', 'yandex'],
    ['a@Hotmail.co.uk', 'outlook'], ['a@outlook.com', 'outlook'], ['a@live.nl', 'outlook'], ['a@msn.com', 'outlook'], ['a@ya.ru', 'yandex'], ['a@mail.ru', 'mailru'], ['a@bk.ru', 'mailru'], ['a@aol.com', 'other'], ['a@gmx.de', 'other']])
    assert.equal(P.byAddress(address), id, address);
  for (const address of ['', 'gmail.com', 'a@', 'a@example.org', 'a@notyahoo.com', 'a@yahoo.example.org', 'a@gmail.com.example.org'])
    assert.equal(P.byAddress(address), '', address);
});

test('the service chosen by hand stays until an address says otherwise', () => {
  assert.equal(P.choose('', '', ''), 'gmail');
  assert.equal(P.choose('me@example.org', '', ''), 'gmail');
  assert.equal(P.choose('me@yahoo.com', '', ''), 'yahoo');
  // Fastmail picked first, for an address of one's own.
  assert.equal(P.choose('me@example.org', 'fastmail', ''), 'fastmail');
  assert.equal(P.choose('me@yahoo.com', 'fastmail', ''), 'yahoo');
  // Picked after the address was there: that is meant.
  assert.equal(P.choose('me@yahoo.com', 'other', 'yahoo'), 'other');
  assert.equal(P.choose('me@icloud.com', 'other', 'yahoo'), 'icloud');
});

test('every service on the screen says all the form needs', () => {
  const ids = P.LIST.map(p => p.id);
  assert.deepEqual(plain(ids), ['gmail', 'outlook', 'icloud', 'yahoo', 'fastmail', 'yandex', 'mailru', 'other']);
  for (const p of P.LIST) {
    for (const key of ['name', 'address', p.browser ? 'browser' : 'secret', 'help']) assert.ok(p[key], `${p.id} has no ${key}`);
    if (p.id === 'other') continue;
    if (!p.browser) assert.match(p.link, /^https:\/\//);
    assert.ok(p.domains.length && p.imap && p.smtp && p.port);
    assert.equal(P.byAddress('me@' + p.domains[0]), p.id);
  }
  assert.deepEqual(plain(P.list(true)), plain(P.LIST));
  assert.deepEqual(plain(P.list(false)).map(p => p.id), plain(ids).filter(id => id !== 'outlook'));
});

test('the servers follow the service', () => {
  assert.deepEqual(plain(P.server('gmail', 'me@example.org')),
    {imap_host: 'imap.gmail.com', imap_port: 993, smtp_host: 'smtp.gmail.com', smtp_port: 465, user: ''});
  // Apple takes outgoing mail on 587 only.
  assert.deepEqual(plain(P.server('icloud', 'me@icloud.com')),
    {imap_host: 'imap.mail.me.com', imap_port: 993, smtp_host: 'smtp.mail.me.com', smtp_port: 587, user: ''});
});

test('other services: known servers, or a guess to correct', () => {
  assert.deepEqual(plain(P.guess('me@gmx.de')), {imap: 'imap.gmx.net', imapPort: '993', smtp: 'mail.gmx.net', smtpPort: '465', user: ''});
  assert.deepEqual(plain(P.guess('me@example.org')), {imap: 'imap.example.org', imapPort: '993', smtp: 'smtp.example.org', smtpPort: '465', user: ''});
  assert.equal(P.guess('me@free.fr').user, 'me');
  // Someone who chooses Other for a service in the list gets its servers.
  assert.deepEqual(plain(P.guess('me@icloud.com')), {imap: 'imap.mail.me.com', imapPort: '993', smtp: 'smtp.mail.me.com', smtpPort: '587', user: ''});
  assert.equal(P.guess('me@yahoo.co.uk').imap, 'imap.mail.yahoo.com');
  assert.equal(P.guess('me@yahoo.co.jp').imap, 'imap.mail.yahoo.co.jp');
  for (const unfinished of ['', 'me', 'me@', 'me@example', 'me@.org', 'me@exa mple.org', 'me@example.']) assert.equal(P.guess(unfinished).imap, '', unfinished);
  const typed = {imap: ' imap.example.org ', imapPort: '993', smtp: 'smtp.example.org', smtpPort: '587', user: ' me '};
  assert.deepEqual(plain(P.server('other', 'me@example.org', typed)),
    {imap_host: 'imap.example.org', imap_port: 993, smtp_host: 'smtp.example.org', smtp_port: 587, user: 'me'});
  assert.equal(P.server('other', 'me@example.org', {...typed, user: 'Me@example.org'}).user, '', 'the address needs no user name');
});

test('what is missing is said before anything is sent', () => {
  const typed = {imap: 'imap.example.org', imapPort: '993', smtp: 'smtp.example.org', smtpPort: '465', user: ''};
  assert.equal(P.missing('gmail', 'me@gmail.com', 'secret', null), '');
  assert.equal(P.missing('other', 'me@example.org', 'secret', typed), '');
  assert.match(P.missing('gmail', '', 'secret', null), /address/);
  assert.match(P.missing('gmail', 'me', 'secret', null), /address/);
  assert.match(P.missing('gmail', 'me@gmail.com', '  ', null), /app password/);
  assert.match(P.missing('other', 'me@example.org', '', typed), /password/);
  assert.match(P.missing('other', 'me@example.org', 'secret', {...typed, imap: ' '}), /IMAP/);
  assert.match(P.missing('other', 'me@example.org', 'secret', {...typed, smtpPort: ''}), /SMTP/);
  assert.match(P.missing('other', 'me@example.org', 'secret', {...typed, smtpPort: '70000'}), /SMTP/);
});

test('app passwords lose the spaces they are shown with, other passwords keep theirs', () => {
  assert.equal(P.password('gmail', ' abcd efgh ijkl mnop '), 'abcdefghijklmnop');
  assert.equal(P.password('icloud', 'abcd-efgh-ijkl-mnop'), 'abcd-efgh-ijkl-mnop');
  assert.equal(P.password('other', ' two words', 'mail.example.org'), ' two words');
  // The same servers, typed in.
  for (const imap of ['imap.aol.com', ' imap.mail.yahoo.com', 'IMAP.gmail.com']) assert.equal(P.password('other', 'abcd efgh ijkl mnop', imap), 'abcdefghijklmnop');
});

test('services no password opens are named, with the reason', () => {
  for (const address of ['a@outlook.com', 'a@Hotmail.co.uk', 'a@live.com', 'a@msn.com', 'a@outlook.com.br'])
    assert.match(P.refused(address, 'gmail'), /Microsoft/, address);
  assert.match(P.refused('me@example.org', 'other', 'outlook.office365.com'), /Microsoft/);
  assert.match(P.refused('me@example.org', 'other', ' IMAP-mail.outlook.com'), /Microsoft/);
  assert.match(P.refused('a@proton.me', 'gmail'), /Proton/);
  for (const address of ['', 'a@gmail.com', 'a@example.org', 'a@outlook.example.org', 'a@delive.com']) assert.equal(P.refused(address, 'gmail'), '', address);
  // Only the servers in the fields count, not ones left there.
  assert.equal(P.refused('me@example.org', 'gmail', 'outlook.office365.com'), '');
  assert.match(P.refused('me@example.org', 'outlook'), /cannot be added/, 'a saved one, in a build that cannot');
});

test('Microsoft is signed in to through its own page only', () => {
  for (const address of ['a@outlook.com', 'me@example.org', '']) {
    assert.equal(P.refused(address, 'outlook', '', true), '', address);
    assert.equal(P.missing('outlook', address, '', null), '', 'its page asks for the rest');
  }
  assert.match(P.refused('a@hotmail.com', 'gmail', '', true), /choose Outlook/);
  assert.match(P.refused('me@example.org', 'other', 'outlook.office365.com', true), /choose Outlook/);
  assert.match(P.refused('a@proton.me', 'gmail', '', true), /Proton/);
});

test('a saved account is recognised by its servers', () => {
  const saved = (imap_host, extra) => ({email: 'me@example.org', server: {imap_host, imap_port: 993, smtp_host: 'smtp.x', smtp_port: 465, user: '', ...extra}});
  assert.equal(P.ofAccount(saved('imap.gmail.com')), 'gmail');
  assert.equal(P.ofAccount(saved('imap.mail.me.com')), 'icloud');
  assert.equal(P.ofAccount(saved('mail.example.org')), 'other');
  assert.equal(P.ofAccount({email: 'me@example.org'}), 'gmail', 'a backend that names no servers');
  assert.equal(P.ofAccount(null), '');
  assert.deepEqual(plain(P.fields(saved('mail.example.org', {imap_port: 1993, user: 'me'}))),
    {imap: 'mail.example.org', imapPort: '1993', smtp: 'smtp.x', smtpPort: '465', user: 'me'});
  // Only what signs in exactly as the service does is shown as the service.
  const as = (id, email, extra) => P.formFor({email, server: {...plain(P.server(id, email, {user: ''})), ...extra}});
  assert.equal(as('gmail', 'me@gmail.com'), 'gmail'); assert.equal(as('gmail', 'me@example.org'), 'gmail');
  assert.equal(as('icloud', 'me@example.org', {user: 'me@icloud.com'}), 'icloud');
  assert.equal(as('fastmail', 'alias@fastmail.com', {user: 'me@fastmail.com'}), 'other');
  assert.equal(as('fastmail', 'me@example.org', {user: 'me@fastmail.com'}), 'fastmail');
  assert.equal(as('gmail', 'me@gmail.com', {smtp_host: 'relay.example.org'}), 'other');
  assert.equal(as('gmail', 'me@gmail.com', {smtp_port: 587}), 'other');
  assert.equal(P.formFor({email: 'me@example.org'}), 'gmail');
  // Without a password, the way in says it.
  const work = {email: 'me@example.org', sign_in: 'microsoft', server: {imap_host: 'outlook.office365.com', imap_port: 993, smtp_host: 'smtp.office365.com', smtp_port: 587, user: ''}};
  assert.equal(P.formFor(work), 'outlook'); assert.equal(P.serviceName(work), 'Outlook');
  assert.equal(P.formFor({...saved('imap.gmail.com', {smtp_port: 587}), sign_in: 'online'}), 'gmail');
  assert.equal(P.formFor({...saved('imap.gmail.com', {smtp_port: 587}), sign_in: 'password'}), 'other');
  assert.equal(P.serviceName(saved('imap.gmail.com')), 'Gmail');
  assert.equal(P.serviceName(saved('imap.mail.yahoo.com')), 'Yahoo');
  assert.equal(P.serviceName(saved('mail.example.org')), 'mail.example.org');
  assert.equal(P.serviceName(null), 'the mail server');
});

test('a service asks who one is there only when the mail has another address', () => {
  assert.equal(P.asksUser('icloud', 'me@icloud.com'), false);
  assert.equal(P.asksUser('icloud', 'me@example.org'), true);
  assert.equal(P.asksUser('icloud', 'me@'), false);
  assert.equal(P.asksUser('other', 'me@example.org'), true);
  assert.equal(P.asksUser('gmail', 'me@example.org'), false);
  assert.equal(P.asksUser('fastmail', 'me@example.org'), true); assert.equal(P.asksUser('fastmail', 'me@fastmail.com'), false);
  assert.equal(P.missing('fastmail', 'me@example.org', 'secret', {user: ''}), '', 'it may be the address');
  assert.equal(P.server('icloud', 'me@example.org', {user: ' me@icloud.com '}).user, 'me@icloud.com');
  assert.equal(P.server('gmail', 'me@example.org', {user: 'left over'}).user, '');
  assert.match(P.missing('icloud', 'me@example.org', 'secret', {user: ''}), /iCloud address/);
  assert.equal(P.missing('icloud', 'me@example.org', 'secret', {user: 'me@icloud.com'}), '');
});
