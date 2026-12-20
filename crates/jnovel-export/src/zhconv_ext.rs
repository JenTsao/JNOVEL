use zhconv::{Variant, zhconv};

use crate::ChineseConversion;

pub fn parse_conversion_mode(raw: &str) -> ChineseConversion {
    // Normalize BCP-47 tags so e.g. "zh_TW" behaves identically to "zh-TW".
    let norm = raw.trim().replace('_', "-").to_ascii_lowercase();
    match norm.as_str() {
        "zh-hans" | "zh-cn" | "zh-sg" | "s" | "t2s" => ChineseConversion::ZhHans,
        "zh-hant" | "zh-hk" | "t" | "s2t" => ChineseConversion::ZhHant,
        "zh-tw" | "s2tw" | "t2tw" => ChineseConversion::ZhTw,
        _ => ChineseConversion::Keep,
    }
}

pub fn convert_chinese(text: &str, mode: ChineseConversion) -> String {
    if text.is_empty() {
        return String::new();
    }
    match mode {
        ChineseConversion::Keep => text.to_string(),
        ChineseConversion::ZhHans => zhconv(text, Variant::ZhHans),
        ChineseConversion::ZhHant => zhconv(text, Variant::ZhHant),
        ChineseConversion::ZhTw => zhconv(text, Variant::ZhTW),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_underscore_bcp47_and_converts() {
        assert_eq!(parse_conversion_mode("zh_TW"), ChineseConversion::ZhTw);
        assert_eq!(parse_conversion_mode("zh-CN"), ChineseConversion::ZhHans);
        assert_eq!(
            convert_chinese("繁體中文小說", ChineseConversion::ZhHans),
            "繁体中文小说"
        );
        let tw = convert_chinese("软件开发测试", ChineseConversion::ZhTw);
        assert!(tw.contains("軟體") || tw.contains("開發") || tw.contains("測試"));
    }
}
