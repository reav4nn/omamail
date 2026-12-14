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
    suggestions: [], suggestionsField: null, suggestionsQuery: '', activeIndex: 0, requestSeq: 0, activeField: {activeFocus: true, text: ''}, debounce: {stop() { stops.push(1) }, restart() {}},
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

test('format_quotes_names_with_any_address_special', () => {
  // Unquoted, these are not a valid address and the mail cannot be sent.
  const {c} = composer();
  assert.equal(c.formatPerson({name: 'Ali (work)', email: 'a@x.test'}), '"Ali (work)" <a@x.test>');
  assert.equal(c.formatPerson({name: '[Ext] Bob', email: 'b@x.test'}), '"[Ext] Bob" <b@x.test>');
  assert.equal(c.formatPerson({name: 'Team: Ops', email: 'o@x.test'}), '"Team: Ops" <o@x.test>');
  assert.equal(c.formatPerson({name: 'a\\b', email: 'k@x.test'}), '"a\\\\b" <k@x.test>');
  assert.equal(c.formatPerson({name: '.Admin', email: 'd@x.test'}), '".Admin" <d@x.test>');
  assert.equal(c.formatPerson({name: 'Jo Kim', email: 'jo@x.test'}), 'Jo Kim <jo@x.test>');
});

test('stale_contact_replies_are_ignored', () => {
  const {c, lookups} = composer();
  const A = {name: 'A', email: 'a@x.test'}, B = {name: 'B', email: 'b@x.test'};
  const field = typing(c, 'jo');
  c.requestSuggestions(field, 'jo');
  field.text = 'jon'; field.cursorPosition = 3;
  c.requestSuggestions(field, 'jon');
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
  const field = typing(c, 'x@y.test, jo');
  c.suggestions = [{name: 'Jo', email: 'jo@x.test'}, {name: 'Joy', email: 'joy@x.test'}];
  c.suggestionsField = field; c.suggestionsQuery = 'jo';
  assert.equal(c.handleSuggestionKey('down'), true); assert.equal(c.activeIndex, 1);
  assert.equal(c.handleSuggestionKey('down'), true); assert.equal(c.activeIndex, 1);
  assert.equal(c.handleSuggestionKey('up'), true); assert.equal(c.activeIndex, 0);
  assert.equal(c.handleSuggestionKey('tab'), true);
  assert.equal(field.text, 'x@y.test, Jo <jo@x.test>, '); assert.equal(field.cursorPosition, field.text.length);
  assert.deepEqual(plain(c.suggestions), []);
});

test('short_tokens_close_the_list_and_drop_pending_replies', () => {
  const {c, lookups} = composer();
  const field = typing(c, 'jo');
  c.requestSuggestions(field, 'jo');
  field.text = 'j'; field.cursorPosition = 1;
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
  const field = typing(c, 'jo');
  c.requestSuggestions(field, 'jo');
  field.activeFocus = false;
  lookups[0].cb([{name: 'A', email: 'a@x.test'}]);
  assert.deepEqual(plain(c.suggestions), []);
});

// A list stays on screen while the next lookup waits. It may only offer
// people who match what is in the field now, and may only fill that field.
function typing(c, text) {
  const field = {text, cursorPosition: text.length, activeFocus: true, forceActiveFocus() {}};
  c.activeField = field;
  return field;
}
const ANNA = {name: 'Anna Lee', email: 'anna@x.test'}, BOB = {name: 'Bob Ray', email: 'bob@x.test'};

test('editing_drops_people_who_no_longer_match', () => {
  const {c, lookups} = composer();
  const field = typing(c, 'an');
  c.fieldEdited(field); c.requestSuggestions(field, 'an');
  lookups[0].cb([ANNA]);
  assert.deepEqual(plain(c.suggestions), [ANNA]);
  field.text = 'bo'; field.cursorPosition = 2;
  c.fieldEdited(field);
  assert.deepEqual(plain(c.suggestions), []);
  assert.equal(c.handleSuggestionKey('tab'), false);
  assert.equal(field.text, 'bo');
});

test('editing_keeps_people_who_still_match', () => {
  const {c, lookups} = composer();
  const field = typing(c, 'an');
  c.fieldEdited(field); c.requestSuggestions(field, 'an');
  lookups[0].cb([ANNA, {name: 'Andy', email: 'andy@x.test'}]);
  field.text = 'ann'; field.cursorPosition = 3;
  c.fieldEdited(field);
  assert.deepEqual(plain(c.suggestions), [ANNA]);
  assert.equal(c.handleSuggestionKey('tab'), true);
  assert.equal(field.text, 'Anna Lee <anna@x.test>, ');
});

test('a_reply_for_earlier_text_is_dropped', () => {
  const {c, lookups} = composer();
  const field = typing(c, 'bo');
  c.fieldEdited(field); c.requestSuggestions(field, 'bo');
  field.text = 'an'; field.cursorPosition = 2;
  c.fieldEdited(field);
  lookups[0].cb([BOB]);
  assert.deepEqual(plain(c.suggestions), []);
});

test('a_list_never_fills_another_field', () => {
  const {c, lookups} = composer();
  const to = typing(c, 'bo');
  c.fieldEdited(to); c.requestSuggestions(to, 'bo');
  lookups[0].cb([BOB]);
  const cc = typing(c, 'bo');
  c.fieldEdited(cc);
  assert.deepEqual(plain(c.suggestions), []);
  assert.equal(c.handleSuggestionKey('enter'), false);
  assert.equal(cc.text, 'bo'); assert.equal(to.text, 'bo');
});

test('accepting_checks_the_field_still_holds_the_query', () => {
  const {c, lookups} = composer();
  const field = typing(c, 'bo');
  c.fieldEdited(field); c.requestSuggestions(field, 'bo');
  lookups[0].cb([BOB]);
  field.text = 'an';   // changed without an edit signal (for example set by code)
  c.acceptSuggestion(0);
  assert.equal(field.text, 'an');
  assert.deepEqual(plain(c.suggestions), []);
});

test('no_suggestions_while_editing_inside_the_text', () => {
  const {c} = composer();
  const field = typing(c, 'anna@x.test, bo');
  field.cursorPosition = 3;
  c.fieldEdited(field);
  assert.deepEqual(plain(c.suggestions), []);
  assert.equal(c.pendingQuery, undefined);
});

test('moving_the_cursor_back_closes_the_list', () => {
  const {c, lookups} = composer();
  const field = typing(c, 'bo');
  c.fieldEdited(field); c.requestSuggestions(field, 'bo');
  lookups[0].cb([BOB]);
  field.cursorPosition = 1;
  c.cursorMoved(field);
  assert.deepEqual(plain(c.suggestions), []);
  assert.equal(c.handleSuggestionKey('tab'), false);
});

test('no_suggestions_during_input_method_composition', () => {
  const {c} = composer();
  const field = typing(c, 'bo');
  field.preeditText = 'b';
  c.fieldEdited(field);
  assert.deepEqual(plain(c.suggestions), []);
  assert.equal(c.typedToken(field), null);
});
