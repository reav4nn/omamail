# Patched dependencies

## imap-proto 0.10.2

Source: the crates.io `imap-proto` 0.10.2 archive (SHA-256
`16a6def1d5ac8975d70b3fd101d57953fe3278ef2ee5d7816cba54b1d1dfc22f`).
Upstream commit: `08f269400ec95b176d30cac7b23730820fe94d7e` in
<https://github.com/djc/tokio-imap> (now <https://github.com/djc/imap-proto>).
The MIT and Apache licenses come from that upstream commit.
`Cargo.toml` is the archive's original `Cargo.toml.orig` without its
`homepage`, which repeated `repository`: Cargo 1.100 warns about that
(`cargo::redundant_homepage`) on every build of the workspace.

`imap` 2.4 requires this parser's 0.10 API. The `[patch.crates-io]` entry
keeps that API and all existing parser behavior, removing the trailing
semicolon from the four function-forwarding arms in `src/macros.rs`.
These macros must return their parser result in expression position.
One addition: `FETCH` replies may carry Gmail's `X-GM-MSGID` and
`X-GM-THRID` (`GmailMsgId`, `GmailThrId`), which the reader's conversation
list asks for; the original parser fails on the whole reply.
A second addition, in `src/parser/mod.rs`: status remarks a server makes on
its own (`* NO [ALERT] …`, `* OK Searched 34% …`) reach `imap` as an empty
`FLAGS` reply, because `imap` 2.4 panics on some of them during `SELECT` and
fails the command on others.
The crate denies `semicolon_in_expressions_from_macros` to prevent regression.

As a path dependency, this crate no longer receives Cargo's registry lint
caps. `src/lib.rs` explicitly allows the external-macro variant of that
lint (from unmodified `nom` 5), upstream dead-code and lifetime-style
warnings, and three Clippy style lints from its code and tests. The
local-macro compatibility lint remains denied. The external-macro lint
exists in Rust 1.100 but not in older toolchains (1.89, 1.97), so
`unknown_lints` is allowed too; without it those builds warn about the
name.
Remove this patch when upgrading to an IMAP client that uses a newer parser.

Run the upstream parser tests, using the application's lockfile, with:

```sh
cd backend
cargo test --locked -p imap-proto
```
