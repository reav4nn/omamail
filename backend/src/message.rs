use crate::images;
use crate::mailbox::{Person, display_text, is_format_char, people};
use crate::otp;
use crate::sanitize::{clean_html_resolved, clean_html_with, is_hidden_style, percent_decode, text_to_html};
use mail_parser::{Encoding, Message, MessageParser, MessagePart, MimeHeaders, PartType};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Serialize)]
pub struct Attachment {
    pub index: usize,
    pub name: String,
    pub size: usize,
    pub mime: String,
}

#[derive(Serialize)]
pub struct View {
    pub uid: u32,
    pub subject: String,
    pub from: Vec<Person>,
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    pub timestamp: i64,
    pub html: String,
    pub remote_images: usize,
    pub images_loaded: bool,
    pub attachments: Vec<Attachment>,
}

#[derive(Serialize)]
pub struct Draft {
    pub to: String,
    pub cc: String,
    /// Only a saved draft that is being edited has one.
    pub bcc: String,
    pub subject: String,
    pub body: String,
    pub in_reply_to: String,
    pub references: String,
    pub attachments: Vec<String>,
    /// A saved draft written elsewhere with formatting, of which the
    /// composer keeps only the text.
    pub formatted: bool,
}

const MAX_HTML_BYTES: usize = 256 * 1024;
const MAX_INLINE_IMAGES: usize = 40;
const MAX_INLINE_BYTES: usize = 5 * 1024 * 1024;
const MAX_INLINE_BATCH_BYTES: usize = 16 * 1024 * 1024;

pub fn parse(raw: &[u8]) -> Option<Message<'_>> {
    MessageParser::default().parse(raw)
}

fn mime_of(part: &MessagePart) -> String {
    part.content_type()
        .map(|ct| match ct.subtype() {
            Some(sub) => format!("{}/{}", ct.ctype(), sub).to_ascii_lowercase(),
            None => ct.ctype().to_ascii_lowercase(),
        })
        .unwrap_or_else(|| "application/octet-stream".into())
}

/// Bytes of an attachment part; a forwarded mail is returned whole. For
/// unencoded mail the parser points into the outer message, while for
/// Base64 and quoted-printable it retains the decoded message bytes.
fn part_bytes<'a>(raw: &'a [u8], part: &'a MessagePart) -> &'a [u8] {
    match &part.body {
        PartType::Message(_) if part.encoding == Encoding::None => raw
            .get(part.offset_body as usize..part.offset_end as usize)
            .unwrap_or_default(),
        PartType::Message(message) => message.raw_message.as_ref(),
        _ => part.contents(),
    }
}

/// Last path segment only, with control/format characters and leading dots
/// removed, so a crafted name like "../../.bashrc" cannot escape the
/// download folder or disguise its extension.
pub fn safe_filename(name: &str, fallback: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned = filename_text(base);
    let cleaned = trim_filename(&cleaned);
    if cleaned.is_empty() {
        return fallback.to_string();
    }
    if cleaned.chars().count() <= MAX_NAME_CHARS {
        return cleaned.to_string();
    }
    // Cut the stem, not the extension: a plain cut drops the real
    // extension and may end on one from the middle of the name. Without a
    // real (short) extension the cut ends in "…".
    let (stem, ext) = match cleaned.rfind('.') {
        Some(i) if i > 0 && cleaned.len() - i <= 16 => (&cleaned[..i], &cleaned[i..]),
        _ => (cleaned, ""),
    };
    let mark = if ext.is_empty() { "…" } else { "" };
    let keep = MAX_NAME_CHARS - ext.chars().count() - mark.chars().count();
    let stem: String = stem.chars().take(keep).collect();
    let stem = stem.trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    format!("{stem}{mark}{ext}")
}

const MAX_NAME_CHARS: usize = 180;

fn filename_text(name: &str) -> String {
    name.chars().filter(|c| !c.is_control() && !is_format_char(*c)).collect()
}

fn trim_filename(name: &str) -> &str {
    name.trim_start_matches(|c: char| c == '.' || c.is_whitespace()).trim_end()
}

fn attachment_name(part: &MessagePart, index: usize, mime: &str) -> String {
    let is_mail = matches!(part.body, PartType::Message(_)) || mime == "message/rfc822";
    if let Some(name) = part.attachment_name().filter(|name| !is_mail || !name.trim().is_empty()) {
        return safe_filename(name, &format!("attachment-{}", index + 1));
    }
    if is_mail {
        // A subject is not a path: "Invoice 3/2026" must not be cut to "2026".
        let subject = match &part.body {
            PartType::Message(m) => m.subject().unwrap_or_default(),
            _ => "",
        };
        let subject = filename_text(&subject.replace(['/', '\\'], "-"));
        let subject = trim_filename(&subject);
        if subject.is_empty() {
            return "message.eml".to_string();
        }
        return safe_filename(&format!("{subject}.eml"), "message.eml");
    }
    let ext = mime_guess::get_mime_extensions_str(mime).and_then(|e| e.first().copied()).unwrap_or("bin");
    format!("attachment-{}.{ext}", index + 1)
}

fn content_id(part: &MessagePart) -> Option<String> {
    part.content_id().map(|id| id.trim().trim_matches(['<', '>']).to_string())
}

/// The part a `cid:` link names. RFC 2392: "cid:logo%40x" is <logo@x>, but
/// some senders write the escaped form in both places.
fn part_for<'a, 'b>(parts: &'a HashMap<String, InlinePart<'b>>, cid: &str) -> Option<&'a InlinePart<'b>> {
    parts.get(cid).or_else(|| parts.get(&percent_decode(cid)?))
}

/// The web addresses in List-Unsubscribe: `<https://…>, <mailto:…>`.
fn list_unsubscribe(msg: &Message) -> Vec<String> {
    msg.header_raw("List-Unsubscribe")
        .map(|raw| {
            raw.split(',')
                .filter_map(|part| part.trim().strip_prefix('<')?.split_once('>').map(|(url, _)| url.trim()))
                .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
                .map(|url| url.replace(['\r', '\n', ' ', '\t'], ""))
                .take(4)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(any(test, feature="demo"))]
pub fn render(raw: &[u8], uid: u32, load_images: bool) -> View {
    render_for(raw, uid, load_images, None)
}

pub fn render_for(raw: &[u8], uid: u32, load_images: bool, account: Option<&str>) -> View {
    render_with_cache(raw, uid, load_images, account, None)
}

fn render_with_cache(
    raw: &[u8],
    uid: u32,
    load_images: bool,
    account: Option<&str>,
    cache_root: Option<&Path>,
) -> View {
    let Some(msg) = parse(raw) else {
        return View {
            uid,
            subject: String::new(),
            from: vec![],
            to: vec![],
            cc: vec![],
            timestamp: 0,
            html: text_to_html(&String::from_utf8_lossy(raw)),
            remote_images: 0,
            images_loaded: false,
            attachments: vec![],
        };
    };

    // html5ever's tree builder is quadratic in nesting depth: a few hundred
    // KB of crafted nesting would stall the backend for minutes. Gmail clips
    // mail at 102 KB, so anything far above that is shown as text instead.
    let html_part = msg.html_bodies().find(|p| p.is_text_html()).filter(|p| p.len() <= MAX_HTML_BYTES);
    // Inline parts the reader shows are left out of the attachment list, by
    // index: another part may carry the same Content-ID.
    let (html, remote_images, images_loaded, shown) = match html_part.and_then(|p| p.text_contents()) {
        Some(source) => {
            let unsubscribe = list_unsubscribe(&msg);
            match account {
                Some(id) => {
                    let cache_base = cache_root
                        .map(Path::to_path_buf)
                        .unwrap_or_else(crate::config::cache_dir);
                    let parts = if source.to_ascii_lowercase().contains("cid:") {
                        collect_inline_parts(&msg)
                    } else {
                        HashMap::new()
                    };
                    let mut inline_dir: Option<PathBuf> = None;
                    let mut written: HashMap<String, PathBuf> = HashMap::new();
                    let mut count = 0usize;
                    let mut batch_bytes = 0usize;
                    let first = clean_html_resolved(
                        source,
                        |cid| {
                            if let Some(existing) = written.get(cid) {
                                return Some(existing.clone());
                            }
                            let part = part_for(&parts, cid)?;
                            if count >= MAX_INLINE_IMAGES
                                || batch_bytes.saturating_add(part.bytes.len()) > MAX_INLINE_BATCH_BYTES
                            {
                                return None;
                            }
                            if inline_dir.is_none() {
                                inline_dir = crate::config::ensure_private_dir(
                                    &cache_base,
                                    &format!("accounts/{id}/inline"),
                                )
                                .ok();
                            }
                            let dir = inline_dir.as_ref()?;
                            let digest: String = Sha256::digest(part.bytes)
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect();
                            let path = dir.join(format!("{digest}.{}", part.ext));
                            if let Ok(meta) = std::fs::symlink_metadata(&path) && meta.is_file() {
                                crate::config::touch(&path);
                            } else if crate::config::write_private(&path, part.bytes).is_err() {
                                return None;
                            }
                            count += 1;
                            batch_bytes += part.bytes.len();
                            written.insert(cid.to_string(), path.clone());
                            Some(path)
                        },
                        None,
                        &unsubscribe,
                    );
                    let shown_parts = |cids: Vec<String>| -> Vec<usize> {
                        cids.iter().filter_map(|cid| part_for(&parts, cid).map(|p| p.index)).collect()
                    };
                    let inline_keep: HashSet<PathBuf> = first
                        .inline_shown
                        .iter()
                        .filter_map(|cid| written.get(cid).cloned())
                        .collect();
                    if load_images && !first.remote_images.is_empty() && cache_root.is_none() {
                        let fetched = images::fetch_all(id, &first.remote_images, &inline_keep);
                        let second = clean_html_with(source, &written, Some(&fetched), &unsubscribe);
                        (second.html, first.remote_images.len(), true, shown_parts(second.inline_shown))
                    } else {
                        if !inline_keep.is_empty() {
                            let base = cache_base.join("accounts").join(id);
                            crate::config::prune_cache(
                                &[&base.join("inline"), &base.join("images")],
                                &inline_keep,
                                crate::config::IMAGE_CACHE_BYTES,
                                crate::config::IMAGE_CACHE_FILES,
                            );
                        }
                        (first.html, first.remote_images.len(), false, shown_parts(first.inline_shown))
                    }
                }
                None => {
                    let first = clean_html_with(source, &HashMap::new(), None, &unsubscribe);
                    (first.html, first.remote_images.len(), false, vec![])
                }
            }
        }
        None => {
            // Converts an HTML-only (or oversized HTML) body to text.
            let text = body_text(&msg);
            (text_to_html(&text), 0, false, vec![])
        }
    };

    let attachments = msg
        .attachments()
        .enumerate()
        .filter(|(index, _)| !shown.contains(index))
        .map(|(index, part)| {
            let mime = mime_of(part);
            Attachment {
                index,
                name: attachment_name(part, index, &mime),
                size: part_bytes(raw, part).len(),
                mime,
            }
        })
        .collect();

    View {
        uid,
        subject: display_text(msg.subject().unwrap_or_default()),
        from: people(msg.from()),
        to: people(msg.to()),
        cc: people(msg.cc()),
        timestamp: msg.date().map(|d| d.to_timestamp()).unwrap_or(0),
        html,
        remote_images,
        images_loaded,
        attachments,
    }
}

struct InlinePart<'a> {
    /// Position in `msg.attachments()`, as the attachment list numbers it.
    index: usize,
    bytes: &'a [u8],
    ext: &'static str,
}

fn collect_inline_parts<'a>(msg: &'a Message<'a>) -> HashMap<String, InlinePart<'a>> {
    let mut parts = HashMap::new();
    for (index, part) in msg.attachments().enumerate() {
        let Some(id) = content_id(part) else { continue };
        let mime = mime_of(part);
        if !matches!(
            mime.as_str(),
            "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/bmp"
        ) {
            continue;
        }
        let bytes = part.contents();
        if bytes.is_empty() || bytes.len() > MAX_INLINE_BYTES {
            continue;
        }
        let Ok(kind) = imagesize::image_type(bytes) else { continue };
        let ext = match kind {
            imagesize::ImageType::Png => "png",
            imagesize::ImageType::Jpeg => "jpg",
            imagesize::ImageType::Gif => "gif",
            imagesize::ImageType::Webp => "webp",
            imagesize::ImageType::Bmp => "bmp",
            _ => continue,
        };
        let Ok(size) = imagesize::blob_size(bytes) else { continue };
        if !crate::sanitize::valid_image_size(size) {
            continue;
        }
        parts.entry(id).or_insert(InlinePart { index, bytes, ext });
    }
    parts
}

/// The one-time code in a mail with this subject. The plain text and the
/// HTML are both looked at: now and then only one of them has the code.
pub fn find_code(subject: &str, raw: &[u8]) -> Option<String> {
    let msg = parse(raw)?;
    let plain = msg.text_bodies().find_map(|p| match &p.body {
        PartType::Text(text) => Some(text.to_string()),
        _ => None,
    });
    let html = msg.html_bodies().find_map(|p| match &p.body {
        PartType::Html(html) => Some(html_text(html)),
        _ => None,
    });
    let bodies: Vec<&str> = plain.iter().chain(&html).map(String::as_str).collect();
    otp::find_code(subject, &bodies)
}

fn body_text(msg: &Message) -> String {
    match msg.text_part(0).map(|p| &p.body) {
        Some(PartType::Html(html)) => html_text(html),
        _ => msg.body_text(0).map(|t| t.into_owned()).unwrap_or_default(),
    }
}

/// Stands for the edge of a block while HTML becomes text.
const EDGE: char = '\u{e000}';

/// The parser's own conversion ends a line at `<br>` and `</p>` only, which
/// glues list items, table cells and lines written as `<div>`s together.
fn html_text(html: &str) -> String {
    let mut marked = String::with_capacity(html.len() + html.len() / 8);
    let mut rest = html;
    // Looked for once only, or a mail of nothing but "<!--" takes forever.
    let mut unclosed = false;
    while let Some(open) = rest.find('<') {
        let tag = &rest[open + 1..];
        // A comment ends at "-->", whatever tags it names.
        if !unclosed && tag.starts_with("!--") {
            if let Some(end) = tag[1..].find("-->") {
                marked.push_str(&rest[..open]);
                rest = &tag[1 + end + 3..];
                continue;
            }
            unclosed = true;
        }
        let closing = tag.starts_with('/');
        let name = &tag[usize::from(closing)..];
        let name = &name[..name.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(name.len())];
        // A tag starts with a letter: "I <3 you" is text.
        if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
            marked.push_str(&rest[..=open]);
            rest = tag;
            continue;
        }
        // Nothing in these is text, whatever attributes the tag has. (The
        // parser skips them only when it has none.)
        if !closing && ["style", "script", "title", "template"].iter().any(|n| name.eq_ignore_ascii_case(n)) {
            marked.push_str(&rest[..open]);
            rest = after_element(tag, name);
            continue;
        }
        // A quote that never closes holds the rest of the mail, as in HTML.
        let Some(end) = start_tag_end(tag) else {
            marked.push_str(&rest[..open]);
            rest = "";
            break;
        };
        // The reader removes hidden elements (preheaders, teasers), so a
        // reply or forward must not quote them either.
        if !closing && hides(&tag[name.len()..end]) {
            marked.push_str(&rest[..open]);
            let is = |names: &[&str]| names.iter().any(|n| name.eq_ignore_ascii_case(n));
            rest = if is(&["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]) {
                &tag[end + 1..]
            } else {
                after_open(&tag[end + 1..], name)
            };
            continue;
        }
        // The text converter ends a tag at any '>', so one in a quoted value
        // must not reach it.
        marked.push_str(&rest[..=open]);
        marked.extend(tag[..end].chars().map(|c| if c == '<' || c == '>' { ' ' } else { c }));
        marked.push('>');
        rest = &tag[end + 1..];
        match name.to_ascii_lowercase().as_str() {
            "li" if !closing => marked.extend([EDGE, '-', ' ']),
            "td" | "th" if closing => marked.push(' '),
            "address" | "article" | "blockquote" | "center" | "dd" | "div" | "dl" | "dt" | "footer" | "h1" | "h2" | "h3"
            | "h4" | "h5" | "h6" | "header" | "hr" | "li" | "main" | "ol" | "p" | "pre" | "section" | "table" | "tr" | "ul" => {
                marked.push(EDGE);
            }
            _ => {}
        }
    }
    marked.push_str(rest);

    // An edge ends the line it is on, a line break ends any, and at most one
    // empty line is kept in a row.
    let mut text = String::with_capacity(marked.len());
    let (mut line_empty, mut blank, mut space) = (true, false, false);
    for c in mail_parser::decoders::html::html_to_text(&marked).chars() {
        match c {
            EDGE | '\n' => {
                if !line_empty {
                    text.push('\n');
                } else if c == '\n' {
                    blank = !text.is_empty();
                }
                (line_empty, space) = (true, false);
            }
            ' ' | '\t' | '\r' | '\u{a0}' => space = !line_empty,
            _ => {
                if blank {
                    text.push('\n');
                }
                if space {
                    text.push(' ');
                }
                text.push(c);
                (line_empty, blank, space) = (false, false, false);
            }
        }
    }
    text
}

/// Where the tag after its '<' ends: the first '>' outside a quoted
/// attribute value, as HTML reads it (`<div title="a>b" hidden>`). An '='
/// with no attribute name before it starts a name, not a value.
fn start_tag_end(tag: &str) -> Option<usize> {
    let bytes = tag.as_bytes();
    // Past the tag's own name ("/p", "div").
    let mut i = tag.find(|c: char| c.is_ascii_whitespace() || c == '>' || (c == '/' && !tag.starts_with(c))).unwrap_or(tag.len());
    // Whether an attribute name was read that a value may follow.
    let mut named = false;
    while i < bytes.len() {
        match bytes[i] {
            b'>' => return Some(i),
            b'=' if named => {
                i += 1;
                while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
                    i += 1;
                }
                match bytes.get(i) {
                    Some(&q @ (b'"' | b'\'')) => i += 2 + tag[i + 1..].find(q as char)?,
                    // Unquoted, a quote is just a character in the value.
                    _ => {
                        while bytes.get(i).is_some_and(|&b| b != b'>' && !b.is_ascii_whitespace()) {
                            i += 1;
                        }
                    }
                }
                named = false;
            }
            b'/' => {
                named = false;
                i += 1;
            }
            b if b.is_ascii_whitespace() => i += 1,
            _ => {
                named = true;
                i += 1;
            }
        }
    }
    None
}

/// Whether a start tag's attributes (`attrs`, after its name) hide the
/// element, as the reader judges it: a `hidden` attribute, or a style that
/// hides it.
fn hides(attrs: &str) -> bool {
    let mut rest = attrs;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if rest.is_empty() {
            return false;
        }
        let len = rest.find(|c: char| c.is_whitespace() || c == '=' || c == '/').unwrap_or(rest.len());
        if len == 0 {
            rest = &rest[1..];
            continue;
        }
        let name = &rest[..len];
        rest = rest[len..].trim_start();
        let mut value = "";
        if let Some(v) = rest.strip_prefix('=') {
            let v = v.trim_start();
            (value, rest) = match v.chars().next() {
                Some(q @ ('"' | '\'')) => v[1..].split_once(q).unwrap_or((&v[1..], "")),
                _ => v.split_at(v.find(char::is_whitespace).unwrap_or(v.len())),
            };
        }
        if name.eq_ignore_ascii_case("hidden") || (name.eq_ignore_ascii_case("style") && is_hidden_style(value)) {
            return true;
        }
    }
}

/// What follows the end of the `name` element whose start tag came just
/// before `html`; nothing when it never ends. A `<p>`, list item or table
/// part may leave out its end tag, so it also ends where HTML ends it.
fn after_open<'a>(html: &'a str, name: &str) -> &'a str {
    let name = name.to_ascii_lowercase();
    // What holds elements like this one: inside another of these, the tags
    // that would end this one belong to that.
    let holders: &[&str] = match name.as_str() {
        "li" => &["ul", "ol"],
        "dt" | "dd" => &["dl"],
        "tr" | "td" | "th" => &["table"],
        "option" => &["select"],
        "p" => &[],
        _ => &[name.as_str()],
    };
    let mut depth = 0;
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        let from = &rest[lt..];
        let tag = &from[1..];
        rest = tag;
        let closing = tag.starts_with('/');
        let inner = &tag[usize::from(closing)..];
        let len = inner.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(inner.len());
        let other = inner[..len].to_ascii_lowercase();
        if depth == 0 {
            if closing && other == name {
                return tag.split_once('>').map_or("", |(_, after)| after);
            }
            if ends_unclosed(&name, &other, closing) {
                return from;
            }
        }
        if holders.contains(&other.as_str()) {
            depth = if closing { depth - 1 } else { depth + 1 };
        }
    }
    ""
}

/// Whether the tag `other` ends an open `name` that has no end tag.
fn ends_unclosed(name: &str, other: &str, closing: bool) -> bool {
    match (name, closing) {
        // Blocks don't fit in a paragraph, and one that closes was around it.
        ("p", _) => [
            "address", "article", "aside", "blockquote", "center", "dd", "details", "div", "dl", "dt", "fieldset", "figure",
            "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "li", "main", "nav", "ol", "p", "pre",
            "section", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul",
        ]
        .contains(&other),
        ("li", false) => other == "li",
        ("li", true) => ["ul", "ol"].contains(&other),
        ("dt" | "dd", false) => ["dt", "dd"].contains(&other),
        ("dt" | "dd", true) => other == "dl",
        ("td" | "th", false) => ["td", "th", "tr", "tbody", "thead", "tfoot"].contains(&other),
        ("td" | "th", true) => ["tr", "tbody", "thead", "tfoot", "table"].contains(&other),
        ("tr", false) => ["tr", "tbody", "thead", "tfoot"].contains(&other),
        ("tr", true) => ["tbody", "thead", "tfoot", "table"].contains(&other),
        ("option", false) => ["option", "optgroup"].contains(&other),
        ("option", true) => ["optgroup", "select"].contains(&other),
        _ => false,
    }
}

/// What follows the closing tag of `name`; nothing when it is never closed.
fn after_element<'a>(html: &'a str, name: &str) -> &'a str {
    html.match_indices("</")
        .map(|(at, _)| &html[at + 2..])
        .find(|tag| tag.get(..name.len()).is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .and_then(|tag| tag.split_once('>'))
        .map_or("", |(_, rest)| rest)
}

/// (file name, bytes) of the attachment at `index` in `render`'s numbering.
pub fn attachment(raw: &[u8], index: usize) -> Option<(String, Vec<u8>)> {
    let msg = parse(raw)?;
    let part = msg.attachments().nth(index)?;
    let mime = mime_of(part);
    Some((attachment_name(part, index, &mime), part_bytes(raw, part).to_vec()))
}

/// Every attachment, for forwarding.
pub fn all_attachments(raw: &[u8]) -> Vec<(String, String, Vec<u8>)> {
    let Some(msg) = parse(raw) else { return vec![] };
    msg.attachments()
        .enumerate()
        .map(|(i, part)| {
            let mime = mime_of(part);
            (attachment_name(part, i, &mime), mime, part_bytes(raw, part).to_vec())
        })
        .collect()
}

/// Recipient list as editable text. Display names come from the sender, so
/// they are quoted: `Evil <a@x>, b@y` must stay one name, not two recipients.
fn format_people(list: &[Person]) -> String {
    list.iter()
        .map(|p| {
            let name: String = p.name.chars().filter(|c| !c.is_control() && *c != '"' && *c != '\\').collect();
            if name.trim().is_empty() { p.email.clone() } else { format!("\"{name}\" <{}>", p.email) }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Addresses a reply can go to. The parser keeps a crafted `<a@x, b@y>` as
/// one address; written into the recipient field it would become two
/// recipients, or with a name break the field. Anything that is not exactly
/// one address is left out (sending could not use it either).
fn deliverable(list: Vec<Person>) -> Vec<Person> {
    list.into_iter().filter(|p| p.email.parse::<lettre::Address>().is_ok()).collect()
}

fn prefixed(subject: &str, prefix: &str) -> String {
    let lower = subject.trim_start().to_ascii_lowercase();
    if lower.starts_with(&format!("{}:", prefix.to_ascii_lowercase())) {
        subject.to_string()
    } else {
        format!("{prefix}: {subject}")
    }
}

/// `<id>` for In-Reply-To and References. The parser keeps a folded id
/// ("<abc\r\n def@x>") with its line break, which sending refuses, so the
/// reply could not be sent at all; an id is one token or it is left out.
fn thread_id(id: &str) -> Option<String> {
    let valid = !id.is_empty() && !id.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>'));
    valid.then(|| format!("<{id}>"))
}

/// A saved draft as it was typed, to go on with it.
fn edit(raw: &[u8], msg: &Message, text: &str) -> Draft {
    let field = |list: Option<&mail_parser::Address>| format_people(&deliverable(people(list)));
    let ids = |header: &mail_parser::HeaderValue| -> String {
        let one = header.as_text().map(|r| vec![r]);
        let list = header.as_text_list().map(|l| l.iter().map(|r| r.as_ref()).collect()).or(one).unwrap_or_default();
        list.into_iter().filter_map(thread_id).collect::<Vec<_>>().join(" ")
    };
    let body = text.replace("\r\n", "\n");
    Draft {
        to: field(msg.to()),
        cc: field(msg.cc()),
        bcc: field(msg.bcc()),
        subject: display_text(msg.subject().unwrap_or_default()),
        body: body.strip_suffix('\n').unwrap_or(&body).to_string(),
        in_reply_to: ids(msg.in_reply_to()),
        references: ids(msg.references()),
        attachments: all_attachments(raw).into_iter().map(|(name, _, _)| name).collect(),
        formatted: msg.parts.iter().any(|p| matches!(p.body, mail_parser::PartType::Html(_))),
    }
}

/// `mode`: "reply", "reply_all", "forward", or "edit" for a saved draft.
/// `me` is left out of recipients.
pub fn draft(raw: &[u8], mode: &str, me: &str) -> Option<Draft> {
    let msg = parse(raw)?;
    let from = people(msg.from());
    let reply_to = deliverable(people(msg.reply_to()));
    let to = people(msg.to());
    let cc = deliverable(people(msg.cc()));
    // An encoded word can decode to a line break or a bidi override; the
    // reader drops them, and so must the subject field and forward header.
    let subject = &display_text(msg.subject().unwrap_or_default());
    let date = msg.date().map(|d| d.to_rfc822()).unwrap_or_default();
    let text = body_text(&msg);
    if mode == "edit" {
        return Some(edit(raw, &msg, &text));
    }
    let not_me = |p: &&Person| !p.email.eq_ignore_ascii_case(me) && !p.email.is_empty();

    let message_id = msg.message_id().and_then(thread_id).unwrap_or_default();
    let mut references: Vec<String> = msg
        .references()
        .as_text_list()
        .map(|l| l.iter().filter_map(|r| thread_id(r)).collect())
        .or_else(|| msg.references().as_text().map(|r| thread_id(r).into_iter().collect()))
        .or_else(|| msg.in_reply_to().as_text().map(|r| thread_id(r).into_iter().collect()))
        .unwrap_or_default();
    if !message_id.is_empty() {
        references.push(message_id.clone());
    }

    if mode == "forward" {
        let header = format!(
            "\n\n---------- Forwarded message ----------\nFrom: {}\nDate: {}\nSubject: {}\nTo: {}\n\n",
            format_people(&from),
            date,
            subject,
            format_people(&to)
        );
        return Some(Draft {
            to: String::new(),
            cc: String::new(),
            bcc: String::new(),
            formatted: false,
            subject: prefixed(subject, "Fwd"),
            body: header + &text,
            in_reply_to: String::new(),
            references: String::new(),
            attachments: all_attachments(raw).into_iter().map(|(name, _, _)| name).collect(),
        });
    }

    let to = deliverable(to);
    let mut primary = if reply_to.is_empty() { deliverable(from.clone()) } else { reply_to };
    // Replying to your own sent mail goes to its recipients, not to you.
    if !primary.is_empty() && primary.iter().all(|p| p.email.eq_ignore_ascii_case(me)) {
        let others: Vec<Person> = to.iter().filter(not_me).cloned().collect();
        // A note to self has no one else to answer.
        if !others.is_empty() {
            primary = others;
        }
    }
    let (to_list, cc_list): (Vec<Person>, Vec<Person>) = if mode == "reply_all" {
        let mut to_all: Vec<Person> = Vec::new();
        for p in primary.iter().chain(to.iter()).filter(not_me) {
            if !to_all.iter().any(|t| t.email.eq_ignore_ascii_case(&p.email)) {
                to_all.push(p.clone());
            }
        }
        let cc_all: Vec<Person> = cc
            .iter()
            .filter(not_me)
            .filter(|p| !to_all.iter().any(|t| t.email.eq_ignore_ascii_case(&p.email)))
            .cloned()
            .collect();
        (to_all, cc_all)
    } else {
        (primary, vec![])
    };

    let who = from.first().map(|p| if p.name.is_empty() { p.email.clone() } else { p.name.clone() }).unwrap_or_default();
    let quoted: String = text.lines().map(|l| if l.starts_with('>') { format!(">{l}\n") } else { format!("> {l}\n") }).collect();
    Some(Draft {
        to: format_people(&to_list),
        cc: format_people(&cc_list),
        bcc: String::new(),
        formatted: false,
        subject: prefixed(subject, "Re"),
        body: format!("\n\nOn {date}, {who} wrote:\n{quoted}"),
        in_reply_to: message_id,
        references: references.join(" "),
        attachments: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIL: &[u8] = b"From: Ali <ali@example.az>\r\n\
To: me@gmail.com, Leyla <leyla@example.az>\r\n\
Cc: Me Again <ME@gmail.com>, Rauf <rauf@example.az>\r\n\
Subject: =?UTF-8?B?R8O2csO8xZ8=?=\r\n\
Message-ID: <abc@example.az>\r\n\
References: <root@example.az>\r\n\
Date: Fri, 16 Oct 2026 10:00:00 +0400\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=b\r\n\
\r\n\
--b\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>Salam <img src=\"https://t.example/p.gif\"></p><script>x</script>\r\n\
--b\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"../../evil/.bashrc\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0=\r\n\
--b--\r\n";

    fn plain_text(raw: &[u8]) -> String {
        body_text(&parse(raw).unwrap())
    }

    fn html_mail(html: &str) -> Vec<u8> {
        format!("From: a@example.test\r\nMIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}").into_bytes()
    }

    #[test]
    fn html_blocks_become_lines_of_text() {
        for (html, text) in [
            ("<p>Settle:</p><ul><li>One</li><li class=x>Two</li></ul><p>Bye</p>", "Settle:\n- One\n- Two\nBye"),
            ("<div>Hi,</div><div><br></div><div><div>see <b>you</b></div></div>soon", "Hi,\n\nsee you\nsoon"),
            ("<h1>Order</h1><table><tr><td>Tea</td><td>2</td></tr><tr><td>Jam</td><td>1</td></tr></table>", "Order\nTea 2\nJam 1"),
            ("one<br><br><br><br>two", "one\n\ntwo"),
            ("a &lt; b <i>and</i> c<!-- <div>no</div> --><style>div</style>", "a < b and c"),
            ("<style type=\"text/css\">p > a { color: red }</style><p>Hi</p><SCRIPT async>if (a<b) {}</SCRIPT >there", "Hi\nthere"),
            ("<!-- <title> goes here --><p>Dear Sam</p><!-->and<!-- <style> --> all", "Dear Sam\nand all"),
            ("<p>Hi</p><!-- <b>never</b> closed", "Hi"),
            ("<title lang=en>Mail</title>Hello<style media=print>never closed", "Hello"),
        ] {
            assert_eq!(plain_text(&html_mail(html)).trim(), text, "{html}");
        }
        assert_eq!(plain_text(b"From: a@example.test\r\nContent-Type: text/plain\r\n\r\na <div>\n\n\n\nb"), "a <div>\n\n\n\nb");
    }

    #[test]
    fn replies_and_forwards_leave_out_what_the_reader_hides() {
        for (html, text) in [
            ("<div style=\"display:none;max-height:0\">Preview text</div><p>Hello</p>", "Hello"),
            ("<div style=\"display: none\"><div>nested</div>more</div><p>Hi</p>", "Hi"),
            ("<span hidden>x</span>Hi <span HIDDEN=\"until-found\">y</span>there", "Hi there"),
            ("<table><tr><td style='opacity:0'>teaser</td><td>Shown</td></tr></table>", "Shown"),
            ("<div style=display:none>a</div><p style=\"color:red\">Kept</p>", "Kept"),
            ("<p>One <img hidden src=x>two<br hidden>three</p>", "One twothree"),
            ("<meta hidden><p hidden>unclosed<p>Next<li hidden>a<li>b", "Next\n- b"),
            ("<p>Before</p><div hidden>never closed<p>rest", "Before"),
            // No end tag: it ends with what is around it, or at the next block.
            ("<p hidden>teaser<div>Hello</div>", "Hello"),
            ("<div><p hidden>teaser</div>Hello", "Hello"),
            ("<table><tr><td hidden>x</tr></table>Hello", "Hello"),
            ("<table><tr hidden><td>x</table>Hello", "Hello"),
            ("<ul><li hidden>x</ul>Hello", "Hello"),
            ("<dl><dt hidden>x<dd>Shown</dl>", "Shown"),
            // A table or list inside a hidden cell or item is hidden with it.
            ("<table><tr><td hidden><table><tr><td>Preview</td></tr></table>more</td><td>Shown</td></tr></table>", "Shown"),
            ("<ul><li hidden>a<ul><li>b</li></ul>c</li><li>Shown</li></ul>", "- Shown"),
        ] {
            assert_eq!(plain_text(&html_mail(html)).trim(), text, "{html}");
        }
        let raw = html_mail("<div style=\"display:none\">Preview text</div><p>Visible</p>");
        for mode in ["reply", "forward"] {
            let body = draft(&raw, mode, "me@example.test").unwrap().body;
            assert!(body.contains("Visible") && !body.contains("Preview"), "{mode}: {body}");
        }
    }

    #[test]
    fn a_quoted_angle_bracket_does_not_end_a_hidden_tag() {
        for html in [
            "<div title=\"a>b\" style=\"display:none\">Preview text</div><p>Hello</p>",
            "<span data-x='>' hidden>Preview text</span><p>Hello</p>",
            "<p title = \"1 > 0\">Hello</p>",
            "<p>Hello</p><div title=\"x><div hidden>Preview text</div>",
            "<p a=b\"c>Hello</p><span hidden title=\">\">Preview text</span>",
            "<p =\" a=\">\" hidden>Preview text</p><p>Hello</p>",
            "<html><head lang=\"en\"><body><p>Hello</p>",
        ] {
            let raw = html_mail(html);
            assert!(!render(&raw, 1, false).html.contains("Preview"), "reader: {html}");
            assert_eq!(plain_text(&raw).trim(), "Hello", "{html}");
        }
        for (html, text) in [
            // Not a tag: an unclosed quote after it does not hide the rest.
            ("<p>I <3 cats=\" and dogs</p><p>Rest</p>", "I\nRest"),
            ("<div =\"a>\" hidden>Shown</div>", "\" hidden>Shown"),
        ] {
            assert_eq!(plain_text(&html_mail(html)).trim(), text, "{html}");
        }
    }

    #[test]
    fn a_code_is_found_however_its_digits_are_laid_out() {
        let code = |html: &str| find_code("Your verification code", &html_mail(html));
        let cells: String = "483920".chars().map(|d| format!("<td>{d}</td>")).collect();
        assert_eq!(code(&format!("<p>Your code is:</p><table><tr>{cells}</tr></table>")).as_deref(), Some("483920"));
        assert_eq!(code("<div>Your code</div><div>483920</div><div>Thanks</div>").as_deref(), Some("483920"));
        assert_eq!(code("<p>No code here</p>"), None);
        assert_eq!(code("<p>Your order is confirmed</p><table><tr><td>2</td><td>500</td></tr></table>"), None);
        assert_eq!(code("<p>Confirm: 1 2 3</p>"), None);
        let own_cells = |digits: &str| digits.chars().map(|d| format!("<td>{d}</td>")).collect::<String>();
        let table = |digits: &str, after: &str| format!("<p>Your code is:</p><table><tr>{}</tr></table>{after}", own_cells(digits));
        assert_eq!(code(&table("483920", "<p>5 minutes left</p>")).as_deref(), Some("483920"));
        assert_eq!(code(&table("483-920", "")).as_deref(), Some("483920"));
        assert_eq!(code("<p>Your code is:</p><div>4</div><div>8</div><div>3</div><div>9</div>").as_deref(), Some("4839"));
        // A scale to rate something on is no code.
        assert_eq!(code(&table("12345", "")), None);
    }

    #[test]
    fn an_unclosed_tag_does_not_make_text_slow() {
        let started = std::time::Instant::now();
        plain_text(&html_mail(&"<div".repeat(500_000)));
        plain_text(&html_mail(&"< ".repeat(500_000)));
        plain_text(&html_mail(&"<!--".repeat(500_000)));
        plain_text(&html_mail(&"<div hidden><div>".repeat(200_000)));
        plain_text(&html_mail(&"<p hidden>x".repeat(200_000)));
        plain_text(&html_mail(&"<td hidden><table>".repeat(200_000)));
        plain_text(&html_mail(&format!("<div style=\"{}", " ".repeat(1_000_000))));
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn list_unsubscribe_keeps_web_addresses_only() {
        let raw = b"From: a@b.az\r\nList-Unsubscribe: <mailto:u@b.az?subject=x>,\r\n <https://b.az/u?a=1&b=2>\r\nSubject: x\r\n\r\nhi";
        let msg = parse(raw).unwrap();
        assert_eq!(list_unsubscribe(&msg), vec!["https://b.az/u?a=1&b=2".to_string()]);
    }

    #[test]
    fn renders_sanitized_view() {
        let view = render(MAIL, 7, false);
        assert_eq!(view.subject, "Görüş");
        assert_eq!(view.from[0].email, "ali@example.az");
        assert!(view.html.contains("Salam") && !view.html.contains("script"), "{}", view.html);
        assert_eq!(view.remote_images, 1);
        assert_eq!(view.attachments.len(), 1);
        assert_eq!(view.attachments[0].name, "bashrc");
        assert_eq!(attachment(MAIL, 0).unwrap().1, b"%PDF-");
    }

    #[test]
    fn reply_all_skips_me_and_threads() {
        let d = draft(MAIL, "reply_all", "me@gmail.com").unwrap();
        assert_eq!(d.to, "\"Ali\" <ali@example.az>, \"Leyla\" <leyla@example.az>");
        assert_eq!(d.cc, "\"Rauf\" <rauf@example.az>");
        assert_eq!(d.subject, "Re: Görüş");
        assert_eq!(d.in_reply_to, "<abc@example.az>");
        assert_eq!(d.references, "<root@example.az> <abc@example.az>");
    }

    #[test]
    fn reply_to_own_mail_goes_to_its_recipients() {
        let mail = b"From: Me <me@gmail.com>\r\nTo: Ali <ali@x.az>, Me <me@gmail.com>\r\nCc: Ali <ALI@x.az>\r\nSubject: s\r\nIn-Reply-To: <p@x.az>\r\n\r\nbody\r\n";
        let d = draft(mail, "reply_all", "me@gmail.com").unwrap();
        assert_eq!(d.to, "\"Ali\" <ali@x.az>");
        assert_eq!(d.cc, "");
        assert_eq!(d.references, "<p@x.az>");
    }

    #[test]
    fn crafted_display_names_stay_one_recipient() {
        let list = vec![
            Person { name: "Evil <x@a.az>, y@b.az".into(), email: "real@z.az".into() },
            Person { name: "Q\"uote".into(), email: "q@z.az".into() },
            Person { name: "Rauf M. Məmmədov".into(), email: "r@z.az".into() },
        ];
        let text = format_people(&list);
        let parsed = crate::send::parse_recipients(&text).unwrap();
        let emails: Vec<String> = parsed.iter().map(|m| m.email.to_string()).collect();
        assert_eq!(emails, vec!["real@z.az", "q@z.az", "r@z.az"], "{text}");
    }

    #[test]
    fn crafted_addresses_add_no_recipients() {
        // The parser keeps "a@x.az, evil@e.az" as one address; written out
        // bare it would be two recipients, and with a name it breaks the
        // whole field.
        let mail = b"From: <a@x.az, evil@e.az>\r\nReply-To: Ali <ali@x.az>, Z <z@x.az; evil@e.az>\r\n\
To: me@gmail.com, <b@x.az,evil@e.az>, Leyla <leyla@x.az>\r\nCc: R <r@x.az evil@e.az>\r\nSubject: s\r\n\r\nbody\r\n";
        let emails = |field: &str| -> Vec<String> {
            crate::send::parse_recipients(field).unwrap().iter().map(|m| m.email.to_string()).collect()
        };
        let d = draft(mail, "reply", "me@gmail.com").unwrap();
        assert_eq!(emails(&d.to), vec!["ali@x.az"], "{}", d.to);
        let d = draft(mail, "reply_all", "me@gmail.com").unwrap();
        assert_eq!(emails(&d.to), vec!["ali@x.az", "leyla@x.az"], "{}", d.to);
        assert_eq!(emails(&d.cc), Vec::<String>::new(), "{}", d.cc);
        let lone = b"From: <a@x.az, evil@e.az>\r\nTo: me@gmail.com\r\nSubject: s\r\n\r\nbody\r\n";
        let d = draft(lone, "reply", "me@gmail.com").unwrap();
        assert!(!d.to.contains("evil"), "{}", d.to);
    }

    #[test]
    fn forward_keeps_attachments() {
        let d = draft(MAIL, "forward", "me@gmail.com").unwrap();
        assert_eq!(d.subject, "Fwd: Görüş");
        assert!(d.to.is_empty() && d.in_reply_to.is_empty());
        assert_eq!(d.attachments, vec!["bashrc"]);
    }

    #[test]
    fn unnamed_attached_mail_uses_a_safe_subject_and_keeps_the_eml_extension() {
        use crate::test_support::attached_mail;

        let long_subject = "報".repeat(200);
        let truncated = format!("{}.eml", "報".repeat(176));
        for (subject, expected) in [
            ("Report", "Report.eml"),
            ("Invoice 3/2026", "Invoice 3-2026.eml"),
            ("a\\b", "a-b.eml"),
            ("../../.draft", "-..-.draft.eml"),
            ("", "message.eml"),
            (" . . ", "message.eml"),
            (long_subject.as_str(), truncated.as_str()),
        ] {
            let inner = format!("From: sender@example.test\r\nSubject: {subject}\r\n\r\nBody");
            let mail = attached_mail("", &inner);
            let raw = mail.as_bytes();
            assert_eq!(render(raw, 1, false).attachments[0].name, expected);
            assert_eq!(attachment(raw, 0).unwrap().0, expected);
        }
    }

    #[test]
    fn named_attached_mail_still_uses_the_sanitized_explicit_filename() {
        use crate::test_support::attached_mail;

        let inner = "From: sender@example.test\r\nSubject: Invoice 3/2026\r\n\r\nBody";
        let named = attached_mail("Content-Disposition: attachment; filename=\"../.report.txt\"\r\n", inner);
        assert_eq!(attachment(named.as_bytes(), 0).unwrap().0, "report.txt");
        let unnamed = attached_mail("Content-Disposition: attachment; filename=\"\"\r\n", inner);
        assert_eq!(attachment(unnamed.as_bytes(), 0).unwrap().0, "Invoice 3-2026.eml");
    }

    #[test]
    fn encoded_subject_line_breaks_stay_out_of_drafts() {
        // "Invoice\r\nFrom: CEO <ceo@bank.az>" plus a bidi override, hidden
        // in an encoded word: the header itself has no line break.
        let mail = b"From: Ali <ali@x.az>\r\nTo: me@gmail.com\r\n\
Subject: =?UTF-8?B?SW52b2ljZQ0KRnJvbTogQ0VPIDxjZW9AYmFuay5hej7igK4=?=\r\n\r\nbody\r\n";
        assert_eq!(render(mail, 1, false).subject, "InvoiceFrom: CEO <ceo@bank.az>");
        let reply = draft(mail, "reply", "me@gmail.com").unwrap();
        assert_eq!(reply.subject, "Re: InvoiceFrom: CEO <ceo@bank.az>");
        // The reply must still be sendable: send refuses a subject with a line break.
        assert!(!reply.subject.contains(['\r', '\n']), "{:?}", reply.subject);
        let fwd = draft(mail, "forward", "me@gmail.com").unwrap();
        assert_eq!(fwd.subject, "Fwd: InvoiceFrom: CEO <ceo@bank.az>");
        // The quoted header block gains no forged "From:" line.
        assert_eq!(fwd.body.lines().filter(|l| l.starts_with("From:")).count(), 1, "{}", fwd.body);
    }

    #[test]
    fn encoded_line_separators_stay_out_of_headers_and_drafts() {
        // U+2028 and U+2029 are not control characters, but Qt lays them out
        // as line breaks even in plain text: "Invoice", then a forged
        // "From: CEO <ceo@bank.az>" line under the subject.
        let mail = b"From: =?UTF-8?B?QWxp4oCpQmFuayBTdXBwb3J0?= <ali@x.az>\r\nTo: me@gmail.com\r\n\
Subject: =?UTF-8?B?SW52b2ljZeKAqEZyb206IENFTyA8Y2VvQGJhbmsuYXo+?=\r\n\r\nbody\r\n";
        let view = render(mail, 1, false);
        assert_eq!(view.subject, "InvoiceFrom: CEO <ceo@bank.az>");
        assert_eq!(view.from[0].name, "AliBank Support");
        let reply = draft(mail, "reply", "me@gmail.com").unwrap();
        assert_eq!(reply.subject, "Re: InvoiceFrom: CEO <ceo@bank.az>");
        let fwd = draft(mail, "forward", "me@gmail.com").unwrap();
        assert!(!fwd.body.contains(['\u{2028}', '\u{2029}']), "{:?}", fwd.body);
    }

    #[test]
    fn oversized_html_is_shown_as_text_quickly() {
        let depth = 60_000;
        let body = "<div>x".repeat(depth) + &"</div>".repeat(depth);
        let mail = format!("Subject: big\r\nContent-Type: text/html\r\n\r\n<p>Hello <b>there</b></p>{body}\r\n");
        let started = std::time::Instant::now();
        let view = render(mail.as_bytes(), 1, false);
        assert!(started.elapsed().as_secs() < 2, "took {:?}", started.elapsed());
        assert!(view.html.contains("Hello") && !view.html.contains("<b>"), "{}", &view.html[..200]);
    }

    #[test]
    fn unreferenced_images_stay_attachments() {
        // The HTML names a cid (a signature logo whose part is missing), and
        // the attached photo carries a Content-ID it never references.
        let mail = b"Subject: photos\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=b\r\n\
\r\n\
--b\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>See attached</p><img src=\"cid:logo@x\">\r\n\
--b\r\n\
Content-Type: image/jpeg\r\n\
Content-ID: <photo@x>\r\n\
Content-Disposition: attachment; filename=\"photo.jpg\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
/9j/4AAQ\r\n\
--b--\r\n";
        let view = render(mail, 1, false);
        let names: Vec<&str> = view.attachments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["photo.jpg"]);
    }

    #[test]
    fn only_visible_valid_inline_images_hit_disk() {
        use base64::{Engine, engine::general_purpose::STANDARD};

        let dir = crate::test_support::TempDir::new();
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&4u32.to_be_bytes());
        png.extend_from_slice(&2u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let valid_b64 = STANDARD.encode(&png);
        let corrupt_b64 = STANDARD.encode(b"not a png");

        let mut hidden_png = png.clone();
        hidden_png[19] = 9;
        let hidden_b64 = STANDARD.encode(&hidden_png);
        let mut unref_png = png.clone();
        unref_png[19] = 7;
        let unref_b64 = STANDARD.encode(&unref_png);
        let mut huge_png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        huge_png.extend_from_slice(&1u32.to_be_bytes());
        huge_png.extend_from_slice(&4_294_967_295u32.to_be_bytes());
        huge_png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let huge_b64 = STANDARD.encode(&huge_png);

        let mail = format!(
            "Subject: inline\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n\
--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
<p>Hi</p><img src=\"cid:visible@x\"><div style=\"display:none\"><img src=\"cid:hidden@x\"></div><img src=\"cid:corrupt@x\"><img src=\"cid:huge@x\">\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <visible@x>\r\nContent-Disposition: inline; filename=\"visible.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{valid_b64}\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <hidden@x>\r\nContent-Disposition: inline; filename=\"hidden.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{hidden_b64}\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <unref@x>\r\nContent-Disposition: attachment; filename=\"unref.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{unref_b64}\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <corrupt@x>\r\nContent-Disposition: inline; filename=\"corrupt.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{corrupt_b64}\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <huge@x>\r\nContent-Disposition: inline; filename=\"huge.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{huge_b64}\r\n\
--b--\r\n"
        );

        let view = render_with_cache(mail.as_bytes(), 1, false, Some("acct1"), Some(dir.path()));
        let inline_dir = dir.path().join("accounts/acct1/inline");
        let files: Vec<_> = std::fs::read_dir(&inline_dir).unwrap().collect();
        assert_eq!(files.len(), 1);
        assert!(view.html.contains("width=\"4\" height=\"2\""), "{}", view.html);
        let names: Vec<&str> = view.attachments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["hidden.png", "unref.png", "corrupt.png", "huge.png"]);
    }

    #[test]
    fn a_shown_image_hides_only_its_own_part_when_content_ids_repeat() {
        use base64::{Engine, engine::general_purpose::STANDARD};

        let dir = crate::test_support::TempDir::new();
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&4u32.to_be_bytes());
        png.extend_from_slice(&2u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let png_b64 = STANDARD.encode(&png);
        // The logo is shown; a contract and a second image reuse its
        // Content-ID and must still be listed for saving.
        let mail = format!(
            "Subject: contract\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n\
--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hi</p><img src=\"cid:logo@x\">\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <logo@x>\r\nContent-Disposition: inline; filename=\"logo.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{png_b64}\r\n\
--b\r\nContent-Type: application/pdf\r\nContent-ID: <logo@x>\r\nContent-Disposition: attachment; filename=\"contract.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0=\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <logo@x>\r\nContent-Disposition: attachment; filename=\"scan.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{png_b64}\r\n\
--b--\r\n"
        );

        let view = render_with_cache(mail.as_bytes(), 1, false, Some("acct1"), Some(dir.path()));
        assert!(view.html.contains("width=\"4\" height=\"2\""), "{}", view.html);
        let listed: Vec<(usize, &str)> = view.attachments.iter().map(|a| (a.index, a.name.as_str())).collect();
        assert_eq!(listed, vec![(1, "contract.pdf"), (2, "scan.png")]);
    }

    #[test]
    fn percent_encoded_cid_links_show_their_image() {
        use base64::{Engine, engine::general_purpose::STANDARD};

        // RFC 2392: a cid: URL is the Content-ID with URL escapes, so
        // <logo@x> may be referenced as "cid:logo%40x".
        let dir = crate::test_support::TempDir::new();
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&4u32.to_be_bytes());
        png.extend_from_slice(&2u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let b64 = STANDARD.encode(&png);
        // Some senders put the escaped form in both places.
        for (id, link) in [("logo@x", "logo%40x"), ("image%20001@x", "image%20001@x"), ("bad%zz", "bad%zz")] {
            let mail = format!(
                "Subject: inline\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=b\r\n\r\n\
--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Hi</p><img src=\"cid:{link}\">\r\n\
--b\r\nContent-Type: image/png\r\nContent-ID: <{id}>\r\nContent-Disposition: inline; filename=\"logo.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{b64}\r\n\
--b--\r\n"
            );
            let view = render_with_cache(mail.as_bytes(), 1, false, Some("acct1"), Some(dir.path()));
            assert!(view.html.contains("width=\"4\" height=\"2\""), "{}", view.html);
            assert!(view.attachments.is_empty(), "{:?}", view.attachments.iter().map(|a| &a.name).collect::<Vec<_>>());
        }
    }

    #[test]
    fn filenames_cannot_escape() {
        assert_eq!(safe_filename("../../x/.ssh", "f"), "ssh");
        assert_eq!(safe_filename("a\\b\\c.txt", "f"), "c.txt");
        assert_eq!(safe_filename("..", "f"), "f");
        assert_eq!(safe_filename("ok\u{0}name.pdf", "f"), "okname.pdf");
        assert_eq!(safe_filename("invoice\u{202E}fdp.exe", "f"), "invoicefdp.exe");
        // Dots and spaces in turn: no pass may leave a hidden name behind.
        assert_eq!(safe_filename(". .bashrc", "f"), "bashrc");
        assert_eq!(safe_filename(" . . .profile ", "f"), "profile");
        assert_eq!(safe_filename(". .", "f"), "f");
        assert_eq!(safe_filename(".\u{3000}.config", "f"), "config");
        assert_eq!(prefixed("RE: x", "Re"), "RE: x");
    }

    #[test]
    fn long_filenames_keep_their_extension() {
        let long = format!("{}.pdf", "Quarterly report ".repeat(12).trim_end());
        let name = safe_filename(&long, "f");
        assert!(name.starts_with("Quarterly report") && name.ends_with("Quarte.pdf") && name.chars().count() == 180, "{name}");
        // The cut must not land on an extension from the middle of the name.
        let inner = format!("{}.pdf{}", "a".repeat(176), "b".repeat(40));
        let name = safe_filename(&inner, "f");
        assert!(name.ends_with('…') && !name.contains(".pdf") && name.chars().count() <= 180, "{name}");
        let tight = format!("{}.exe", "c".repeat(200));
        let name = safe_filename(&tight, "f");
        assert!(name.ends_with("c.exe") && name.chars().count() == 180, "{name}");
        let exact = format!("{}.txt", "d".repeat(176));
        assert_eq!(safe_filename(&exact, "f"), exact);
    }

    #[test]
    fn folded_message_ids_do_not_block_replies() {
        // Sending refuses In-Reply-To and References with line breaks, so a
        // reply to this mail could not be sent at all.
        let mail = b"From: Ali <ali@x.az>\r\nTo: me@gmail.com\r\nSubject: s\r\n\
Message-ID: <abc\r\n def@x.az>\r\n\
References: <root@x.az>\r\n <mid\r\n\tdle@x.az>\r\n\r\nbody\r\n";
        let d = draft(mail, "reply", "me@gmail.com").unwrap();
        assert!(!d.in_reply_to.contains(['\r', '\n']), "{:?}", d.in_reply_to);
        assert!(!d.references.contains(['\r', '\n']), "{:?}", d.references);
        assert_eq!(d.in_reply_to, "");
        assert_eq!(d.references, "<root@x.az>");
    }
}
