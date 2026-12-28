mod accounts;
mod config;
mod contacts;
#[cfg(feature = "demo")]
mod demo;
mod images;
mod listcache;
mod liveness;
mod mailbox;
mod message;
mod otp;
mod sanitize;
mod secret;
mod send;
mod server;
mod settings;
mod signin;
#[cfg(test)]
mod test_support;
mod tls;
mod unread;
mod update;
mod utf7;
mod watch;

fn main() {
    // The app password lives in this process's memory; keep it out of core
    // dumps and away from ptrace by other processes of the same user.
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
    tls::install_default_provider();
    match std::env::args().nth(1).as_deref() {
        // The demo build (screenshots) must never act on the real account.
        Some("watch" | "update-check" | "copy" | "open" | "compose") if cfg!(feature = "demo") => {
            eprintln!("omamail: the demo build only serves the window");
            std::process::exit(2);
        }
        Some("serve") if std::env::args().nth(2).as_deref() == Some("--linger") => server::linger(),
        Some("serve") => server::run(),
        Some("attach") => server::attach(),
        Some("watch") => std::process::exit(watch::run()),
        Some("update-check") => std::process::exit(update::check()),
        Some(cmd @ ("copy" | "open")) => std::process::exit(watch::click(cmd, &std::env::args().skip(2).collect::<Vec<_>>())),
        Some("compose") => std::process::exit(watch::compose(&std::env::args().skip(2).collect::<Vec<_>>())),
        Some("--version") => println!("omamail {}", env!("CARGO_PKG_VERSION")),
        _ => {
            eprintln!(
                "usage: omamail serve   # backend for the Omamail window (JSON lines on stdio)"
            );
            eprintln!("       omamail attach  # the same, through a backend kept signed in between windows");
            eprintln!("       omamail watch   # new-mail notifications (run as a user service)");
            eprintln!("       omamail compose mailto:...   # start a mail to that address in the window");
            eprintln!(
                "       omamail update-check   # notify when the plugin has updates (run by a user timer)"
            );
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    /// The plugin listing shows manifest.json's version and `omamail
    /// --version` the crate's: every change bumps both (see CONTRIBUTING.md).
    /// A stale Cargo.lock is caught by `cargo test --locked`, not here: a
    /// plain `cargo test` rewrites it before this test is even compiled.
    #[test]
    fn manifest_and_crate_versions_match() {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../manifest.json")).unwrap();
        assert_eq!(
            manifest["version"].as_str(),
            Some(env!("CARGO_PKG_VERSION"))
        );
    }

    /// Cargo 1.100 warns on every build (`cargo::redundant_homepage`) when a
    /// workspace member's `homepage` repeats its `repository`, and the
    /// vendored parser is one: source installs would print it each time.
    #[test]
    fn vendored_parser_manifest_has_no_redundant_homepage() {
        let manifest = include_str!("../vendor/imap-proto/Cargo.toml");
        let value = |key: &str| {
            manifest.lines().find_map(|line| {
                let (k, v) = line.split_once('=')?;
                (k.trim() == key).then(|| v.trim().trim_matches('"').trim_end_matches('/').to_string())
            })
        };
        let homepage = value("homepage");
        assert!(homepage.is_none() || homepage != value("repository"), "homepage repeats repository");
    }

    #[test]
    fn pinned_checksum_files_are_valid() {
        let checksum_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../share/checksums");
        if !checksum_dir.exists() {
            return;
        }
        let mut entries: Vec<_> = std::fs::read_dir(&checksum_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("sha256"))
            .collect();
        entries.sort();

        for path in entries {
            let name = path.file_name().unwrap().to_str().unwrap();
            let version = name
                .strip_prefix('v')
                .and_then(|rest| rest.strip_suffix(".sha256"))
                .unwrap_or_else(|| panic!("invalid checksum filename: {name}"));
            let parts: Vec<_> = version.split('.').collect();
            assert!(
                parts.len() == 3
                    && parts
                        .iter()
                        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())),
                "checksum filename must use vX.Y.Z.sha256: {name}"
            );

            let content = std::fs::read_to_string(&path).unwrap();
            assert!(!content.contains('\r'), "{name}: unexpected CR line ending");

            let mut seen = std::collections::BTreeSet::new();
            for (idx, line) in content.lines().enumerate() {
                let (digest, asset) = line
                    .split_once("  ")
                    .unwrap_or_else(|| panic!("{name}:{}: expected '<sha256>  <asset>'", idx + 1));
                assert!(
                    digest.len() == 64
                        && digest
                            .bytes()
                            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                    "{name}:{}: invalid lowercase sha256 digest",
                    idx + 1
                );
                assert!(
                    matches!(asset, "omamail-x86_64-linux" | "omamail-aarch64-linux"),
                    "{name}:{}: unexpected asset {asset}",
                    idx + 1
                );
                assert!(seen.insert(asset), "{name}: duplicate asset {asset}");
            }

            assert!(
                seen.contains("omamail-x86_64-linux") && seen.contains("omamail-aarch64-linux"),
                "{name}: must list both x86_64 and aarch64 binaries"
            );
        }
    }
}
