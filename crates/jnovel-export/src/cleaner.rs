use std::sync::LazyLock;

use html_escape::decode_html_entities;
use regex::Regex;
use scraper::{Html, Node, Selector};

static RE_NUMERIC_PREFIX_TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{1,5})\s*[.、:：\-]\s*(.+)$").unwrap());
static RE_MULTI_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t\u{00A0}]+").unwrap());

#[derive(Debug, Clone)]
pub struct CleanOptions {
    pub filter_text_regex: Option<String>,
    pub filter_tags_css: Vec<String>,
    pub normalize_title: bool,
}

impl Default for CleanOptions {
    fn default() -> Self {
        Self {
            filter_text_regex: None,
            filter_tags_css: vec![
                "script".to_string(),
                "style".to_string(),
                "noscript".to_string(),
            ],
            normalize_title: true,
        }
    }
}

/// Removes invisible control characters, zero-width formatters, and Private Use Area glyphs
/// while preserving newlines/tabs and all normal text (including `<`, `>`, `&`).
pub fn clean_invisible_and_pua(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let code = ch as u32;
        let is_zero_width = matches!(
            code,
            0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF | 0x2028 | 0x2029
        );
        let is_pua = matches!(code, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD);
        let is_bad_ctrl = ch.is_control() && !matches!(ch, '\n' | '\r' | '\t');
        if !is_zero_width && !is_pua && !is_bad_ctrl {
            out.push(ch);
        }
    }
    out
}

/// Decodes HTML entities iteratively (up to 4 passes) until convergence.
pub fn bounded_decode_entities(input: &str) -> String {
    let mut cur = input.to_string();
    for _ in 0..4 {
        let next = decode_html_entities(&cur).into_owned();
        if next == cur {
            break;
        }
        cur = next;
    }
    cur
}

/// Normalizes leading numeric titles like `1.序幕` -> `第1章 序幕`.
pub fn normalize_chapter_title(raw: &str) -> String {
    let cleaned = clean_invisible_and_pua(&bounded_decode_entities(raw));
    let trimmed = cleaned.trim();
    if trimmed.starts_with('第') {
        return trimmed.to_string();
    }
    if let Some(cap) = RE_NUMERIC_PREFIX_TITLE.captures(trimmed) {
        let num = &cap[1];
        let rest = cap[2].trim();
        if !rest.is_empty() {
            return format!("第{num}章 {rest}");
        }
    }
    trimmed.to_string()
}

fn should_skip_element(el: scraper::ElementRef<'_>, skip_selectors: &[Selector]) -> bool {
    skip_selectors.iter().any(|sel| sel.matches(&el))
}

fn walk_element(
    el: scraper::ElementRef<'_>,
    skip_selectors: &[Selector],
    buf: &mut String,
    lines: &mut Vec<String>,
) {
    if should_skip_element(el, skip_selectors) {
        return;
    }
    let tag = el.value().name();
    if tag.eq_ignore_ascii_case("br") {
        flush_line(buf, lines);
        return;
    }
    let is_block = matches!(
        tag,
        "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "blockquote" | "section"
    );
    if is_block {
        flush_line(buf, lines);
    }
    for child in el.children() {
        match child.value() {
            Node::Text(text) => buf.push_str(&text.text),
            Node::Element(_) => {
                if let Some(child_el) = scraper::ElementRef::wrap(child) {
                    walk_element(child_el, skip_selectors, buf, lines);
                }
            }
            _ => {}
        }
    }
    if is_block {
        flush_line(buf, lines);
    }
}

fn flush_line(buf: &mut String, lines: &mut Vec<String>) {
    if buf.is_empty() {
        return;
    }
    let taken = std::mem::take(buf);
    for seg in taken.split(['\n', '\r']) {
        let trimmed = seg.trim();
        if !trimmed.is_empty() {
            lines.push(trimmed.to_string());
        }
    }
}

/// Cleans raw chapter HTML (or plain text) into normalized paragraph strings.
/// Legal characters like `<`, `>`, `&` decoded from entities are preserved in plain text
/// so downstream writers (`quick-xml` for EPUB, direct write for TXT) escape exactly once.
pub fn clean_chapter_to_paragraphs(
    raw_html: &str,
    chapter_title: &str,
    opts: &CleanOptions,
) -> Vec<String> {
    let mut skip_selectors = Vec::new();
    for css in &opts.filter_tags_css {
        if let Ok(sel) = Selector::parse(css) {
            skip_selectors.push(sel);
        }
    }
    for always in ["script", "style", "noscript"] {
        if let Ok(sel) = Selector::parse(always) {
            skip_selectors.push(sel);
        }
    }

    let fragment = Html::parse_fragment(raw_html);
    let mut buf = String::new();
    let mut raw_lines = Vec::new();
    walk_element(
        fragment.root_element(),
        &skip_selectors,
        &mut buf,
        &mut raw_lines,
    );
    flush_line(&mut buf, &mut raw_lines);

    let filter_re = opts
        .filter_text_regex
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|pat| Regex::new(pat).ok());

    let norm_title = chapter_title.trim().replace([' ', '\u{3000}', '\t'], "");

    let mut paragraphs = Vec::with_capacity(raw_lines.len());
    for (idx, line) in raw_lines.into_iter().enumerate() {
        let decoded = bounded_decode_entities(&line);
        let stripped = clean_invisible_and_pua(&decoded);
        let filtered = if let Some(re) = filter_re.as_ref() {
            re.replace_all(&stripped, "").into_owned()
        } else {
            stripped
        };
        let collapsed = RE_MULTI_SPACE.replace_all(&filtered, " ");
        let trimmed = collapsed.trim().trim_start_matches('\u{3000}').trim();
        if trimmed.is_empty() {
            continue;
        }
        // Drop duplicate leading chapter title lines.
        if idx == 0 && !norm_title.is_empty() {
            let norm_line = trimmed.replace([' ', '\u{3000}', '\t'], "");
            if norm_line == norm_title {
                continue;
            }
        }
        paragraphs.push(trimmed.to_string());
    }
    paragraphs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_entities_strips_pua_and_ads_and_dedups_title() {
        let html = r#"
          <div class="body">
            <p>第一章 启程</p>
            <script>alert('bad')</script>
            <div class="ads">点此领红包</div>
            <p>A &amp; B &lt;C&gt;&#x200B;&#xE001; 正文内容。请勿开启浏览器阅读模式</p>
            <p>第二段<br>第三段</p>
          </div>
        "#;
        let opts = CleanOptions {
            filter_text_regex: Some("请勿开启浏览器阅读模式".to_string()),
            filter_tags_css: vec!["div.ads".to_string()],
            normalize_title: true,
        };
        let paras = clean_chapter_to_paragraphs(html, "第一章 启程", &opts);
        assert_eq!(paras.len(), 3);
        assert_eq!(paras[0], "A & B <C> 正文内容。");
        assert_eq!(paras[1], "第二段");
        assert_eq!(paras[2], "第三段");
    }

    #[test]
    fn normalizes_numeric_chapter_title() {
        assert_eq!(normalize_chapter_title("1.序章"), "第1章 序章");
        assert_eq!(
            normalize_chapter_title("第12章 已有前缀"),
            "第12章 已有前缀"
        );
    }
}
