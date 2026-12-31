"""Drafts, labels, spam, conversations and sending against a local mailbox that
keeps state the way Gmail does. Run against a non-demo binary:

    python3 tests/loopback-gmail.py backend/target/debug/omamail [scenario...]

Only temporary TLS servers on 127.0.0.1 are used; no real account, keyring,
desktop service or Internet access. Scenarios run side by side, each with its
own servers and home folder.
"""
from concurrent.futures import ThreadPoolExecutor
import base64
import email
import email.policy
import json
import os
from pathlib import Path
import re
import signal
import socket
import socketserver
import ssl
import struct
import subprocess
import sys
import tempfile
import threading
import time
import traceback

from loopback_tls import make_certs, server_context

ME, ACCOUNT, OTHER = 'me@example.test', 'a' * 32, 'b' * 32
INBOX, STARRED, SENT, DRAFTS, ALL, SPAM, TRASH = (
    'INBOX', '[Gmail]/Starred', '[Gmail]/Sent Mail', '[Gmail]/Drafts', '[Gmail]/All Mail', '[Gmail]/Spam', '[Gmail]/Trash')
ATTRS = {STARRED: '\\Flagged', SENT: '\\Sent', DRAFTS: '\\Drafts', ALL: '\\All', SPAM: '\\Junk', TRASH: '\\Trash'}


class Message:
    def __init__(self, raw, number, thread, date):
        self.raw, self.number, self.thread, self.date = raw, number, thread, date
        self.flags = set()

    def header(self, name):
        value = email.message_from_bytes(self.raw).get(name)
        return re.sub(r'\r?\n[ \t]', ' ', str(value)) if value is not None else ''


class Store:
    """Folders are labels on shared messages, as in Gmail."""

    def __init__(self):
        self.lock = threading.RLock()
        self.folders = {path: {} for path in [INBOX, STARRED, SENT, DRAFTS, ALL, SPAM, TRASH, 'Projects', 'Receipts']}
        # Every folder has its own numbering, so a UID used in the wrong one shows.
        self.next = {path: 100 * (i + 1) for i, path in enumerate(self.folders)}
        self.validity = {path: 7 + i for i, path in enumerate(self.folders)}
        self.count = 0
        self.log = []
        self.sent = []
        self.append_answer = None   # 'no': refuse; 'drop': store it, then cut the line
        self.lost = []
        self.fetch_delay = 0
        self.list_status = None
        self.lists = []

    def add(self, path, message):
        with self.lock:
            uid = self.next[path]
            self.next[path] += 1
            self.folders[path][uid] = message
            return uid

    def uid(self, path, message):
        return next((u for u, m in self.folders[path].items() if m is message), None)

    def deliver(self, path, raw, thread=None, seen=True):
        with self.lock:
            self.count += 1
            known = {m.header('Message-ID'): m for m in self.folders[ALL].values()}
            parent = known.get(email.message_from_bytes(raw).get('In-Reply-To', '').strip())
            message = Message(raw, 9_000_000_000_000_000_000 + self.count,
                              thread or (parent.thread if parent else 8_000_000_000_000_000_000 + self.count),
                              1_790_000_000 + self.count * 60)
            if seen:
                message.flags.add('\\Seen')
            uid = self.add(path, message)
            if path not in (ALL, SPAM, TRASH):
                self.add(ALL, message)
            return uid

    def relabel(self, source, uid, dest, keep):
        """COPY (keep) or MOVE one message."""
        message = self.folders[source].get(uid)
        if message is None:
            return
        if not keep:
            if source == ALL and dest != TRASH and dest != SPAM:
                self.lost.append(uid)   # Gmail deletes mail moved out of All Mail
            del self.folders[source][uid]
        if dest in (TRASH, SPAM):
            for path, held in self.folders.items():
                for other in [u for u, m in held.items() if m is message]:
                    del held[other]
        elif self.uid(ALL, message) is None:
            self.add(ALL, message)
        if self.uid(dest, message) is None:
            self.add(dest, message)


def expand(text, uids):
    out, top = set(), max(uids, default=0)
    for part in text.split(','):
        lo, _, hi = part.partition(':')
        lo = top if lo == '*' else int(lo)
        hi = lo if not hi else top if hi == '*' else int(hi)
        out |= {u for u in uids if min(lo, hi) <= u <= max(lo, hi)}
    return sorted(out)


def unquote(text):
    text = text.strip()
    return text[1:-1].replace('\\"', '"').replace('\\\\', '\\') if text.startswith('"') else text


class Imap(socketserver.StreamRequestHandler):
    def send(self, data):
        self.wfile.write(data if isinstance(data, bytes) else data.encode())

    def handle(self):
        try:
            self.serve()
        except (BrokenPipeError, ConnectionResetError, ssl.SSLError, ValueError):
            pass

    def serve(self):
        store, self.path = self.server.store, None
        self.send('* OK ready\r\n')
        for line in self.rfile:
            tag, _, rest = line.decode().rstrip('\r\n').partition(' ')
            word = rest.split(' ', 1)[0].upper()
            if word == 'IDLE':
                self.send('+ idling\r\n')
                if not self.rfile.readline():
                    return
                self.send(f'{tag} OK done\r\n')
                continue
            with store.lock:
                if word not in ('LOGIN', 'CAPABILITY', 'LOGOUT', 'SELECT', 'LIST'):
                    store.log.append((self.path, rest))
                answer = self.command(store, word, rest)
            if answer is None:
                return
            self.send(f'{tag} {answer}\r\n')
            if word == 'LOGOUT':
                return

    def command(self, store, word, rest):
        if word == 'CAPABILITY':
            extra = ' LIST-STATUS' if store.list_status else ''
            if store.list_status != 'unmarked':
                extra += ' SPECIAL-USE'
            self.send(f'* CAPABILITY IMAP4rev1 IDLE MOVE UIDPLUS X-GM-EXT-1 LITERAL+{extra}\r\n')
        elif word == 'LIST':
            store.lists.append(rest)
            counts = 'RETURN' in rest
            if counts and store.list_status == 'refuse':
                return 'BAD no extensions'
            if counts and store.list_status == 'busy':
                store.list_status = 'complete'
                return 'NO [UNAVAILABLE] try again'
            if counts and store.list_status == 'malformed':
                self.send('* LIST broken\r\n')
                return 'OK done'
            for path, held in store.folders.items():
                attr = ATTRS.get(path) if not counts or 'SPECIAL-USE' in rest else None
                self.send(f'* LIST (\\HasNoChildren{" " + attr if attr else ""}) "/" "{path}"\r\n')
                if counts and not (store.list_status == 'partial' and path == 'Projects'):
                    unseen = sum('\\Seen' not in m.flags for m in held.values())
                    self.send(f'* STATUS "{path}" (UNSEEN {unseen})\r\n')
        elif word == 'SELECT':
            path = unquote(rest.split(' ', 1)[1])
            if path not in store.folders:
                return 'NO no such folder'
            self.path = path
            self.send(f'* {len(store.folders[path])} EXISTS\r\n* OK [UIDVALIDITY {store.validity[path]}] ok\r\n'
                      f'* OK [UIDNEXT {store.next[path]}] ok\r\n')
        elif word == 'STATUS':
            path = unquote(re.match(r'STATUS ("(?:[^"\\]|\\.)*"|\S+)', rest).group(1))
            key = rest[rest.rindex('(') + 1:-1]
            value = store.next[path] if key == 'UIDNEXT' else sum('\\Seen' not in m.flags for m in store.folders[path].values())
            self.send(f'* STATUS "{path}" ({key} {value})\r\n')
        elif word == 'APPEND':
            return self.append(store, rest)
        elif word == 'LOGOUT':
            self.send('* BYE\r\n')
        elif word == 'UID':
            verb, _, args = rest.split(' ', 1)[1].partition(' ')
            return self.uid_command(store, verb.upper(), args)
        elif word == 'SEARCH':
            uids = sorted(store.folders[self.path])
            wanted = int(rest.split()[-1])
            self.send(f'* SEARCH{" " + str(uids.index(wanted) + 1) if wanted in uids else ""}\r\n')
        elif word == 'FETCH':
            _, seqs, items = rest.split(' ', 2)
            uids = sorted(store.folders[self.path])
            for seq in expand(seqs, range(1, len(uids) + 1)):
                self.fetch(store, uids[seq - 1], items)
        return 'OK done'

    def append(self, store, rest):
        path = unquote(re.match(r'APPEND ("(?:[^"\\]|\\.)*"|\S+)', rest).group(1))
        size = int(re.search(r'\{(\d+)\}$', rest).group(1))
        if store.append_answer == 'no':
            return 'NO [OVERQUOTA] full'
        self.send('+ go\r\n')
        raw = self.rfile.read(size)
        assert self.rfile.readline() == b'\r\n'
        uid = store.deliver(path, raw)
        flags = re.search(r'\(([^)]*)\)', rest).group(1).split()
        store.folders[path][uid].flags |= set(flags)
        if store.append_answer == 'drop':
            store.append_answer = None
            return None
        return f'OK [APPENDUID {store.validity[path]} {uid}] done'

    def uid_command(self, store, verb, args):
        held = store.folders[self.path]
        if verb == 'SEARCH':
            args = args.removeprefix('CHARSET UTF-8 ')
            if args.startswith('X-GM-THRID '):
                hits = [u for u, m in held.items() if m.thread == int(args.split()[1])]
            elif args.startswith('X-GM-MSGID '):
                hits = [u for u, m in held.items() if m.number == int(args.split()[1])]
            elif args.startswith('HEADER Message-ID '):
                hits = [u for u, m in held.items() if unquote(args[18:]) in m.header('Message-ID')]
            elif args == 'UNSEEN':
                hits = [u for u, m in held.items() if '\\Seen' not in m.flags]
            elif args.startswith('UID '):
                hits = expand(args[4:], held)
            else:
                return f'BAD unexpected search {args}'
            self.send('* SEARCH' + ''.join(f' {u}' for u in sorted(hits)) + '\r\n')
            return 'OK done'
        uids, _, tail = args.partition(' ')
        uids = expand(uids, held)
        if verb == 'FETCH':
            time.sleep(store.fetch_delay)
            for uid in uids:
                self.fetch(store, uid, tail)
        elif verb == 'STORE':
            op, flags = tail.split(' ', 1)
            for uid in uids:
                names = set(flags.strip('()').split())
                held[uid].flags = held[uid].flags | names if op.startswith('+') else held[uid].flags - names
        elif verb in ('MOVE', 'COPY'):
            dest = unquote(tail)
            if dest not in store.folders:
                return 'NO [TRYCREATE] no such folder'
            order = sorted(held)
            for uid in uids:
                store.relabel(self.path, uid, dest, verb == 'COPY')
                if verb == 'MOVE':
                    self.send(f'* {order.index(uid) + 1} EXPUNGE\r\n')
                    order.remove(uid)
        else:
            return f'BAD unexpected {verb}'
        return 'OK done'

    def fetch(self, store, uid, items):
        message = store.folders[self.path][uid]
        seq = sorted(store.folders[self.path]).index(uid) + 1
        out = [f'UID {uid}'.encode()]
        if 'FLAGS' in items:
            out.append(f'FLAGS ({" ".join(sorted(message.flags))})'.encode())
        if 'INTERNALDATE' in items:
            out.append(b'INTERNALDATE "' + time.strftime('%d-%b-%Y %H:%M:%S +0000', time.gmtime(message.date)).encode() + b'"')
        if 'RFC822.SIZE' in items:
            out.append(f'RFC822.SIZE {len(message.raw)}'.encode())
        if 'X-GM-MSGID' in items:
            out.append(f'X-GM-MSGID {message.number}'.encode())
        if 'X-GM-THRID' in items:
            out.append(f'X-GM-THRID {message.thread}'.encode())
        body = re.search(r'BODY(?:\.PEEK)?\[(HEADER\.FIELDS \(([^)]*)\))?\](?:<(\d+)\.(\d+)>)?', items)
        if body:
            data = message.raw
            if body.group(1):
                head = message.raw.split(b'\r\n\r\n', 1)[0].decode() + '\r\n'
                names = {n.lower() for n in body.group(2).split()}
                fields = re.findall(r'(?m)^([^\s:]+):((?:.*\r\n)(?:[ \t].*\r\n)*)', head)
                data = (''.join(f'{n}:{v}' for n, v in fields if n.lower() in names) + '\r\n').encode()
            offset = ''
            if body.group(3) is not None:
                data = data[int(body.group(3)):][:int(body.group(4))]
                offset = f'<{body.group(3)}>'
            out.append(f'BODY[{body.group(1) or ""}]{offset} {{{len(data)}}}\r\n'.encode() + data)
        self.send(b'* %d FETCH (' % seq + b' '.join(out) + b')\r\n')


class Smtp(socketserver.StreamRequestHandler):
    def handle(self):
        def reply(line):
            self.wfile.write((line + '\r\n').encode())
        store, rcpt = self.server.store, []
        try:
            reply('220 ready')
            for line in self.rfile:
                text = line.decode().strip()
                verb = text.split(' ', 1)[0].upper()
                if verb == 'EHLO':
                    reply('250-hello'); reply('250 AUTH PLAIN LOGIN')
                elif verb == 'AUTH':
                    reply('235 ok')
                elif verb == 'RCPT':
                    rcpt.append(re.search('<(.*)>', text).group(1)); reply('250 ok')
                elif verb == 'DATA':
                    reply('354 go')
                    raw = b''
                    while (part := self.rfile.readline()) != b'.\r\n':
                        raw += part[1:] if part.startswith(b'..') else part
                    time.sleep(self.server.delay)
                    if self.server.refuse:
                        reply('550 no'); continue
                    with store.lock:
                        store.sent.append((sorted(rcpt), raw)); store.deliver(SENT, raw); store.log.append((None, 'SENT'))
                    reply('250 ok')
                elif verb == 'QUIT':
                    reply('221 bye'); return
                else:
                    reply('250 ok')
        except (BrokenPipeError, ConnectionResetError, ssl.SSLError):
            pass


class TlsServer(socketserver.ThreadingTCPServer):
    daemon_threads = True
    refuse, delay = False, 0


class Window:
    """One window's end of the backend."""

    def __init__(self, desk, command='serve'):
        self.desk, self.seq, self.events = desk, 0, []
        self.process = subprocess.Popen([desk.binary, command], env=desk.env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.status = self.ok('status')
        self.session = self.status['session']

    def ask(self, cmd, **args):
        self.seq += 1
        line = dict(id=self.seq, cmd=cmd, **args)
        if cmd != 'status':
            line['session'] = self.session
        self.process.stdin.write(json.dumps(line) + '\n')
        self.process.stdin.flush()
        while True:
            text = self.process.stdout.readline()
            assert text, f'the backend ended during {cmd}'
            reply = json.loads(text)
            if reply.get('id') == self.seq:
                return reply
            self.events.append(reply)

    def ok(self, cmd, **args):
        reply = self.ask(cmd, **args)
        assert reply['ok'], (cmd, args, reply)
        return reply['data']

    def error(self, cmd, **args):
        reply = self.ask(cmd, **args)
        assert not reply['ok'], (cmd, args, reply)
        return reply['error']

    def tell(self, cmd, **args):
        """Asks without waiting for the answer."""
        self.seq += 1
        self.process.stdin.write(json.dumps(dict(id=self.seq, cmd=cmd, session=self.session, **args)) + '\n')
        self.process.stdin.flush()

    def event(self, name):
        while text := self.process.stdout.readline():
            if (reply := json.loads(text)).get('event') == name:
                return reply
        raise AssertionError(f'no {name} event')

    def close(self):
        self.process.stdin.close()
        self.process.wait(timeout=20)


class Desk:
    def __init__(self, root, binary, certs):
        self.root, self.binary, self.store, self.windows = root, binary, Store(), []
        tls = server_context(certs)
        self.servers = []
        for handler in (Imap, Smtp):
            server = TlsServer(('127.0.0.1', 0), handler)
            server.store = self.store
            server.socket = tls.wrap_socket(server.socket, server_side=True)
            threading.Thread(target=server.serve_forever, kwargs=dict(poll_interval=0.05), daemon=True).start()
            self.servers.append(server)
        imap, self.smtp = self.servers
        config = root / 'config/omamail/config.json'
        config.parent.mkdir(parents=True)
        config.write_text(json.dumps(dict(active=ACCOUNT, accounts=[dict(
            id=ACCOUNT, email=ME, imap_host='127.0.0.1', imap_port=imap.server_address[1],
            smtp_host='127.0.0.1', smtp_port=self.smtp.server_address[1])])))
        (root / 'run').mkdir(mode=0o700)
        self.script('secret-tool', '[ "$1" = lookup ] && printf secret')
        self.script('systemctl', 'exit 0')
        self.script('omarchy-shell', 'printf "%s\\n" "$@" > "$HOME/summoned"')
        self.env = dict(os.environ, PATH=str(root), HOME=str(root), XDG_CONFIG_HOME=str(root / 'config'),
                        XDG_CACHE_HOME=str(root / 'cache'), XDG_STATE_HOME=str(root / 'state'),
                        XDG_RUNTIME_DIR=str(root / 'run'), SSL_CERT_FILE=str(certs / 'ca.crt'),
                        DBUS_SESSION_BUS_ADDRESS='unix:path=/nonexistent/omamail-test')

    def backend(self):
        """The process number of the backend that stays between windows."""
        with socket.socket(socket.AF_UNIX) as s:
            s.connect(str(self.root / 'run/omamail/panel.sock'))
            return struct.unpack('3i', s.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[0]

    def script(self, name, body):
        # Put in place whole: the old one may be running.
        path = self.root / f'{name}.new'
        path.write_text(f'#!/bin/sh\n{body}\n')
        path.chmod(0o700)
        path.rename(self.root / name)

    def window(self, command='serve'):
        self.windows.append(Window(self, command))
        return self.windows[-1]

    def settings(self, **values):
        (self.root / 'config/omamail/settings.json').write_text(json.dumps(dict(v=1, **values)))

    def folder(self, path):
        with self.store.lock:
            return dict(self.store.folders[path])

    def wait(self, what, check, seconds=10):
        end = time.time() + seconds
        while time.time() < end:
            if check():
                return
            time.sleep(0.02)
        raise AssertionError(f'timed out waiting for {what}')

    def end(self):
        for window in self.windows:
            if window.process.poll() is None:
                window.process.kill()
        try:
            os.kill(self.backend(), signal.SIGKILL)
        except OSError:
            pass  # It has left already.
        for server in self.servers:
            server.shutdown()


def mail(subject, who='Ann <ann@example.test>', to=ME, ident=None, parent=None, body='Hi'):
    head = [f'From: {who}', f'To: {to}', f'Subject: {subject}', f'Message-ID: <{ident or subject.replace(" ", "-")}@example.test>']
    if parent:
        head += [f'In-Reply-To: <{parent}@example.test>', f'References: <{parent}@example.test>']
    return ('\r\n'.join(head) + f'\r\n\r\n{body}\r\n').encode()


def parsed(raw):
    return email.message_from_bytes(raw, policy=email.policy.default)


LIMIT = 30  # seconds for one scenario
DRAFT = dict(to='"Lee, Ann" <ann@example.test>', cc='carl@example.test', bcc='hidden@example.test', subject='Pläne', body='Salam\n\n-- \nR')


# ---- scenarios ---------------------------------------------------------------
def all_unread_counts_take_one_command(desk):
    store = desk.store
    store.list_status = 'complete'
    for path in (INBOX, SPAM, 'Projects', 'Projects', SENT):
        store.deliver(path, mail('New'), seen=False)
    w = desk.window()
    folders = {f['path']: f for f in w.ok('folders')}
    assert folders[INBOX]['unread'] == folders[SPAM]['unread'] == 1
    assert folders['Projects']['unread'] == 2 and folders[SENT]['unread'] == 0
    assert folders[TRASH]['role'] == 'trash' and folders[ALL]['role'] == 'all'
    assert store.lists == ['LIST "" "*" RETURN (SPECIAL-USE STATUS (UNSEEN))'], store.lists
    assert not [cmd for _, cmd in store.log if cmd.startswith('STATUS ')]


def gmail_system_folders_keep_their_roles_without_special_use(desk):
    desk.store.list_status = 'unmarked'
    desk.store.deliver(INBOX, mail('New'), seen=False)
    folders = {f['path']: f for f in desk.window().ok('folders')}
    assert folders[TRASH]['role'] == 'trash' and folders[ALL]['role'] == 'all'
    assert folders[INBOX]['unread'] == 1
    assert ['RETURN' in cmd for cmd in desk.store.lists] == [True, False]
    assert not [cmd for _, cmd in desk.store.log if cmd.startswith('STATUS ')]


def missing_counts_are_asked_for_separately(desk):
    desk.store.list_status = 'partial'
    desk.store.deliver('Projects', mail('New'), seen=False)
    counts = {f['path']: f['unread'] for f in desk.window().ok('folders')}
    assert counts['Projects'] == 1
    assert [cmd for _, cmd in desk.store.log if cmd.startswith('STATUS ')] == ['STATUS "Projects" (UNSEEN)']


def a_refused_list_status_falls_back_to_list(desk):
    desk.store.list_status = 'refuse'
    desk.store.deliver(INBOX, mail('New'), seen=False)
    w = desk.window()
    for _ in range(2):
        assert {f['path']: f['unread'] for f in w.ok('folders')}[INBOX] == 1
    assert ['RETURN' in cmd for cmd in desk.store.lists] == [True, False, False]


def a_passing_list_status_refusal_is_forgotten(desk):
    desk.store.list_status = 'busy'
    desk.store.deliver(INBOX, mail('New'), seen=False)
    w = desk.window()
    for _ in range(2):
        assert {f['path']: f['unread'] for f in w.ok('folders')}[INBOX] == 1
    assert ['RETURN' in cmd for cmd in desk.store.lists] == [True, False, True]


def a_broken_list_status_is_retried_on_a_clean_connection(desk):
    desk.store.list_status = 'malformed'
    desk.store.deliver(INBOX, mail('New'), seen=False)
    w = desk.window()
    assert {f['path']: f['unread'] for f in w.ok('folders')}[INBOX] == 1
    assert ['RETURN' in cmd for cmd in desk.store.lists] == [True, False]
    assert w.ok('unread', folder=INBOX) == 1


def read_ahead_uses_list_sizes_and_skips_large_messages(desk):
    store = desk.store
    small = store.deliver(INBOX, mail('Small'), seen=False)
    big = store.deliver(INBOX, mail('Big', body='x' * 1048576))
    w = desk.window()
    validity = w.ok('list', folder=INBOX)['uidvalidity']
    store.log.clear()
    assert w.ok('prefetch', folder=INBOX, uids=[small, big], uidvalidity=validity) == [small]
    fetches = [cmd for _, cmd in store.log if cmd.startswith('UID FETCH')]
    assert len(fetches) == 1 and f'{small} (UID FLAGS BODY.PEEK[]' in fetches[0], fetches
    view = w.ok('open', folder=INBOX, uid=small, uidvalidity=validity, mark=False)
    assert view['subject'] == 'Small' and view['uidvalidity'] == validity
    w.ok('open', folder=INBOX, uid=small, uidvalidity=validity, images=True)
    assert w.ok('unread', folder=INBOX) == 1
    w.ok('open', folder=INBOX, uid=small, uidvalidity=validity)
    assert w.ok('unread', folder=INBOX) == 0


def read_ahead_only_asks_for_unknown_sizes(desk):
    store = desk.store
    first = store.deliver(INBOX, mail('Saved'))
    w = desk.window()
    w.ok('list', folder=INBOX)
    w.close()
    w = desk.window()
    validity = w.ok('list', folder=INBOX)['uidvalidity']
    second = store.deliver(INBOX, mail('New'))
    store.log.clear()
    assert w.ok('prefetch', folder=INBOX, uids=[first, second], uidvalidity=validity) == [first, second]
    sizes = [cmd for _, cmd in store.log if 'RFC822.SIZE' in cmd]
    assert sizes == [f'UID FETCH {second} (UID RFC822.SIZE)'], sizes


def read_ahead_respects_the_folder_and_uidvalidity(desk):
    store = desk.store
    uid = store.deliver(INBOX, mail('Large', body='x' * 1048576))
    store.next['Projects'] = uid
    store.validity['Projects'] = store.validity[INBOX]
    store.deliver('Projects', mail('Small'))
    w = desk.window()
    old = w.ok('list', folder=INBOX)['uidvalidity']
    assert w.ok('prefetch', folder='Projects', uids=[uid], uidvalidity=old) == [uid]
    with store.lock:
        store.validity[INBOX] += 1
        store.folders[INBOX][uid].raw = mail('Rebuilt')
    assert w.ok('prefetch', folder=INBOX, uids=[uid], uidvalidity=old + 1) == [uid]
    assert w.ok('open', folder=INBOX, uid=uid, uidvalidity=old + 1)['subject'] == 'Rebuilt'


def rapid_opens_answer_each_request_with_its_own_message(desk):
    uids = [desk.store.deliver(INBOX, mail(f'Letter {i}')) for i in range(10)]
    w = desk.window()
    validity = w.ok('list', folder=INBOX)['uidvalidity']
    expected = {}
    for i, uid in enumerate(uids):
        w.tell('open', folder=INBOX, uid=uid, mark=False, uidvalidity=validity)
        expected[w.seq] = (uid, f'Letter {i}', validity)
    while expected:
        reply = json.loads(w.process.stdout.readline())
        if 'id' in reply:
            assert reply['ok'], reply
            view = reply['data']
            assert (view['uid'], view['subject'], view['uidvalidity']) == expected.pop(reply['id'])


def saves_a_draft_and_replaces_it(desk):
    w = desk.window()
    first = w.ok('save_draft', **DRAFT, in_reply_to='<x@example.test>', references='<x@example.test>')
    assert first['folder'] == DRAFTS and first['uidvalidity'] == desk.store.validity[DRAFTS], first
    held = desk.folder(DRAFTS)
    assert list(held) == [first['uid']], (first, held)
    message = held[first['uid']]
    assert {'\\Draft', '\\Seen'} <= message.flags, message.flags
    m = parsed(message.raw)
    assert m['Subject'] == 'Pläne' and m['Bcc'] == 'hidden@example.test' and m['Cc'] == 'carl@example.test'
    assert m['To'].addresses[0].display_name == 'Lee, Ann' and m['In-Reply-To'] == '<x@example.test>'
    second = w.ok('save_draft', **{**DRAFT, 'subject': 'Later'}, replaces=first)
    assert list(desk.folder(DRAFTS)) == [second['uid']] and second['uid'] != first['uid']
    assert [m for m in desk.folder(TRASH).values()] == [message], 'the old version goes to Trash'
    order = [rest.split(' ')[0] if not rest.startswith('UID') else ' '.join(rest.split(' ')[:2]) for _, rest in desk.store.log]
    assert order.index('UID MOVE') > len(order) - 1 - order[::-1].index('APPEND'), 'the new version is saved first'


def an_empty_draft_is_kept_too(desk):
    w = desk.window()
    saved = w.ok('save_draft', subject='Only a subject')
    assert parsed(desk.folder(DRAFTS)[saved['uid']].raw)['Subject'] == 'Only a subject'
    assert 'Not a valid address' in w.error('save_draft', to='ann@', subject='x')
    assert len(desk.folder(DRAFTS)) == 1


def a_draft_of_another_mailbox_generation_is_left_alone(desk):
    w = desk.window()
    first = w.ok('save_draft', **DRAFT)
    w.ok('save_draft', **DRAFT, replaces={**first, 'uidvalidity': 999})
    # Only a draft may be replaced, whatever the window asks.
    uid = desk.store.deliver(INBOX, mail('Keep me'))
    w.ok('save_draft', **DRAFT, replaces=dict(folder=INBOX, uid=uid, uidvalidity=desk.store.validity[INBOX]))
    assert len(desk.folder(DRAFTS)) == 3 and not desk.folder(TRASH) and uid in desk.folder(INBOX)


def a_refused_draft_loses_nothing(desk):
    w = desk.window()
    first = w.ok('save_draft', **DRAFT)
    desk.store.append_answer = 'no'
    w.error('save_draft', **DRAFT, replaces=first)
    assert list(desk.folder(DRAFTS)) == [first['uid']] and not desk.folder(TRASH)
    desk.store.append_answer = None
    assert w.ok('list', folder=INBOX)['total'] == 0, 'the connection still works'


def a_cut_line_does_not_save_twice(desk):
    w = desk.window()
    desk.store.append_answer = 'drop'
    saved = w.ok('save_draft', **DRAFT)
    assert list(desk.folder(DRAFTS)) == [saved['uid']]


def a_draft_is_edited_and_sent_with_its_files(desk):
    w = desk.window()
    notes = desk.root / 'notes.txt'
    notes.write_text('one')
    saved = w.ok('save_draft', **DRAFT, files=[str(notes)])
    opened = w.ok('draft', folder=DRAFTS, uid=saved['uid'], uidvalidity=saved['uidvalidity'], mode='edit')
    assert opened['to'] == '"Lee, Ann" <ann@example.test>' and opened['cc'] == 'carl@example.test', opened
    assert opened['bcc'] == 'hidden@example.test' and opened['subject'] == 'Pläne', opened
    assert opened['body'] == DRAFT['body'] and opened['attachments'] == ['notes.txt'], opened
    w.ok('send', **{k: opened[k] for k in ('to', 'cc', 'bcc', 'subject', 'body', 'in_reply_to', 'references')},
         forward_folder=DRAFTS, forward_uid=saved['uid'], uidvalidity=saved['uidvalidity'], replaces=saved)
    desk.wait('the sent draft to leave Drafts', lambda: not desk.folder(DRAFTS))
    rcpt, raw = desk.store.sent[0]
    assert rcpt == ['ann@example.test', 'carl@example.test', 'hidden@example.test'] and b'hidden' not in raw
    assert [p.get_filename() for p in parsed(raw).iter_attachments()] == ['notes.txt']
    assert len(desk.folder(TRASH)) == 1
    log = [rest for _, rest in desk.store.log]
    assert max(i for i, l in enumerate(log) if 'UID MOVE' in l) > log.index('SENT'), 'removed only after it went out'


def a_failed_send_keeps_the_draft(desk):
    w = desk.window()
    saved = w.ok('save_draft', **DRAFT)
    desk.smtp.refuse = True
    w.error('send', **DRAFT, replaces=saved)
    w.ok('list', folder=INBOX)
    assert list(desk.folder(DRAFTS)) == [saved['uid']]


def a_held_draft_comes_back(desk):
    w = desk.window('attach')
    assert w.status['held'] is None
    held = dict(DRAFT, owner=ACCOUNT, files=[])
    assert w.ok('hold', draft=held) is None
    w.close()
    again = desk.window('attach')
    assert again.status['held'] == held and not desk.folder(DRAFTS)
    again.ok('hold', draft=None)
    assert again.ok('status')['held'] is None


def a_backend_that_leaves_saves_the_held_draft(desk):
    desk.settings(linger=0)
    w = desk.window('attach')
    w.ok('hold', draft=dict(DRAFT, owner=ACCOUNT))
    w.close()
    desk.wait('the held draft in Drafts', lambda: len(desk.folder(DRAFTS)) == 1)
    assert parsed(next(iter(desk.folder(DRAFTS).values())).raw)['Subject'] == 'Pläne'
    desk.wait('the backend to leave', lambda: not (desk.root / 'run/omamail/panel.sock').exists())
    assert len(desk.folder(DRAFTS)) == 1


def a_held_draft_with_a_half_typed_address_is_still_saved(desk):
    w = desk.window()
    first = w.ok('save_draft', **DRAFT)
    w.ok('hold', draft=dict(DRAFT, owner=ACCOUNT, to='ann@example.test, ley', replaces=first))
    w.close()
    held = list(desk.folder(DRAFTS).values())
    assert len(held) == 1 and len(desk.folder(TRASH)) == 1
    m = parsed(held[0].raw)
    assert m['To'] == 'ann@example.test' and 'ley' in m.get_content() and 'Salam' in m.get_content(), held[0].raw


def a_sent_mail_is_not_held_any_more(desk):
    w = desk.window()
    w.ok('hold', draft=dict(DRAFT, owner=ACCOUNT))
    w.ok('send', **DRAFT)
    assert w.ok('status')['held'] is None
    w.close()
    assert not desk.folder(DRAFTS) and len(desk.store.sent) == 1


def a_draft_keeps_its_files_however_often_it_is_saved(desk):
    notes = desk.root / 'notes.txt'
    notes.write_text('one')
    more = desk.root / 'more.txt'
    more.write_text('two')
    w = desk.window()
    first = w.ok('save_draft', **DRAFT, files=[str(notes)])
    # Edited: its own files come along, one more is added.
    fields = dict(DRAFT, files=[str(more)], forward_folder=DRAFTS, forward_uid=first['uid'], uidvalidity=first['uidvalidity'])
    second = w.ok('save_draft', **fields, replaces=first)
    # The first version is gone now, so the second one is the source, of the first file only.
    fields.update(forward_uid=second['uid'], forward_take=1)
    third = w.ok('save_draft', **fields, replaces=second)
    w.ok('hold', draft=dict(fields, forward_uid=third['uid'], replaces=third, owner=ACCOUNT))
    w.close()
    held = list(desk.folder(DRAFTS).values())
    assert len(held) == 1 and held[0] is not None
    assert [p.get_filename() for p in parsed(held[0].raw).iter_attachments()] == ['notes.txt', 'more.txt']


def a_closed_window_saves_its_mail_after_a_while(desk):
    notes = desk.root / 'notes.txt'
    notes.write_text('one')
    w = desk.window('attach')
    first = w.ok('save_draft', **DRAFT, files=[str(notes)])
    w.ok('hold', draft=dict(DRAFT, subject='Later', owner=ACCOUNT, replaces=first, files=[],
                            forward_folder=DRAFTS, forward_uid=first['uid'], uidvalidity=first['uidvalidity']))
    w.close()
    time.sleep(5)
    assert list(desk.folder(DRAFTS)) == [first['uid']], 'not while the user may be back at once'
    desk.wait('the held draft in Drafts', lambda: first['uid'] not in desk.folder(DRAFTS), 20)
    (uid, message), = desk.folder(DRAFTS).items()
    assert parsed(message.raw)['Subject'] == 'Later' and b'notes.txt' in message.raw
    # The next window goes on with that version.
    again = desk.window('attach')
    held = again.status['held']
    assert held['subject'] == 'Later' and held['replaces']['uid'] == uid and held['forward_uid'] == uid and held['forward_take'] == 1, held
    again.close()
    time.sleep(1)
    assert list(desk.folder(DRAFTS)) == [uid]


def a_backend_stays_until_the_mail_is_saved(desk):
    desk.settings(linger=0)
    desk.store.append_answer = 'no'
    w = desk.window('attach')
    w.ok('hold', draft=dict(DRAFT, owner=ACCOUNT))
    w.close()
    desk.wait('a refused save', lambda: any('APPEND' in rest for _, rest in desk.store.log))
    time.sleep(1)
    again = desk.window('attach')
    assert again.status['held'] == dict(DRAFT, owner=ACCOUNT) and again.session == w.session, 'the same backend'
    desk.store.append_answer = None
    again.close()
    desk.wait('the held draft in Drafts', lambda: len(desk.folder(DRAFTS)) == 1)


def files_that_do_not_fit_stay_in_the_version_before(desk):
    desk.settings(linger=0)
    small, big = desk.root / 'small.txt', desk.root / 'big.bin'
    small.write_text('one')
    big.write_bytes(b'')
    os.truncate(big, 19 << 20)
    w = desk.window('attach')
    first = w.ok('save_draft', **DRAFT, files=[str(small)])
    w.ok('hold', draft=dict(DRAFT, subject='Later', owner=ACCOUNT, replaces=first, files=[str(big)],
                            forward_folder=DRAFTS, forward_uid=first['uid'], uidvalidity=first['uidvalidity']))
    w.close()
    desk.wait('the text in Drafts', lambda: len(desk.folder(DRAFTS)) == 2)
    assert not desk.folder(TRASH) and b'small.txt' in desk.folder(DRAFTS)[first['uid']].raw


def subjects(home):
    return sorted(parsed(m.raw)['Subject'] for m in home.folder(DRAFTS).values())


def saved_without_its_files(home):
    """A closed window's mail whose files do not fit, once its text is saved."""
    big = home.root / 'big.bin'
    big.write_bytes(b'')
    os.truncate(big, 19 << 20)
    w = home.window('attach')
    first = w.ok('save_draft', **DRAFT)
    held = dict(DRAFT, owner=ACCOUNT, composer='one', replaces=first, files=[str(big)])
    w.ok('hold', draft=dict(held, subject='Second'))
    w.close()
    home.wait('a copy of the text', lambda: subjects(home) == ['Pläne', 'Second'], 20)
    return held, home.window('attach')


def a_copy_without_the_files_makes_way_for_the_whole_mail(desk):
    held, w = saved_without_its_files(desk)
    # Drafts has no whole copy of it, and the files are not forgotten.
    assert w.status['held_saved'] is False and w.status['held'] == dict(held, subject='Second'), w.status
    w.ok('save_draft', **dict(held, subject='Whole', files=[]))
    w.ok('list', folder=INBOX)
    assert subjects(desk) == ['Whole']


def a_copy_without_the_files_makes_way_for_the_next(desk):
    held, w = saved_without_its_files(desk)
    w.ok('hold', draft=dict(held, subject='Third'))
    w.close()
    os.kill(desk.backend(), signal.SIGTERM)
    desk.wait('the backend to leave', lambda: not (desk.root / 'run/omamail/panel.sock').exists())
    assert subjects(desk) == ['Pläne', 'Third']


def a_copy_goes_with_its_mail_after_a_switch_of_accounts(desk):
    path = desk.root / 'config/omamail/config.json'
    config = json.loads(path.read_text())
    config['accounts'].append(dict(config['accounts'][0], id=OTHER, email='other@example.test'))
    path.write_text(json.dumps(config))
    _, w = saved_without_its_files(desk)
    w.session = w.ok('select', account=OTHER)['session']
    w.ok('hold', draft=None, composer='one')
    desk.wait('the copy to leave', lambda: subjects(desk) == ['Pläne'])


def a_file_gone_from_the_disk_stays_in_the_version_before(desk):
    desk.settings(linger=0)
    notes = desk.root / 'notes.txt'
    notes.write_text('one')
    w = desk.window('attach')
    first = w.ok('save_draft', **DRAFT, files=[str(notes)])
    notes.unlink()
    w.ok('hold', draft=dict(DRAFT, subject='Later', owner=ACCOUNT, replaces=first, files=[str(notes)]))
    w.close()
    desk.wait('the text in Drafts', lambda: len(desk.folder(DRAFTS)) == 2)
    assert not desk.folder(TRASH)


def a_backend_told_to_end_saves_the_mail_first(desk):
    w = desk.window('attach')
    w.ok('hold', draft=dict(DRAFT, owner=ACCOUNT))
    w.close()
    # What install.sh does to the backend of the version before.
    os.kill(desk.backend(), signal.SIGTERM)
    desk.wait('the backend to leave', lambda: not (desk.root / 'run/omamail/panel.sock').exists())
    assert [parsed(m.raw)['Subject'] for m in desk.folder(DRAFTS).values()] == ['Pläne']


def a_backend_told_to_end_leaves_the_open_draft_where_it_is(desk):
    w = desk.window('attach')
    first = w.ok('save_draft', **DRAFT)
    w.ok('hold', draft=dict(DRAFT, subject='Later', owner=ACCOUNT, replaces=first))
    os.kill(desk.backend(), signal.SIGTERM)
    desk.wait('the backend to leave', lambda: not (desk.root / 'run/omamail/panel.sock').exists())
    # The window goes on with the version it knows.
    assert first['uid'] in desk.folder(DRAFTS) and len(desk.folder(DRAFTS)) == 2


def a_mail_whose_files_cannot_be_fetched_is_not_lost_with_the_window(desk):
    uid = desk.store.deliver(INBOX, mail('Files'))
    w = desk.window('attach')
    desk.store.fetch_delay = 1
    w.tell('send', **DRAFT, forward_folder=INBOX, forward_uid=uid + 50, uidvalidity=desk.store.validity[INBOX])
    time.sleep(0.3)
    w.close()
    again = desk.window('attach')
    if not again.status['held']:
        again.event('unsent')
    held = again.ok('status')['held']
    assert held['subject'] == 'Pläne' and held['error'] and not desk.store.sent, held


def tells_whether_a_draft_is_still_there(desk):
    w = desk.window('attach')
    first = w.ok('save_draft', **DRAFT)
    w.ok('hold', draft=dict(DRAFT, owner=ACCOUNT, replaces=first))
    assert w.ok('draft_there', draft=first) is True
    # Sent from the phone.
    desk.store.relabel(DRAFTS, first['uid'], SENT, False)
    assert w.ok('draft_there', draft=first) is False
    assert w.ok('draft_there', draft=dict(first, uidvalidity=first['uidvalidity'] + 1)) is False


def a_mail_that_fails_after_the_window_closed_comes_back(desk):
    desk.smtp.refuse, desk.smtp.delay = True, 1
    w = desk.window('attach')
    w.ok('hold', draft=dict(DRAFT, owner=ACCOUNT))
    w.tell('send', **DRAFT)
    time.sleep(0.3)
    w.close()
    again = desk.window('attach')
    assert again.status['held'] is None, 'it is on its way'
    again.event('unsent')
    held = again.ok('status')['held']
    assert {k: held[k] for k in DRAFT} == DRAFT and held['owner'] == ACCOUNT and held['error'], held


def a_failed_mail_and_the_next_one_are_both_kept(desk):
    desk.smtp.refuse, desk.smtp.delay = True, 1
    w = desk.window('attach')
    w.tell('send', **DRAFT, composer='one')
    time.sleep(0.3)
    w.close()
    again = desk.window('attach')
    again.event('unsent')
    # Written on without a look at the one that failed.
    again.ok('hold', draft=dict(owner=ACCOUNT, composer='two', subject='Next'))
    desk.wait('the failed mail in Drafts', lambda: len(desk.folder(DRAFTS)) == 1)
    assert parsed(next(iter(desk.folder(DRAFTS).values())).raw)['Subject'] == 'Pläne'
    assert again.ok('status')['held']['subject'] == 'Next'
    again.ok('hold', draft=None, composer='two')
    assert again.ok('status')['held']['subject'] == 'Pläne'


def a_window_closed_during_a_save_leaves_one_draft(desk):
    desk.settings(linger=0)
    w = desk.window('attach')
    w.ok('hold', draft=dict(DRAFT, owner=ACCOUNT, composer='one', files=[]))
    w.tell('save_draft', **DRAFT, files=[], composer='one')
    w.close()
    desk.wait('the backend to leave', lambda: not (desk.root / 'run/omamail/panel.sock').exists())
    assert len(desk.folder(DRAFTS)) == 1 and not desk.folder(TRASH), 'saved once'


def a_formatted_draft_is_told_apart(desk):
    html = b'From: me@example.test\r\nSubject: Rich\r\nMessage-ID: <rich@example.test>\r\nContent-Type: text/html\r\n\r\n<p>One <b>two</b></p>\r\n'
    validity = desk.store.validity[DRAFTS]
    rich, flat = desk.store.deliver(DRAFTS, html), desk.store.deliver(DRAFTS, mail('Flat', who=ME))
    w = desk.window()
    assert w.ok('draft', folder=DRAFTS, uid=rich, uidvalidity=validity, mode='edit')['formatted'] is True
    assert w.ok('draft', folder=DRAFTS, uid=flat, uidvalidity=validity, mode='edit')['formatted'] is False


def windows_cannot_give_chores(desk):
    uid = desk.store.deliver(DRAFTS, mail('Mine', who=ME))
    w = desk.window()
    assert 'unknown command' in w.error('discard_draft', _chore=True, owner=ACCOUNT, draft=dict(
        folder=DRAFTS, uid=uid, uidvalidity=desk.store.validity[DRAFTS]))
    assert uid in desk.folder(DRAFTS)


def moves_to_a_label_and_back(desk):
    uid = desk.store.deliver(INBOX, mail('Invoice'))
    w = desk.window()
    page = w.ok('list', folder=INBOX)
    done = w.ok('move', folder=INBOX, uids=[uid], path='Projects', uidvalidity=page['uidvalidity'])
    assert not desk.folder(INBOX) and len(desk.folder('Projects')) == 1 and done['undo'] and not done['copied']
    back = w.ok('undo', undo=done['undo'])
    assert back['folder'] == INBOX and not desk.folder('Projects') and list(desk.folder(INBOX)) == [back['uid']]
    assert not desk.store.lost
    for bad in ('Nowhere', DRAFTS, ALL, SENT):
        w.error('move', folder=INBOX, uids=[back['uid']], path=bad)
    assert list(desk.folder(INBOX)) == [back['uid']]


def labels_mail_from_all_mail_without_losing_it(desk):
    desk.store.deliver(INBOX, mail('Invoice'))
    uid = next(iter(desk.folder(ALL)))
    w = desk.window()
    done = w.ok('move', folder=ALL, uids=[uid], path='Receipts')
    assert done['copied'] and done['undo'] is None, done
    assert uid in desk.folder(ALL) and len(desk.folder('Receipts')) == 1 and len(desk.folder(INBOX)) == 1
    assert not desk.store.lost


def reports_spam_and_takes_it_back(desk):
    uid = desk.store.deliver(INBOX, mail('Win'))
    w = desk.window()
    done = w.ok('move', folder=INBOX, uids=[uid], to='junk')
    assert len(desk.folder(SPAM)) == 1 and not desk.folder(INBOX) and not desk.folder(ALL)
    assert w.ok('undo', undo=done['undo'])['folder'] == INBOX and len(desk.folder(INBOX)) == 1


def lists_the_conversation(desk):
    desk.store.deliver(INBOX, mail('Trip', ident='t1'))
    desk.store.deliver(SENT, mail('Re: Trip', who=ME, to='ann@example.test', ident='t2', parent='t1'))
    uid = desk.store.deliver(INBOX, mail('Re: Trip', ident='t3', parent='t2'), seen=False)
    alone = desk.store.deliver(INBOX, mail('Other'))
    w = desk.window()
    page = w.ok('list', folder=INBOX)
    found = w.ok('thread', folder=INBOX, uid=uid, uidvalidity=page['uidvalidity'])
    everything = desk.folder(ALL)
    assert found['folder'] == ALL and found['uidvalidity'] == desk.store.validity[ALL], found
    assert [everything[m['uid']].header('Message-ID') for m in found['messages']] == [f'<t{i}@example.test>' for i in (1, 2, 3)]
    assert everything[found['self']].header('Message-ID') == '<t3@example.test>'
    assert found['messages'][2]['seen'] is False, 'looking at the list marks nothing read'
    view = w.ok('open', folder=ALL, uid=found['messages'][1]['uid'], uidvalidity=found['uidvalidity'], mark=False)
    assert view['from'][0]['email'] == ME
    assert w.ok('thread', folder=INBOX, uid=alone, uidvalidity=page['uidvalidity'])['messages'] == []
    # A reply being written is not one of them.
    w.ok('save_draft', to='ann@example.test', subject='Re: Trip', in_reply_to='<t3@example.test>')
    assert len(w.ok('thread', folder=INBOX, uid=uid, uidvalidity=page['uidvalidity'])['messages']) == 3
    # From All Mail itself, and a UID the mailbox no longer has.
    assert len(w.ok('thread', folder=ALL, uid=found['self'], uidvalidity=found['uidvalidity'])['messages']) == 3
    assert w.ok('thread', folder=INBOX, uid=4_000_000, uidvalidity=page['uidvalidity'])['messages'] == []


def mail_links_open_the_composer(desk):
    link = 'mailto:ann@example.test?subject=A%20%26%20B&body=x'
    run = subprocess.run([desk.binary, 'compose', link], env=desk.env, timeout=10)
    assert run.returncode == 0
    lines = (desk.root / 'summoned').read_text().splitlines()
    assert lines[:3] == ['shell', 'summon', 'reavann.omamail'] and json.loads(lines[3]) == dict(mailto=link)
    (desk.root / 'summoned').unlink()
    for bad in (['https://example.test'], [], [link, link], ['mailto:' + 'a' * 70_000]):
        assert subprocess.run([desk.binary, 'compose', *bad], env=desk.env, timeout=10, stderr=subprocess.DEVNULL).returncode == 2, bad
    assert not (desk.root / 'summoned').exists()


SCENARIOS = [f for f in list(globals().values()) if callable(f) and getattr(f, '__code__', None) and f.__code__.co_varnames[:1] == ('desk',)
             and f.__code__.co_argcount == 1 and f.__module__ == __name__]


def main(binary, names, scenarios=SCENARIOS, make_desk=Desk):
    chosen = [f for f in scenarios if not names or f.__name__ in names]
    with tempfile.TemporaryDirectory(prefix='omamail-gmail-') as directory:
        root = Path(directory)
        (root / 'certs').mkdir()
        make_certs(root / 'certs')

        def attempt(scenario):
            home = root / str(chosen.index(scenario))
            home.mkdir()
            desk = make_desk(home, binary, root / 'certs')
            # An answer that never comes ends the scenario, not the run.
            watchdog = threading.Timer(LIMIT, lambda: [w.process.kill() for w in desk.windows])
            watchdog.daemon = True
            watchdog.start()
            try:
                scenario(desk)
            except Exception:
                return traceback.format_exc(limit=-2)
            finally:
                watchdog.cancel()
                desk.end()

        with ThreadPoolExecutor(12) as pool:
            results = list(pool.map(attempt, chosen))
    failed = 0
    for scenario, problem in zip(chosen, results):
        print(('FAILED ' if problem else 'ok     ') + scenario.__name__.replace('_', ' '))
        if problem:
            failed += 1
            print('    ' + problem.strip().replace('\n', '\n    '))
    print(f'{len(chosen) - failed} of {len(chosen)} passed')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main(str(Path(sys.argv[1]).resolve()), sys.argv[2:]))
