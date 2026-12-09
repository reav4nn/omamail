// Run with node --test tests/bar-widget.mjs. Executes the pure helpers of BarWidget.qml.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

function controller(file, state) {
  const context = vm.createContext(state);
  const source = fs.readFileSync(new URL('../' + file, import.meta.url), 'utf8');
  for (const [fn] of source.matchAll(/^  function \w+\([^\n]*\) \{[\s\S]*?^  \}/gm)) vm.runInContext(fn, context);
  return context;
}
const w = () => controller('BarWidget.qml', {});
const plain = v => JSON.parse(JSON.stringify(v));

test('parses_valid_file', () => {
  const r = w().parseUnread('{"v":1,"total":3,"accounts":[{"email":"a@x.test","unread":3}]}');
  assert.deepEqual(plain(r), {total: 3, accounts: [{email: 'a@x.test', unread: 3}]});
});

test('bad_input_is_zero', () => {
  for (const s of ['', '{', 'null', '[]', '{"accounts":"x"}'])
    assert.deepEqual(plain(w().parseUnread(s)), {total: 0, accounts: []}, s);
});

test('total_is_recomputed_and_clamped', () => {
  const r = w().parseUnread('{"total":999,"accounts":[{"email":"a","unread":-4},{"email":"b","unread":2.5},{"email":"c","unread":7}]}');
  assert.equal(r.total, 7);
  assert.deepEqual(plain(r.accounts.map(a => a.unread)), [0, 0, 7]);
});

test('accounts_and_emails_are_capped', () => {
  const many = Array.from({length: 40}, (_, i) => ({email: 'u' + i, unread: 1}));
  const r = w().parseUnread(JSON.stringify({accounts: many}));
  assert.equal(r.accounts.length, 16);
  assert.equal(r.total, 16);
  const long = w().parseUnread(JSON.stringify({accounts: [{email: 'x'.repeat(500), unread: 1}]}));
  assert.equal(long.accounts[0].email.length, 254);
});

test('labels', () => {
  const c = w();
  assert.equal(c.countLabel(0), '');
  assert.equal(c.countLabel(7), '7');
  assert.equal(c.countLabel(99), '99');
  assert.equal(c.countLabel(100), '99+');
});

test('escapes_tooltip_markup', () => {
  assert.equal(w().escapeMarkup('<img src=x>&'), '&lt;img src=x&gt;&amp;');
});

test('account_line_escapes_email_and_ignores_placeholders_in_it', () => {
  const line = w().accountLine('%1: %2 unread', '<b>%2@x', 5);
  assert.equal(line, '&lt;b&gt;%2@x: 5 unread');
});

test('hidden_accounts_leave_the_total', () => {
  const text = '{"accounts":[{"email":"a@x.test","unread":5},{"email":"b@x.test","unread":7}]}';
  const r = w().parseUnread(text, ['b@x.test']);
  assert.equal(r.total, 5);
  assert.equal(r.accounts.length, 1);
  assert.equal(r.accounts[0].email, 'a@x.test');
});

test('hidden_match_ignores_case', () => {
  const text = '{"accounts":[{"email":"A@X.test","unread":5},{"email":"b@x.test","unread":7}]}';
  const r = w().parseUnread(text, parseHiddenOf('{"bar":{"hidden":["a@x.TEST"]}}'));
  assert.equal(r.total, 7);
});

function parseHiddenOf(text) { return w().parseHidden(text); }

test('hidden_list_is_read_defensively', () => {
  for (const s of ['', '{', 'null', '[]', '{}', '{"bar":null}', '{"bar":{"hidden":"a"}}'])
    assert.deepEqual(plain(parseHiddenOf(s)), [], s);
  assert.deepEqual(plain(parseHiddenOf('{"bar":{"hidden":["A@x",3,null,"b@y"]}}')), ['a@x', 'b@y']);
});
