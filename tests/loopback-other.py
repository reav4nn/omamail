"""Signing in to mail services other than Gmail, and what is different there:
folders known by name, an Archive folder, copies in Sent, no IDLE. Run against
a non-demo debug binary:

    python3 tests/loopback-other.py backend/target/debug/omamail [scenario...]

Like loopback-gmail.py, only temporary servers on 127.0.0.1 are used.
"""
import base64
import copy
import importlib.util
import json
from pathlib import Path
import re
import signal
import os
import socket
import socketserver
import ssl
import struct
import sys
import threading
import time

spec = importlib.util.spec_from_file_location('loopback_gmail', Path(__file__).with_name('loopback-gmail.py'))
gmail = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gmail)
from loopback_tls import make_certs, server_context

ME, DRAFT, mail, parsed, unquote = gmail.ME, gmail.DRAFT, gmail.mail, gmail.parsed, gmail.unquote
INBOX, SENT, DRAFTS, TRASH, SPAM = 'INBOX', 'Sent Messages', 'Drafts', 'Deleted Messages', 'Junk'
USER, SECRET = 'lee', 'two words'


class Store(gmail.Store):
    """Plain folders: a message is in one of them, and nothing is marked."""

    def __init__(self):
        super().__init__()
        self.folders = {path: {} for path in [INBOX, SENT, DRAFTS, TRASH, SPAM, 'Projects']}
        self.next = {path: 100 * (i + 1) for i, path in enumerate(self.folders)}
        self.validity = {path: 7 + i for i, path in enumerate(self.folders)}
        self.logins, self.inside = [], False
        self.can = 'MOVE UIDPLUS'
        self.full = False           # the server mentions things nobody asked about
        self.login_answer = None
        self.expunge_answer = None
        self.cut_after = None       # a command after which the line is cut, once

    def deliver(self, path, raw, thread=None, seen=True):
        with self.lock:
            self.count += 1
            message = gmail.Message(raw, self.count, self.count, 1_790_000_000 + self.count * 60)
            if seen:
                message.flags.add('\\Seen')
            return self.add(path, message)

    def relabel(self, source, uid, dest, keep):
        message = self.folders[source].get(uid)
        if message is not None:
            if not keep:
                del self.folders[source][uid]
            self.add(dest, message)


class Imap(gmail.Imap):
    def command(self, store, word, rest):
        if word == 'CAPABILITY':
            self.send(f'* CAPABILITY IMAP4rev1 {store.can}'.rstrip() + '\r\n')
        elif word == 'LOGIN':
            user, password = re.fullmatch(r'LOGIN ("(?:[^"\\]|\\.)*") ("(?:[^"\\]|\\.)*")', rest).groups()
            store.logins.append((unquote(user), unquote(password)))
            if store.login_answer:
                return store.login_answer
            if store.logins[-1] != (USER, SECRET):
                return 'NO [AUTHENTICATIONFAILED] Turn on IMAP access first'
        elif word == 'CREATE':
            path = unquote(rest.split(' ', 1)[1])
            if store.inside and not path.startswith('INBOX.'):
                return 'NO only inside INBOX'
            if path in store.folders:
                return 'NO [ALREADYEXISTS] it is there'
            store.folders[path], store.next[path], store.validity[path] = {}, 1, 99
            if store.cut_after == word:
                store.cut_after = None
                return None
        elif word == 'LIST' and store.inside:
            for path in store.folders:
                self.send(f'* LIST () "." "{path}"\r\n')
        elif word == 'EXPUNGE' and store.expunge_answer:
            return store.expunge_answer
        elif word == 'EXPUNGE':
            self.expunge(store, set(store.folders[self.path]))
        else:
            if store.full and word in ('SELECT', 'STATUS', 'LIST'):
                self.send('* NO [ALERT] Mailbox is at 95% of quota\r\n')
            return super().command(store, word, rest)
        return 'OK done'

    def expunge(self, store, uids):
        held = store.folders[self.path]
        for uid in [u for u in sorted(uids) if u in held and '\\Deleted' in held[u].flags]:
            self.send(f'* {sorted(held).index(uid) + 1} EXPUNGE\r\n')
            del held[uid]

    def uid_command(self, store, verb, args):
        answer = self.answer(store, verb, args)
        if store.cut_after == verb:
            store.cut_after = None
            return None
        return answer

    def answer(self, store, verb, args):
        if store.full and verb in ('SEARCH', 'FETCH'):
            self.send('* OK Searched 34% of the mailbox, ETA 0:15\r\n')
        if verb == 'EXPUNGE':
            self.expunge(store, {int(u) for u in args.split(',')})
            return 'OK done'
        if verb == 'COPY':
            # Its own flags in every folder.
            uids, dest = args.split(' ', 1)
            for uid in gmail.expand(uids, store.folders[self.path]):
                store.add(unquote(dest), copy.copy(store.folders[self.path][uid]))
                store.folders[unquote(dest)][store.next[unquote(dest)] - 1].flags = set(store.folders[self.path][uid].flags)
            return 'OK done'
        if verb == 'SEARCH' and args == 'DELETED':
            self.send('* SEARCH' + ''.join(f' {u}' for u, m in sorted(store.folders[self.path].items()) if '\\Deleted' in m.flags) + '\r\n')
            return 'OK done'
        if verb != 'SEARCH' or re.match(r'(UID|HEADER Message-ID|UNSEEN$)', args):
            return super().uid_command(store, verb, args)
        assert not args.startswith('CHARSET'), 'not needed for ASCII'
        hits = set(store.folders[self.path])
        for no, key, value in re.findall(r'(NOT )?(TEXT|FROM|SUBJECT|FLAGGED)(?: "([^"]*)")?', args):
            def fits(m):
                text = m.raw.decode() if key == 'TEXT' else m.header(key.title())
                return '\\Flagged' in m.flags if key == 'FLAGGED' else value.lower() in text.lower()
            hits = {u for u in hits if fits(store.folders[self.path][u]) != bool(no)}
        self.send('* SEARCH' + ''.join(f' {u}' for u in sorted(hits)) + '\r\n')
        return 'OK done'


class Smtp(gmail.Smtp):
    """Starts in plain text; nothing but EHLO is answered before STARTTLS."""
    how, refusal = 'PLAIN', '535 5.7.8 no'

    def knows(self, answer):
        return base64.b64decode(answer).decode().split('\0')[1:] == [USER, SECRET]

    def handle(self):
        try:
            self.wfile.write(b'220 ready\r\n')
            assert self.rfile.readline().startswith(b'EHLO')
            self.wfile.write(b'250-hello\r\n250 STARTTLS\r\n')
            if self.rfile.readline().strip() != b'STARTTLS':
                self.server.store.log.append((None, 'PLAIN'))
                return
            self.wfile.write(b'220 go\r\n')
            self.request = self.server.tls.wrap_socket(self.request, server_side=True)
            self.setup()
            self.talk()
        except (OSError, AssertionError):
            pass

    def talk(self):
        def reply(line):
            self.wfile.write((line + '\r\n').encode())
        store, rcpt = self.server.store, []
        for line in self.rfile:
            verb = line.decode().strip().split(' ', 1)[0].upper()
            if verb == 'EHLO':
                reply('250-hello'); reply('250 AUTH ' + self.how)
            elif verb == 'AUTH':
                how, answer = line.decode().split()[1:]
                reply('235 ok' if how == self.how and self.knows(answer) and not self.server.refuse else self.refusal)
            elif verb == 'RCPT':
                rcpt.append(re.search('<(.*)>', line.decode()).group(1)); reply('250 ok')
            elif verb == 'DATA':
                time.sleep(self.server.delay)
                reply('354 go')
                raw = b''
                while (part := self.rfile.readline()) != b'.\r\n':
                    raw += part[1:] if part.startswith(b'..') else part
                with store.lock:
                    store.sent.append((sorted(rcpt), raw))
                if self.server.keeps_copy is not None:
                    threading.Timer(self.server.keeps_copy, store.deliver, (SENT, raw)).start()
                reply('250 ok')
            elif verb == 'QUIT':
                return reply('221 bye')
            else:
                reply('250 ok')


class Direct(Smtp):
    """TLS from the start, on a port that does not tell."""

    def handle(self):
        try:
            self.wfile.write(b'220 ready\r\n')
            self.talk()
        except OSError:
            pass


class Desk(gmail.Desk):
    """Nobody is signed in yet, and the servers are of another service."""
    kinds = Imap, Smtp

    def __init__(self, root, binary, certs):
        super().__init__(root, binary, certs)
        for server in self.servers:
            server.shutdown()
        self.store = Store()
        self.certs = certs
        self.newest = None
        (root / 'config/omamail/config.json').unlink()
        self.script('secret-tool', f'''f="$HOME/secret-$6"
case "$1" in
  lookup) f="$HOME/secret-$5"; [ -f "$f" ] || exit 1; IFS= read -r p < "$f"; printf %s "$p";;
  store) IFS= read -r p; printf "%s\\n" "$p" > "$f";;
  clear) echo "$5" >> "$HOME/forgotten";;
esac''')
        self.env['OMAMAIL_TEST_POLL_MS'] = '200'
        self.serve()

    def serve(self, newest=None):
        """newest: the newest TLS version the servers know."""
        tls = server_context(self.certs)
        if newest:
            tls.maximum_version = newest
        self.servers = []
        for handler in self.kinds:
            server = gmail.TlsServer(('127.0.0.1', 0), handler)
            server.store, server.tls, server.keeps_copy = self.store, tls, None
            if issubclass(handler, gmail.Imap):
                server.socket = tls.wrap_socket(server.socket, server_side=True)
            threading.Thread(target=server.serve_forever, kwargs=dict(poll_interval=0.05), daemon=True).start()
            self.servers.append(server)
        self.imap, self.smtp = self.servers

    def server(self, **changes):
        return dict(imap_host='127.0.0.1', imap_port=self.imap.server_address[1], smtp_host='127.0.0.1',
                    smtp_port=self.smtp.server_address[1], smtp_starttls=True, user=USER) | changes

    def signed_in(self, command='serve'):
        w = self.window(command)
        status = w.ok('login', email=ME, password=SECRET, server=self.server())
        w.session = status['session']
        self.account = status['account']
        return w

    def saved(self):
        path = self.root / 'config/omamail/config.json'
        return json.loads(path.read_text())['accounts'] if path.exists() else []


# ---- scenarios ---------------------------------------------------------------
def signs_in_with_the_servers_given(desk):
    w = desk.window()
    assert w.status['configured'] is False and w.status['accounts'] == []
    status = w.ok('login', email=ME, password=SECRET, server=desk.server())
    shown, = status['accounts']
    assert status['configured'] and shown['email'] == ME
    assert shown['server'] == {k: v for k, v in desk.server().items() if k != 'smtp_starttls'}
    saved, = desk.saved()
    assert saved['smtp_starttls'] is True and saved['user'] == USER and 'tls12' not in saved
    assert SECRET not in json.dumps(saved)
    w.close()
    assert desk.window().status['configured'], 'and it is there the next time'


def a_refused_sign_in_says_why_and_saves_nothing(desk):
    w = desk.window()
    def login(password=SECRET, **changes):
        return w.error('login', email=ME, password=password, server=desk.server(**changes))
    said = login('wrong')
    assert said == '127.0.0.1 rejected the login: Turn on IMAP access first', said
    desk.smtp.refuse = True
    assert login() == '127.0.0.1 rejected the password'
    desk.smtp.refuse = False
    # Neither a port without TLS nor a missing host is a riddle.
    assert 'does not use TLS on port' in login(imap_port=desk.smtp.server_address[1])
    assert login(imap_host='').startswith('Enter the IMAP server')
    assert login(smtp_host='a b').startswith('Enter the SMTP server')
    assert login(imap_port=0).startswith('Enter the IMAP server')
    assert login('two\nlines') == 'Enter the password'
    assert desk.saved() == [] and not list(desk.root.glob('secret-*[!l]'))
    assert not [rest for _, rest in desk.store.log if rest == 'PLAIN']


def signing_in_again_can_change_the_servers(desk):
    w = desk.signed_in()
    before, = desk.saved()
    desk.serve()
    status = w.ok('login', email=ME.upper(), password=SECRET, server=desk.server())
    after, = desk.saved()
    assert after['id'] == before['id'] and after['email'] == ME
    assert after['imap_port'] == desk.imap.server_address[1] != before['imap_port']
    w.session = status['session']
    assert w.ok('list', folder=INBOX)['messages'] == []


def servers_without_tls_1_3_are_known_at_sign_in(desk):
    desk.serve(ssl.TLSVersion.TLSv1_2)
    w = desk.signed_in()
    saved, = desk.saved()
    assert saved['tls12'] is True
    desk.store.deliver(INBOX, mail('Old'))
    assert [m['subject'] for m in w.ok('list', folder=INBOX)['messages']] == ['Old']
    w.ok('send', **DRAFT)
    assert len(desk.store.sent) == 1


def an_account_with_tls_1_3_never_goes_back(desk):
    desk.signed_in().close()
    saved = desk.saved()
    desk.serve(ssl.TLSVersion.TLSv1_2)
    config = desk.root / 'config/omamail/config.json'
    value = json.loads(config.read_text())
    value['accounts'][0].update(imap_port=desk.imap.server_address[1])
    config.write_text(json.dumps(value))
    before = len(desk.store.logins)
    w = desk.window()
    assert 'Network error' in w.error('list', folder=INBOX)
    assert len(desk.store.logins) == before and 'tls12' not in saved[0]


def folders_are_known_by_name(desk):
    w = desk.signed_in()
    roles = {f['path']: f['role'] for f in w.ok('folders')}
    assert roles == {INBOX: 'inbox', SENT: 'sent', DRAFTS: 'drafts', TRASH: 'trash', SPAM: 'junk', 'Projects': None}


def list_status_keeps_folders_known_by_name(desk):
    desk.store.can += ' LIST-STATUS SPECIAL-USE'
    desk.store.deliver(SPAM, mail('New'), seen=False)
    w = desk.signed_in()
    folders = {f['path']: f for f in w.ok('folders')}
    assert folders[SPAM]['role'] == 'junk' and folders[SPAM]['unread'] == 1
    assert folders[TRASH]['role'] == 'trash' and folders[SENT]['role'] == 'sent'
    assert desk.store.lists == ['LIST "" "*" RETURN (SPECIAL-USE STATUS (UNSEEN))']
    assert not [cmd for _, cmd in desk.store.log if cmd.startswith('STATUS ')]


def a_virtual_folder_marked_only_in_plain_list_keeps_its_mail(desk):
    store = desk.store
    store.can += ' LIST-STATUS'
    store.folders[gmail.ALL], store.next[gmail.ALL], store.validity[gmail.ALL] = {}, 1, 99
    uid = store.deliver(gmail.ALL, mail('One'))
    w = desk.signed_in()
    folders = {f['path']: f for f in w.ok('folders')}
    assert folders[gmail.ALL]['role'] == 'all'
    assert store.lists == ['LIST "" "*" RETURN (STATUS (UNSEEN))', 'LIST "" "*"']
    assert not [cmd for _, cmd in store.log if cmd.startswith('STATUS ')]
    assert w.ok('move', folder=gmail.ALL, uids=[uid], path='Projects')['copied']
    assert uid in desk.folder(gmail.ALL) and len(desk.folder('Projects')) == 1


def archiving_makes_the_folder_and_undo_takes_mail_back(desk):
    one, two = desk.store.deliver(INBOX, mail('One')), desk.store.deliver(INBOX, mail('Two'))
    w = desk.signed_in()
    done = w.ok('move', folder=INBOX, uids=[one], to='all')
    assert done['made'] is True and len(desk.folder('Archive')) == 1 and list(desk.folder(INBOX)) == [two]
    assert {f['path']: f['role'] for f in w.ok('folders')}['Archive'] == 'archive'
    back = w.ok('undo', undo=done['undo'])
    assert back['copied'] is False and not desk.folder('Archive') and len(desk.folder(INBOX)) == 2
    assert w.ok('move', folder=INBOX, uids=[two], to='all')['made'] is False
    # Out of the archive again, to the inbox.
    uid, = desk.folder('Archive')
    w.ok('move', folder='Archive', uids=[uid], path=INBOX)
    assert not desk.folder('Archive') and len(desk.folder(INBOX)) == 2


def folders_can_be_inside_the_inbox(desk):
    desk.store.inside = True
    uid = desk.store.deliver(INBOX, mail('One'))
    w = desk.signed_in()
    w.ok('move', folder=INBOX, uids=[uid], to='all')
    archive = next(f for f in w.ok('folders') if f['role'] == 'archive')
    assert archive['path'] == 'INBOX.Archive' and len(desk.folder('INBOX.Archive')) == 1


def mail_is_moved_out_of_sent_not_copied(desk):
    uid = desk.store.deliver(SENT, mail('Mine', who=ME))
    w = desk.signed_in()
    assert w.ok('move', folder=SENT, uids=[uid], path='Projects')['copied'] is False
    assert not desk.folder(SENT) and len(desk.folder('Projects')) == 1


def a_sent_mail_gets_its_copy(desk):
    w = desk.signed_in()
    w.ok('send', **DRAFT)
    # The window may be closed at once.
    w.close()
    kept, = desk.folder(SENT).values()
    (rcpt, raw), = desk.store.sent
    assert rcpt == ['ann@example.test', 'carl@example.test', 'hidden@example.test'] and b'hidden@' not in raw
    assert parsed(kept.raw)['Bcc'] == 'hidden@example.test' and parsed(kept.raw)['Subject'] == 'Pläne'
    assert '\\Seen' in kept.flags and parsed(kept.raw)['Message-ID'] == parsed(raw)['Message-ID']


def a_server_that_keeps_the_copy_itself_gets_no_second_one(desk):
    desk.smtp.keeps_copy = 1.5
    w = desk.signed_in()
    w.ok('send', **DRAFT)
    w.close()
    time.sleep(0.5)
    assert len(desk.folder(SENT)) == 1


def a_copy_that_is_refused_is_told(desk):
    desk.store.append_answer = 'no'
    w = desk.signed_in()
    w.ok('send', **DRAFT)
    assert w.event('unfiled')['error'] and not desk.folder(SENT)


def drafts_and_deleting_work_the_same(desk):
    uid = desk.store.deliver(INBOX, mail('One'))
    w = desk.signed_in()
    first = w.ok('save_draft', **DRAFT)
    second = w.ok('save_draft', **dict(DRAFT, subject='Second'), replaces=first)
    assert list(desk.folder(DRAFTS)) == [second['uid']] and len(desk.folder(TRASH)) == 1
    undo = w.ok('move', folder=INBOX, uids=[uid], to='trash')['undo']
    assert not desk.folder(INBOX)
    w.ok('undo', undo=undo)
    assert len(desk.folder(INBOX)) == 1
    assert w.ok('thread', folder=INBOX, uid=next(iter(desk.folder(INBOX))))['messages'] == []


def search_knows_the_usual_operators(desk):
    for subject, who in [('Budget for May', 'Ann <ann@example.test>'), ('Budget', 'Bob <bob@example.test>'), ('Lunch', 'Ann <ann@example.test>')]:
        desk.store.deliver(INBOX, mail(subject, who=who, ident=subject.replace(' ', '')))
    w = desk.signed_in()
    def found(query):
        return sorted(m['subject'] for m in w.ok('search', folder=INBOX, query=query)['messages'])
    assert found('from:ann subject:budget') == ['Budget for May']
    assert found('budget') == ['Budget', 'Budget for May']
    assert found('from:ann -lunch') == ['Budget for May']


def new_mail_is_found_without_idle(desk):
    w = desk.signed_in()
    w.ok('list', folder=INBOX)
    time.sleep(1)
    desk.store.deliver(INBOX, mail('New'), seen=False)
    assert w.event('changed')['folder'] == INBOX
    assert not [rest for _, rest in desk.store.log if rest == 'IDLE']
    # It keeps the connection it has.
    assert len(desk.store.logins) < 6, desk.store.logins


def warnings_nobody_asked_for_do_no_harm(desk):
    desk.store.full = True
    uid = desk.store.deliver(INBOX, mail('Budget'), seen=False)
    w = desk.signed_in()
    assert [m['uid'] for m in w.ok('list', folder=INBOX)['messages']] == [uid]
    assert w.ok('search', folder=INBOX, query='budget')['total'] == 1
    assert {f['path']: f['unread'] for f in w.ok('folders')}[INBOX] == 1
    w.ok('move', folder=INBOX, uids=[uid], to='trash')
    desk.store.deliver(INBOX, mail('New'), seen=False)
    assert w.event('changed')['folder'] == INBOX


def without_move_only_the_message_meant_is_removed(desk):
    desk.store.can = ''
    one, other = desk.store.deliver(INBOX, mail('One')), desk.store.deliver(INBOX, mail('Marked by another program'))
    desk.folder(INBOX)[other].flags.add('\\Deleted')
    w = desk.signed_in()
    desk.store.cut_after = 'COPY'
    w.ok('move', folder=INBOX, uids=[one], to='trash')
    assert list(desk.folder(INBOX)) == [other], 'the other one is still there'
    assert '\\Deleted' in desk.folder(INBOX)[other].flags, 'and marked as it was'
    # The answer to the first COPY was lost; the one to the second was not.
    assert len(desk.folder(TRASH)) == 2
    two = desk.store.deliver(INBOX, mail('Two'))
    desk.store.cut_after = 'STORE'
    w.ok('move', folder=INBOX, uids=[two], to='trash')
    assert len(desk.folder(TRASH)) == 3 and list(desk.folder(INBOX)) == [other]
    assert '\\Deleted' in desk.folder(INBOX)[other].flags


def a_server_that_is_busy_does_not_ask_for_the_password(desk):
    desk.signed_in().close()
    for answer in ['NO [LIMIT] Maximum number of connections from user+IP exceeded', 'NO [SERVERBUG] Internal error occurred',
                   'NO [INUSE] Mailbox is locked', 'NO [UNAVAILABLE] Later']:
        desk.store.login_answer = answer
        w = desk.window()
        assert w.ask('list', folder=INBOX)['code'] != 'auth', answer
        w.close()
    desk.store.login_answer = 'NO [AUTHENTICATIONFAILED] Wrong password'
    assert desk.window().ask('list', folder=INBOX)['code'] == 'auth'


def drafts_are_replaced_without_a_trash_folder(desk):
    del desk.store.folders[TRASH]
    w = desk.signed_in()
    first = w.ok('save_draft', **DRAFT)
    second = w.ok('save_draft', **dict(DRAFT, subject='Second'), replaces=first)
    assert list(desk.folder(DRAFTS)) == [second['uid']] and len(desk.folder('Trash')) == 1


def the_smtp_port_need_not_say_how_it_does_tls(desk):
    w = desk.window()
    plain = {k: v for k, v in desk.server().items() if k != 'smtp_starttls'}
    w.session = w.ok('login', email=ME, password=SECRET, server=plain)['session']
    assert desk.saved()[0]['smtp_starttls'] is True
    direct = gmail.TlsServer(('127.0.0.1', 0), Direct)
    direct.store, direct.keeps_copy = desk.store, None
    direct.socket = desk.smtp.tls.wrap_socket(direct.socket, server_side=True)
    threading.Thread(target=direct.serve_forever, kwargs=dict(poll_interval=0.05), daemon=True).start()
    desk.servers.append(direct)
    plain['smtp_port'] = direct.server_address[1]
    w.session = w.ok('login', email=ME, password=SECRET, server=plain)['session']
    assert 'smtp_starttls' not in desk.saved()[0]
    direct.refuse = True
    assert w.error('login', email=ME, password=SECRET, server=plain) == '127.0.0.1 rejected the password'
    # What is wrong is said at once, not what the other way would have met.
    (desk.root / 'other').mkdir()
    make_certs(desk.root / 'other')
    untrusted = gmail.TlsServer(('127.0.0.1', 0), Direct)
    untrusted.store, untrusted.keeps_copy = desk.store, None
    untrusted.socket = server_context(desk.root / 'other').wrap_socket(untrusted.socket, server_side=True)
    threading.Thread(target=untrusted.serve_forever, kwargs=dict(poll_interval=0.05), daemon=True).start()
    desk.servers.append(untrusted)
    plain['smtp_port'], begun = untrusted.server_address[1], time.time()
    assert 'certificate' in w.error('login', email=ME, password=SECRET, server=plain) and time.time() - begun < 5


def a_forged_alert_does_not_allow_older_tls(desk):
    def between(real, starttls):
        """Passes everything on, but the first try at TLS gets an alert."""
        hits = []
        class Between(socketserver.BaseRequestHandler):
            def handle(self):
                hits.append(1)
                with socket.create_connection(('127.0.0.1', real)) as on:
                    if len(hits) == 1:
                        for _ in range(2 if starttls else 0):
                            self.request.sendall(on.recv(4096)); on.sendall(self.request.recv(4096))
                        if starttls:
                            self.request.sendall(on.recv(4096))
                        self.request.recv(4096)
                        return self.request.sendall(b'\x15\x03\x03\x00\x02\x02\x46')
                    def pump(a, b):
                        try:
                            while data := a.recv(65536):
                                b.sendall(data)
                            b.shutdown(socket.SHUT_WR)
                        except OSError:
                            pass
                    back = threading.Thread(target=pump, args=(on, self.request), daemon=True)
                    back.start(); pump(self.request, on); back.join()
        server = socketserver.ThreadingTCPServer(('127.0.0.1', 0), Between)
        server.daemon_threads = True
        threading.Thread(target=server.serve_forever, kwargs=dict(poll_interval=0.05), daemon=True).start()
        desk.servers.append(server)
        return server.server_address[1], hits
    w = desk.window()
    for key, real, starttls in [('imap_port', desk.imap, False), ('smtp_port', desk.smtp, True)]:
        port, hits = between(real.server_address[1], starttls)
        w.session = w.ok('login', email=ME, password=SECRET, server=desk.server(**{key: port}))['session']
        assert len(hits) >= 2 and 'tls12' not in desk.saved()[0], key


def a_busy_server_does_not_hide_that_it_needs_older_tls(desk):
    seen = []
    class Busy(Smtp):
        def handle(self):
            seen.append(self)
            if len(seen) == 3:
                self.wfile.write(b'421 4.7.0 Too many connections\r\n')
            else:
                super().handle()
    desk.smtp.tls, desk.smtp.RequestHandlerClass = server_context(desk.certs), Busy
    desk.smtp.tls.maximum_version = ssl.TLSVersion.TLSv1_2
    w = desk.window()
    said = w.error('login', email=ME, password=SECRET, server=desk.server())
    assert 'Too many connections' in said and not desk.saved(), said
    w.session = w.ok('login', email=ME, password=SECRET, server=desk.server())['session']
    assert desk.saved()[0]['tls12'] is True
    w.ok('send', **DRAFT)
    assert len(desk.store.sent) == 1


def a_refused_copy_is_notified_when_the_window_is_gone(desk):
    path, heard = desk.root / 'bus', []
    class Bus(socketserver.StreamRequestHandler):
        rbufsize = 0  # BEGIN and the first call may come together
        def handle(self):
            assert self.rfile.read(1) == b'\0'
            while (line := self.rfile.readline()).startswith(b'AUTH') or line.startswith(b'NEGOTIATE'):
                self.wfile.write(b'OK 0123456789abcdef0123456789abcdef\r\n')
            for serial in (1, 2):
                heard.append(self.request.recv(65536))
                self.wfile.write(b'l\2\0\1' + struct.pack('<IIIBBBBI', 0, serial, 8, 5, 1, ord('u'), 0, serial))
    bus = socketserver.ThreadingUnixStreamServer(str(path), Bus)
    bus.daemon_threads = True
    threading.Thread(target=bus.serve_forever, kwargs=dict(poll_interval=0.05), daemon=True).start()
    desk.servers.append(bus)
    desk.env['DBUS_SESSION_BUS_ADDRESS'] = f'unix:path={path}'
    desk.store.append_answer = 'no'
    w = desk.signed_in()
    desk.smtp.delay = 0.5
    w.tell('send', **DRAFT)
    time.sleep(0.2)
    w.close()
    assert len(desk.store.sent) == 1 and len(heard) == 2, heard
    assert b'Sent, but not kept in Sent' in heard[1] and ME.encode() in heard[1] and b'Pl' not in heard[1]


def a_move_that_is_refused_midway_leaves_the_marks_as_they_were(desk):
    desk.store.can = ''
    one, other = desk.store.deliver(INBOX, mail('One')), desk.store.deliver(INBOX, mail('Marked by another program'))
    desk.folder(INBOX)[other].flags.add('\\Deleted')
    w = desk.signed_in()
    desk.store.expunge_answer = 'NO not now'
    assert 'not now' in w.error('move', folder=INBOX, uids=[one], to='trash')
    assert '\\Deleted' in desk.folder(INBOX)[other].flags and '\\Deleted' not in desk.folder(INBOX)[one].flags


def a_folder_made_elsewhere_meanwhile_is_found(desk):
    one, two = desk.store.deliver(INBOX, mail('One')), desk.store.deliver(INBOX, mail('Two'))
    w = desk.signed_in()
    w.ok('folders')
    desk.store.folders['Archive'], desk.store.next['Archive'], desk.store.validity['Archive'] = {}, 1, 99
    w.ok('move', folder=INBOX, uids=[one], to='all')
    assert len(desk.folder('Archive')) == 1 and not [p for p in desk.store.folders if p.startswith('INBOX/')]
    # Its answer lost, a CREATE is tried again and refused: it is there.
    del desk.store.folders[TRASH]
    w.close()
    w = desk.window()
    desk.store.cut_after = 'CREATE'
    w.ok('move', folder=INBOX, uids=[two], to='trash')
    assert len(desk.folder('Trash')) == 1 and not [p for p in desk.store.folders if p.startswith('INBOX/')]


SCENARIOS = [f for f in list(globals().values()) if callable(f) and getattr(f, '__code__', None) and f.__code__.co_varnames[:1] == ('desk',)
             and f.__code__.co_argcount == 1 and f.__module__ == __name__]

if __name__ == '__main__':
    sys.exit(gmail.main(str(Path(sys.argv[1]).resolve()), sys.argv[2:], SCENARIOS, Desk))
