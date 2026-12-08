// Run with node --test tests/composer-contacts.mjs. Executes the composer's
// suggestion functions from Composer.qml with the fields and backend stubbed.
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
const plain = v => JSON.parse(JSON.stringify(v));

function composer() {
  const lookups = [], calls = [], stops = [];
  const c = controller('components/Composer.qml', {
    suggestions: [], activeIndex: 0, requestSeq: 0, activeField: {activeFocus: true, text: ''}, debounce: {stop() { stops.push(1) }, restart() {}},
    app: {lookupContacts: (query, cb) => lookups.push({query, cb}), discardCompose: () => calls.push('discard')},
  });
  c.root = c;
  return {c, lookups, calls, stops};
}

test('last_token', () => {
  const {c} = composer();
  assert.deepEqual(plain(c.lastToken('a@x.test, Jo')), {start: 10, token: 'Jo'});
  assert.deepEqual(plain(c.lastToken('jo')), {start: 0, token: 'jo'});
  assert.deepEqual(plain(c.lastToken('a@x.test; Jo')), {start: 10, token: 'Jo'});
  assert.deepEqual(plain(c.lastToken('a@x.test, b@x.test;Jo')), {start: 19, token: 'Jo'});
  assert.equal(c.applySuggestion('a@x.test; Jo', {name: '', email: 'jo@x.test'}), 'a@x.test; jo@x.test, ');
});

test('apply_replaces_only_the_last_token', () => {
  const {c} = composer();
  assert.equal(c.applySuggestion('a@x.test, Jo', {name: 'Jo Kim', email: 'jo@x.test'}), 'a@x.test, Jo Kim <jo@x.test>, ');
});

test('format_quotes_risky_names', () => {
  const {c} = composer();
  assert.equal(c.formatPerson({name: 'Kim, Jo', email: 'k@x.test'}), '"Kim, Jo" <k@x.test>');
  assert.equal(c.formatPerson({name: 'A "B" C;', email: 'k@x.test'}), '"A \\"B\\" C;" <k@x.test>');
  assert.equal(c.formatPerson({name: '', email: 'k@x.test'}), 'k@x.test');
});

test('stale_contact_replies_are_ignored', () => {
  const {c, lookups} = composer();
  const A = {name: 'A', email: 'a@x.test'}, B = {name: 'B', email: 'b@x.test'};
  c.requestSuggestions('jo'); c.requestSuggestions('jon');
  lookups[1].cb([B]); lookups[0].cb([A]);
  assert.deepEqual(plain(c.suggestions), [B]);
});

test('escape_closes_list_first', () => {
  const {c, calls} = composer();
  c.suggestions = [{name: 'A', email: 'a@x.test'}];
  assert.equal(c.handleSuggestionKey('escape'), true);
  assert.deepEqual(plain(c.suggestions), []); assert.deepEqual(calls, []);
  assert.equal(c.handleSuggestionKey('escape'), false);
  assert.equal(c.handleSuggestionKey('enter'), false);
});

test('keys_move_and_accept', () => {
  const {c} = composer();
  const field = {text: 'x@y.test, jo', cursorPosition: 0, forceActiveFocus() {}};
  c.activeField = field;
  c.suggestions = [{name: 'Jo', email: 'jo@x.test'}, {name: 'Joy', email: 'joy@x.test'}];
  assert.equal(c.handleSuggestionKey('down'), true); assert.equal(c.activeIndex, 1);
  assert.equal(c.handleSuggestionKey('down'), true); assert.equal(c.activeIndex, 1);
  assert.equal(c.handleSuggestionKey('up'), true); assert.equal(c.activeIndex, 0);
  assert.equal(c.handleSuggestionKey('tab'), true);
  assert.equal(field.text, 'x@y.test, Jo <jo@x.test>, '); assert.equal(field.cursorPosition, field.text.length);
  assert.deepEqual(plain(c.suggestions), []);
});

test('short_tokens_close_the_list_and_drop_pending_replies', () => {
  const {c, lookups} = composer();
  const field = {text: 'j'};
  c.requestSuggestions('jo');
  c.fieldEdited(field);
  lookups[0].cb([{name: 'A', email: 'a@x.test'}]);
  assert.deepEqual(plain(c.suggestions), []);
});

test('closing_stops_the_debounce', () => {
  const {c, stops} = composer();
  c.closeSuggestions();
  assert.equal(stops.length, 1);
});

test('replies_after_focus_moved_on_keep_the_list_closed', () => {
  const {c, lookups} = composer();
  c.requestSuggestions('jo');
  c.activeField.activeFocus = false;
  lookups[0].cb([{name: 'A', email: 'a@x.test'}]);
  assert.deepEqual(plain(c.suggestions), []);
});
