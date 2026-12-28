// Run with node --test tests/bulk-select.mjs. Executes Panel.qml's own JS with
// the transport, timers and list model replaced (not a visual test).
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

function model(rows) {
  const list = rows.map(r => ({...r}));
  return {
    list,
    get count() { return list.length; },
    get: i => list[i],
    remove(i, n = 1) { list.splice(i, n); },
    setProperty(i, k, v) { list[i][k] = v; },
    set(i, row) { list[i] = {...row}; },
    append(row) { list.push({...row}); },
    clear() { list.length = 0; },
  };
}

function row(uid, seen = true, flagged = false) {
  return {uid, fromName:'n', fromEmail:'n@example.test', subject:'s'+uid, timestamp:1000-uid, seen, flagged, attachment:false};
}

function wire(uids = [10, 11, 12], extra = {}) {
  const requests = [];
  const rows = uids.map(u => row(u));
  const p = controller('Panel.qml', {busy:false, confirming:false, sending:false, configured:true, phase:'mail',
    accounts:[{id:'A',email:'a@example.test'},{id:'B',email:'b@example.test'}],
    accountId:'A', email:'a@example.test', draft:null, saving:false, pickerMode:'', pendingLink:'', conversation:null, opening:null, threadTimer:{restart(){},stop(){}},
    backend:{session:'one',request:(cmd,args,cb)=>requests.push({cmd,args,cb})},
    pollTimer:{restart(){}}, noteTimer:{restart(){},stop(){}}, aboutOpen:false, openTimer:{stop(){},restart(){}}, statusTimer:{stop(){},restart(){}},
    messages:model(rows), folders:[{path:'INBOX',name:'Inbox',role:'inbox',unread:5},{path:'Sent',name:'Sent',role:'sent',unread:0}],
    folder:'INBOX', query:'', listToken:4, viewToken:3, listValidity:1, listLive:true, loadingList:false,
    view:null, viewFolder:'', viewValidity:0, cursor:1, selectedUid:11, total:3, marked:[], status:'', undoId:0,
    currentFlagged:false, warm:[], syncStage:'', refreshPending:false, pendingSelectUid:-1,
    Fmt:{person:()=> 'n'}, Qt:{callLater(){}, Key_Escape:1, Key_A:2, Key_X:3, ControlModifier:4, AltModifier:8, MetaModifier:16, ShiftModifier:32},
    listLoader:{item:null}, confirmDialog:{}, keySink:{forceActiveFocus(){}}, composerLoader:{item:{focusFirst(){}}},
    settings:{openOnMove:true, markRead:'open', remoteImages:'ask'}, settingsLoaded:true, markPending:null, markTimer:{stop(){},restart(){}},
    ...extra});
  p.mailApp = p;
  return {p, requests};
}

test('x_marks_and_unmarks', () => {
  const {p} = wire();
  p.toggleMark(); assert.deepEqual([...p.marked], [11]);
  p.toggleMark(); assert.deepEqual([...p.marked], []);
});

test('bulk_archive_sends_one_request', () => {
  const {p, requests} = wire();
  p.marked = [10, 12];
  p.moveCurrent('all');
  assert.equal(requests.length, 1);
  assert.equal(requests[0].cmd, 'move');
  assert.deepEqual([...requests[0].args.uids], [10, 12]);
  assert.equal(requests[0].args.to, 'all');
  requests[0].cb(true, {undo: 5});
  assert.deepEqual(p.messages.list.map(r => r.uid), [11]);
  assert.deepEqual([...p.marked], []);
  assert.match(p.status, /2/);
  assert.equal(p.undoId, 5);
});

test('bulk_seen_marks_all_read_when_any_unread', () => {
  const {p, requests} = wire();
  p.messages.list[1].seen = false;
  p.marked = [10, 11];
  p.toggleSeen();
  assert.equal(requests.length, 1);
  const a = requests[0].args;
  assert.equal(requests[0].cmd, 'flag'); assert.equal(a.flag, 'seen'); assert.equal(a.on, true);
  assert.deepEqual([...a.uids], [10, 11]);
  requests[0].cb(true, {});
  assert.equal(p.messages.list[1].seen, true);
  assert.equal(p.folders[0].unread, 4);
});

test('bulk_star_unstars_only_when_all_starred', () => {
  const {p, requests} = wire();
  p.messages.list[0].flagged = true; p.messages.list[1].flagged = true;
  p.marked = [10, 11];
  p.toggleStar(); assert.equal(requests.pop().args.on, false);
  p.messages.list[1].flagged = false;
  p.toggleStar(); assert.equal(requests.pop().args.on, true);
});

test('marks_are_cleared_on_list_change', () => {
  const changes = {
    folder: p => p.selectFolder('Sent'),
    search: p => p.search('x'),
    account: p => { p.changeAccount('select', {account:'B'}, true); p.backend.request.last().cb(true, {configured:true, accounts:p.accounts, email:'b@example.test', account:'B', session:'two'}); },
    reload: (p, requests) => { p.loadList(false); requests.pop().cb(true, {messages:[12,9].map(uid=>({uid,from:[],subject:'s',timestamp:100-uid,seen:true,flagged:false,attachment:false})), total:2, uidvalidity:1}); },
  };
  for (const [name, change] of Object.entries(changes)) {
    const {p, requests} = wire([10, 11, 12], {listLoader:{item:{searchField:{text:''}}}});
    p.backend.request.last = () => requests[requests.length - 1];
    p.marked = [10];
    change(p, requests);
    assert.deepEqual([...p.marked], [], name);
  }
});

test('marked_rows_that_survive_a_reload_stay_marked', () => {
  const {p, requests} = wire();
  p.marked = [11];
  p.loadList(false);
  requests.pop().cb(true, {messages:[10, 11].map(uid => ({uid, from:[], subject:'s', timestamp:100 - uid, seen:true, flagged:false, attachment:false})), total:2, uidvalidity:1});
  assert.deepEqual([...p.marked], [11]);
});

test('escape_clears_marks_before_search', () => {
  const {p, requests} = wire([10, 11, 12], {listLoader:{item:{searchField:{text:'q'}}}});
  p.query = 'q'; p.marked = [10];
  const esc = {key: 1, modifiers: 0};
  assert.equal(p.handleKey(esc), true);
  assert.deepEqual([...p.marked], []); assert.equal(p.query, 'q');
  assert.equal(p.handleKey(esc), true);
  assert.equal(p.query, '');
});

test('ctrl_a_marks_every_loaded_row_only_in_the_mail_phase', () => {
  const {p} = wire();
  assert.equal(p.handleKey({key: 2, modifiers: 4}), true);
  assert.deepEqual([...p.marked], [10, 11, 12]);
  const {p: q} = wire([10, 11], {draft:{owner:'A'}});
  assert.equal(q.handleKey({key: 2, modifiers: 4}), false);
  assert.deepEqual([...q.marked], []);
});

function opened(p) {
  const picked = [];
  const real = p.select;
  p.select = i => { picked.push(i); return real(i); };
  return picked;
}

test('bulk_move_reselects_the_row_that_takes_the_removed_one_place', () => {
  const {p, requests} = wire([10, 11, 12, 13, 14, 15], {cursor:2, selectedUid:12});
  p.marked = [10, 11, 12];
  p.moveCurrent('all');
  requests[0].cb(true, {undo: 1});
  assert.equal(p.selectedUid, 13);
  assert.equal(p.cursor, 0);
});

test('bulk_move_keeps_the_selection_when_it_was_not_moved', () => {
  const {p, requests} = wire([10, 11, 12, 13], {cursor:3, selectedUid:13});
  p.marked = [10, 11];
  p.moveCurrent('all');
  requests[0].cb(true, {undo: 1});
  assert.equal(p.selectedUid, 13);
  assert.equal(p.cursor, 1);
});

test('bulk_move_reply_after_a_folder_change_opens_nothing', () => {
  const {p, requests} = wire([10, 11, 12]);
  p.marked = [10, 11];
  p.moveCurrent('all');
  p.selectFolder('Sent');
  p.messages.list.push(row(50), row(51));
  const picked = opened(p);
  requests[0].cb(true, {undo: 1});
  assert.equal(picked.length, 0);
  assert.equal(p.selectedUid, -1);
  assert.deepEqual(p.messages.list.map(r => r.uid), [50, 51]);
});

test('marks_are_cleared_when_the_mailbox_generation_changes', () => {
  const {p, requests} = wire();
  p.marked = [11];
  p.loadList(false);
  requests.pop().cb(true, {messages:[10, 11].map(uid => ({uid, from:[], subject:'s', timestamp:100 - uid, seen:true, flagged:false, attachment:false})), total:2, uidvalidity:2});
  assert.deepEqual([...p.marked], []);
});

test('bulk_move_on_a_saved_list_sends_nothing', () => {
  const {p, requests} = wire([10, 11, 12], {listLive:false, view:{uid:11}, viewFolder:'INBOX', flash(){}});
  p.marked = [10, 12];
  p.moveCurrent('all');
  assert.deepEqual(requests.filter(r => r.cmd === 'move'), []);
  assert.deepEqual([...p.marked], [10, 12]);
});
