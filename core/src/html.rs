//! Makes email HTML safe to show, and converts between HTML and plain text.
//!
//! Email HTML is treated as hostile. Cleaning it here is one of three layers:
//! 1. this module removes scripts, forms, frames, event handlers and every
//!    reference that would load something from the network;
//! 2. the result is shown in a sandboxed frame that cannot run scripts;
//! 3. a content security policy blocks all network loads from that frame.

use ammonia::{Builder, UrlRelative};
use linkify::{LinkFinder, LinkKind};
use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

/// An image the body refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageRef {
    /// On the internet. Loading it tells the sender the mail was opened.
    Remote(String),
    /// Attached to the message itself, by Content-ID.
    Inline(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Purpose {
    /// Shown in the reading pane.
    Display,
    /// Quoted inside a message the user is sending.
    Quote,
}

/// `image` decides what each image's address becomes; `None` removes it.
pub fn clean(
    raw: &str,
    purpose: Purpose,
    image: impl Fn(ImageRef) -> Option<String> + Send + Sync + 'static,
) -> String {
    let mut builder = Builder::default();
    builder
        .add_tags(&["font", "big", "tfoot", "address", "section", "main"])
        .rm_tags(&["map", "area"])
        .add_generic_attributes(&[
            "style", "class", "dir", "align", "valign", "width", "height", "bgcolor", "color",
            "border", "cellpadding", "cellspacing", "nowrap", "face", "size",
        ])
        .add_tag_attributes("li", &["value"])
        .add_tag_attributes("ol", &["type"])
        .add_tag_attributes("ul", &["type"])
        .url_schemes(HashSet::from(["http", "https", "mailto", "cid", "data"]))
        .url_relative(UrlRelative::Deny)
        .link_rel(Some("noopener noreferrer"))
        .attribute_filter(move |tag, attr, value| match (tag, attr) {
            ("img", "src") => {
                let value = value.trim();
                let lower = value.to_ascii_lowercase();
                if lower.starts_with("http:") || lower.starts_with("https:") {
                    image(ImageRef::Remote(value.into())).map(Cow::Owned)
                } else if lower.starts_with("cid:") {
                    image(ImageRef::Inline(value[4..].into())).map(Cow::Owned)
                } else {
                    ["png", "jpeg", "jpg", "gif", "webp"]
                        .iter()
                        .any(|t| lower.starts_with(&format!("data:image/{t};base64,")))
                        .then(|| Cow::Owned(value.to_string()))
                }
            }
            ("a", "href") => is_external_link(value).then_some(Cow::Borrowed(value)),
            (_, "src" | "href" | "cite") => None,
            (_, "style") => Some(Cow::Owned(defuse_css(value))),
            _ => Some(Cow::Borrowed(value)),
        });
    if purpose == Purpose::Display {
        builder.rm_clean_content_tags(&["style"]).add_tags(&["style"]);
    }
    defuse_style_blocks(&builder.clean(raw).to_string())
}

/// The only addresses the app will hand to the system.
pub fn is_external_link(url: &str) -> bool {
    url::Url::parse(url.trim()).is_ok_and(|u| match u.scheme() {
        "http" | "https" => u.host_str().is_some(),
        "mailto" => true,
        _ => false,
    })
}

/// Breaks everything in CSS that can load a file. A declaration that uses an
/// unknown function is ignored by the browser. Backslashes go first because
/// they can spell `url` as `\75rl`.
fn defuse_css(css: &str) -> String {
    static LOADERS: [&str; 5] = ["url(", "image-set(", "image(", "src(", "@import"];
    let css = css.replace('\\', "");
    let lower = css.to_ascii_lowercase();
    if !LOADERS.iter().any(|l| lower.contains(l)) {
        return css;
    }
    let mut out = String::with_capacity(css.len() + 16);
    let mut i = 0;
    while i < css.len() {
        if let Some(l) = LOADERS.iter().find(|l| lower[i..].starts_with(**l)) {
            out.push_str(if l.starts_with('@') { "@blocked" } else { "blocked(" });
            i += l.len();
        } else {
            let c = css[i..].chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// Runs on the cleaner's own output, where tags are well formed and `</style`
/// always ends the block.
fn defuse_style_blocks(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<style") {
        let body = start + rest[start..].find('>').map_or(rest.len() - start, |n| n + 1);
        let end = body + rest[body..].find("</style").unwrap_or(rest.len() - body);
        out.push_str(&rest[..body]);
        out.push_str(&defuse_css(&rest[body..end]));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

pub struct Rendered {
    /// A whole page for the sandboxed frame.
    pub document: String,
    /// Remote images, without the trackers. Shown or blocked all together.
    pub remote_images: usize,
    /// Left out for good, whether the rest is shown or not.
    pub trackers: usize,
}

/// Builds the page for the reading pane. `image_base` is where the app serves
/// images from; it is the only address the page may load.
pub fn render(
    raw: &str,
    image_base: &str,
    allow_remote: bool,
    register: impl Fn(ImageRef) -> Option<String> + Send + Sync + 'static,
) -> Rendered {
    // Whether an image is a tracker shows only once its tag is complete, so
    // remote addresses are set aside until the mail is clean.
    let register = Arc::new(register);
    let addresses = Arc::new(Mutex::new(Vec::new()));
    let (found, inline) = (addresses.clone(), register.clone());
    let body = clean(raw, Purpose::Display, move |image| match image {
        ImageRef::Remote(url) => {
            let mut found = found.lock().unwrap();
            found.push(url);
            Some(format!("{SET_ASIDE}{}", found.len() - 1))
        }
        image => inline(image),
    });
    let addresses = std::mem::take(&mut *addresses.lock().unwrap());
    let (mut shown, mut trackers) = (HashSet::new(), HashSet::new());
    let body = place_images(&body, |tag, n| {
        let url = addresses.get(n)?;
        if is_tracker(tag, url) {
            trackers.insert(url);
            return None;
        }
        shown.insert(url);
        Some(allow_remote.then(|| register(ImageRef::Remote(url.clone()))).flatten())
    });
    let document = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         img-src {image_base} data:; style-src 'unsafe-inline'\">\
         <meta name=\"referrer\" content=\"no-referrer\"><base target=\"_blank\">\
         <style>html{{background:#fff;color:#1f1f1f;overflow-y:hidden}}\
         body{{margin:0;padding:2px;font:14px/1.5 system-ui,-apple-system,'Segoe UI',sans-serif;\
         overflow-wrap:break-word}}img{{max-width:100%}}a{{color:#0b57d0}}\
         blockquote{{margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex}}</style>\
         </head><body>{body}</body></html>"
    );
    Rendered { document, remote_images: shown.len(), trackers: trackers.len() }
}

/// Stands in for a remote address. Mail cannot write it itself: the cleaner
/// refuses its scheme, and the frame could not load it.
const SET_ASIDE: &str = "remote:";

/// Gives every image set aside the address `decide` returns for its tag and
/// number: `None` takes the whole image out, `Some(None)` only its address.
fn place_images(html: &str, mut decide: impl FnMut(&str, usize) -> Option<Option<String>>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<img") {
        let end = (start + 1 + tag_end(&rest[start + 1..]) + 1).min(rest.len());
        let tag = &rest[start..end];
        out.push_str(&rest[..start]);
        let number = attribute(tag, "src").and_then(|s| s.strip_prefix(SET_ASIDE)?.parse().ok());
        match number {
            None => out.push_str(tag),
            Some(n) => {
                if let Some(address) = decide(tag, n) {
                    let new = address.map(|a| format!(" src=\"{a}\"")).unwrap_or_default();
                    out.push_str(&tag.replace(&format!(" src=\"{SET_ASIDE}{n}\""), &new));
                }
            }
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Of a tag the cleaner wrote, which has no bare quotes inside values.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let start = format!(" {name}=\"");
    let value = &tag[tag.find(&start)? + start.len()..];
    value.split('"').next()
}

/// Whether an image is only there to report that the mail was opened: too
/// small to see, hidden, or from an address known for nothing else. An
/// ordinary picture can report it too, and nothing in the mail shows that.
fn is_tracker(tag: &str, url: &str) -> bool {
    const TINY: f32 = 3.0;
    let style: String =
        attribute(tag, "style").unwrap_or("").to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    let css = |name: &str| style.split(';').rev().find_map(|d| d.strip_prefix(name)?.strip_prefix(':')).map(|v| v.trim_end_matches("!important"));
    // A length in pixels; other units say nothing certain about the size.
    let pixels = |v: &str| v.trim().trim_end_matches("px").parse::<f32>().ok();
    let size = |name: &str| css(name).and_then(pixels).or_else(|| attribute(tag, name).and_then(pixels));
    let (width, height) = (size("width"), size("height"));
    let tiny = width.is_some_and(|w| w <= TINY) && height.is_some_and(|h| h <= TINY);
    let gone = [width, height, css("max-width").and_then(pixels), css("max-height").and_then(pixels), css("opacity").and_then(pixels)]
        .iter()
        .any(|v| v.is_some_and(|v| v <= 0.0));
    tiny || gone || css("display") == Some("none") || css("visibility") == Some("hidden") || is_tracking_address(url)
}

/// Addresses that mailing services use to count opened mail. Hosts match with
/// everything below them; an empty host is any, for services that run under
/// the sender's own name.
fn is_tracking_address(url: &str) -> bool {
    const KNOWN: [(&str, &str); 9] = [
        ("", "/wf/open"),                      // SendGrid
        ("list-manage.com", "/track/open.php"), // Mailchimp
        ("mandrillapp.com", "/track/open.php"),
        ("awstrack.me", "/i0/"),               // Amazon SES
        ("pstmrk.it", "/open"),                // Postmark
        ("google-analytics.com", "/"),
        ("facebook.com", "/tr"),
        ("emltrk.com", "/"),                   // Litmus
        ("mailtrack.io", "/trace/"),
    ];
    let Ok(url) = url::Url::parse(url) else { return false };
    let (host, path) = (url.host_str().unwrap_or("").to_ascii_lowercase(), url.path().to_ascii_lowercase());
    KNOWN.iter().any(|(h, p)| {
        let below = |rest: &str| rest.is_empty() || p.ends_with('/') || rest.starts_with('/');
        (h.is_empty() || host == *h || host.strip_suffix(h).is_some_and(|r| r.ends_with('.')))
            && path.strip_prefix(p).is_some_and(below)
    })
}

/// What [`from_text`] starts with.
pub const PLAIN_TEXT: &str = "<div style=\"white-space:pre-wrap\">";

/// Plain text as HTML, with web addresses made clickable.
pub fn from_text(text: &str) -> String {
    static FINDER: LazyLock<LinkFinder> = LazyLock::new(|| {
        let mut f = LinkFinder::new();
        f.kinds(&[LinkKind::Url]);
        f
    });
    let mut out = String::from(PLAIN_TEXT);
    for span in FINDER.spans(text) {
        let escaped = html_escape::encode_double_quoted_attribute(span.as_str());
        if span.kind().is_some() && is_external_link(span.as_str()) {
            out.push_str(&format!("<a href=\"{escaped}\">{escaped}</a>"));
        } else {
            out.push_str(&html_escape::encode_text(span.as_str()));
        }
    }
    out.push_str("</div>");
    out
}

/// Cleans what the compose box produced, or what it is about to show when a
/// draft is opened: simple formatting, and only images that `image` knows.
pub fn clean_editor(html: &str, image: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> String {
    let out = Builder::empty()
        .add_tags(&[
            "b", "strong", "i", "em", "u", "s", "strike", "a", "p", "div", "br", "ul", "ol", "li",
            "blockquote", "span", "h1", "h2", "h3", "pre", "code", "img",
        ])
        .add_clean_content_tags(&["script", "style"])
        .add_generic_attributes(&["style"])
        .add_tag_attributes("a", &["href"])
        .add_tag_attributes("img", &["src", "alt", "width"])
        .filter_style_properties(HashSet::from([
            "color", "background-color", "font-family", "font-size", "font-weight", "font-style",
            "text-align", "text-decoration", "text-decoration-line", "margin", "margin-left",
            "padding", "padding-left", "border", "border-left",
        ]))
        .url_schemes(HashSet::from(["http", "https", "mailto", "cid", "mailimg"]))
        .url_relative(UrlRelative::Deny)
        .link_rel(None)
        .attribute_filter(move |tag, attr, value| match (tag, attr) {
            ("img", "src") => image(value).map(Cow::Owned),
            ("a", "href") => is_external_link(value).then_some(Cow::Borrowed(value)),
            (_, "style") => Some(Cow::Owned(defuse_css(value))),
            _ => Some(Cow::Borrowed(value)),
        })
        .clean(html)
        .to_string();
    drop_empty_images(&out)
}

/// An image whose address was refused is left as a bare tag; take that out too.
fn drop_empty_images(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<img") {
        let end = start + 1 + tag_end(&rest[start + 1..]) + 1;
        let tag = rest.get(start..end).unwrap_or(&rest[start..]);
        out.push_str(&rest[..start]);
        if tag.contains(" src=\"") {
            out.push_str(tag);
        }
        rest = rest.get(end..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// Splits a draft into the part being written and the quoted original below it.
pub fn split_quote(html: &str) -> (String, Option<String>) {
    // Lowercasing only ASCII keeps every position the same.
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    let mut cut = None;
    while let Some(start) = lower[from..].find("<div").map(|n| n + from) {
        let end = start + 1 + tag_end(&lower[start + 1..]);
        if lower[start..end].contains("gmail_quote") {
            cut = Some(start);
            break;
        }
        from = end;
    }
    let head = html[..cut.unwrap_or(html.len())].trim();
    let head = if cut.is_some() { head.strip_suffix("<br>").unwrap_or(head).trim_end() } else { head };
    (unwrap_div(head).to_string(), cut.map(|c| html[c..].to_string()))
}

/// Takes off the one `<div dir="ltr">` that goes round every message, so that
/// saving and reopening does not add another each time.
fn unwrap_div(html: &str) -> &str {
    let Some(inner) = html.strip_prefix("<div dir=\"ltr\">").and_then(|h| h.strip_suffix("</div>")) else {
        return html;
    };
    let mut depth = 0i32;
    for (i, _) in inner.match_indices('<') {
        if inner[i..].starts_with("<div") {
            depth += 1;
        } else if inner[i..].starts_with("</div") {
            depth -= 1;
        }
        if depth < 0 {
            return html;
        }
    }
    inner
}

/// Whether the compose box would lose some of this draft's formatting.
pub fn loses_formatting(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    ["<table", "<font", "<style", "src=\"http", "src='http", "src=http"].iter().any(|t| lower.contains(t))
}

/// A readable plain text version, for the text part of outgoing mail and for
/// quoting messages that came without one.
pub fn to_text(html: &str) -> String {
    let html = Builder::default()
        .link_rel(None)
        .rm_tags(&["img"])
        .clean(html)
        .to_string();
    let mut out = String::new();
    let mut rest = html.as_str();
    let mut pre = 0usize;
    while !rest.is_empty() {
        if let Some(tag) = rest.strip_prefix('<') {
            let end = tag_end(tag);
            let inner = &tag[..end];
            let closing = inner.starts_with('/');
            let name: String = inner
                .trim_start_matches('/')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            match name.as_str() {
                "br" => out.push('\n'),
                "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "table" | "ul"
                | "ol" => new_line(&mut out, 2),
                "pre" => {
                    new_line(&mut out, 1);
                    pre = if closing { pre.saturating_sub(1) } else { pre + 1 };
                }
                "li" if !closing => {
                    new_line(&mut out, 1);
                    out.push_str("- ");
                }
                "div" | "li" | "tr" | "hr" | "section" | "article" | "header" | "footer" => {
                    new_line(&mut out, 1)
                }
                "td" | "th" if closing => out.push(' '),
                _ => {}
            }
            rest = tag.get(end + 1..).unwrap_or("");
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            let text = html_escape::decode_html_entities(&rest[..end]);
            if pre > 0 {
                out.push_str(&text);
            } else {
                for c in text.chars() {
                    if !(c.is_ascii_whitespace() && out.ends_with(|p: char| p.is_ascii_whitespace())) {
                        out.push(if c.is_ascii_whitespace() { ' ' } else { c });
                    }
                }
            }
            rest = &rest[end..];
        }
    }
    let lines: Vec<&str> = out.lines().map(str::trim_end).collect();
    let mut text = String::new();
    let mut blank = 0;
    for line in lines {
        blank = if line.is_empty() { blank + 1 } else { 0 };
        if blank < 3 {
            text.push_str(line);
            text.push('\n');
        }
    }
    text.trim().replace('\u{a0}', " ")
}

/// Where a tag ends, skipping any `>` inside a quoted attribute.
fn tag_end(tag: &str) -> usize {
    let mut quoted = false;
    for (i, c) in tag.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '>' if !quoted => return i,
            _ => {}
        }
    }
    tag.len()
}

fn new_line(out: &mut String, count: usize) {
    while out.ends_with(' ') {
        out.pop();
    }
    if out.is_empty() {
        return;
    }
    let have = out.chars().rev().take_while(|c| *c == '\n').count();
    for _ in have..count {
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "mailimg://localhost/";

    fn show(raw: &str) -> String {
        clean(raw, Purpose::Display, |_| None)
    }

    #[test]
    fn removes_everything_that_can_run_or_load() {
        let hostile = [
            "<script>alert(1)</script>",
            "<img src=x onerror=alert(1)>",
            "<svg onload=alert(1)><script>alert(1)</script></svg>",
            "<iframe src='https://evil.test'></iframe>",
            "<object data='https://evil.test'></object><embed src='https://evil.test'>",
            "<form action='https://evil.test'><input name=password><button>Go</button></form>",
            "<meta http-equiv=refresh content='0;url=https://evil.test'>",
            "<base href='https://evil.test'>",
            "<link rel=stylesheet href='https://evil.test/a.css'>",
            "<a href='javascript:alert(1)'>x</a>",
            "<a href='JaVa\tScript:alert(1)'>x</a>",
            "<a href='data:text/html,<script>alert(1)</script>'>x</a>",
            "<a href='file:///c:/windows'>x</a>",
            "<a href='ms-msdt:/id'>x</a>",
            "<a href='tauri://localhost/'>x</a>",
            "<img src='data:image/svg+xml;base64,PHN2Zz4='>",
            "<img srcset='https://evil.test/a.png 2x'>",
            "<table background='https://evil.test/a.png'><tr><td>x</table>",
            "<video poster='https://evil.test/a.png' src='https://evil.test/v'></video>",
            "<div style='background:url(https://evil.test/a.png)'>x</div>",
            "<div style='background:u\\72l(https://evil.test/a.png)'>x</div>",
            "<div style='background:URL (https://evil.test/a.png)'>x</div>",
            "<style>@import 'https://evil.test/a.css'; p{background:URL(https://evil.test/a)}</style>",
            "<style>p{background:\\75 rl(https://evil.test/a)}</style>",
            "<math><mtext><table><mglyph><style><!--</style><img src onerror=alert(1)>",
            "<noscript><p title='</noscript><img src=x onerror=alert(1)>'>",
            "<style></style><img src=x onerror=alert(1)></style>",
        ];
        for raw in hostile {
            let out = show(raw).to_ascii_lowercase();
            for bad in [
                "<script", "onerror=", "onload=", "javascript:", "<iframe", "<object", "<embed", "<form",
                "<input", "<meta", "<base", "<link", "<svg", "<video", "srcset", "background=\"", "poster",
                "data:", "file:", "ms-msdt", "tauri:", " url(", ":url(", "@import",
            ] {
                assert!(!out.contains(bad), "{raw}\n  became {out}\n  which contains {bad}");
            }
        }
    }

    #[test]
    fn keeps_ordinary_formatting() {
        let out = show("<style>p{color:red}</style><table width=600 bgcolor='#eee'><tr><td style='padding:4px' class=x>Hi <b>there</b></table>");
        for kept in ["p{color:red}", "width=\"600\"", "bgcolor=\"#eee\"", "padding:4px", "<b>there</b>"] {
            assert!(out.contains(kept), "{kept} missing from {out}");
        }
    }

    #[test]
    fn remote_images_wait_for_permission_and_are_never_loaded_directly() {
        let raw = "<img src='https://t.test/pixel.gif'><img src='https://t.test/pixel.gif'><img src='cid:logo'>";
        let register = |i: ImageRef| Some(match i {
            ImageRef::Remote(_) => format!("{BASE}1"),
            ImageRef::Inline(cid) => format!("{BASE}{cid}"),
        });
        let blocked = render(raw, BASE, false, register);
        assert_eq!((blocked.remote_images, blocked.trackers), (1, 0));
        assert!(!blocked.document.contains("t.test"));
        assert!(blocked.document.contains("mailimg://localhost/logo"));

        let allowed = render(raw, BASE, true, register);
        assert!(!blocked.document.contains(SET_ASIDE) && !allowed.document.contains(SET_ASIDE));
        assert!(allowed.document.contains("mailimg://localhost/1"));
        assert!(!allowed.document.contains("t.test"), "the page never sees the real address");
    }

    #[test]
    fn hidden_trackers_are_never_loaded() {
        // What the page would load, with everything allowed.
        let loads = |raw: &str| {
            let asked = Arc::new(Mutex::new(Vec::new()));
            let seen = asked.clone();
            let page = render(raw, BASE, true, move |i| {
                seen.lock().unwrap().push(i);
                Some(format!("{BASE}1"))
            });
            let n = asked.lock().unwrap().len();
            assert!(!page.document.contains(SET_ASIDE), "{raw}");
            (n, page.remote_images, page.trackers)
        };
        for tracker in [
            "<img src='https://a.test/x' width=1 height=1>",
            "<img width='1' height='1' alt='a > b' src=\"https://a.test/x\">",
            "<IMG SRC=https://a.test/x WIDTH=0>",
            "<img src='https://a.test/x' style='WIDTH: 1px; height:1px !important'>",
            "<img src='https://a.test/x' width=600 height=200 style='display: none'>",
            "<img src='https://a.test/x' style='opacity:0'><!-- -->",
            "<img src='https://a.test/x' style='max-height:0;visibility:visible'>",
            "<img src='https://u1.ct.sendgrid.net/wf/open?upn=abc'>",
            "<img src='https://shop.us2.list-manage.com/track/open.php?u=1'>",
            "<img src='https://x.r.us-east-1.awstrack.me/I0/abc'>",
        ] {
            assert_eq!(loads(tracker), (0, 0, 1), "{tracker}");
        }
        for picture in [
            "<img src='https://a.test/hero.jpg'>",
            "<img src='https://a.test/hero.jpg' width=560 height=160>",
            "<img src='https://a.test/line.png' width=600 height=1>",
            "<img src='https://a.test/hero.jpg' width='100%' style='height:auto;opacity:1'>",
            "<img src='https://a.test/a.jpg' alt=' width=\"1\" height=\"1\"'>",
            "<img src='https://a.test/wf/opening.jpg'>",
            "<img src='https://notlist-manage.com/track/open.php'>",
            "<img src='https://www.facebook.com/travel.jpg'>",
        ] {
            assert_eq!(loads(picture), (1, 1, 0), "{picture}");
        }
        assert_eq!(loads("<style>x{} <img src=\"remote:0\" y=\"</style><img src='https://a.test/x' width=1 height=1>").0, 0);
        assert_eq!(loads("<img src='remote:0'>").0, 0);
    }

    #[test]
    fn the_page_policy_comes_before_the_mail() {
        let page = render("</body></html><b>x</b>", BASE, true, |_| None).document;
        let policy = page.find("Content-Security-Policy").unwrap();
        assert!(policy < page.find("<b>x</b>").unwrap());
        assert!(page.contains("default-src 'none'") && !page.contains("script-src"));
    }

    #[test]
    fn links_open_nothing_but_web_and_mail() {
        assert!(is_external_link("https://example.com/a?b=c") && is_external_link("mailto:a@b.c"));
        for bad in ["javascript:alert(1)", "file:///etc/passwd", "\\\\host\\share", "/relative", "tauri://localhost", "C:\\x.exe"] {
            assert!(!is_external_link(bad), "{bad}");
        }
    }

    #[test]
    fn text_becomes_escaped_html_with_links() {
        let out = from_text("a <b> & https://x.test/?a=1&b=2\nnext");
        assert!(out.contains("a &lt;b&gt; &amp; <a href=\"https://x.test/?a=1&amp;b=2\">"), "{out}");
        assert!(out.contains("\nnext"));
        assert_eq!(
            from_text("https://x.test/\"onmouseover=alert(1)"),
            "<div style=\"white-space:pre-wrap\"><a href=\"https://x.test/\">https://x.test/</a>\"onmouseover=alert(1)</div>"
        );
    }

    #[test]
    fn html_becomes_readable_text() {
        let html = "<style>p{}</style><p>Hello&nbsp;<b>Ann</b>,</p><p>One<br>Two</p><ul><li>x</li><li>y</li></ul><div>a &lt; b</div>";
        assert_eq!(to_text(html), "Hello Ann,\n\nOne\nTwo\n\n- x\n- y\n\na < b");
        assert_eq!(to_text("<a href=\"https://x.test/?q=>\">link</a>"), "link");
    }

    #[test]
    fn the_editor_allows_simple_formatting_only() {
        let out = clean_editor("<div onclick=x style='color:red'>Hi <b>x</b><script>1</script><img src=y><a href='javascript:1'>l</a></div>", |_| None);
        assert_eq!(out, "<div style=\"color:red\">Hi <b>x</b><a>l</a></div>");
        let out = clean_editor("<span style='position:fixed;font-size:20px;background-color:url(https://x.test/a)'>a</span>", |_| None);
        assert!(!out.contains("position") && out.contains("font-size:20px") && !out.contains("url("), "{out}");
    }

    #[test]
    fn the_editor_keeps_only_images_it_knows() {
        let html = "<img src=\"mailimg://localhost/7\" width=\"300\" onload=x> <img src=\"https://t.test/p.gif\"><img alt=\"a>b\">.";
        let out = clean_editor(html, |src| (src == "mailimg://localhost/7").then(|| "cid:a@b".into()));
        assert_eq!(out, "<img src=\"cid:a@b\" width=\"300\"> .");
    }

    #[test]
    fn a_draft_is_split_where_the_quote_starts() {
        let (head, tail) = split_quote("<div dir=\"ltr\"><div>Hi</div></div><br><DIV class=\"gmail_quote x\">On…<div>old</div></div>");
        assert_eq!((head.as_str(), tail.as_deref()), ("<div>Hi</div>", Some("<DIV class=\"gmail_quote x\">On…<div>old</div></div>")));
        assert_eq!(split_quote("<div dir=\"ltr\">a</div><div dir=\"ltr\">b</div>").0, "<div dir=\"ltr\">a</div><div dir=\"ltr\">b</div>");
        assert_eq!(split_quote("ÄÖ <div"), ("ÄÖ <div".into(), None));
    }
}
