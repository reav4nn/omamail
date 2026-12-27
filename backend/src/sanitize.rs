//! Untrusted mail HTML → the small rich-text subset Qt's TextEdit renders.
//!
//! Everything that could act on the reader is dropped: scripts, styles,
//! forms, event handlers, and every attribute not on the allowlist. Inline
//! styles go too, so mail follows the Omarchy theme instead of painting its
//! own background. Remote images are blocked unless the caller passes a map
//! of already-downloaded copies, so opening a mail never pings a tracker.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MAX_IMAGE_WIDTH: u32 = 560;
const MAX_IMAGE_DIMENSION: usize = 16_384;
const MAX_IMAGE_PIXELS: u64 = 64_000_000;

/// Rejects zero-area or absurdly large headers (e.g. crafted 4B-pixel PNG/BMP)
/// before caching or feeding them to Qt's layout engine.
pub fn valid_image_size(size: imagesize::ImageSize) -> bool {
    size.width > 0
        && size.height > 0
        && size.width <= MAX_IMAGE_DIMENSION
        && size.height <= MAX_IMAGE_DIMENSION
        && (size.width as u64).saturating_mul(size.height as u64) <= MAX_IMAGE_PIXELS
}

const TAGS: &[&str] = &[
    "a", "abbr", "b", "big", "blockquote", "br", "caption", "center", "cite", "code", "dd", "del", "div", "dl",
    "dt", "em", "h1", "h2", "h3", "h4", "h5", "h6", "hr", "i", "img", "ins", "kbd", "li", "ol", "p", "pre", "q",
    "s", "samp", "small", "span", "strike", "strong", "sub", "sup", "table", "tbody", "td", "tfoot", "th",
    "thead", "tr", "tt", "u", "ul", "var",
];
const DROP_WITH_CONTENT: &[&str] = &["script", "style", "title", "noscript", "template", "head", "svg", "math"];
/// Containers Qt has no use for. They are kept through cleaning so the
/// hidden marker can land on them (`<font hidden>`, `<section
/// style="display:none">`), then unwrapped; ammonia would unwrap them first
/// and their hidden content and images would show.
const UNWRAP: &[&str] = &[
    "acronym", "address", "article", "aside", "bdi", "bdo", "button", "data", "details", "dfn", "dialog",
    "fieldset", "figcaption", "figure", "font", "footer", "form", "header", "hgroup", "label", "legend", "main",
    "mark", "marquee", "menu", "nav", "nobr", "output", "picture", "rp", "rt", "ruby", "section", "summary", "time",
];
/// Marker the attribute filter leaves on elements the sender hid with CSS or
/// the `hidden` attribute (newsletter preheaders, tracking blocks), as the
/// value of `style` or `hidden`. Every other style is dropped, so once styles
/// are gone the hidden text would otherwise show up. No other kept attribute
/// can have this value: `href` needs a link scheme, the rest are numbers.
const HIDDEN: &str = "=\"display:none\"";
// Ammonia checks URL schemes before the filter can write this marker.
const REMOTE: &str = "omamail-remote:";
const INLINE: &str = "omamail-inline:";

pub struct Clean {
    pub html: String,
    /// Remote image URLs outside hidden elements, in document order.
    pub remote_images: Vec<String>,
    /// Keys of `inline` whose image is in `html`; the other parts are
    /// attachments the reader should list.
    pub inline_shown: Vec<String>,
}

/// `inline`: `cid:` reference (without the scheme) → file of the extracted part.
/// `remote`: remote URL → downloaded copy; `None` blocks all remote images.
#[cfg(test)]
pub fn clean_html(
    html: &str,
    inline: &HashMap<String, PathBuf>,
    remote: Option<&HashMap<String, PathBuf>>,
) -> Clean {
    clean_html_with(html, inline, remote, &[])
}

/// `unsubscribe`: the http(s) addresses of the mail's List-Unsubscribe
/// header. A link to one of them marks where the small print starts.
pub fn clean_html_with(
    html: &str,
    inline: &HashMap<String, PathBuf>,
    remote: Option<&HashMap<String, PathBuf>>,
    unsubscribe: &[String],
) -> Clean {
    clean_html_resolved(html, |cid| inline.get(cid).cloned(), remote, unsubscribe)
}

/// Like [`clean_html_with`], but resolves `cid:` attachments lazily after hidden
/// elements have been stripped so unreferenced or hidden inline images never
/// hit disk.
pub fn clean_html_resolved(
    html: &str,
    mut resolve_inline: impl FnMut(&str) -> Option<PathBuf>,
    remote: Option<&HashMap<String, PathBuf>>,
    unsubscribe: &[String],
) -> Clean {
    let candidates: Arc<Mutex<Vec<String>>> = Arc::default();
    let filter_candidates = Arc::clone(&candidates);
    let inline_candidates: Arc<Mutex<Vec<String>>> = Arc::default();
    let filter_inline = Arc::clone(&inline_candidates);

    let mut tag_attrs: HashMap<&str, HashSet<&str>> = HashMap::new();
    // Only attributes whose values the post-processing can trust: nothing
    // free-text (title, alt) that could carry tag-like characters.
    tag_attrs.insert("a", ["href"].into());
    tag_attrs.insert("img", ["src", "width"].into());
    tag_attrs.insert("td", ["colspan", "rowspan"].into());
    tag_attrs.insert("th", ["colspan", "rowspan"].into());
    tag_attrs.insert("ol", ["start"].into());

    let mut builder = ammonia::Builder::empty();
    builder
        .tags(TAGS.iter().chain(UNWRAP).copied().collect())
        .clean_content_tags(DROP_WITH_CONTENT.iter().copied().collect())
        .tag_attributes(tag_attrs)
        .url_schemes(["http", "https", "mailto", "cid"].into())
        .generic_attributes(["style", "hidden"].into())
        .url_relative(ammonia::UrlRelative::Deny)
        .link_rel(None)
        .strip_comments(true)
        .attribute_filter(move |tag, attr, value| -> Option<Cow<'_, str>> {
            match (tag, attr) {
                ("a", "href") => is_link(value).then_some(Cow::Borrowed(value)),
                ("img", "src") => {
                    if let Some(cid) = strip_scheme(value, "cid:") {
                        let cid = cid.trim().trim_matches(['<', '>']);
                        if cid.is_empty() {
                            return None;
                        }
                        // RFC 2392: "cid:logo%40x" names <logo@x>.
                        let cid = percent_decode(cid).unwrap_or_else(|| cid.to_string());
                        let mut list = filter_inline.lock().ok()?;
                        let index = list.len();
                        list.push(cid);
                        return Some(format!("{INLINE}{index}").into());
                    }
                    if is_web(value) {
                        let mut list = filter_candidates.lock().ok()?;
                        let index = list.len();
                        list.push(value.to_string());
                        return Some(format!("{REMOTE}{index}").into());
                    }
                    None
                }
                (_, "style") => is_hidden_style(value).then_some(Cow::Borrowed("display:none")),
                // Any value hides the element, "until-found" included.
                (_, "hidden") => Some(Cow::Borrowed("display:none")),
                (_, "width" | "colspan" | "rowspan" | "start") => {
                    let digits = value.trim().trim_end_matches("px");
                    digits.parse::<u32>().ok().filter(|n| *n <= 4000).map(|n| n.to_string().into())
                }
                _ => Some(Cow::Borrowed(value)),
            }
        });
    let cleaned = builder.clean(html).to_string();
    let candidates = candidates.lock().map(|mut list| std::mem::take(&mut *list)).unwrap_or_default();
    let inline_candidates = inline_candidates.lock().map(|mut list| std::mem::take(&mut *list)).unwrap_or_default();
    let (fitted, remote_images, resolved_inline) =
        fit_images(&unwrap(&remove_hidden(&cleaned)), &inline_candidates, &mut resolve_inline, &candidates, remote);
    let html = tidy(&fitted, unsubscribe);
    // Hidden elements and images that could not be sized are gone by now.
    // Parts with equal bytes share a file, so the cid must also have been used.
    let shown = image_sources(&html);
    let inline_shown = resolved_inline
        .into_iter()
        .filter(|(_, path)| shown.contains(&file_url(path)))
        .map(|(cid, _)| cid)
        .collect();
    Clean { html, remote_images, inline_shown }
}

/// Newsletters are built from dozens of nested layout tables, and Qt adds
/// spacing and padding to every one, so text drifts right in steps and
/// blocks float apart. Mail reads better as a plain flow: rows become
/// blocks, cells become inline runs, and the empty shells left behind by
/// blocked images and spacer cells are dropped.
fn tidy(html: &str, unsubscribe: &[String]) -> String {
    let html = html.replace([GAP, LEAF], "");
    collapse_spaces(&mark_footer(&trim_links(&rhythm(&place_gaps(&flatten(&html)))), unsubscribe))
}

/// Marks the end of a table that held other tables: a visual card or
/// section in the original layout, which gets a blank line after it.
const GAP: char = '\u{1}';
/// Marks the end of a table with no table inside: one piece of a card
/// (a name, a headline, a button). It separates, but adds no space.
const LEAF: char = '\u{2}';
/// The one blank between blocks; the reader's stylesheet sets its height.
const GAP_BLOCK: &str = "<p class=\"gap\">&nbsp;</p>";
/// Text a table needs to count as a card (see `is_card`).
const CARD_TEXT: usize = 24;
const SECTION_TEXT: usize = 120;
/// A table row this long is a section; list items in rows stay below it.
const ROW_TEXT: usize = 240;
/// A link or label this short after a card mark joins the card above.
const SHORT_PIECE: usize = 18;
/// Markup a short cell may hold and still be checked for a label.
const CELL_SCAN: usize = 4096;
/// Short cells whose text is all capitals are labels ("APP", "NEW").
const LABEL_MAX: usize = 24;

const EMPTYABLE: &[&str] = &[
    "a", "b", "big", "blockquote", "center", "div", "em", "h3", "h4", "i", "li", "ol", "p", "small", "span",
    "strong", "u", "ul",
];

/// Output name for tags that flatten() rewrites; None inside means the
/// tag disappears (table wrappers).
fn mapped(name: &str) -> Option<Option<&'static str>> {
    Some(match name {
        "table" | "tbody" | "thead" | "tfoot" => None,
        "tr" => Some("div"),
        "td" => Some("span"),
        "th" => Some("b"),
        // Every mail reads left-aligned in one column; centred blocks are
        // the sender's layout, not part of the message.
        "center" => Some("div"),
        // Qt sizes headings by level and ignores CSS for them, and mail h1s
        // are poster-sized; two smaller levels read calmer.
        "h1" | "h2" => Some("h3"),
        "h3" | "h4" | "h5" | "h6" => Some("h4"),
        _ => return None,
    })
}

struct Open {
    source: String,
    /// Element name in the output, None for vanished table wrappers.
    name: Option<String>,
    start: usize,
    content: bool,
    nbsp: bool,
    /// A table that holds a table with visible content.
    inner: bool,
    /// Visible text inside, counted as it passes (see `text_len`), so
    /// closing an element never rescans what it holds.
    text: usize,
}

/// One pass with a stack, linear in the input: flattens tables (marking each
/// table end with GAP) and drops elements left with nothing visible inside.
/// A `<p>&nbsp;</p>` outside the tables is a deliberate blank line (Outlook
/// writes them), so it becomes `<br>` instead.
fn flatten(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut stack: Vec<Open> = Vec::new();
    let mut cells = 0usize;
    let mut pre = 0usize;
    let mut rest = html;
    while !rest.is_empty() {
        let lt = rest.find('<').unwrap_or(rest.len());
        if lt > 0 {
            note_text(&rest[..lt], pre > 0, &mut stack);
            out.push_str(&rest[..lt]);
            rest = &rest[lt..];
            continue;
        }
        let Some(gt) = rest.find('>').map(|i| i + 1) else {
            out.push_str(rest);
            break;
        };
        let tag = &rest[..gt];
        rest = &rest[gt..];
        let closing = tag.starts_with("</");
        let source: String =
            tag.trim_start_matches(['<', '/']).chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if matches!(source.as_str(), "br" | "hr" | "img") {
            if let Some(top) = stack.last_mut() {
                top.content = true;
            }
            out.push_str(tag);
            continue;
        }
        if !closing {
            let start = out.len();
            let name = match mapped(&source) {
                Some(Some(to)) => {
                    out.push_str(&format!("<{to}>"));
                    Some(to.to_string())
                }
                Some(None) => None,
                None => {
                    out.push_str(tag);
                    Some(source.clone())
                }
            };
            if matches!(source.as_str(), "td" | "th") {
                cells += 1;
            }
            if source == "pre" {
                pre += 1;
            }
            stack.push(Open { source, name, start, content: false, nbsp: false, inner: false, text: 0 });
            continue;
        }
        // ammonia's output is balanced; anything unexpected passes through.
        if stack.last().is_none_or(|o| o.source != source) {
            out.push_str(tag);
            continue;
        }
        let open = stack.pop().expect("checked above");
        let cell = matches!(source.as_str(), "td" | "th");
        if cell {
            cells -= 1;
        }
        if source == "pre" {
            pre -= 1;
        }
        let kept = match &open.name {
            None => {
                if open.content && source == "table" {
                    out.push(if is_card(open.text, open.inner) { GAP } else { LEAF });
                    if let Some(outer) = stack.iter_mut().rev().find(|o| o.source == "table") {
                        outer.inner = true;
                    }
                }
                open.content
            }
            Some(name) if open.content || !EMPTYABLE.contains(&name.as_str()) => {
                // Only a short cell can be a label: longer ones are not scanned.
                if cell && open.content && open.text <= LABEL_MAX * 2 && out.len() - open.start <= CELL_SCAN {
                    inline_short_cell(&mut out, open.start);
                }
                out.push_str(&format!("</{name}>"));
                // A row with a paragraph's worth of text is a section of the
                // layout, spaced like a card.
                if source == "tr" && open.content && open.text >= ROW_TEXT {
                    out.push(GAP);
                }
                if cell {
                    out.push(' ');
                }
                true
            }
            Some(_) if open.nbsp && cells == 0 && matches!(source.as_str(), "p" | "div") => {
                out.truncate(open.start);
                out.push_str("<br>");
                true
            }
            Some(_) => {
                out.truncate(open.start);
                out.push(' ');
                // `<p><span>&nbsp;</span></p>`: the blank line belongs to the p.
                if open.nbsp && !cell && let Some(parent) = stack.last_mut() {
                    parent.nbsp = true;
                }
                false
            }
        };
        if let Some(parent) = stack.last_mut() {
            parent.text += open.text;
            if kept {
                parent.content = true;
            }
        }
    }
    out
}

/// Inside `<pre>` whitespace is content (indentation in highlighted code).
fn note_text(text: &str, in_pre: bool, stack: &mut [Open]) {
    let Some(top) = stack.last_mut() else { return };
    top.text += text_len(text);
    let visible = text.replace("&nbsp;", "").chars().any(|c| !c.is_whitespace() && c != '\u{a0}');
    if visible || (in_pre && !text.is_empty()) {
        top.content = true;
    } else if text.contains("&nbsp;") {
        top.nbsp = true;
    }
}

/// True when byte `i` falls inside an `&nbsp;` entity.
fn in_nbsp(text: &str, i: usize) -> bool {
    (i.saturating_sub(5)..=i).any(|s| text.get(s..).is_some_and(|t| t.starts_with("&nbsp;")))
}

/// One blank line per run of card ends that has visible content on both
/// sides; ends with nothing visible in between (nested tables closing
/// together, spacer tables) or at the very start or end produce nothing.
fn place_gaps(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut seen_content = false;
    let mut card = false;
    let mut rest = html;
    while let Some(c) = rest.chars().next() {
        match c {
            GAP | LEAF => {
                card |= c == GAP;
                let after = &rest[c.len_utf8()..];
                // A short piece after the mark (a "View" or "Read more"
                // link) belongs to the block above: the blank goes after it.
                if seen_content && has_content_before_next_gap(after) {
                    if starts_section(after) || (card && !short_piece(after)) {
                        out.push_str("<br>");
                        card = false;
                    } else if !short_piece(after) {
                        card = false;
                    }
                }
                rest = after;
            }
            '<' => {
                let end = rest.find('>').map(|e| e + 1).unwrap_or(rest.len());
                if rest.starts_with("<img") {
                    seen_content = true;
                }
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            }
            '&' if rest.starts_with("&nbsp;") => {
                out.push_str("&nbsp;");
                rest = &rest[6..];
            }
            _ => {
                if !c.is_whitespace() {
                    seen_content = true;
                }
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// The visible text up to the next gap mark is a button's worth or less,
/// and a card ends right after it: the last link of that card.
fn short_piece(rest: &str) -> bool {
    let Some(end) = rest.find([GAP, LEAF]) else { return false };
    let piece = &rest[..end];
    if text_len(piece) > SHORT_PIECE || !all_link(piece) {
        return false;
    }
    // Marks with nothing visible between them end together.
    let mut tail = &rest[end..];
    loop {
        if tail.starts_with(GAP) {
            return true;
        }
        tail = &tail[LEAF.len_utf8()..];
        match tail.find([GAP, LEAF]) {
            Some(n) if text_len(&tail[..n]) == 0 => tail = &tail[n..],
            _ => return false,
        }
    }
}

/// The piece up to the next gap mark opens a section: its first text is
/// not a link, and it has a title and a line under it in their own
/// paragraphs ("Job changes" over "6 people changed jobs last week").
fn starts_section(rest: &str) -> bool {
    let end = rest.find([GAP, LEAF]).unwrap_or(rest.len());
    let piece = &rest[..end];
    let blocks = piece.matches("<p>").count() + piece.matches("<h3>").count() + piece.matches("<h4>").count();
    if blocks < 2 {
        return false;
    }
    let first_text = piece
        .split('<')
        .enumerate()
        .find(|(i, part)| {
            let text = if *i == 0 { part } else { part.split_once('>').map_or("", |(_, t)| t) };
            text_len(text) > 0
        })
        .map(|(i, _)| i);
    let Some(first) = first_text else { return false };
    let before: String = piece.split('<').take(first + 1).collect::<Vec<_>>().join("<");
    before.matches("<a ").count() + before.matches("<a>").count() <= before.matches("</a>").count()
}

/// Every visible character is inside a link: a button, not a heading.
fn all_link(html: &str) -> bool {
    let mut depth = 0usize;
    let mut linked = false;
    let mut rest = html;
    while !rest.is_empty() {
        if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |e| e + 1);
            let tag = &rest[..end];
            if tag_name(tag) == "a" {
                if tag.starts_with("</") {
                    depth = depth.saturating_sub(1);
                } else {
                    depth += 1;
                }
            }
            rest = &rest[end..];
            continue;
        }
        let end = rest.find('<').unwrap_or(rest.len());
        if text_len(&rest[..end]) > 0 {
            if depth == 0 {
                return false;
            }
            linked = true;
        }
        rest = &rest[end..];
    }
    linked
}

fn has_content_before_next_gap(rest: &str) -> bool {
    let mut in_tag = false;
    let mut tag_start = 0;
    for (i, c) in rest.char_indices() {
        if in_tag {
            if c == '>' {
                in_tag = false;
                if rest[tag_start..i].starts_with("<img") {
                    return true;
                }
            }
            continue;
        }
        match c {
            GAP | LEAF => return false,
            '<' => {
                in_tag = true;
                tag_start = i;
            }
            c if c.is_whitespace() || in_nbsp(rest, i) => {}
            _ => return true,
        }
    }
    false
}

/// A table that reads as a card or section of its own: one holding other
/// tables with some text in them, or a single table with a paragraph's
/// worth. A name, a headline or a button alone is a piece of a card.
fn is_card(len: usize, inner: bool) -> bool {
    (inner && len >= CARD_TEXT) || len >= SECTION_TEXT
}

/// Visible characters, with each run of whitespace counted once.
fn text_len(html: &str) -> usize {
    visible_text(html).split_whitespace().map(|w| w.chars().count() + 1).sum()
}

/// A cell's content is laid out in a row in the mail, but its divs would
/// stack it here: "APP" over "CLI" over the feature they label. A short
/// cell is set inline instead, and one in capitals is marked as a label.
fn inline_short_cell(out: &mut String, start: usize) {
    let cell = &out[start..];
    // A cell holding a table is layout, not a label.
    if (!cell.contains("<div>") && !cell.contains("<p>")) || cell.contains([GAP, LEAF]) {
        return;
    }
    let text = visible_text(cell);
    let text = text.trim();
    if text.chars().count() > LABEL_MAX || cell.contains("<img") {
        return;
    }
    let mut inline = cell
        .replace("<div>", "<span>")
        .replace("</div>", "</span> ")
        .replace("<p>", "<span>")
        .replace("</p>", "</span> ");
    let letters: Vec<char> = text.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() >= 2 && letters.iter().all(|c| c.is_uppercase()) {
        inline = format!("<span class=\"label\">{inline}</span>");
    }
    out.truncate(start);
    out.push_str(&inline);
}

fn visible_text(html: &str) -> String {
    let mut text = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    text.replace("&nbsp;", " ").replace("&amp;", "&")
}

/// Tag name of `<x ...>` or `</x>`.
fn tag_name(tag: &str) -> &str {
    let name = tag.trim_start_matches(['<', '/']);
    let end = name.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(name.len());
    &name[..end]
}

/// Inline wrappers that show nothing by themselves.
const INLINE_QUIET: &[&str] = &["span", "b", "i", "u", "em", "strong", "small", "big"];
const BLOCKS: &[&str] = &["div", "p", "center", "h3", "h4", "ul", "ol", "li", "blockquote", "dl", "dt", "dd"];

/// Vertical rhythm. Mail spaces its blocks with stacks of `<br>`, empty
/// rows and spacer cells, and once tables are gone those stack up into
/// screens of nothing. Every run of blank lines that sits between blocks
/// becomes one blank of a fixed height; at the very start or end of the
/// mail it goes away. Line breaks inside running text stay, at most two
/// in a row.
fn rhythm(html: &str) -> String {
    #[derive(PartialEq)]
    enum Kind {
        Break,
        Block,
        Quiet,
        Content,
    }
    let mut tokens: Vec<(&str, Kind)> = Vec::new();
    let mut pre = 0usize;
    let mut rest = html;
    while !rest.is_empty() {
        let (token, after) = if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |e| e + 1);
            rest.split_at(end)
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            rest.split_at(end)
        };
        rest = after;
        let kind = if token.starts_with('<') {
            let name = tag_name(token);
            if name == "pre" {
                if token.starts_with("</") {
                    pre = pre.saturating_sub(1);
                } else {
                    pre += 1;
                }
            }
            if pre > 0 {
                Kind::Content
            } else if name == "br" {
                Kind::Break
            } else if BLOCKS.contains(&name) && !token.contains(' ') {
                Kind::Block
            } else if INLINE_QUIET.contains(&name) && !token.contains(' ') {
                Kind::Quiet
            } else {
                Kind::Content
            }
        } else if pre == 0 && token.replace("&nbsp;", "").trim().is_empty() {
            Kind::Quiet
        } else {
            Kind::Content
        };
        tokens.push((token, kind));
    }

    let mut out = String::with_capacity(html.len());
    let mut seen_content = false;
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].1 == Kind::Content {
            seen_content = true;
            out.push_str(tokens[i].0);
            i += 1;
            continue;
        }
        let end = tokens[i..].iter().position(|t| t.1 == Kind::Content).map_or(tokens.len(), |n| i + n);
        let run = &tokens[i..end];
        let between_blocks = run.iter().any(|t| t.1 == Kind::Block);
        let at_edge = !seen_content || end == tokens.len();
        let mut gap_placed = false;
        let mut kept_breaks = 0;
        for (token, kind) in run {
            match kind {
                Kind::Break if between_blocks || at_edge => {
                    if !gap_placed && !at_edge {
                        out.push_str(GAP_BLOCK);
                    }
                    gap_placed = true;
                }
                Kind::Break => {
                    if kept_breaks < 2 {
                        out.push_str(token);
                    }
                    kept_breaks += 1;
                }
                // Whitespace-only text keeps words apart; nbsp-only runs
                // between blocks were blank lines.
                Kind::Quiet if !token.starts_with('<') => {
                    if token.contains("&nbsp;") && between_blocks {
                        out.push(' ');
                    } else {
                        out.push_str(token);
                    }
                }
                _ => out.push_str(token),
            }
        }
        i = end;
    }
    out
}

/// Words that mark the small print at the end of bulk mail, matched in
/// lower-cased text and link addresses. A few languages the mailbox sees.
const FOOTER_SIGNS: &[&str] = &[
    "©", "&copy;", "unsubscribe", "emailunsub", "optout", "opt-out", "opt out", "notificationsettings",
    "notification settings", "email preferences", "mypreferences", "all rights reserved",
    "you are receiving", "you received this", "this email was sent", "this email was intended",
    "abonelikten", "tüm hakları", "abunəlikdən", "bütün hüquqlar", "отписаться", "все права защищены",
];
/// The small print starts no earlier than this share of the visible text.
const FOOTER_FROM: f32 = 0.55;

/// Bulk mail ends in small print: the address, the legal line, links to
/// unsubscribe and to settings. It is set small and quiet, so the message
/// ends where its content ends. The small print starts at the blank before
/// the first sign of it in the last part of the mail.
fn mark_footer(html: &str, unsubscribe: &[String]) -> String {
    let total = text_len(html);
    if total == 0 {
        return html.to_string();
    }
    let mut seen = 0usize;
    let mut cut = None;
    let mut rest = 0usize;
    while rest < html.len() {
        let end = if html[rest..].starts_with('<') {
            html[rest..].find('>').map_or(html.len(), |e| rest + e + 1)
        } else {
            html[rest..].find('<').map_or(html.len(), |e| rest + e)
        };
        // Lowered per token: some letters change length ("İ").
        let token = html[rest..end].to_lowercase();
        let is_text = !token.starts_with('<');
        let marked = (is_text || token.starts_with("<a ")) && FOOTER_SIGNS.iter().any(|w| token.contains(w));
        // The sender's own unsubscribe link says so in any language, and
        // may sit a little higher than the words do.
        let listed = token.starts_with("<a ")
            && attr(&html[rest..end], "href").is_some_and(|href| {
                let href = href.replace("&amp;", "&");
                unsubscribe.contains(&href)
            });
        let from = if listed { FOOTER_FROM - 0.15 } else { FOOTER_FROM };
        if (marked || listed) && seen as f32 >= total as f32 * from {
            cut = Some(rest);
            break;
        }
        if is_text {
            seen += text_len(&html[rest..end]);
        }
        rest = end;
    }
    let Some(sign) = cut else { return html.to_string() };
    // Back to the blank that opens this part, if it is not too far up.
    // Back to the blank that opens this part, else to the block that holds
    // it, as long as that does not reach up into the message.
    let floor = |at: &usize| text_len(&html[..*at]) as f32 >= total as f32 * (FOOTER_FROM - 0.25);
    let start = html[..sign]
        .rfind(GAP_BLOCK)
        .filter(floor)
        .or_else(|| html[..sign].rfind("<div>").filter(floor))
        .or_else(|| html[..sign].rfind("<p>"))
        .unwrap_or(sign);
    let mut out = String::with_capacity(html.len() + 512);
    out.push_str(&html[..start]);
    let mut rest = &html[start..];
    let mut pre = 0usize;
    let mut after_break = false;
    while !rest.is_empty() {
        if rest.starts_with('<') {
            let end = rest.find('>').map_or(rest.len(), |e| e + 1);
            let tag = &rest[..end];
            match tag_name(tag) {
                "pre" if tag.starts_with("</") => pre = pre.saturating_sub(1),
                "pre" => pre += 1,
                _ => {}
            }
            let was_break = std::mem::replace(&mut after_break, tag == "<br>");
            if tag == "<br>" && was_break {
                // One line break at a time in the small print.
            } else if matches!(tag, "<p>" | "<div>") {
                // Tighter lines and paragraphs than the message itself.
                out.push_str(&tag.replace('>', " class=\"footblock\">"));
            } else if let Some(attrs) = tag.strip_prefix("<a ") {
                out.push_str("<a class=\"foot\" ");
                out.push_str(attrs);
            } else if tag == "<p class=\"gap\">" {
                // Blanks in the small print are as small as its text.
                out.push_str("<p class=\"footgap\">");
            } else if matches!(tag, "<b>" | "<strong>" | "<h3>" | "<h4>") {
                // Nothing in the small print asks for attention.
                out.push_str("<span>");
            } else if matches!(tag, "</b>" | "</strong>") {
                out.push_str("</span>");
            } else if matches!(tag, "</h3>" | "</h4>") {
                out.push_str("</span><br>");
            } else {
                out.push_str(tag);
            }
            rest = &rest[end..];
            continue;
        }
        let end = rest.find('<').unwrap_or(rest.len());
        let text = &rest[..end];
        if text_len(text) > 0 {
            after_break = false;
        }
        if pre == 0 && text_len(text) > 0 {
            out.push_str("<span class=\"foot\">");
            out.push_str(text);
            out.push_str("</span>");
        } else {
            out.push_str(text);
        }
        rest = &rest[end..];
    }
    out
}

/// Runs of ASCII whitespace in text collapse to one space; they only made
/// the serialized output large. Tags and `<pre>` blocks are left as they are.
fn collapse_spaces(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut pre = 0usize;
    let mut last_space = false;
    let mut rest = html;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            let end = rest.find('>').map(|i| i + 1).unwrap_or(rest.len());
            let tag = &rest[..end];
            if tag.starts_with("<pre") && matches!(tag.as_bytes().get(4), Some(b'>') | Some(b' ')) {
                pre += 1;
            } else if tag == "</pre>" {
                pre = pre.saturating_sub(1);
            }
            out.push_str(tag);
            rest = &rest[end..];
            last_space = false;
            continue;
        }
        if pre == 0 && c.is_ascii_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// `<a href="x"> Apply now </a>` → ` <a href="x">Apply now</a> `, so link
/// styling does not extend over the padding spaces.
fn trim_links(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<a ") {
        let Some(open_end) = rest[start..].find('>').map(|i| start + i + 1) else { break };
        let Some(close) = rest[open_end..].find("</a>").map(|i| open_end + i) else { break };
        let inner = &rest[open_end..close];
        out.push_str(&rest[..start]);
        if inner.contains('<') {
            out.push_str(&rest[start..close + 4]);
        } else {
            if inner.starts_with(char::is_whitespace) {
                out.push(' ');
            }
            out.push_str(&rest[start..open_end]);
            out.push_str(inner.trim());
            out.push_str("</a>");
            if inner.ends_with(char::is_whitespace) {
                out.push(' ');
            }
        }
        rest = &rest[close + 4..];
    }
    out.push_str(rest);
    out
}

fn is_hidden_style(style: &str) -> bool {
    let compact: String = style.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    let zero = |prop: &str| {
        compact.split(';').any(|decl| {
            decl.strip_prefix(prop)
                .and_then(|v| v.strip_prefix(':'))
                // Zero in any unit or spelling: "0", "0px", "0.0", ".0", "0em".
                .map(|v| v.trim_end_matches("!important"))
                .and_then(|v| v.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%').parse::<f64>().ok())
                .is_some_and(|n| n == 0.0)
        })
    };
    compact.contains("display:none")
        || compact.contains("visibility:hidden")
        || compact.contains("mso-hide:all")
        || zero("max-height")
        || zero("opacity")
}

/// Removes every element carrying the hidden marker, with its content.
/// ammonia's output is serialized from a DOM, so tags are balanced and the
/// marker can only come from the attribute filter (text is escaped).
fn remove_hidden(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(marker) = rest.find(HIDDEN) {
        // Text nodes keep their quotes, so the marker can appear in plain
        // text; only a marker inside an open tag counts.
        let open = rest[..marker].rfind('<');
        let Some(open) = open.filter(|o| !rest[*o..marker].contains('>')) else {
            out.push_str(&rest[..marker + HIDDEN.len()]);
            rest = &rest[marker + HIDDEN.len()..];
            continue;
        };
        let name: String = rest[open + 1..marker].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        out.push_str(&rest[..open]);
        let Some(tag_end) = rest[marker..].find('>').map(|i| marker + i + 1) else {
            rest = "";
            break;
        };
        if matches!(name.as_str(), "br" | "hr" | "img") {
            rest = &rest[tag_end..];
            continue;
        }
        // Walk the following tags once, counting this element's own
        // opens and closes, to find where it ends.
        let mut depth = 1;
        let mut pos = tag_end;
        while depth > 0 {
            let Some(lt) = rest[pos..].find('<').map(|i| pos + i) else {
                pos = rest.len();
                break;
            };
            let gt = rest[lt..].find('>').map(|i| lt + i + 1).unwrap_or(rest.len());
            let tag = &rest[lt..gt];
            let closing = tag.starts_with("</");
            let tag_name: String =
                tag.trim_start_matches(['<', '/']).chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            if tag_name == name {
                if closing {
                    depth -= 1;
                } else {
                    depth += 1;
                }
            }
            pos = gt;
        }
        rest = &rest[pos..];
    }
    out.push_str(rest);
    out
}

/// Drops the tags of the UNWRAP containers left after `remove_hidden`,
/// keeping their content. They carry no attribute by then (only the hidden
/// marker is ever kept on them) and text is escaped, so `<font>` can only be
/// a tag.
fn unwrap(html: &str) -> String {
    let mut out = html.to_string();
    for tag in UNWRAP {
        out = out.replace(&format!("<{tag}>"), "").replace(&format!("</{tag}>"), "");
    }
    out
}

fn strip_scheme<'a>(value: &'a str, scheme: &str) -> Option<&'a str> {
    value.get(..scheme.len()).filter(|p| p.eq_ignore_ascii_case(scheme)).map(|_| &value[scheme.len()..])
}

fn is_web(value: &str) -> bool {
    strip_scheme(value, "https://").is_some() || strip_scheme(value, "http://").is_some()
}

fn is_link(value: &str) -> bool {
    is_web(value) || strip_scheme(value, "mailto:").is_some()
}

/// `%XX` escapes decoded, or None when one is malformed or the result is
/// not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let raw = text.as_bytes();
    let mut bytes = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            let hex = raw.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit))?;
            bytes.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).ok()
}

fn file_url(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn file_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let mut bytes = Vec::with_capacity(rest.len());
    let raw = rest.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            let hex = std::str::from_utf8(&raw[i + 1..i + 3]).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(String::from_utf8(bytes).ok()?))
}

/// Collect remote and inline URLs after hidden elements have been removed.
/// Render local copies of images at a size that fits the Qt reader.
fn fit_images(
    html: &str,
    inline_candidates: &[String],
    resolve_inline: &mut impl FnMut(&str) -> Option<PathBuf>,
    candidates: &[String],
    remote: Option<&HashMap<String, PathBuf>>,
) -> (String, Vec<String>, Vec<(String, PathBuf)>) {
    let mut out = String::with_capacity(html.len());
    let mut urls = Vec::new();
    let mut seen = HashSet::new();
    let mut inline_cache: HashMap<String, Option<PathBuf>> = HashMap::new();
    let mut inline_resolved: Vec<(String, PathBuf)> = Vec::new();
    let mut inline_seen = HashSet::new();
    let mut rest = html;
    while let Some(start) = rest.find("<img") {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            rest = &rest[start..];
            break;
        };
        let tag = &rest[start..start + end + 1];
        rest = &rest[start + end + 1..];
        let Some(mut src) = attr(tag, "src") else { continue };
        let mut inline_used: Option<(String, PathBuf)> = None;
        if let Some(marker) = src.strip_prefix(INLINE) {
            let Some(cid) = marker.parse::<usize>().ok().and_then(|i| inline_candidates.get(i)) else { continue };
            let path = inline_cache
                .entry(cid.clone())
                .or_insert_with(|| resolve_inline(cid))
                .clone();
            let Some(path) = path else { continue };
            src = file_url(&path);
            inline_used = Some((cid.clone(), path));
        } else if let Some(marker) = src.strip_prefix(REMOTE) {
            let Some(url) = marker.parse::<usize>().ok().and_then(|i| candidates.get(i)) else { continue };
            if seen.insert(url.as_str()) {
                urls.push(url.clone());
            }
            let Some(path) = remote.and_then(|copies| copies.get(url)) else { continue };
            src = file_url(path);
        } else {
            continue;
        }
        let Some(size) = file_path(&src).and_then(|p| imagesize::size(p).ok()) else { continue };
        if !valid_image_size(size) {
            continue;
        }
        let (w, h) = (size.width, size.height);
        if let Some((cid, path)) = inline_used
            && inline_seen.insert(cid.clone())
        {
            inline_resolved.push((cid, path));
        }
        let wanted = attr(tag, "width").and_then(|v| v.parse::<u32>().ok()).unwrap_or(w as u32);
        let width = wanted.min(w as u32).clamp(1, MAX_IMAGE_WIDTH);
        let height = ((h as u64 * width as u64) / w as u64).max(1);
        out.push_str(&format!("<img src=\"{src}\" width=\"{width}\" height=\"{height}\">"));
    }
    out.push_str(rest);
    (out, urls, inline_resolved)
}

/// `src` of every <img> in the final output (text is escaped there).
fn image_sources(html: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut rest = html;
    while let Some(start) = rest.find("<img") {
        let end = rest[start..].find('>').map_or(rest.len(), |e| start + e + 1);
        out.extend(attr(&rest[start..end], "src"));
        rest = &rest[end..];
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!(" {name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')?;
    Some(tag[start..start + end].to_string())
}

/// Plain-text body → rich text with clickable links, keeping line breaks.
pub fn text_to_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    out.push_str("<div style=\"white-space: pre-wrap\">");
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let quoted = line.starts_with('>');
        if quoted {
            out.push_str("<span class=\"quote\">");
        }
        linkify(line, &mut out);
        if quoted {
            out.push_str("</span>");
        }
    }
    out.push_str("</div>");
    out
}

fn linkify(line: &str, out: &mut String) {
    let mut rest = line;
    loop {
        let next = ["https://", "http://"].iter().filter_map(|p| rest.find(p)).min();
        let Some(start) = next else {
            out.push_str(&escape(rest));
            return;
        };
        out.push_str(&escape(&rest[..start]));
        let tail = &rest[start..];
        let mut end = tail.find(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"').unwrap_or(tail.len());
        // Preserve the last closing parenthesis matched inside the URL.
        let mut unmatched = 0;
        let mut last_close = 0;
        for (index, byte) in tail[..end].bytes().enumerate() {
            match byte {
                b'(' => unmatched += 1,
                b')' if unmatched > 0 => {
                    unmatched -= 1;
                    last_close = index + 1;
                }
                _ => {}
            }
        }
        while end > 0 {
            match tail.as_bytes()[end - 1] {
                b'.' | b',' | b';' | b':' | b'!' | b'?' | b'\'' => {}
                b')' if end > last_close => {}
                _ => break,
            }
            end -= 1;
        }
        let url = &tail[..end];
        if url.len() <= "https://".len() {
            out.push_str(&escape(url));
        } else {
            out.push_str(&format!("<a class=\"u\" href=\"{0}\">{0}</a>", escape(url)));
        }
        rest = &tail[end..];
    }
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(html: &str) -> Clean {
        clean_html(html, &HashMap::new(), None)
    }

    #[test]
    fn strips_active_content() {
        let out = clean(
            r#"<script>alert(1)</script><style>p{}</style><p onclick="x()" style="color:red">hi</p>
               <iframe src="https://evil"></iframe><form action="https://x"><input value="v"></form>
               <a href="javascript:alert(1)">js</a><a href="https://ok.az/x">ok</a>"#,
        )
        .html;
        assert!(!out.contains("script") && !out.contains("alert"), "{out}");
        assert!(!out.contains("style") && !out.contains("onclick"), "{out}");
        assert!(!out.contains("iframe") && !out.contains("form") && !out.contains("input"), "{out}");
        assert!(out.contains("<p>hi</p>"), "{out}");
        assert!(out.contains(r#"<a href="https://ok.az/x">ok</a>"#), "{out}");
        assert!(out.contains("<a>js</a>"), "{out}");
    }

    #[test]
    fn blocks_remote_images_by_default() {
        let out = clean(r#"<p>x</p><img src="https://tracker.example/p.gif"><img src="http://a.b/c.png">"#);
        assert!(!out.html.contains("<img"), "{}", out.html);
        assert_eq!(out.remote_images, vec!["https://tracker.example/p.gif", "http://a.b/c.png"]);
    }

    #[test]
    fn hidden_remote_images_are_neither_offered_nor_fetched() {
        let html = r#"<div style="display:none"><img src="https://tracker.example/open.gif"></div>
            <img src="https://tracker.example/pixel.gif" style="display:none"><p>Hi</p>"#;
        let out = clean(html);
        assert!(out.remote_images.is_empty(), "{:?}", out.remote_images);
        assert_eq!(out.html.trim(), "<p>Hi</p>");

        let html = r#"<p style="display:none"><img src="https://t.example/a.png"></p><img src="https://cdn.example/b.png">"#;
        assert_eq!(clean(html).remote_images, vec!["https://cdn.example/b.png"]);

        let repeated = format!(r#"{html}<img src="https://t.example/a.png"><img src="https://cdn.example/b.png">"#);
        assert_eq!(clean(&repeated).remote_images, vec!["https://cdn.example/b.png", "https://t.example/a.png"]);

        // Loaded: the visible image shows its copy, the hidden one stays out.
        let dir = crate::test_support::TempDir::new();
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&2u32.to_be_bytes());
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let (a, b) = (dir.path().join("a.png"), dir.path().join("b.png"));
        std::fs::write(&a, &png).unwrap();
        std::fs::write(&b, &png).unwrap();
        let fetched = HashMap::from([
            ("https://t.example/a.png".to_string(), a.clone()),
            ("https://cdn.example/b.png".to_string(), b.clone()),
        ]);
        let loaded = clean_html(html, &HashMap::new(), Some(&fetched)).html;
        assert_eq!(loaded, format!(r#"<img src="{}" width="2" height="1">"#, file_url(&b)));
    }

    #[test]
    fn zero_written_any_way_hides_the_element() {
        for style in [
            "opacity:0.0", "opacity:.0", "opacity:0.00!important", "max-height:0em", "max-height:0rem",
            "max-height:0.0px", "MAX-HEIGHT: 0PT", "opacity:-0",
        ] {
            let html = format!(r#"<div style="{style}"><img src="https://t.example/open.gif">preview</div><p>Hi</p>"#);
            let out = clean(&html);
            assert!(out.remote_images.is_empty(), "{style}: {:?}", out.remote_images);
            assert_eq!(out.html.trim(), "<p>Hi</p>", "{style}");
        }
        for style in ["opacity:0.5", "opacity:1", "max-height:10px", "max-height:none", "max-height:0.1em", "opacity:"] {
            let html = format!(r#"<div style="{style}"><img src="https://cdn.example/b.png"></div>"#);
            assert_eq!(clean(&html).remote_images, vec!["https://cdn.example/b.png"], "{style}");
        }
    }

    #[test]
    fn drops_local_and_relative_images() {
        let out = clean(r#"<img src="file:///etc/passwd"><img src="/x.png"><img src="data:image/png;base64,AA">"#);
        assert!(!out.html.contains("<img"), "{}", out.html);
        assert!(out.remote_images.is_empty());
    }

    #[test]
    fn cid_urls_are_percent_decoded() {
        let mut asked = Vec::new();
        clean_html_resolved(
            r#"<img src="cid:logo%40x"><img src="cid:plain@x"><img src="cid:bad%zz"><img src="cid:a%+1"><img src="cid:end%4">"#,
            |cid| {
                asked.push(cid.to_string());
                None
            },
            None,
            &[],
        );
        assert_eq!(asked, ["logo@x", "plain@x", "bad%zz", "a%+1", "end%4"]);
    }

    #[test]
    fn rejects_cid_links_and_unknown_cids() {
        let out = clean(r#"<a href="cid:x">a</a><img src="cid:unknown@x">"#).html;
        assert_eq!(out, "<a>a</a>");
    }

    #[test]
    fn scales_inline_images_to_fit() {
        let dir = std::env::temp_dir().join(format!("omamail-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wide image.png");
        // 1x1 PNG header claiming 1200x300.
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&1200u32.to_be_bytes());
        png.extend_from_slice(&300u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        std::fs::write(&path, &png).unwrap();
        let inline = HashMap::from([("logo@x".to_string(), path.clone())]);
        let clean = clean_html(r#"<img src="cid:logo@x" style="x" onerror="y">"#, &inline, None);
        let out = clean.html;
        assert!(out.contains(r#"width="560" height="140""#), "{out}");
        assert!(out.contains("wide%20image.png"), "{out}");
        assert_eq!(clean.inline_shown, vec!["logo@x"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_displayed_inline_images_count_as_shown() {
        let dir = std::env::temp_dir().join(format!("omamail-shown-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let inline = HashMap::from([
            ("logo@x".to_string(), write("logo.png", &png)),
            ("hidden@x".to_string(), write("hidden.png", &png)),
            ("broken@x".to_string(), write("broken.png", b"not an image")),
            ("photo@x".to_string(), write("photo.png", &png)),
            ("link@x".to_string(), write("link.png", &png)),
            ("twin@x".to_string(), dir.join("logo.png")),
        ]);
        let html = r#"<img src="cid:logo@x"><div style="display:none"><img src="cid:hidden@x"></div>
                      <img src="cid:broken@x"><a href="cid:link@x">cid:link@x</a>"#;
        let mut shown = clean_html(html, &inline, None).inline_shown;
        shown.sort();
        assert_eq!(shown, vec!["logo@x"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hidden_inline_images_are_never_resolved() {
        let dir = crate::test_support::TempDir::new();
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&2u32.to_be_bytes());
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let logo = dir.path().join("logo.png");
        std::fs::write(&logo, &png).unwrap();
        let html = r#"<div style="display:none"><img src="cid:hidden@x"></div>
                      <a href="cid:link@x">link</a><img src="cid:logo@x">"#;
        let mut looked_up = Vec::new();
        let out = clean_html_resolved(
            html,
            |cid| {
                looked_up.push(cid.to_string());
                (cid == "logo@x").then(|| logo.clone())
            },
            None,
            &[],
        );
        assert_eq!(looked_up, vec!["logo@x"]);
        assert_eq!(out.inline_shown, vec!["logo@x"]);
    }

    #[test]
    fn oversized_image_dimensions_are_rejected() {
        let dir = crate::test_support::TempDir::new();
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&1u32.to_be_bytes());
        png.extend_from_slice(&4_294_967_295u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        let huge = dir.path().join("huge.png");
        std::fs::write(&huge, &png).unwrap();
        let inline = HashMap::from([("huge@x".to_string(), huge)]);
        let clean = clean_html(r#"<p>Hi</p><img src="cid:huge@x">"#, &inline, None);
        assert!(!clean.html.contains("<img"), "{}", clean.html);
        assert!(clean.inline_shown.is_empty());
        assert!(!valid_image_size(imagesize::ImageSize { width: 20_000, height: 20_000 }));
    }

    #[test]
    fn hidden_preheaders_are_removed_with_content() {
        let out = clean(
            r#"<div style="display:none;max-height:0">preview <div>nested</div> text</div><p style="color:red">shown</p>
               <span style="opacity:0">x</span><span style="opacity:0.5">half</span><td style="mso-hide:all">o</td>
               <div>a<div style="visibility: hidden">b<div>c</div></div>d</div>"#,
        )
        .html;
        assert!(!out.contains("preview") && !out.contains("nested") && !out.contains("display"), "{out}");
        assert!(out.contains("<p>shown</p>") && out.contains("<span>half</span>"), "{out}");
        assert!(!out.contains(">x<") && !out.contains(">b<") && !out.contains(">c<"), "{out}");
        assert!(out.contains("<div>ad</div>"), "{out}");
    }

    #[test]
    fn elements_with_the_hidden_attribute_are_removed_with_their_images() {
        let html = r#"<div hidden>preview <div>nested</div><img src="https://t.example/open.gif"></div>
            <img hidden src="https://t.example/pixel.gif"><p HIDDEN="until-found">found</p>
            <p>Hi <span hidden="">x</span><img src="https://cdn.example/b.png"></p>"#;
        let out = clean(html);
        assert_eq!(out.remote_images, vec!["https://cdn.example/b.png"]);
        assert!(!out.html.contains("preview") && !out.html.contains("nested"), "{}", out.html);
        assert!(!out.html.contains("found") && !out.html.contains(">x<"), "{}", out.html);
        assert!(!out.html.contains("hidden"), "{}", out.html);
        assert!(out.html.contains("Hi"), "{}", out.html);

        let text = clean(r#"<p>a hidden="display:none" is text</p><p>keep</p>"#).html;
        assert!(text.contains("is text") && text.contains("keep"), "{text}");
    }

    #[test]
    fn hidden_elements_outside_the_tag_list_are_removed_with_their_images() {
        let html = r#"<font hidden>preview <img src="https://t.example/open.gif"></font>
            <section style="display:none"><div>teaser</div><img src="https://t.example/pixel.gif"></section>
            <label style="opacity:0">label text</label><article hidden><p>article text</p></article>
            <button style="display:none">button text<img src="https://t.example/button.gif"></button>
            <fieldset hidden><legend>legend text</legend></fieldset>
            <section><p>Hi <font>there</font></p><img src="https://cdn.example/b.png"></section><form>form text</form>"#;
        let out = clean(html);
        assert_eq!(out.remote_images, vec!["https://cdn.example/b.png"]);
        for hidden in ["preview", "teaser", "label text", "article text", "button text", "legend text"] {
            assert!(!out.html.contains(hidden), "{hidden}: {}", out.html);
        }
        assert!(out.html.contains("<p>Hi there</p>"), "{}", out.html);
        assert!(out.html.contains("form text"), "{}", out.html);
        for tag in ["section", "font", "form"] {
            assert!(!out.html.contains(&format!("<{tag}")) && !out.html.contains(&format!("</{tag}")), "{tag}: {}", out.html);
        }
    }

    #[test]
    fn marker_text_in_body_is_not_a_marker() {
        let out = clean(r#"<p>a style="display:none" is text</p><p>keep</p>"#).html;
        assert!(out.contains("keep") && out.contains("is text"), "{out}");
    }

    #[test]
    fn layout_tables_become_a_plain_flow() {
        let out = clean(
            r#"<table><tr><td><table><tr><td><a href="https://a.az/x"> Job </a></td><td>Baku</td></tr></table></td></tr>
               <tr><td><a href="https://t.az/p"><img src="https://t.az/p.gif"></a></td></tr><tr><td> </td></tr></table>"#,
        )
        .html;
        assert!(!out.contains("<table") && !out.contains("<td") && !out.contains("<tr"), "{out}");
        assert!(out.contains(r#"<a href="https://a.az/x">Job</a>"#), "{out}");
        assert!(out.contains("Baku"), "{out}");
        assert!(!out.contains("t.az"), "empty link left behind: {out}");
    }

    #[test]
    fn angle_brackets_in_attributes_cannot_become_markup() {
        let out = clean(
            r#"<a href="https://a.az/?q=<img src=x>" title='"><img src="https://evil">'>t</a>
               <img src="cid:none" alt='"><img src="https://evil2">'>"#,
        )
        .html;
        assert!(!out.contains("evil") && !out.contains("<img"), "{out}");
        assert!(!out.contains("title") && !out.contains("alt"), "{out}");
    }

    #[test]
    fn pre_blocks_keep_their_whitespace() {
        let out = clean("<pre>line1\n    indented\nline3</pre><p>a   b</p>").html;
        assert!(out.contains("<pre>line1\n    indented\nline3</pre>"), "{out}");
        assert!(out.contains("<p>a b</p>"), "{out}");
    }

    #[test]
    fn outlook_blank_lines_stay() {
        let out = clean("<p>Hi,</p><p>&nbsp;</p><p>Body</p>").html;
        assert!(out.contains(&format!("<p>Hi,</p>{GAP_BLOCK}<p>Body</p>")), "{out}");
        let wrapped = clean(r#"<p>Hi,</p><p class="MsoNormal"><span style="x"><o:p>&nbsp;</o:p></span></p><p>x</p>"#).html;
        assert!(wrapped.contains(&format!("<p>Hi,</p>{GAP_BLOCK}<p>x</p>")), "{wrapped}");
        let in_cell = clean("<table><tr><td><p>A</p><p>&nbsp;</p></td></tr></table>").html;
        assert!(!in_cell.contains("<br>"), "{in_cell}");
    }

    #[test]
    fn highlighted_code_keeps_indentation() {
        let out = clean("<pre>def f():\n<span>    </span>return 1<span>\n</span>x = 2</pre>").html;
        assert!(out.contains("def f():\n<span>    </span>return 1<span>\n</span>x = 2"), "{out}");
    }

    #[test]
    fn spacer_tables_do_not_add_blank_lines() {
        let a = "A paragraph long enough to stand as a section of its own in the mail layout, \
                 well past one hundred and twenty characters of text.";
        let out = clean(&format!(
            "<table><tr><td>{a}</td></tr></table><table><tr><td>&nbsp;</td></tr></table>\
             <table><tr><td>B</td></tr></table><table><tr><td>&nbsp;</td></tr></table>",
        ))
        .html;
        assert_eq!(out.matches(GAP_BLOCK).count(), 1, "{out}");
        assert!(!out.trim_end().ends_with(GAP_BLOCK), "{out}");
    }

    #[test]
    fn deep_empty_nesting_is_linear() {
        let depth = 5000;
        let html = "<div><span>".repeat(depth) + " " + &"</span></div>".repeat(depth) + "<p>end</p>";
        let started = std::time::Instant::now();
        let out = tidy(&html, &[]);
        assert!(started.elapsed().as_millis() < 500, "took {:?}", started.elapsed());
        assert!(out.contains("<p>end</p>") && !out.contains("<span>"), "{}", &out[..out.len().min(200)]);
    }

    #[test]
    fn cards_are_separated_once() {
        let out = clean(
            "<table><tr><td><table><tr><td>Ada Lovelace wrote the first program</td></tr></table></td></tr></table>\
             <table><tr><td><table><tr><td>Babbage built the engine it ran on</td></tr></table></td></tr></table>\
             <h1>T</h1>",
        )
        .html;
        // A|B and B|T are card boundaries; the nested closes add nothing.
        assert_eq!(out.matches(GAP_BLOCK).count(), 2, "{out}");
        assert!(out.contains("<h3>T</h3>") && !out.contains(['\u{1}', '\u{2}']), "{out}");
        let gap = out.find(GAP_BLOCK);
        assert!(out.find("Ada") < gap && gap < out.find("Babbage"), "{out}");
    }

    #[test]
    fn empty_wrappers_are_dropped_but_content_kept() {
        let out = clean("<div><p> </p><span>&nbsp;</span><b>x</b><br></div><p><i> </i></p><b><br></b>").html;
        // The trailing blank lines at the very end go too.
        assert_eq!(out.trim(), "<div> <b>x</b></div> <b></b>", "{out}");
    }

    /// A person card in a digest: name and headline in one table, the
    /// button in another, all inside the card's table.
    fn person(name: &str) -> String {
        format!(
            "<table><tr><td><table><tr><td><table><tr><td><a href=\"https://a.az/p\">{name}</a></td></tr></table>\
             <div>Systems developer working on distributed storage and networking</div></td></tr></table>\
             <table><tr><td><a href=\"https://a.az/m\">Message</a></td></tr></table></td></tr></table>"
        )
    }

    #[test]
    fn a_card_keeps_its_button_and_cards_are_spaced() {
        let out = clean(&(person("Ada") + &person("Grace"))).html;
        assert_eq!(out.matches(GAP_BLOCK).count(), 1, "{out}");
        let (gap, message, grace) = (out.find(GAP_BLOCK), out.find("Message"), out.find("Grace"));
        // Name, headline and button together; the one blank is after the button.
        assert!(message < gap && gap < grace, "{out}");
    }

    #[test]
    fn a_section_title_gets_space_above_it() {
        let html = person("Ada")
            + "<table><tr><td><a href=\"https://a.az/all\">See more</a></td></tr></table>\
               <table><tr><td><p>Job changes</p><p>6 people changed jobs last week</p></td></tr></table>"
            + &person("Grace");
        let out = clean(&html).html;
        let see_more = out.find("See more").unwrap();
        let title = out.find("Job changes").unwrap();
        // "See more" closes the section above; the blank is before the title.
        assert!(!out[..see_more].ends_with(GAP_BLOCK), "{out}");
        assert!(out[see_more..title].contains(GAP_BLOCK), "{out}");
    }

    #[test]
    fn stacked_blank_lines_become_one() {
        let rows = "<div><br></div>".repeat(12);
        let out = clean(&format!("<div><a href=\"https://a.az\">Pin</a><br><br></div>{rows}<div>See more</div>")).html;
        assert_eq!(out.matches(GAP_BLOCK).count(), 1, "{out}");
        assert!(!out.contains("<br>"), "{out}");
        let text = clean("<p>one<br>two<br><br><br><br>three</p>").html;
        assert!(text.contains("one<br>two<br><br>three"), "{text}");
    }

    #[test]
    fn short_capital_cells_sit_inline_as_labels() {
        let out = clean(
            "<table><tr><td><div>APP</div><div>CLI</div></td>\
             <td><a href=\"https://a.az\">Voice mode</a>: talk to your agent</td></tr></table>",
        )
        .html;
        assert!(out.contains(r#"<span class="label">"#), "{out}");
        assert!(!out.contains("<div>APP"), "{out}");
        let mixed = clean("<table><tr><td><div>Hello</div><div>there</div></td></tr></table>").html;
        assert!(!mixed.contains("label") && mixed.contains("Hello</span> <span>there"), "{mixed}");
    }

    #[test]
    fn small_print_at_the_end_is_marked_quiet() {
        let body = "<p>Your order has shipped and will arrive on Friday. Track it from your account \
                    page at any time, and reply to this message if anything looks wrong.</p>";
        let html = format!(
            "{body}<table><tr><td><table><tr><td>Thanks for shopping with us today</td></tr></table></td></tr></table>\
             <table><tr><td><p>You received this because you have an account.</p>\
             <p><a href=\"https://a.az/u\">Unsubscribe</a> · © 2026 Shop</p></td></tr></table>"
        );
        let out = clean(&html).html;
        assert!(out.contains(r#"<span class="foot">You received this"#), "{out}");
        assert!(out.contains(r#"<a class="foot" href="https://a.az/u">"#), "{out}");
        let footer = &out[out.find("You received").unwrap()..];
        assert!(!footer.contains("<b>") && !footer.contains(GAP_BLOCK), "{footer}");
        assert!(!out[..out.find("Thanks").unwrap()].contains("foot"), "{out}");
    }

    #[test]
    fn early_signs_do_not_make_the_message_small_print() {
        let out = clean(
            "<p>© notice up top. Then the whole letter follows, long enough that the sign sits in the \
             first half of the text and must not turn the message into small print.</p>",
        )
        .html;
        assert!(!out.contains("foot"), "{out}");
    }

    #[test]
    fn small_print_is_found_after_letters_that_change_length() {
        let body = "İSTEK LİSTENİZDEKİ OYUN İNDİRİMDE. ".repeat(6);
        let out = clean(&format!("<p>{body}</p><p>Abonelikten çık · © Valve</p>")).html;
        assert!(out.contains(r#"<span class="foot">Abonelikten"#), "{out}");
    }

    #[test]
    fn the_listed_unsubscribe_link_marks_small_print_in_any_language() {
        let body = "Yeni məhsullarımız artıq mağazada. Bu həftə bütün sifarişlərə pulsuz çatdırılma var. ".repeat(3);
        let html = format!(
            "<p>{body}</p><table><tr><td><p>Sizə yazırıq, çünki qeydiyyatdan keçmisiniz.</p>\
             <p><a href=\"https://m.shop.az/u?id=7&amp;t=x\">Siyahıdan çıx</a></p></td></tr></table>"
        );
        let plain = clean(&html).html;
        assert!(!plain.contains("foot"), "{plain}");
        let listed = clean_html_with(&html, &HashMap::new(), None, &["https://m.shop.az/u?id=7&t=x".to_string()]).html;
        assert!(listed.contains(r#"<span class="foot">Sizə yazırıq"#), "{listed}");
    }

    #[test]
    fn deep_nesting_stays_fast() {
        let depth = 3000;
        let html = format!(
            "{}{}{}",
            "<table><tr><td>".repeat(depth),
            "word ".repeat(100_000),
            "</td></tr></table>".repeat(depth)
        );
        let started = std::time::Instant::now();
        let _ = clean(&html);
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
    }

    #[test]
    fn centred_blocks_read_left_aligned() {
        assert_eq!(clean("<center>Hi there</center>").html.trim(), "<div>Hi there</div>");
    }

    #[test]
    fn plain_text_links_are_escaped() {
        let html = text_to_html("see https://a.az/x?q=1&b=2. <b>\n> quoted");
        assert!(html.contains(r#"<a class="u" href="https://a.az/x?q=1&amp;b=2">"#), "{html}");
        assert!(html.contains("&lt;b&gt;"), "{html}");
        assert!(html.contains(r#"<span class="quote">&gt; quoted</span>"#), "{html}");
    }

    #[test]
    fn link_text_cannot_break_out_of_href() {
        let html = text_to_html(r#"https://a.az/"onmouseover="x"#);
        assert!(html.contains(r#"href="https://a.az/""#), "{html}");
        assert!(!html.contains(r#""onmouseover"#), "{html}");
    }

    #[test]
    fn plain_text_links_keep_their_own_parentheses() {
        let html = text_to_html("Read https://en.wikipedia.org/wiki/Baku_(city) first.");
        assert!(html.contains(r#"href="https://en.wikipedia.org/wiki/Baku_(city)""#), "{html}");
        assert!(html.contains(">https://en.wikipedia.org/wiki/Baku_(city)</a> first."), "{html}");
        // The closing parenthesis of the sentence is still left out.
        let html = text_to_html("(see https://a.az/x) and (https://en.wikipedia.org/wiki/Baku_(city)).");
        assert!(html.contains(r#"href="https://a.az/x""#), "{html}");
        assert!(html.contains(r#"href="https://en.wikipedia.org/wiki/Baku_(city)""#), "{html}");
        assert!(html.contains("</a>)."), "{html}");

        let html = text_to_html("https://a.az/x)y(z)");
        assert!(html.contains(r#"href="https://a.az/x)y(z)""#), "{html}");
    }

    #[test]
    fn closing_parentheses_after_a_link_are_trimmed_in_linear_time() {
        let line = format!("https://a.az/x{}", ")".repeat(200_000));
        let start = std::time::Instant::now();
        let html = text_to_html(&line);
        assert!(start.elapsed() < std::time::Duration::from_secs(2), "{:?}", start.elapsed());
        assert!(html.contains(r#"href="https://a.az/x""#));
    }
}

#[cfg(test)]
mod perf {
    #[test]
    fn deep_hidden_element_is_removed_in_linear_time() {
        let depth = 20000;
        // Already in ammonia's normalized form, so only remove_hidden is timed.
        let html = r#"<div style="display:none">"#.to_string() + &"<div>x".repeat(depth) + &"</div>".repeat(depth) + "</div><p>end</p>";
        let started = std::time::Instant::now();
        let out = super::remove_hidden(&html);
        assert_eq!(out, "<p>end</p>");
        assert!(started.elapsed().as_millis() < 200, "took {:?}", started.elapsed());
    }
}
