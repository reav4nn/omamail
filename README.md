<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="share/logo-white.svg">
  <img src="share/logo-black.svg" width="104" alt="Omamail logo">
</picture>

# Omamail

**A light, keyboard-driven mail client for the Omarchy shell.**

[![Version](https://img.shields.io/github/manifest-json/v/reav4nn/omamail?label=version&color=blue)](manifest.json)
[![Platform](https://img.shields.io/badge/platform-Omarchy-1793d1)](https://omarchy.org)
[![Backend](https://img.shields.io/badge/backend-Rust-b7410e)](backend)
[![License](https://img.shields.io/badge/license-MIT-lightgrey)](LICENSE)

![Omamail in Tokyo Night, Catppuccin Latte and Gruvbox](preview.png)

<sub>Sample mail, from the demo mailbox.</sub>

</div>

Omamail puts your inbox one key away on the Omarchy desktop: Gmail, iCloud,
Yahoo, Fastmail, Yandex, Mail.ru or any other service with IMAP. It is a
mail panel built from the shell's own components, so it looks like part of
your desktop in every theme, with desktop notifications for new mail and
verification codes you copy with one click. The Rust backend is about 5 MB
and uses about 7 MB of memory.

## Contents

- [Highlights](#highlights)
- [Requirements](#requirements)
- [Installation](#installation)
- [Usage](#usage)
- [Settings](#settings)
- [Updates](#updates)
- [Privacy and safety](#privacy-and-safety)
- [Uninstall](#uninstall)
- [Development](#development)
- [License](#license)

## Highlights

| Verification codes | Compose and reply | Search |
|:---:|:---:|:---:|
| ![A sign-in code mail in Rose Pine](docs/images/code.png) | ![Replying to a mail in Gruvbox](docs/images/compose.png) | ![Search results in Kanagawa](docs/images/search.png) |
| A new mail with a one-time code shows the code in its notification; a click copies it. | `c` to compose, `r`, `a` and `f` to reply, reply all and forward; `Ctrl+Enter` sends. Addresses from your mail are suggested as you type; `Tab` or `Enter` picks one. | `/` searches the way Gmail does, such as `from:x has:attachment`. |

| Conversations | Labels |
|:---:|:---:|
| ![A mail with its conversation below it in Nord](docs/images/conversation.png) | ![Moving a mail to a label in Tokyo Night](docs/images/labels.png) |
| The rest of the conversation is under the open mail, your own replies included; `n` and `p` go through it. | `v` moves mail to a label and `g` goes to a folder: type a few letters of its name and press `Enter`. |

- **Part of the shell.** Built from `omarchy-shell`'s own components and theme
  tokens, so colours, font and rounding change with the theme.
- **Gmail and others.** Add accounts of several services and switch between
  them: iCloud, Yahoo, Fastmail, Yandex, Mail.ru or your own domain's server.
  See [Sign in](#sign-in).
- **Notifications.** A user service watches each saved inbox independently with IMAP IDLE and
  posts notifications labelled with the receiving account. Clicking a message selects that account and opens the message.
  After a suspend or a Wi-Fi or VPN change it reconnects within seconds.
  Gmail itself usually announces new mail over IMAP 10–50 seconds after it
  arrives, for any client.
- **Verification codes.** When a new mail carries a one-time code, in its
  subject or in its text, the notification shows it and a click copies only
  that account’s code. If you already opened the mail on the phone, that works
  for the first five minutes after it came. Order numbers, phone numbers and
  coupons are normally not taken for codes. When more than three mails arrive
  at once, the text is read only where the subject is about signing in. Clicks
  for removed accounts or an unknown mailbox generation do nothing. The copy is
  marked sensitive and stays out of clipboard history.
- **Unread in the bar.** An optional bar widget shows the total unread count
  across your saved accounts, with one line per account in its tooltip.
  A click opens Omamail. It reads a small file the watch service keeps up to
  date (addresses and counts only), so it needs no polling of its own.
- **Keyboard first.** Move with `j`/`k`, search with `/`, compose with `c`.
  The keys work while you type in Russian, Greek or another script too.
  See [Usage](#usage).
- **Drafts.** `Ctrl+S` keeps a mail in your account's Drafts, and `Esc` or closing
  the window saves it for you. Open one in the Drafts folder to go on with it
  here, on the phone or in the browser. A mail that
  could not be sent is kept too.
- **Spam and undo.** `!` reports spam, and `z` takes back the last move,
  whether it was to spam, a label, the archive or Trash.
- **Opens on the last list.** The newest 200 headers of each folder you
  open are kept in `~/.local/state/omamail/accounts/<id>/list.json` (readable only by
  you), so the list is there when the window opens and settles when the server
  replies. Starring or moving a saved row waits until that reply confirms
  the mailbox. Removing an account deletes its file.
- **Quick to open again.** After you close the window the backend stays
  signed in for a while (ten minutes unless you change it in Settings), so
  opening it again skips the login and the last mails you read open at
  once. Only the headers of new mail are
  fetched; the rest of the list comes from the saved copy.
- **Easy to read.** Mail is set in a proportional face at a comfortable
  size and line height, newsletters keep an even rhythm between their
  sections, and the small print at the bottom (address, legal line,
  unsubscribe links) is set small and quiet.
- **Light.** A ~5 MB Rust backend using about 7 MB of RAM. Ten minutes after
  the window closes it ends (you can change this in Settings), and only the
  notification service keeps running.
- **Careful with mail.** HTML is sanitized, remote images load only when
  you ask, and attachments never overwrite a file or run as a program. See
  [Privacy and safety](#privacy-and-safety).

## Requirements

| | |
|---|---|
| **Desktop** | [Omarchy](https://omarchy.org) with `omarchy-shell`. The panel is built from the shell's components, so other desktops need a port. |
| **Account** | Gmail, iCloud Mail, Yahoo, Fastmail, Yandex, Mail.ru or another service with IMAP and SMTP over TLS, and an app password where the service asks for one (Gmail works [without](#sign-in) too). Not Outlook.com, Hotmail or Microsoft 365: see [Sign in](#sign-in). |
| **Attachments** | zenity, for the attachment file picker. |
| **Gmail without a password (optional)** | `gnome-online-accounts-gtk`, the desktop's Online Accounts window. |
| **Build (optional)** | Rust 1.89 or newer with Cargo, available through Omarchy’s development tools, only needed when building from source (`--source` or architectures without a release binary). |

Install the desktop and attachment prerequisites before running `install.sh`.

## Installation

```bash
omarchy plugin add https://github.com/reav4nn/omamail.git --enable
~/.config/omarchy/plugins/reavann.omamail/install.sh
```

`omarchy plugin add` clones the plugin; `install.sh` downloads the prebuilt
`x86_64` or `aarch64` release binary when its SHA-256 matches the digest in
`share/checksums/`, falling back to a `--locked` Cargo build if needed. Pass
`--source` to build locally, or `--prebuilt` to require a verified download. It
installs the backend into `~/.local/lib/omamail/` along with the launcher
entry, the icon and the notification service.

Release binaries are built in CI from `main` with GitHub build provenance
(`gh attestation verify <file> -R reav4nn/omamail`).

### Sign in

Type your address and Omamail picks the service by itself. For an address of
your own domain, choose the service that has its mail, or enter its servers
under *Other*. Most services do not let a mail program use your normal password.
They give out an **app password** for it instead, some only once two-step
verification is on:

| Service | Where to get the password | Good to know |
|---|---|---|
| **Gmail** | [App passwords](https://myaccount.google.com/apppasswords) | For Google Workspace with your own domain, choose *Gmail*. |
| **iCloud** | [Apple Account](https://account.apple.com/account/manage), *App-Specific Passwords* | With your own domain, choose *iCloud* and enter your iCloud address too. |
| **Yahoo** | [Account security](https://login.yahoo.com/account/security) | |
| **Fastmail** | [Privacy & Security](https://app.fastmail.com/settings/security) | The password needs access to IMAP and SMTP. With your own domain or an alias, enter your Fastmail user name too. |
| **Yandex** | [App passwords](https://id.yandex.com/security/app-passwords) | First allow IMAP under *Email clients* in the settings of Yandex Mail. Accounts of an organisation need a paid Yandex 360 plan. |
| **Mail.ru** | [Passwords for external apps](https://account.mail.ru/user/2-step-auth/passwords/) | Since June 2026 Mail.ru lets mail programs in only with its paid Mail Space plan. |
| **Other** | The help pages of your service | Omamail fills in the servers it knows and guesses the rest from your address. |

![Adding a Fastmail account in the Everforest theme](docs/images/sign-in.png)

**Gmail without a password.** *Sign in with Google* on the sign-in screen opens
your desktop's Online Accounts, where you sign in to Google in the browser. Leave
*Mail* switched on there; Omamail notices the account and opens it. An account
that is there already shows as *Use you@gmail.com*. Omamail asks Online Accounts
for a short-lived access token when it connects and keeps no password for the
account. After you remove it in Online Accounts, Omamail cannot connect again.

The password is kept in the desktop keyring, never in a file. An account is
saved only after signing in to it worked. Everything goes over TLS, usually on
port 993 for IMAP and 465 or 587 (STARTTLS) for SMTP; a server without TLS is
refused.

**Outlook.com, Hotmail and Microsoft 365** cannot be added. Microsoft
[no longer accepts a password](https://support.microsoft.com/en-us/office/f4202ebf-89c6-4a8a-bec3-3d60cf7deaef)
from mail programs. Proton Mail and Tuta have no IMAP server to sign in to.

Outside Gmail a few things differ:

- The rest of a conversation under a mail is shown in Gmail only.
- `e` moves mail to the account's Archive folder and makes one if there is none.
- Labels are folders: a mail is in one of them at a time.
- Search knows `from:`, `to:`, `cc:`, `subject:`, `is:unread`, `is:read`,
  `is:starred`, `has:attachment`, `"exact words"` and `-word`.
- A server without IMAP IDLE, such as Mail.ru's, is asked for new mail once a
  minute.

### Accounts

With two or more accounts the sidebar lists them with their unread mail. Press
an account's number, or `H` and `L` for the previous and the next one. `g` finds
accounts by their address too. Going back to an account you left in the last five
minutes is quicker, as its connection is kept open that long. The counts of the
accounts you are not in are the watch service's last ones, as in the bar.

*Manage accounts* at the bottom of the sidebar **adds**, **opens**, **signs in
again** to or **removes** an account. The last selection is restored when Omamail opens.
Choose *Saved accounts* on the sign-in screen if one password is missing or
rejected. Adding an address again (regardless of case) updates that account.
An existing single-account installation keeps its server settings and keyring entry.

![Account picker in the Tokyo Night theme, showing two demo accounts](docs/images/accounts.png)

Every composer shows **From**. Switching starts at the new inbox, with no
previous search, open message or undo. A mail being written is saved to its
account's Drafts first. During a send, account changes wait. Removing the last
account returns to sign-in; it does not delete messages from the server.

## Usage

Open Omamail from the app launcher, or bind a key in
`~/.config/hypr/bindings.lua` to:

```bash
omarchy-shell shell toggle reavann.omamail '{}'
```

To add the unread count to the bar:

```bash
omarchy bar put reavann.omamail --section right
```

These are the default keys. Every one of them can be changed in Settings (`,`).

| Key | Action |
|---|---|
| `j` / `k`, arrows | Next / previous message (opens it) |
| `J` / `K` | Next / previous folder |
| `1` to `9` | Open that account in the sidebar's list |
| `H` / `L` | Previous / next account |
| `Enter` | Open the selected message |
| `Space` / `Shift+Space` | Scroll the message |
| `/` | Search, such as `from:x has:attachment` |
| `g` | Go to a folder or another account: type part of its name, then `Enter` |
| `n` / `p` | Next / previous message in the conversation |
| `c` | Compose |
| `r` / `a` / `f` | Reply / reply all / forward |
| `e` | Archive |
| `#`, `Delete` | Move to Trash |
| `!` | Report spam |
| `v` | Move to a label, or back to the inbox |
| `s` | Star |
| `u` | Toggle read |
| `x` | Mark or unmark the message; while any are marked, `e`, `#`/`Delete`, `!`, `v`, `s` and `u` act on every marked message |
| `Ctrl+A` | Mark every loaded message |
| `i` | Load remote images |
| `z` | Undo the last archive or move (while the status bar offers it) |
| `R` | Refresh |
| `,` | Settings |
| `?` | About: version, author, source and license; `u` there checks for updates |
| `Esc` | Clear marks, then the search, then close |
| `Ctrl+Enter` | Send (composer) |
| `Ctrl+S` | Save the draft (composer) |
| `Esc` | Save the draft and close (composer) |

Letters of another script (Cyrillic, Greek, Hebrew, Arabic and others) count by
their place on a US keyboard: in Russian, `о` is `j`. Anything else goes by the
character you type: where `#` is not on the keyboard, use `Delete`. On layouts that type a dot with the slash key, that
key searches as well.

In the Drafts folder `Enter` or a double click goes on writing the draft. Omamail
writes plain text: a formatted draft from another program opens as text, and
keeps only the words once you save it here.

### Mail links

To write with Omamail when you click a mail address in the browser:

```bash
xdg-mime default omamail-mailto.desktop x-scheme-handler/mailto
```

The address, copies, subject and text of the link are filled in; nothing is
sent until you send it. Mail addresses inside a message always open in
Omamail.

## Settings

Press `,` or click the gear at the bottom of the sidebar. Changes apply as you
make them. Settings are grouped into six areas.

- **Keyboard.** Every mail key can be changed: `Enter` on a row replaces its
  key, `a` adds another, up to three. Press Backspace on a row to put its
  default back, or use *Reset all keys*.
- **Reading.** The typeface, text size, line spacing and list density, with a
  live sample.
- **Behaviour.** Whether moving through the list opens the message, when a
  message counts as read (on open, after 3 seconds or never), and whether
  remote images are asked about or always loaded.
- **Notifications.** On or off for each account, quiet hours, whether the
  notification shows a verification code, and whether the code is copied when
  the mail arrives.
- **Writing.** A signature for each account.
- **Other.** The download folder, how long the backend stays connected after
  the window closes (0, 10 or 30 minutes), checking for updates now or once a
  day, and which accounts are left out of the bar count.

The choices are saved in `~/.config/omamail/settings.json`. Without that file
Omamail behaves as it always did.

## Updates

*Check for updates* in About (`?`) and in *Settings → Other* looks for a new
version when you press it. If there is one, the button becomes *Review update*
and opens a terminal that shows the changes and asks before installing.

Once a day a user timer checks for new commits and posts a notification
listing them. Click it, or run:

```bash
~/.config/omarchy/plugins/reavann.omamail/update.sh
```

This runs `omarchy plugin update`, which shows the diff before anything is
installed. Read changes to `backend/`, `share/checksums/` and `install.sh` before accepting:
`install.sh` verifies and installs that release binary (or builds `backend/`). Only then does it update the backend and restart the
shell. If you installed from a checkout elsewhere, the button compares the
latest GitHub release instead and replaces the installed copy with it; your
checkout stays as it is. The daily check fetches into `~/.cache/omamail/update.git` and never
touches the plugin folder. To turn it off for good:

```bash
systemctl --user disable --now omamail-update-check.timer
```

## Privacy and safety

Everything runs as your own user, and nothing in your existing configuration
changes besides enabling the plugin.

| | |
|---|---|
| **Network** | The IMAP and SMTP server of each account you add (for Gmail `imap.gmail.com:993` and `smtp.gmail.com:465`), TLS only. TLS 1.3, or 1.2 for a server that has nothing newer. A daily `git fetch` of this repository for the update check, a request to this repository on GitHub when you press *Check for updates*, and downloading the checksum-verified release binary from this repository during install. |
| **Secrets** | The app password lives only in the keyring (`secret-tool`): never in argv, a file or a log. Access tokens from Online Accounts stay in memory. Notifications go straight to D-Bus and codes are piped to `wl-copy`, so senders, subjects and codes never appear in process arguments. The one exception is a mail link you click in another program, which the desktop passes as an argument. |
| **Files** | Backend in `~/.local/lib/omamail/`, account settings and `settings.json` in `~/.config/omamail/`, image, build and update caches in `~/.cache/omamail/`, service state and saved headers in `~/.local/state/omamail/` (including `unread.json`, the INBOX unread count per account, which only you can read), the window's socket in `$XDG_RUNTIME_DIR/omamail/` (only you can open it), attachments in `$XDG_DOWNLOAD_DIR` (or `~/Downloads`) unless you choose another folder in Settings. |
| **Desktop** | Launcher entry, mail link entry and icon in `~/.local/share/`; `omamail-watch.service`, `omamail-update-check.service` and `.timer` in `~/.config/systemd/user/`. |

How mail is handled:

- **HTML** is sanitized (ammonia) to the subset Qt renders: no scripts,
  forms, iframes, inline styles or event handlers. Subjects and names are
  always plain text.
- **Links** open only for `http(s)` and `mailto`; the target shows in the
  status bar on hover. A mail link cannot attach a file or add a hidden
  recipient.
- **Unsaved mail** is kept in the memory of the backend, never in a file,
  until it is in your account's Drafts.
- **Remote images** stay blocked until you press *Load images*, so opening a
  mail does not ping trackers. They are then fetched from public addresses
  only (no LAN, localhost or Tailscale), at most 40 images of 5 MB each. As
  in any mail client, the sender's server sees your IP, and `http://`
  images travel unencrypted. If you choose to always load them in Settings,
  they load as soon as you open a mail, with the same limits.
- **Attachments** are saved under a sanitized name and never overwrite a
  file. *Save and open* opens only common document, image and media types,
  checked by extension and by content: a JAR named `invoice.pdf` is saved,
  not run.
- **Verification codes** stay out of clipboard history, but do appear in
  Omarchy's notification history.
- **Removing an account** deletes its saved sign-in, settings, cached headers and
  images, watcher position and saved codes. Downloads stay in your Downloads
  folder. Pre-upgrade files without verifiable ownership (including the old
  shared image cache) are never reused; uninstall removes those files.

## Uninstall

```bash
systemctl --user disable --now omamail-watch.service omamail-update-check.timer
pkill -u "$(id -u)" -xf "$HOME/.local/lib/omamail/omamail serve --linger"
omarchy plugin remove reavann.omamail
rm -rf ~/.local/lib/omamail ~/.config/omamail ~/.cache/omamail ~/.local/state/omamail
rm ~/.config/systemd/user/omamail-watch.service ~/.config/systemd/user/omamail-update-check.{service,timer} \
   ~/.local/share/applications/omamail{,-mailto}.desktop \
   ~/.local/share/icons/hicolor/scalable/apps/omamail.svg
secret-tool clear application omamail
```

## Development

```
Panel.qml, Backend.qml, Format.js, components/   QML panel (Panel.qml is the entry point)
Providers.js                                     mail services: addresses, servers, app password pages
backend/                                         Rust: IMAP/SMTP, MIME, sanitizer, JSON-lines server, watcher
share/                                           launcher entry, icon, logo, systemd units, pinned release checksums
install.sh, update.sh                            install backend and units; update
tools/make-preview.sh                            regenerate preview.png
docs/images/                                     README screenshots, from the demo mailbox
```

From a checkout elsewhere, `./install.sh` defaults to building from local source
and copies the plugin into `~/.config/omarchy/plugins/reavann.omamail`. Run it
after each change, and restart the shell for QML changes (it caches compiled QML):

```bash
cd backend && cargo test --locked && cd ..
./install.sh
omarchy restart shell
```

For the offline checks, run these from the repository root:

```bash
(cd backend && cargo test --locked && cargo test --locked --features demo && cargo build --locked)
bash tests/install-script.sh
node --test tests/*.mjs
python3 tests/loopback-imap.py backend/target/debug/omamail
python3 tests/loopback-gmail.py backend/target/debug/omamail
python3 tests/loopback-other.py backend/target/debug/omamail
python3 tests/loopback-tokens.py backend/target/debug/omamail
```

The last four use Python, OpenSSL and temporary loopback TLS servers. The
second plays the parts of Gmail that drafts, labels and conversations need, the
third a service that is not Gmail.
The QML controller tests do not render the desktop. On Omarchy, the `demo`
build starts with two synthetic accounts; use `demo` as the app password to
exercise adding another. It never signs in anywhere or uses your keyring.

The backend speaks one JSON object per line on stdio (`omamail serve`). The
window runs `omamail attach`, which passes the same lines to a backend that
stays signed in between windows (`serve --linger`, see
`backend/src/server/linger.rs`). Start with
`{"id":1,"cmd":"status"}`, then include the returned `session` value on every
account or mailbox command. Obtain the new token after a successful change;
commands from an earlier session or backend process are rejected. See
`backend/src/server.rs`. The rules every change follows are in
[AGENTS.md](AGENTS.md); how to report a bug or send a change is in
[CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE). Omamail is not affiliated with, made or endorsed by Google
or any other mail service it can sign in to.
