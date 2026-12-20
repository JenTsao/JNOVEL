use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::LazyLock;

use html_escape::decode_html_entities;
use regex::Regex;
use scraper::{Html, Node, Selector};
use url::Url;

static RE_NUMERIC_PREFIX_TITLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d{1,5})\s*[.、:：\-]\s*(.+)$").unwrap());
static RE_MULTI_SPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t\u{00A0}]+").unwrap());
static RE_INLINE_HIDDEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:display\s*:\s*none|visibility\s*:\s*hidden|font-size\s*:\s*0(?:px|em|rem|%)?(?:\s|;|$))",
    )
    .unwrap()
});
static RE_STYLE_HIDDEN_CLASS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)\.([a-zA-Z_][a-zA-Z0-9_\-]*)\s*\{[^}]*display\s*:\s*none[^}]*\}").unwrap()
});
static RE_HTML_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static ALWAYS_SKIP_SELECTORS: LazyLock<Vec<Selector>> = LazyLock::new(|| {
    ["script", "style", "noscript"]
        .into_iter()
        .filter_map(|s| Selector::parse(s).ok())
        .collect()
});

#[derive(Debug, Clone)]
pub struct CleanOptions {
    pub filter_text_regex: Option<String>,
    pub filter_tags_css: Vec<String>,
    pub normalize_title: bool,
    pub paragraph_tag_closed: bool,
    pub paragraph_tag: String,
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
            paragraph_tag_closed: true,
            paragraph_tag: "<br>+".to_string(),
        }
    }
}

/// Pre-compiled chapter cleaner reused across an entire book export to avoid
/// recompiling CSS selectors and regexes on every chapter.
pub struct CompiledCleaner {
    skip_selectors: Vec<Selector>,
    filter_re: Option<Regex>,
    paragraph_split_re: Option<Regex>,
}

impl CompiledCleaner {
    pub fn new(opts: &CleanOptions) -> Self {
        let mut skip_selectors = Vec::with_capacity(opts.filter_tags_css.len());
        for css in &opts.filter_tags_css {
            if matches!(css.trim(), "script" | "style" | "noscript") {
                continue;
            }
            if let Ok(sel) = Selector::parse(css) {
                skip_selectors.push(sel);
            }
        }
        let filter_re = opts
            .filter_text_regex
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .and_then(|pat| Regex::new(pat).ok());
        let paragraph_split_re =
            if !opts.paragraph_tag_closed && !opts.paragraph_tag.trim().is_empty() {
                Regex::new(&format!("(?i){}", opts.paragraph_tag.trim())).ok()
            } else {
                None
            };
        Self {
            skip_selectors,
            filter_re,
            paragraph_split_re,
        }
    }

    pub fn clean_chapter_to_paragraphs(&self, raw_html: &str, chapter_title: &str) -> Vec<String> {
        let hidden_classes = if raw_html.contains("<style") || raw_html.contains("<STYLE") {
            collect_hidden_classes(raw_html)
        } else {
            HashSet::new()
        };

        let normalized_source: Cow<'_, str> = match self.paragraph_split_re.as_ref() {
            Some(re) => re.replace_all(raw_html, "\n"),
            None => Cow::Borrowed(raw_html),
        };

        let fragment = Html::parse_fragment(&normalized_source);
        let mut buf = String::with_capacity(256);
        let mut raw_lines = Vec::new();
        walk_element(
            fragment.root_element(),
            &self.skip_selectors,
            &hidden_classes,
            &mut buf,
            &mut raw_lines,
        );
        flush_line(&mut buf, &mut raw_lines);

        let norm_title = if chapter_title.is_empty() {
            String::new()
        } else {
            chapter_title.trim().replace([' ', '\u{3000}', '\t'], "")
        };

        let mut paragraphs = Vec::with_capacity(raw_lines.len());
        for (idx, line) in raw_lines.into_iter().enumerate() {
            let decoded = bounded_decode_entities_cow(&line);
            let stripped = clean_invisible_and_pua_cow(&decoded);
            let filtered: Cow<'_, str> = match self.filter_re.as_ref() {
                Some(re) => re.replace_all(&stripped, ""),
                None => Cow::Borrowed(&stripped),
            };
            let collapsed: Cow<'_, str> = if filtered.contains("  ")
                || filtered.contains('\t')
                || filtered.contains('\u{00A0}')
            {
                RE_MULTI_SPACE.replace_all(&filtered, " ")
            } else {
                Cow::Borrowed(&filtered)
            };
            let trimmed = collapsed.trim().trim_start_matches('\u{3000}').trim();
            if trimmed.is_empty() {
                continue;
            }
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
}

/// Removes HTML tags from highlighted search snippets (e.g. `<em>关键词</em>`).
pub fn strip_html_tags(input: &str) -> String {
    if !input.contains('<') && !input.contains('&') {
        return clean_invisible_and_pua(input).trim().to_string();
    }
    let stripped = if input.contains('<') {
        RE_HTML_TAG.replace_all(input, "")
    } else {
        Cow::Borrowed(input)
    };
    let decoded = bounded_decode_entities_cow(&stripped);
    clean_invisible_and_pua_cow(&decoded).trim().to_string()
}

/// Extracts resolved `http(s)` image URLs from chapter HTML (`img[src]` / `data-src` / `data-original`).
pub fn extract_image_urls(raw_html: &str, base_url: Option<&str>) -> Vec<String> {
    if !raw_html.contains("<img") && !raw_html.contains("<IMG") {
        return Vec::new();
    }
    static IMG_SEL: LazyLock<Selector> = LazyLock::new(|| Selector::parse("img").unwrap());
    let fragment = Html::parse_fragment(raw_html);
    let parsed_base = base_url.and_then(|b| Url::parse(b).ok());
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for img in fragment.select(&IMG_SEL) {
        let candidate = img
            .value()
            .attr("src")
            .or_else(|| img.value().attr("data-src"))
            .or_else(|| img.value().attr("data-original"))
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with("data:"));
        let Some(src) = candidate else {
            continue;
        };
        let resolved = if src.starts_with("http://") || src.starts_with("https://") {
            src.to_string()
        } else if let Some(base) = parsed_base.as_ref()
            && let Ok(joined) = base.join(src)
        {
            joined.to_string()
        } else {
            continue;
        };
        if seen.insert(resolved.clone()) {
            out.push(resolved);
        }
    }
    out
}

fn is_bad_char(ch: char) -> bool {
    let code = ch as u32;
    let is_zero_width = matches!(
        code,
        0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF | 0x2028 | 0x2029
    );
    let is_pua = matches!(code, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD);
    let is_bad_ctrl = ch.is_control() && !matches!(ch, '\n' | '\r' | '\t');
    is_zero_width || is_pua || is_bad_ctrl
}

/// Zero-allocation fast path when no invisible/control/PUA characters are present.
pub fn clean_invisible_and_pua_cow(input: &str) -> Cow<'_, str> {
    if !input.chars().any(is_bad_char) {
        return Cow::Borrowed(input);
    }
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if !is_bad_char(ch) {
            out.push(ch);
        }
    }
    Cow::Owned(out)
}

pub fn clean_invisible_and_pua(input: &str) -> String {
    clean_invisible_and_pua_cow(input).into_owned()
}

/// Zero-allocation fast path when no `&` entity marker is present.
pub fn bounded_decode_entities_cow(input: &str) -> Cow<'_, str> {
    if !input.contains('&') {
        return Cow::Borrowed(input);
    }
    let first = decode_html_entities(input);
    if first == input {
        return Cow::Borrowed(input);
    }
    let mut cur = first.into_owned();
    for _ in 0..3 {
        if !cur.contains('&') {
            break;
        }
        let next = decode_html_entities(&cur);
        if next == cur {
            break;
        }
        cur = next.into_owned();
    }
    Cow::Owned(cur)
}

pub fn bounded_decode_entities(input: &str) -> String {
    bounded_decode_entities_cow(input).into_owned()
}

/// Normalizes leading numeric titles like `1.序幕` -> `第1章 序幕`.
pub fn normalize_chapter_title(raw: &str) -> String {
    let decoded = bounded_decode_entities_cow(raw);
    let cleaned = clean_invisible_and_pua_cow(&decoded);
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

fn collect_hidden_classes(raw_html: &str) -> HashSet<String> {
    let mut classes = HashSet::new();
    for cap in RE_STYLE_HIDDEN_CLASS.captures_iter(raw_html) {
        classes.insert(cap[1].to_string());
    }
    classes
}

fn is_hidden_element(el: scraper::ElementRef<'_>, hidden_classes: &HashSet<String>) -> bool {
    if let Some(style) = el.value().attr("style")
        && RE_INLINE_HIDDEN.is_match(style)
    {
        return true;
    }
    if !hidden_classes.is_empty()
        && let Some(class_attr) = el.value().attr("class")
        && class_attr
            .split_whitespace()
            .any(|cls| hidden_classes.contains(cls))
    {
        return true;
    }
    false
}

fn should_skip_element(
    el: scraper::ElementRef<'_>,
    skip_selectors: &[Selector],
    hidden_classes: &HashSet<String>,
) -> bool {
    is_hidden_element(el, hidden_classes)
        || ALWAYS_SKIP_SELECTORS.iter().any(|sel| sel.matches(&el))
        || skip_selectors.iter().any(|sel| sel.matches(&el))
}

fn walk_element(
    el: scraper::ElementRef<'_>,
    skip_selectors: &[Selector],
    hidden_classes: &HashSet<String>,
    buf: &mut String,
    lines: &mut Vec<String>,
) {
    if should_skip_element(el, skip_selectors, hidden_classes) {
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
                    walk_element(child_el, skip_selectors, hidden_classes, buf, lines);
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

pub fn clean_chapter_to_paragraphs(
    raw_html: &str,
    chapter_title: &str,
    opts: &CleanOptions,
) -> Vec<String> {
    CompiledCleaner::new(opts).clean_chapter_to_paragraphs(raw_html, chapter_title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_entities_strips_pua_hidden_decoys_ads_and_dedups_title() {
        let html = r#"
          <style>.decoy { display: none; }</style>
          <div class="body">
            <p>第一章 启程</p>
            <script>alert('bad')</script>
            <div class="ads">点此领红包</div>
            <p style="display:none">防盗假段落</p>
            <span class="decoy">样式表隐藏假词</span>
            <p>A &amp; B &lt;C&gt;&#x200B;&#xE001; 正文内容。请勿开启浏览器阅读模式</p>
            <p>第二段<br>第三段</p>
          </div>
        "#;
        let opts = CleanOptions {
            filter_text_regex: Some("请勿开启浏览器阅读模式".to_string()),
            filter_tags_css: vec!["div.ads".to_string()],
            normalize_title: true,
            paragraph_tag_closed: true,
            paragraph_tag: "<br>+".to_string(),
        };
        let paras = clean_chapter_to_paragraphs(html, "第一章 启程", &opts);
        assert_eq!(paras.len(), 3);
        assert_eq!(paras[0], "A & B <C> 正文内容。");
        assert_eq!(paras[1], "第二段");
        assert_eq!(paras[2], "第三段");
    }

    #[test]
    fn splits_unclosed_paragraph_tags_and_extracts_images() {
        let html = r#"第一段<br><br>第二段<img data-src="/imgs/1.png"><img src="https://cdn.example.com/2.jpg">"#;
        let opts = CleanOptions {
            paragraph_tag_closed: false,
            paragraph_tag: "<br>+".to_string(),
            ..CleanOptions::default()
        };
        let paras = clean_chapter_to_paragraphs(html, "", &opts);
        assert_eq!(paras, vec!["第一段", "第二段"]);
        let imgs = extract_image_urls(html, Some("https://site.example.com/ch/1"));
        assert_eq!(
            imgs,
            vec![
                "https://site.example.com/imgs/1.png",
                "https://cdn.example.com/2.jpg"
            ]
        );
        assert_eq!(strip_html_tags("<em>诡秘</em>之主"), "诡秘之主");
    }

    #[test]
    fn cow_fast_paths_borrow_without_allocation() {
        let plain = "这是一段干净的普通中文段落。";
        assert!(matches!(
            clean_invisible_and_pua_cow(plain),
            Cow::Borrowed(_)
        ));
        assert!(matches!(
            bounded_decode_entities_cow(plain),
            Cow::Borrowed(_)
        ));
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
