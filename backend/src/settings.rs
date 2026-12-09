//! The window's settings, in `settings.json` next to the account list.
//!
//! The file is read as hostile input: every field is checked on its own and
//! falls back to its default when it is missing or invalid, so one bad value
//! never costs the others. With no file, everything behaves as before
//! settings existed. Only the window writes it (`set_setting`); the watcher
//! and the lingering backend read it.

use crate::config;
use serde::{Serialize, Serializer};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Larger files are ignored whole, and a save that would not fit is refused.
const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_FONT_CHARS: usize = 128;
const MAX_SIGNATURE_CHARS: usize = 2000;
const MAX_KEYS_PER_ACTION: usize = 3;
const MAX_KEY_CHARS: usize = 32;
/// Actions with their own keys, and addresses in each per-account list.
const MAX_ENTRIES: usize = 64;
const MAX_PATH_BYTES: usize = 4096;

const SIZES: &[&str] = &["s", "m", "l", "xl"];
const SPACINGS: &[&str] = &["compact", "normal", "airy"];
const DENSITIES: &[&str] = &["compact", "comfortable"];
const MARK_READ: &[&str] = &["open", "delay", "never"];
const REMOTE_IMAGES: &[&str] = &["ask", "always"];
const LINGER_MINUTES: &[u64] = &[0, 10, 30];

pub fn path() -> PathBuf {
    config::config_dir().join("settings.json")
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub v: u32,
    /// Action id to the keys that run it; actions not listed keep their
    /// default keys, an empty list means no key.
    pub keys: BTreeMap<String, Vec<String>>,
    pub reading: Reading,
    pub open_on_move: bool,
    pub mark_read: String,
    pub remote_images: String,
    pub notify: Notify,
    /// Account address to its signature.
    pub signatures: BTreeMap<String, String>,
    /// An absolute directory, or "" for the system's download folder.
    pub downloads: String,
    /// Minutes the backend stays signed in after the last window closes.
    pub linger: u64,
    pub bar: Bar,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub font: String,
    pub size: String,
    pub spacing: String,
    pub density: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notify {
    /// Accounts whose new mail posts no notification.
    pub off: Vec<String>,
    pub quiet: Quiet,
    pub show_code: bool,
    pub copy_code: bool,
}

/// Hours without notifications; `from` after `to` crosses midnight.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quiet {
    pub on: bool,
    /// Minutes since midnight, written as "HH:MM".
    #[serde(serialize_with = "hhmm")]
    pub from: u32,
    #[serde(serialize_with = "hhmm")]
    pub to: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bar {
    /// Accounts left out of the bar's unread count.
    pub hidden: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            v: 1,
            keys: BTreeMap::new(),
            reading: Reading {
                font: String::new(),
                size: "m".into(),
                spacing: "normal".into(),
                density: "comfortable".into(),
            },
            open_on_move: true,
            mark_read: "open".into(),
            remote_images: "ask".into(),
            notify: Notify {
                off: Vec::new(),
                quiet: Quiet {
                    on: false,
                    from: 22 * 60,
                    to: 8 * 60,
                },
                show_code: true,
                copy_code: false,
            },
            signatures: BTreeMap::new(),
            downloads: String::new(),
            linger: 10,
            bar: Bar { hidden: Vec::new() },
        }
    }
}

impl Settings {
    pub fn load() -> Settings {
        Settings::load_from(&path())
    }

    pub fn load_from(path: &Path) -> Settings {
        read_bounded(path)
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| value.as_object().map(Settings::from_file))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let mut data = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        data.push(b'\n');
        // A file this size would be ignored on the next read.
        if data.len() as u64 > MAX_FILE_BYTES {
            return Err(std::io::Error::other("the settings are too large to save"));
        }
        config::write_private(path, &data)
    }

    /// Takes each valid field of the file; the rest keep their defaults.
    fn from_file(file: &Map<String, Value>) -> Settings {
        let mut s = Settings::default();
        let get = |key: &str| file.get(key).unwrap_or(&Value::Null);
        let reading = get("reading");
        let notify = get("notify");
        let quiet = &notify["quiet"];
        if let Some(keys) = get("keys").as_object() {
            s.keys = keys
                .iter()
                .filter_map(|(action, keys)| Some((action_id(action).ok()?, key_list(keys).ok()?)))
                .take(MAX_ENTRIES)
                .collect();
        }
        take(&mut s.reading.font, font(&reading["font"]));
        take(&mut s.reading.size, one_of(&reading["size"], SIZES));
        take(
            &mut s.reading.spacing,
            one_of(&reading["spacing"], SPACINGS),
        );
        take(
            &mut s.reading.density,
            one_of(&reading["density"], DENSITIES),
        );
        take(&mut s.open_on_move, flag(get("openOnMove")));
        take(&mut s.mark_read, one_of(get("markRead"), MARK_READ));
        take(
            &mut s.remote_images,
            one_of(get("remoteImages"), REMOTE_IMAGES),
        );
        s.notify.off = lenient_addresses(&notify["off"]);
        take(&mut s.notify.quiet.on, flag(&quiet["on"]));
        take(&mut s.notify.quiet.from, time(&quiet["from"]));
        take(&mut s.notify.quiet.to, time(&quiet["to"]));
        take(&mut s.notify.show_code, flag(&notify["showCode"]));
        take(&mut s.notify.copy_code, flag(&notify["copyCode"]));
        if let Some(signatures) = get("signatures").as_object() {
            s.signatures = signatures
                .iter()
                .filter_map(|(email, text)| {
                    let text = signature(text).ok()?;
                    (!text.is_empty())
                        .then_some((address(&Value::from(email.as_str())).ok()?, text))
                })
                .take(MAX_ENTRIES)
                .collect();
        }
        // Not checked for existence here: a folder on a drive that is not
        // mounted right now stays chosen, and `download_dir` falls back.
        take(&mut s.downloads, path_text(get("downloads")));
        take(&mut s.linger, linger(get("linger")));
        s.bar.hidden = lenient_addresses(&get("bar")["hidden"]);
        s
    }

    /// Changes one setting, or explains why the value is not allowed and
    /// leaves everything as it was.
    pub fn apply(&mut self, key: &str, value: &Value) -> Result<(), String> {
        match key {
            "keys" => {
                let map = value.as_object().ok_or("Keys must be a map of actions")?;
                if map.len() > MAX_ENTRIES {
                    return Err("Too many actions".into());
                }
                self.keys = map
                    .iter()
                    .map(|(action, keys)| Ok((action_id(action)?, key_list(keys)?)))
                    .collect::<Result<_, String>>()?;
            }
            "reading.font" => self.reading.font = font(value)?,
            "reading.size" => self.reading.size = one_of(value, SIZES)?,
            "reading.spacing" => self.reading.spacing = one_of(value, SPACINGS)?,
            "reading.density" => self.reading.density = one_of(value, DENSITIES)?,
            "openOnMove" => self.open_on_move = flag(value)?,
            "markRead" => self.mark_read = one_of(value, MARK_READ)?,
            "remoteImages" => self.remote_images = one_of(value, REMOTE_IMAGES)?,
            "notify.off" => self.notify.off = addresses(value)?,
            "notify.quiet" => {
                self.notify.quiet = Quiet {
                    on: flag(&value["on"])?,
                    from: time(&value["from"])?,
                    to: time(&value["to"])?,
                }
            }
            "notify.showCode" => self.notify.show_code = flag(value)?,
            "notify.copyCode" => self.notify.copy_code = flag(value)?,
            "signature" => {
                let email = address(&value["email"])?;
                let text = signature(&value["text"])?;
                let others = self
                    .signatures
                    .keys()
                    .filter(|k| !k.eq_ignore_ascii_case(&email))
                    .count();
                if !text.is_empty() && others >= MAX_ENTRIES {
                    return Err("Too many signatures".into());
                }
                self.signatures
                    .retain(|k, _| !k.eq_ignore_ascii_case(&email));
                if !text.is_empty() {
                    self.signatures.insert(email, text);
                }
            }
            "downloads" => {
                let dir = path_text(value)?;
                if !dir.is_empty() && !Path::new(&dir).is_dir() {
                    return Err("That folder does not exist".into());
                }
                self.downloads = dir;
            }
            "linger" => self.linger = linger(value)?,
            "bar.hidden" => self.bar.hidden = addresses(value)?,
            other => return Err(format!("Unknown setting {other}")),
        }
        Ok(())
    }

    /// Drops what belongs to a removed account.
    pub fn forget(&mut self, email: &str) {
        let other = |e: &String| !e.eq_ignore_ascii_case(email);
        self.signatures.retain(|e, _| other(e));
        self.notify.off.retain(other);
        self.bar.hidden.retain(other);
    }

    /// Where attachments are saved: the chosen folder while it exists.
    pub fn download_dir(&self) -> PathBuf {
        let dir = Path::new(&self.downloads);
        if dir.is_absolute() && dir.is_dir() {
            dir.to_path_buf()
        } else {
            config::download_dir()
        }
    }

    pub fn linger(&self) -> Duration {
        Duration::from_secs(60 * self.linger)
    }

    pub fn notify_off(&self, email: &str) -> bool {
        self.notify
            .off
            .iter()
            .any(|e| e.eq_ignore_ascii_case(email))
    }
}

/// "" or an absolute path.
fn path_text(value: &Value) -> Result<String, String> {
    let dir = value.as_str().ok_or("Choose a folder")?;
    if dir.is_empty() {
        return Ok(String::new());
    }
    if !Path::new(dir).is_absolute()
        || dir.len() > MAX_PATH_BYTES
        || dir.chars().any(char::is_control)
    {
        return Err("Choose a folder by its full path".into());
    }
    Ok(dir.into())
}

fn read_bounded(path: &Path) -> Option<String> {
    // Non-blocking, so a FIFO in place of the file cannot stall the reader.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= MAX_FILE_BYTES).then_some(text)
}

fn take<T>(field: &mut T, value: Result<T, String>) {
    if let Ok(value) = value {
        *field = value;
    }
}

fn flag(value: &Value) -> Result<bool, String> {
    value.as_bool().ok_or_else(|| "Expected on or off".into())
}

fn one_of(value: &Value, allowed: &[&str]) -> Result<String, String> {
    value
        .as_str()
        .filter(|v| allowed.contains(v))
        .map(String::from)
        .ok_or_else(|| format!("Choose one of: {}", allowed.join(", ")))
}

fn font(value: &Value) -> Result<String, String> {
    let name = value.as_str().ok_or("The font must be a name")?;
    if name.chars().count() > MAX_FONT_CHARS || name.chars().any(char::is_control) {
        return Err(format!(
            "A font name has at most {MAX_FONT_CHARS} characters"
        ));
    }
    Ok(name.into())
}

fn linger(value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .filter(|m| LINGER_MINUTES.contains(m))
        .ok_or_else(|| "Choose 0, 10 or 30 minutes".into())
}

/// "HH:MM" to minutes since midnight.
fn time(value: &Value) -> Result<u32, String> {
    let bad = || "Times are written as HH:MM, from 00:00 to 23:59".to_string();
    let text = value.as_str().ok_or_else(bad)?;
    let (h, m) = text.split_once(':').ok_or_else(bad)?;
    let part = |p: &str, max: u32| {
        (p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit()))
            .then(|| p.parse::<u32>().ok())
            .flatten()
            .filter(|n| *n < max)
    };
    match (part(h, 24), part(m, 60)) {
        (Some(h), Some(m)) => Ok(h * 60 + m),
        _ => Err(bad()),
    }
}

fn hhmm<S: Serializer>(minutes: &u32, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&format!("{:02}:{:02}", minutes / 60 % 24, minutes % 60))
}

/// Plain text without control characters other than newlines.
fn signature(value: &Value) -> Result<String, String> {
    let text: String = value
        .as_str()
        .ok_or("The signature must be text")?
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect();
    if text.chars().count() > MAX_SIGNATURE_CHARS {
        return Err(format!(
            "A signature has at most {MAX_SIGNATURE_CHARS} characters"
        ));
    }
    Ok(text)
}

fn address(value: &Value) -> Result<String, String> {
    value
        .as_str()
        .filter(|e| !e.chars().any(char::is_control) && e.parse::<lettre::Address>().is_ok())
        .map(String::from)
        .ok_or_else(|| "Expected an email address".into())
}

fn addresses(value: &Value) -> Result<Vec<String>, String> {
    let list = value
        .as_array()
        .ok_or("Expected a list of email addresses")?;
    if list.len() > MAX_ENTRIES {
        return Err("Too many addresses".into());
    }
    let mut out: Vec<String> = Vec::new();
    for item in list {
        let email = address(item)?;
        if !out.iter().any(|e| e.eq_ignore_ascii_case(&email)) {
            out.push(email);
        }
    }
    Ok(out)
}

/// The valid addresses of a list read from the file.
fn lenient_addresses(value: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for email in value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| address(v).ok())
    {
        if out.len() < MAX_ENTRIES && !out.iter().any(|e| e.eq_ignore_ascii_case(&email)) {
            out.push(email);
        }
    }
    out
}

/// Action ids come from the window's key table: short ASCII names.
fn action_id(action: &str) -> Result<String, String> {
    let ok = !action.is_empty()
        && action.len() <= MAX_KEY_CHARS
        && action
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    ok.then(|| action.to_string())
        .ok_or_else(|| format!("Unknown action {action:?}"))
}

/// At most three keys, each one key name with an optional "Shift+".
fn key_list(value: &Value) -> Result<Vec<String>, String> {
    let list = value.as_array().ok_or("Expected a list of keys")?;
    if list.len() > MAX_KEYS_PER_ACTION {
        return Err(format!(
            "An action takes at most {MAX_KEYS_PER_ACTION} keys"
        ));
    }
    list.iter()
        .map(|key| {
            let key = key.as_str().ok_or("Expected a key name")?;
            let name = key.strip_prefix("Shift+").unwrap_or(key);
            let single = name.chars().count() == 1 || !name.contains('+');
            let ok = !name.is_empty()
                && key.chars().count() <= MAX_KEY_CHARS
                && single
                && !name.chars().any(|c| c.is_control() || c.is_whitespace());
            ok.then(|| key.to_string())
                .ok_or_else(|| format!("{key:?} is not a single key"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn missing_file_gives_defaults() {
        let dir = TempDir::new();
        let settings = Settings::load_from(&dir.path().join("settings.json"));
        assert_eq!(settings, Settings::default());
        let value = json!(settings);
        assert_eq!(value["markRead"], "open");
        assert_eq!(value["remoteImages"], "ask");
        assert_eq!(value["linger"], 10);
        assert_eq!(value["openOnMove"], true);
        assert_eq!(
            value["reading"],
            json!({"font": "", "size": "m", "spacing": "normal", "density": "comfortable"})
        );
        assert_eq!(value["v"], 1);
        assert_eq!(value["keys"], json!({}));
        assert_eq!(value["signatures"], json!({}));
        assert_eq!(value["bar"], json!({"hidden": []}));
        assert_eq!(
            value["notify"],
            json!({"off": [], "quiet": {"on": false, "from": "22:00", "to": "08:00"},
                   "showCode": true, "copyCode": false})
        );
        assert_eq!(value["downloads"], "");
    }

    #[test]
    fn bad_values_fall_back_to_defaults() {
        let dir = TempDir::new();
        let path = dir.path().join("settings.json");
        let file = json!({
            "v": 1,
            "linger": 7,
            "markRead": 5,
            "remoteImages": "always",
            "reading": {"size": "huge", "font": "f".repeat(129), "spacing": "airy"},
            "keys": {"archive": "e", "trash": ["#", "Delete"]},
            "signatures": {"a@x.test": "s".repeat(2001), "b@x.test": "B\u{7}"},
            "notify": {"quiet": {"on": true, "from": "25:00", "to": "07:30"}},
            "zzz": 1
        });
        fs::write(&path, file.to_string()).unwrap();
        let s = Settings::load_from(&path);
        assert_eq!(s.linger, 10);
        assert_eq!(s.mark_read, "open");
        assert_eq!(s.reading.size, "m");
        assert_eq!(s.reading.font, "");
        assert!(!s.keys.contains_key("archive"));
        assert!(!s.signatures.contains_key("a@x.test"));
        // The valid neighbours of a bad value survive.
        assert_eq!(s.remote_images, "always");
        assert_eq!(s.reading.spacing, "airy");
        assert_eq!(s.keys["trash"], ["#", "Delete"]);
        assert_eq!(s.signatures["b@x.test"], "B");
        assert!(s.notify.quiet.on);
        assert_eq!(s.notify.quiet.from, 22 * 60);
        assert_eq!(s.notify.quiet.to, 7 * 60 + 30);

        fs::write(&path, "{not json").unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());

        let huge = format!(
            "{{\"linger\":30,\"downloads\":\"{}\"}}",
            " ".repeat(2 * 1024 * 1024)
        );
        fs::write(&path, huge).unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());

        fs::write(&path, "[1, 2]").unwrap();
        assert_eq!(Settings::load_from(&path), Settings::default());
    }

    #[test]
    fn apply_validates() {
        let dir = TempDir::new();
        let mut s = Settings::default();
        assert!(s.apply("linger", &json!(30)).is_ok());
        assert_eq!(s.linger, 30);
        assert_eq!(s.linger(), Duration::from_secs(30 * 60));
        assert!(s.apply("linger", &json!(5)).is_err());
        assert_eq!(s.linger, 30, "a rejected value leaves the old one");
        assert!(s.apply("markRead", &json!("delay")).is_ok());
        assert_eq!(s.mark_read, "delay");
        assert!(s.apply("markRead", &json!("never")).is_ok());
        assert_eq!(s.mark_read, "never");
        assert!(s.apply("markRead", &json!("sometimes")).is_err());
        assert_eq!(s.mark_read, "never");
        assert!(s.apply("downloads", &json!("relative/dir")).is_err());
        assert!(
            s.apply("downloads", &json!(dir.path().join("missing")))
                .is_err()
        );
        assert!(s.apply("downloads", &json!(dir.path())).is_ok());
        assert_eq!(s.download_dir(), dir.path());
        assert!(s.apply("downloads", &json!("")).is_ok());
        assert_eq!(s.download_dir(), config::download_dir());

        let quiet = json!({"on": true, "from": "22:00", "to": "07:30"});
        assert!(s.apply("notify.quiet", &quiet).is_ok());
        assert!(s.notify.quiet.on);
        assert_eq!(s.notify.quiet.from, 1320);
        assert_eq!(s.notify.quiet.to, 450);
        assert_eq!(json!(&s)["notify"]["quiet"], quiet);
        let late = json!({"on": true, "from": "25:00", "to": "07:30"});
        assert!(s.apply("notify.quiet", &late).is_err());
        assert_eq!(s.notify.quiet.from, 1320);

        let sig = json!({"email": "a@x.test", "text": "R\u{7}\nH"});
        assert!(s.apply("signature", &sig).is_ok());
        assert_eq!(s.signatures["a@x.test"], "R\nH");
        let long = json!({"email": "a@x.test", "text": "s".repeat(2001)});
        assert!(s.apply("signature", &long).is_err());
        assert!(
            s.apply("signature", &json!({"email": "a@x.test", "text": ""}))
                .is_ok()
        );
        assert!(!s.signatures.contains_key("a@x.test"));

        assert!(s.apply("keys", &json!({"archive": ["Shift+e"]})).is_ok());
        assert_eq!(s.keys["archive"], ["Shift+e"]);
        assert!(
            s.apply("keys", &json!({"archive": ["a", "b", "c", "d"]}))
                .is_err()
        );
        assert!(
            s.apply("keys", &json!({"archive": ["k".repeat(33)]}))
                .is_err()
        );
        assert!(s.apply("keys", &json!({"archive": ["Ctrl+e"]})).is_err());
        assert_eq!(s.keys["archive"], ["Shift+e"]);
        assert!(s.apply("keys", &json!({})).is_ok());
        assert!(s.keys.is_empty());

        assert!(s.apply("reading.font", &json!("Noto Serif")).is_ok());
        assert!(s.apply("reading.font", &json!("f".repeat(129))).is_err());
        assert!(s.apply("reading.size", &json!("xl")).is_ok());
        assert!(s.apply("reading.size", &json!("huge")).is_err());
        assert!(s.apply("reading.spacing", &json!("compact")).is_ok());
        assert!(s.apply("reading.density", &json!("compact")).is_ok());
        assert!(s.apply("openOnMove", &json!(false)).is_ok());
        assert!(s.apply("openOnMove", &json!("no")).is_err());
        assert!(s.apply("remoteImages", &json!("always")).is_ok());
        assert!(s.apply("notify.off", &json!(["a@x.test"])).is_ok());
        assert!(s.notify_off("a@x.test"));
        assert!(!s.notify_off("b@x.test"));
        assert!(s.apply("notify.off", &json!(["not an address"])).is_err());
        assert!(s.apply("notify.showCode", &json!(false)).is_ok());
        assert!(s.apply("notify.copyCode", &json!(true)).is_ok());
        assert!(s.apply("bar.hidden", &json!(["a@x.test"])).is_ok());
        assert_eq!(s.bar.hidden, ["a@x.test"]);

        assert!(s.apply("theme", &json!("dark")).is_err());
    }

    #[test]
    fn save_round_trips_private() {
        let dir = TempDir::new();
        let path = dir.path().join("omamail").join("settings.json");
        let mut s = Settings::default();
        s.apply("linger", &json!(0)).unwrap();
        s.apply(
            "notify.quiet",
            &json!({"on": true, "from": "23:15", "to": "06:00"}),
        )
        .unwrap();
        s.apply("signature", &json!({"email": "a@x.test", "text": "Rəvan"}))
            .unwrap();
        s.apply("keys", &json!({"trash": ["#", "Delete"]})).unwrap();
        s.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path), s);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"from\": \"23:15\""), "{text}");
    }

    #[test]
    fn every_mark_read_choice_loads_back() {
        let dir = TempDir::new();
        let path = dir.path().join("settings.json");
        for choice in ["open", "delay", "never"] {
            let mut s = Settings::default();
            s.apply("markRead", &json!(choice)).unwrap();
            s.save_to(&path).unwrap();
            assert_eq!(Settings::load_from(&path).mark_read, choice);
        }
        fs::write(&path, json!({"markRead": "never"}).to_string()).unwrap();
        assert_eq!(Settings::load_from(&path).mark_read, "never");
    }

    #[test]
    fn forget_drops_an_accounts_entries() {
        let mut s = Settings::default();
        s.apply("signature", &json!({"email": "a@x.test", "text": "A"}))
            .unwrap();
        s.apply("signature", &json!({"email": "b@x.test", "text": "B"}))
            .unwrap();
        s.apply("notify.off", &json!(["a@x.test", "b@x.test"]))
            .unwrap();
        s.apply("bar.hidden", &json!(["b@x.test", "a@x.test"]))
            .unwrap();
        s.forget("a@x.test");
        assert_eq!(s.signatures.keys().collect::<Vec<_>>(), ["b@x.test"]);
        assert_eq!(s.notify.off, ["b@x.test"]);
        assert_eq!(s.bar.hidden, ["b@x.test"]);
    }

    #[test]
    fn missing_download_dir_falls_back() {
        let dir = TempDir::new();
        let target = dir.path().join("Mail");
        fs::create_dir(&target).unwrap();
        let mut s = Settings::default();
        s.apply("downloads", &json!(target)).unwrap();
        assert_eq!(s.download_dir(), target);
        fs::remove_dir(&target).unwrap();
        assert_eq!(s.download_dir(), config::download_dir());
    }
}
