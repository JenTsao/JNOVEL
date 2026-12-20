use std::sync::LazyLock;

use chardetng::EncodingDetector;
use encoding_rs::{BIG5, Encoding, GB18030, GBK, UTF_8};
use regex::Regex;

static RE_CONTENT_TYPE_CHARSET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)charset\s*=\s*["']?([a-zA-Z0-9_\-]+)"#).unwrap());
static RE_META_CHARSET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<meta[^>]+charset\s*=\s*["']?\s*([a-zA-Z0-9_\-]+)"#).unwrap()
});
static RE_META_HTTP_EQUIV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<meta[^>]+content\s*=\s*["'][^"']*charset\s*=\s*([a-zA-Z0-9_\-]+)"#).unwrap()
});

fn resolve_encoding(label: &str) -> Option<&'static Encoding> {
    let norm = label.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
    if norm.is_empty() || norm == "auto" {
        return None;
    }
    match norm.as_str() {
        "gb2312" | "gbk" | "cp936" => Some(GBK),
        "gb18030" => Some(GB18030),
        "big5" | "big5-hkscs" | "cp950" => Some(BIG5),
        "utf8" | "utf-8" | "utf-8-bom" => Some(UTF_8),
        _ => Encoding::for_label(norm.as_bytes()),
    }
}

fn sniff_meta_charset(bytes: &[u8]) -> Option<&'static Encoding> {
    let head_len = bytes.len().min(4096);
    let head = String::from_utf8_lossy(&bytes[..head_len]);
    if let Some(cap) = RE_META_CHARSET.captures(&head)
        && let Some(enc) = resolve_encoding(&cap[1])
    {
        return Some(enc);
    }
    if let Some(cap) = RE_META_HTTP_EQUIV.captures(&head)
        && let Some(enc) = resolve_encoding(&cap[1])
    {
        return Some(enc);
    }
    None
}

/// Decodes raw HTTP response bytes using priority:
/// explicit rule override -> HTTP Content-Type charset -> HTML `<meta charset>` -> chardetng -> UTF-8.
pub fn decode_html_bytes(
    bytes: &[u8],
    explicit_encoding: Option<&str>,
    content_type_header: Option<&str>,
) -> (String, String) {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (text, _, _) = UTF_8.decode(&bytes[3..]);
        return (text.into_owned(), "utf-8".to_string());
    }

    let enc = explicit_encoding
        .and_then(resolve_encoding)
        .or_else(|| {
            content_type_header
                .and_then(|ct| RE_CONTENT_TYPE_CHARSET.captures(ct))
                .and_then(|cap| resolve_encoding(&cap[1]))
        })
        .or_else(|| sniff_meta_charset(bytes))
        .unwrap_or_else(|| {
            if std::str::from_utf8(bytes).is_ok() {
                UTF_8
            } else {
                let mut detector = EncodingDetector::new();
                detector.feed(bytes, true);
                detector.guess(None, true)
            }
        });

    let (decoded, used_enc, _) = enc.decode(bytes);
    (decoded.into_owned(), used_enc.name().to_ascii_lowercase())
}

/// Encodes UTF-8 text into the requested TXT output charset (`utf-8`, `utf-8-bom`, `gb18030`, `gbk`, `big5`).
pub fn encode_text_bytes(text: &str, encoding_name: &str) -> (Vec<u8>, &'static str) {
    let norm = encoding_name.trim().to_ascii_lowercase();
    match norm.as_str() {
        "utf-8-bom" | "utf8-bom" => {
            let mut out = Vec::with_capacity(3 + text.len());
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(text.as_bytes());
            (out, "utf-8-bom")
        }
        "gb18030" => {
            let (cow, _, _) = GB18030.encode(text);
            (cow.into_owned(), "gb18030")
        }
        "gbk" | "gb2312" => {
            let (cow, _, _) = GBK.encode(text);
            (cow.into_owned(), "gbk")
        }
        "big5" => {
            let (cow, _, _) = BIG5.encode(text);
            (cow.into_owned(), "big5")
        }
        _ => (text.as_bytes().to_vec(), "utf-8"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_gbk_meta_charset_without_http_header() {
        let html =
            r#"<html><head><meta charset="gbk"></head><body><h1>玄幻小说搜索</h1></body></html>"#;
        let (gbk_bytes, _, _) = GBK.encode(html);
        let (decoded, enc) = decode_html_bytes(&gbk_bytes, None, None);
        assert!(decoded.contains("玄幻小说搜索"));
        assert!(enc == "gbk" || enc == "gb18030");
    }

    #[test]
    fn decodes_big5_bytes_via_chardetng_or_header() {
        let html = "<html><body>繁體中文小說測試頁面內容</body></html>";
        let (big5_bytes, _, _) = BIG5.encode(html);
        let (decoded, enc) = decode_html_bytes(&big5_bytes, None, Some("text/html; charset=big5"));
        assert!(decoded.contains("繁體中文小說"));
        assert_eq!(enc, "big5");
    }

    #[test]
    fn encodes_utf8_bom_and_gb18030() {
        let (bom, label) = encode_text_bytes("测试", "utf-8-bom");
        assert_eq!(label, "utf-8-bom");
        assert_eq!(&bom[..3], &[0xEF, 0xBB, 0xBF]);

        let (gb, label2) = encode_text_bytes("中文小说", "gb18030");
        assert_eq!(label2, "gb18030");
        let (back, _, _) = GB18030.decode(&gb);
        assert_eq!(back, "中文小说");
    }
}
