"""Signing in without a password: with Microsoft in the browser, and with the
desktop's Online Accounts. Run against a non-demo debug binary:

    python3 tests/loopback-tokens.py backend/target/debug/omamail [scenario...]

Microsoft, Online Accounts and the mail servers are all made up here, on
127.0.0.1; no account and no Internet are needed.
"""
import base64
import hashlib
import http.server
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

spec = importlib.util.spec_from_file_location('loopback_other', Path(__file__).with_name('loopback-other.py'))
other = importlib.util.module_from_spec(spec)
spec.loader.exec_module(other)
from loopback_tls import server_context

gmail, ME, DRAFT, INBOX, mail = other.gmail, other.ME, other.DRAFT, other.INBOX, other.mail
PERSONAL = '9188040d-6c67-4c5b-b112-36a304b66dad'


def proof(store, answer):
    """Whether a SASL XOAUTH2 answer shows a token that is good now."""
    user, auth = base64.b64decode(answer).decode().split('\1')[:2]
    store.shown.append((user, auth))
    return user == f'user={ME}' and auth.removeprefix('auth=Bearer ') in store.good


class Imap(other.Imap):
    def command(self, store, word, rest):
        if word == 'AUTHENTICATE':
            assert rest == 'AUTHENTICATE XOAUTH2', rest
            self.send('+ \r\n')
            if not proof(store, self.rfile.readline()):
                if store.explains:
                    self.send('+ ' + base64.b64encode(b'{"status":"400"}').decode() + '\r\n')
                    assert self.rfile.readline() == b'\r\n'
                return 'NO AUTHENTICATE failed.'
        elif store.imap_off and word == 'EXAMINE':
            return 'BAD User is authenticated but not connected.'
        elif word == 'EXAMINE':
            return super().command(store, 'SELECT', rest)
        elif word == 'LOGIN':
            return 'NO LOGIN is disabled'
        else:
            return super().command(store, word, rest)
        return 'OK done'


class Smtp(other.Smtp):
    how, refusal = 'XOAUTH2', '535 5.7.139 SmtpClientAuthentication is disabled for the Tenant'

    def knows(self, answer):
        return proof(self.server.store, answer)


class Microsoft(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        desk = self.server.desk
        form = dict(urllib.parse.parse_qsl(self.rfile.read(int(self.headers['Content-Length'])).decode(), keep_blank_values=True))
        desk.asked.append(form)
        assert self.path == '/common/token' and 'client_id' in form and 'offline_access' in form['scope']
        status, answer = 200, None
        if desk.trouble:
            status, answer = desk.trouble
        elif form['grant_type'] == 'authorization_code':
            visit = desk.visit
            challenge = base64.urlsafe_b64encode(hashlib.sha256(form['code_verifier'].encode()).digest()).rstrip(b'=').decode()
            if (form['code'], form['redirect_uri'], challenge) != (visit['code'], visit['redirect_uri'], visit['code_challenge']):
                status, answer = 400, dict(error='invalid_grant', error_description='AADSTS70000: no such code')
        elif form['refresh_token'] not in desk.refresh:
            status, answer = 400, dict(error='invalid_grant', error_description='AADSTS700082: The grant has expired.\r\nTrace ID: 1')
        if answer is None:
            answer = desk.grant(with_id=form['grant_type'] == 'authorization_code')
        body = json.dumps(answer).encode()
        self.send_response(status)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


class Desk(other.Desk):
    kinds = Imap, Smtp

    def __init__(self, root, binary, certs):
        super().__init__(root, binary, certs)
        self.store.good, self.store.shown, self.store.explains, self.store.imap_off = set(), [], False, False
        self.asked, self.refresh, self.count, self.trouble, self.lasts = [], [], 0, None, 3600
        self.claims = dict(tid=PERSONAL, email=ME, preferred_username=ME)
        web = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Microsoft)
        web.desk, web.socket = self, server_context(certs).wrap_socket(web.socket, server_side=True)
        threading.Thread(target=web.serve_forever, kwargs=dict(poll_interval=0.05), daemon=True).start()
        self.servers.append(web)
        self.env['OMAMAIL_TEST_MICROSOFT'] = \
            f'https://127.0.0.1:{web.server_address[1]}/common {self.imap.server_address[1]} {self.smtp.server_address[1]}'

    def grant(self, with_id=False):
        self.count += 1
        access, refresh = f'access-{self.count}', f'refresh-{self.count}'
        self.store.good = {access}
        self.refresh.append(refresh)
        answer = dict(token_type='Bearer', access_token=access, refresh_token=refresh, expires_in=self.lasts)
        if with_id:
            claims = base64.urlsafe_b64encode(json.dumps(self.claims).encode()).rstrip(b'=').decode()
            answer['id_token'] = f'e30.{claims}.sig'
        return answer

    def browser(self, url, **answer):
        """Signs in on the page and comes back, as a browser does."""
        asked = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(url).query))
        self.visit = dict(asked, code=f'code-{self.count}')
        back = answer or dict(code=self.visit['code'])
        with urllib.request.urlopen(asked['redirect_uri'] + '/?' + urllib.parse.urlencode(dict(dict(state=asked['state']), **back)), timeout=5) as page:
            return page.read().decode()

    def signed_in(self, command='serve'):
        w = self.window(command)
        self.browser(w.ok('browse', hint=ME)['url'])
        event = w.event('granted')
        assert event.get('email') == ME, event
        status = w.ok('login', microsoft=True)
        w.session, self.account = status['session'], status['account']
        return w

    def secret(self):
        path = self.root / f'secret-{ME}'
        return path.read_text().strip() if path.exists() else None

    def online(self, attention=False, **mail):
        """A Google account in the desktop's Online Accounts."""
        of = lambda values: {k: dict(type='s', data=v) for k, v in values.items()}
        (self.root / 'online.json').write_text(json.dumps(dict(type='a{oa{sa{sv}}}', data=[{
            '/org/gnome/OnlineAccounts/Accounts/account_1_0': {
                'org.gnome.OnlineAccounts.Account': of(dict(MailDisabled=False, AttentionNeeded=attention)),
                'org.gnome.OnlineAccounts.OAuth2Based': {},
                'org.gnome.OnlineAccounts.Mail': of(dict(dict(
                    EmailAddress=ME, ImapSupported=True, ImapHost=f'127.0.0.1:{self.imap.server_address[1]}', ImapUseSsl=True, ImapUserName=ME,
                    SmtpSupported=True, SmtpHost=f'127.0.0.1:{self.smtp.server_address[1]}', SmtpUseTls=True, SmtpAuthXoauth2=True), **mail)),
            }}])))
        self.script('busctl', f'''echo "$@" >> "$HOME/busctl.log"
case "$*" in
  *GetManagedObjects) read -r line < "$HOME/online.json" || [ -n "$line" ]; printf "%s\\n" "$line";;
  *account_1_0*GetAccessToken) read -r token < "$HOME/online-token" || exit 1
     printf '{{"type":"si","data":["%s",3000]}}\\n' "$token";;
  *EnsureCredentials) [ -f "$HOME/online-next" ] && read -r token < "$HOME/online-next" && echo "$token" > "$HOME/online-token"
     printf '{{"type":"i","data":[3000]}}\\n';;
  *) echo "Call failed: no such thing" >&2; exit 1;;
esac''')


# ---- scenarios ---------------------------------------------------------------
def signs_in_with_microsoft_in_the_browser(desk):
    w = desk.window()
    assert w.status['microsoft'] is True
    page = desk.browser(w.ok('browse', hint=ME)['url'])
    assert 'You can close this page' in page
    assert desk.visit['login_hint'] == ME and desk.visit['code_challenge_method'] == 'S256'
    assert w.event('granted')['email'] == ME
    assert desk.saved() == [] and desk.secret() is None, 'nothing before the window says so'
    status = w.ok('login', microsoft=True)
    shown, = status['accounts']
    assert status['configured'] and (shown['email'], shown['sign_in']) == (ME, 'microsoft')
    saved, = desk.saved()
    assert saved['sign_in'] == 'microsoft' and 'tls12' not in saved
    assert desk.secret() == 'refresh-1' and 'refresh' not in json.dumps(saved)
    assert len(desk.asked) == 1, 'one token opens both servers'
    w.session = status['session']
    uid = desk.store.deliver(INBOX, mail('Hello'))
    assert [m['uid'] for m in w.ok('list', folder=INBOX)['messages']] == [uid]
    w.ok('send', **DRAFT)
    assert len(desk.store.sent) == 1
    w.close()
    # The next one starts from the keyring, and keeps the newer token there.
    w = desk.window()
    assert w.status['configured']
    w.ok('list', folder=INBOX)
    assert desk.asked[-1]['refresh_token'] == 'refresh-1'
    desk.wait('the newer token', lambda: desk.secret() == f'refresh-{desk.count}')
    assert [f['grant_type'] for f in desk.asked].count('authorization_code') == 1


def a_name_that_is_not_the_address_is_used_to_sign_in(desk):
    desk.claims = dict(tid='contoso', email='lee@example.org', preferred_username=ME)
    w = desk.window()
    desk.browser(w.ok('browse', hint='')['url'])
    assert desk.visit['prompt'] == 'select_account' and 'login_hint' not in desk.visit
    assert w.event('granted')['email'] == 'lee@example.org'
    w.ok('login', microsoft=True)
    saved, = desk.saved()
    assert (saved['email'], saved['user']) == ('lee@example.org', ME)


def a_token_withdrawn_early_is_replaced(desk):
    for desk.store.explains in (False, True):
        w = desk.signed_in()
        desk.store.good = {'none'}
        w.ok('send', **DRAFT)
        w.close()
    w = desk.window()
    w.ok('list', folder=INBOX)
    desk.store.good = {'none'}
    w.close()
    w = desk.window()
    w.ok('list', folder=INBOX)


def an_expired_token_is_renewed_before_it_is_used(desk):
    desk.lasts = 60
    w = desk.signed_in()
    before = len(desk.asked)
    w.ok('send', **DRAFT)
    assert len(desk.asked) > before and desk.asked[-1]['grant_type'] == 'refresh_token'


def being_offline_does_not_ask_to_sign_in_again(desk):
    w = desk.signed_in()
    w.close()
    w = desk.window()
    desk.trouble = 503, dict(error='temporarily_unavailable')
    reply = w.ask('list', folder=INBOX)
    assert not reply['ok'] and reply['code'] == 'error', reply
    desk.trouble = None
    w.ok('list', folder=INBOX)
    w.close()
    w = desk.window()
    desk.refresh.clear()
    reply = w.ask('list', folder=INBOX)
    assert reply['code'] == 'auth' and 'The grant has expired' in reply['error'] and 'Trace' not in reply['error'], reply


def refusals_are_explained_and_save_nothing(desk):
    w = desk.window()
    assert 'cancelled' in (desk.browser(w.ok('browse', hint='')['url'], error='access_denied') and w.event('granted')['error'])
    assert w.error('login', microsoft=True) == 'Sign in with Microsoft first'
    desk.store.imap_off = True
    desk.browser(w.ok('browse', hint='')['url'])
    w.event('granted')
    assert 'turn on IMAP' in w.error('login', microsoft=True)
    desk.store.imap_off, desk.smtp.refuse = False, True
    said = w.error('login', microsoft=True)
    assert 'SmtpClientAuthentication is disabled' in said, said
    assert desk.saved() == [] and desk.secret() is None
    # The sign-in in the browser is still good once the mailbox lets one in.
    desk.smtp.refuse = False
    assert w.ok('login', microsoft=True)['configured']


def strangers_do_not_end_the_wait(desk):
    w = desk.window()
    url = w.ok('browse', hint='')['url']
    back = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(url).query))['redirect_uri']
    for path in ('/favicon.ico', '/?code=x&state=guess', '/?error=access_denied'):
        try:
            urllib.request.urlopen(back + path, timeout=5)
            raise AssertionError(path)
        except urllib.error.HTTPError as e:
            assert e.code == 404
    desk.browser(url)
    assert w.event('granted')['email'] == ME


def a_new_or_cancelled_visit_ends_the_one_before(desk):
    w = desk.window()
    first = w.ok('browse', hint='')['url']
    second = w.ok('browse', hint='')['url']
    desk.wait('the first to be closed', lambda: not reachable(first))
    assert reachable(second)
    w.ok('stop_browsing')
    desk.wait('the second to be closed', lambda: not reachable(second))
    assert w.error('login', microsoft=True) == 'Sign in with Microsoft first'


def reachable(url):
    back = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(url).query))['redirect_uri']
    try:
        urllib.request.urlopen(back + '/none', timeout=5)
    except urllib.error.HTTPError:
        return True
    except OSError:
        return False


def removing_the_account_forgets_its_token(desk):
    w = desk.signed_in()
    w.ok('remove', account=desk.account)
    assert desk.saved() == [] and (desk.root / 'forgotten').read_text().strip() == ME


def uses_an_account_the_desktop_knows(desk):
    desk.online()
    (desk.root / 'online-token').write_text('desk-1\n')
    desk.store.good = {'desk-1'}
    w = desk.window()
    # Only Google's are offered; this one says it is at 127.0.0.1.
    assert w.ok('online_accounts') == []
    status = w.ok('login', online='account_1_0')
    shown, = status['accounts']
    assert (shown['email'], shown['sign_in']) == (ME, 'online')
    saved, = desk.saved()
    assert saved['sign_in'] == {'online': 'account_1_0'} and desk.secret() is None
    w.session = status['session']
    w.ok('list', folder=INBOX)
    w.ok('send', **DRAFT)
    w.close()
    # A token that ran out: Online Accounts is asked to look at it.
    desk.store.good = {'desk-2'}
    (desk.root / 'online-next').write_text('desk-2\n')
    w = desk.window()
    assert w.status['configured']
    w.ok('list', folder=INBOX)
    assert 'desk-' not in (desk.root / 'busctl.log').read_text()


def a_google_account_is_offered(desk):
    desk.online(attention=True, ImapHost='imap.gmail.com', SmtpHost='smtp.gmail.com', SmtpUseSsl=True)
    w = desk.window()
    assert w.ok('online_accounts') == [dict(id='account_1_0', email=ME, attention=True)]


def an_account_gone_from_the_desktop_asks_to_sign_in(desk):
    desk.online()
    (desk.root / 'online-token').write_text('desk-1\n')
    desk.store.good = {'desk-1'}
    w = desk.window()
    w.ok('login', online='account_1_0')
    w.close()
    (desk.root / 'online-token').unlink()
    w = desk.window()
    assert w.ask('list', folder=INBOX)['code'] == 'error', 'it may come back'
    (desk.root / 'online.json').write_text('{"data":[{}]}')
    reply = w.ask('list', folder=INBOX)
    assert reply['code'] == 'auth' and 'no longer in Online Accounts' in reply['error'], reply
    assert 'no longer' in w.error('login', online='account_1_0')


def the_keyring_gets_a_later_token_when_it_missed_one(desk):
    """Mailboxes only ask again once their token is over, so each send does."""
    desk.lasts = 60
    w = desk.signed_in()
    works = (desk.root / 'secret-tool').read_text()
    desk.script('secret-tool', works.replace('  store)', '  store) [ -f "$HOME/deaf" ] && exit 1;'))
    (desk.root / 'deaf').touch()
    before = desk.secret()
    w.ok('send', **DRAFT)
    time.sleep(0.3)
    assert desk.secret() == before
    (desk.root / 'deaf').unlink()
    w.ok('send', **DRAFT)
    desk.wait('the newest token', lambda: desk.secret() == f'refresh-{desk.count}')


def a_waiting_keyring_holds_up_nobody(desk):
    desk.lasts = 60
    w = desk.signed_in()
    tool = (desk.root / 'secret-tool').read_text()
    desk.script('secret-tool', tool.replace('case "$1" in', '[ -f "$HOME/asks" ] && /usr/bin/sleep 4\ncase "$1" in', 1))
    (desk.root / 'asks').touch()
    begun = time.monotonic()
    w.ok('list', folder=INBOX)
    w.ok('send', **DRAFT)
    assert time.monotonic() - begun < 3


def a_window_that_closes_ends_its_visit(desk):
    w = desk.window('attach')
    url = w.ok('browse', hint='')['url']
    assert reachable(url)
    w.close()
    desk.wait('the port to be closed', lambda: not reachable(url))
    w = desk.window('attach')
    url = w.ok('browse', hint='')['url']
    desk.browser(url)
    w.event('granted')
    w.close()
    w = desk.window('attach')
    assert w.error('login', microsoft=True) == 'Sign in with Microsoft first'


def an_app_password_makes_way_and_the_keyring_is_not_needed(desk):
    desk.online()
    (desk.root / 'online-token').write_text('desk-1\n')
    desk.store.good = {'desk-1'}
    w = desk.signed_in()
    desk.store.good.add('desk-1')
    works = (desk.root / 'secret-tool').read_text()
    desk.script('secret-tool', 'exit 2')
    assert 'keyring' in w.error('login', online='account_1_0')
    assert desk.saved()[0]['sign_in'] == 'microsoft', 'nothing is half done'
    desk.script('secret-tool', works)
    status = w.ok('login', online='account_1_0')
    assert (desk.root / 'forgotten').read_text().strip() == ME
    w.session = status['session']
    # From here on nothing of it is in the keyring.
    desk.script('secret-tool', 'exit 2')
    w.ok('list', folder=INBOX)
    w.ok('remove', account=status['account'])
    assert desk.saved() == []


def a_silent_desktop_is_not_waited_for_long(desk):
    desk.online()
    (desk.root / 'online-token').write_text('desk-1\n')
    desk.store.good = {'desk-1'}
    w = desk.window()
    w.ok('login', online='account_1_0')
    w.close()
    desk.script('busctl', 'n=${3#--timeout=}; echo "$n" >> "$HOME/waits"; exec /usr/bin/sleep "$n"')
    w = desk.window()
    begun = time.monotonic()
    assert w.ask('list', folder=INBOX)['code'] == 'error'
    assert time.monotonic() - begun < 14, (desk.root / 'waits').read_text()


def the_watcher_waits_for_the_desktop(desk):
    desk.online()
    (desk.root / 'online-token').write_text('desk-1\n')
    desk.store.good = {'desk-1'}
    w = desk.window()
    w.ok('login', online='account_1_0')
    w.close()
    # Right after login: no token yet, and the desktop thinks it needs help.
    (desk.root / 'online-token').unlink()
    desk.online(attention=True)
    watch = subprocess.Popen([desk.binary, 'watch'], env=desk.env, stderr=subprocess.DEVNULL)
    try:
        time.sleep(1.6)
        assert watch.poll() is None, 'it gave up'
        (desk.root / 'online-token').write_text('desk-1\n')
        desk.wait('the watcher to get in', lambda: list(desk.root.glob('state/omamail/accounts/*/watch.json')), 12)
    finally:
        watch.kill()
        watch.wait()


SCENARIOS = [f for f in list(globals().values()) if callable(f) and getattr(f, '__code__', None) and f.__code__.co_varnames[:1] == ('desk',)
             and f.__code__.co_argcount == 1 and f.__module__ == __name__]

if __name__ == '__main__':
    sys.exit(gmail.main(str(Path(sys.argv[1]).resolve()), sys.argv[2:], SCENARIOS, Desk))
