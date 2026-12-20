use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use jnovel_core::SourceError;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use url::Url;

use crate::js_sandbox::run_js_transform;

static RE_XPATH_SIMPLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^//([a-zA-Z0-9_\-]+)(?:\[@([a-zA-Z0-9_\-]+)=['\x22]([^'\x22]+)['\x22]\])?(?:/(@[a-zA-Z0-9_\-]+|text\(\)))?$")
        .unwrap()
});

#[derive(Debug, Clone)]
pub enum TransformStep {
    Js(String),
    Base64Decode,
    RegexReplace {
        pattern: String,
        replacement: String,
    },
    Replace {
        from: String,
        to: String,
    },
    Trim,
}

#[derive(Debug, Clone)]
pub enum AttrHint {
    Text,
    Html,
    Attr(String),
}

#[derive(Debug, Clone)]
pub struct ParsedExpr {
    pub selector: String,
    pub attr: AttrHint,
    pub transforms: Vec<TransformStep>,
}

/// Splits a rule expression into `(selector, attr_hint, chained_transforms)`.
/// Supported transform tokens: `@js:`, `@base64:decode`, `@regex:<pat>=> <rep>`, `@replace:<a>=><b >`, `@trim`.
pub fn parse_expr(raw: &str) -> ParsedExpr {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedExpr {
            selector: String::new(),
            attr: AttrHint::Text,
            transforms: Vec::new(),
        };
    }

    // If expression starts directly with `@js:`, operate on full document HTML/text.
    let (selector_and_attr, transform_tail) = if let Some(idx) = find_first_transform(trimmed) {
        (trimmed[..idx].trim(), trimmed[idx..].trim())
    } else {
        (trimmed, "")
    };

    let (selector, attr) = split_attr_hint(selector_and_attr);
    let transforms = parse_transforms(transform_tail);

    ParsedExpr {
        selector,
        attr,
        transforms,
    }
}

fn find_first_transform(s: &str) -> Option<usize> {
    let markers = ["@js:", "@base64:", "@regex:", "@replace:", "@trim"];
    markers.iter().filter_map(|m| s.find(m)).min()
}

fn split_attr_hint(s: &str) -> (String, AttrHint) {
    let t = s.trim();
    if t.starts_with("//")
        && let Some(cap) = RE_XPATH_SIMPLE.captures(t)
    {
        let tag = &cap[1];
        let css = if let (Some(attr_name), Some(attr_val)) = (cap.get(2), cap.get(3)) {
            format!("{tag}[{}=\"{}\"]", attr_name.as_str(), attr_val.as_str())
        } else {
            tag.to_string()
        };
        let hint = match cap.get(4).map(|m| m.as_str()) {
            Some("text()") | None => AttrHint::Text,
            Some(a) => AttrHint::Attr(a.trim_start_matches('@').to_string()),
        };
        return (css, hint);
    }

    for (suffix, hint) in [
        ("@href", AttrHint::Attr("href".to_string())),
        ("@src", AttrHint::Attr("src".to_string())),
        ("@text", AttrHint::Text),
        ("@html", AttrHint::Html),
    ] {
        if let Some(base) = t.strip_suffix(suffix) {
            return (base.trim().to_string(), hint);
        }
    }

    if let Some(idx) = t.rfind("@attr(")
        && t.ends_with(')')
    {
        let attr_name = t[idx + 6..t.len() - 1].trim().to_string();
        return (t[..idx].trim().to_string(), AttrHint::Attr(attr_name));
    }

    if t.starts_with("meta[") {
        return (t.to_string(), AttrHint::Attr("content".to_string()));
    }

    (t.to_string(), AttrHint::Text)
}

fn parse_transforms(tail: &str) -> Vec<TransformStep> {
    if tail.is_empty() {
        return Vec::new();
    }
    let mut steps = Vec::new();
    let mut rest = tail;

    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("@js:") {
            if let Some(next_idx) = find_next_transform(after) {
                steps.push(TransformStep::Js(after[..next_idx].trim().to_string()));
                rest = after[next_idx..].trim();
            } else {
                steps.push(TransformStep::Js(after.trim().to_string()));
                break;
            }
        } else if let Some(after) = rest.strip_prefix("@base64:decode()") {
            steps.push(TransformStep::Base64Decode);
            rest = after.trim();
        } else if let Some(after) = rest.strip_prefix("@base64:decode") {
            steps.push(TransformStep::Base64Decode);
            rest = after.trim();
        } else if let Some(after) = rest.strip_prefix("@trim") {
            steps.push(TransformStep::Trim);
            rest = after.trim();
        } else if let Some(after) = rest.strip_prefix("@regex:") {
            let (seg, next) = match find_next_transform(after) {
                Some(idx) => (&after[..idx], after[idx..].trim()),
                None => (after, ""),
            };
            if let Some((pat, rep)) = seg.split_once("=>") {
                steps.push(TransformStep::RegexReplace {
                    pattern: pat.trim().to_string(),
                    replacement: rep.trim().to_string(),
                });
            }
            rest = next;
        } else if let Some(after) = rest.strip_prefix("@replace:") {
            let (seg, next) = match find_next_transform(after) {
                Some(idx) => (&after[..idx], after[idx..].trim()),
                None => (after, ""),
            };
            if let Some((from, to)) = seg.split_once("=>") {
                steps.push(TransformStep::Replace {
                    from: from.to_string(),
                    to: to.to_string(),
                });
            }
            rest = next;
        } else {
            break;
        }
    }

    steps
}

fn find_next_transform(s: &str) -> Option<usize> {
    let markers = ["@js:", "@base64:", "@regex:", "@replace:", "@trim"];
    markers.iter().filter_map(|m| s.find(m)).min()
}

pub fn apply_pipeline(input: &str, steps: &[TransformStep]) -> Result<String, SourceError> {
    let mut cur = input.to_string();
    for step in steps {
        cur = match step {
            TransformStep::Js(code) => run_js_transform(code, &cur, 50_000)?,
            TransformStep::Base64Decode => {
                let mut decoded_lines = Vec::new();
                for line in cur.lines() {
                    let t = line.trim();
                    if t.is_empty() {
                        continue;
                    }
                    let bytes = BASE64
                        .decode(t)
                        .map_err(|e| SourceError::Decrypt(format!("base64 decode failed: {e}")))?;
                    decoded_lines.push(String::from_utf8_lossy(&bytes).into_owned());
                }
                decoded_lines.join("\n")
            }
            TransformStep::RegexReplace {
                pattern,
                replacement,
            } => {
                thread_local! {
                    static RE_CACHE: std::cell::RefCell<std::collections::HashMap<String, Regex>> =
                        std::cell::RefCell::new(std::collections::HashMap::new());
                }
                RE_CACHE.with(|cache| -> Result<String, SourceError> {
                    let mut map = cache.borrow_mut();
                    if let Some(re) = map.get(pattern) {
                        return Ok(re.replace_all(&cur, replacement.as_str()).into_owned());
                    }
                    if map.len() > 128 {
                        map.clear();
                    }
                    let re = Regex::new(pattern).map_err(|e| {
                        SourceError::InvalidInput(format!("bad @regex pattern: {e}"))
                    })?;
                    let replaced = re.replace_all(&cur, replacement.as_str()).into_owned();
                    map.insert(pattern.clone(), re);
                    Ok(replaced)
                })?
            }
            TransformStep::Replace { from, to } => cur.replace(from.as_str(), to.as_str()),
            TransformStep::Trim => cur.trim().to_string(),
        };
    }
    Ok(cur)
}

pub fn resolve_abs_url(base_url: Option<&str>, href: &str) -> String {
    let t = href.trim();
    if t.is_empty() {
        return String::new();
    }
    if t.starts_with("http://") || t.starts_with("https://") {
        return t.to_string();
    }
    if let Some(base) = base_url
        && let Ok(base_parsed) = Url::parse(base)
        && let Ok(joined) = base_parsed.join(t)
    {
        return joined.to_string();
    }
    t.to_string()
}

pub fn extract_from_element(
    el: ElementRef<'_>,
    expr: &str,
    base_url: Option<&str>,
) -> Result<String, SourceError> {
    let parsed = parse_expr(expr);
    let raw = if parsed.selector.is_empty() || parsed.selector.eq_ignore_ascii_case("self") {
        extract_node_value(el, &parsed.attr, base_url)
    } else if parsed.selector.eq_ignore_ascii_case("html") {
        el.html()
    } else {
        let sel = Selector::parse(&parsed.selector).map_err(|e| {
            SourceError::InvalidInput(format!("invalid CSS selector '{}': {e:?}", parsed.selector))
        })?;
        match el.select(&sel).next() {
            Some(found) => extract_node_value(found, &parsed.attr, base_url),
            None => String::new(),
        }
    };
    apply_pipeline(&raw, &parsed.transforms)
}

pub fn extract_from_doc(
    doc: &Html,
    expr: &str,
    base_url: Option<&str>,
) -> Result<String, SourceError> {
    let parsed = parse_expr(expr);
    let raw = if parsed.selector.is_empty() || parsed.selector.eq_ignore_ascii_case("html") {
        doc.html()
    } else {
        let sel = Selector::parse(&parsed.selector).map_err(|e| {
            SourceError::InvalidInput(format!("invalid CSS selector '{}': {e:?}", parsed.selector))
        })?;
        match doc.select(&sel).next() {
            Some(found) => extract_node_value(found, &parsed.attr, base_url),
            None => String::new(),
        }
    };
    apply_pipeline(&raw, &parsed.transforms)
}

fn extract_node_value(el: ElementRef<'_>, attr: &AttrHint, base_url: Option<&str>) -> String {
    match attr {
        AttrHint::Text => el.text().collect::<String>().trim().to_string(),
        AttrHint::Html => el.inner_html(),
        AttrHint::Attr(name) => {
            let val = el.value().attr(name).unwrap_or_default();
            if name.eq_ignore_ascii_case("href") || name.eq_ignore_ascii_case("src") {
                resolve_abs_url(base_url, val)
            } else {
                val.trim().to_string()
            }
        }
    }
}

pub fn extract_og_meta(doc: &Html, key: &str) -> String {
    for attr in ["property", "name"] {
        let sel_str = format!("meta[{attr}=\"{key}\"]");
        if let Ok(sel) = Selector::parse(&sel_str)
            && let Some(el) = doc.select(&sel).next()
            && let Some(content) = el.value().attr("content")
            && !content.trim().is_empty()
        {
            return content.trim().to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_css_xpath_og_and_chained_transforms() {
        let html = r#"
          <html>
            <head>
              <meta property="og:novel:book_name" content="测试之书">
            </head>
            <body>
              <h1 id="title">第一章 启程（第1页）</h1>
              <div class="secret">5L2g5aW9</div>
              <a class="link" href="/book/99/">详情</a>
            </body>
          </html>
        "#;
        let doc = Html::parse_document(html);

        assert_eq!(extract_og_meta(&doc, "og:novel:book_name"), "测试之书");
        assert_eq!(
            extract_from_doc(&doc, "h1#title@js:r=r.replace(/（第\\d+页）$/,'')", None).unwrap(),
            "第一章 启程"
        );
        assert_eq!(
            extract_from_doc(&doc, "div.secret@base64:decode()", None).unwrap(),
            "你好"
        );
        assert_eq!(
            extract_from_doc(
                &doc,
                "//a[@class='link']/@href",
                Some("https://example.com")
            )
            .unwrap(),
            "https://example.com/book/99/"
        );
    }
}
