use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Txt,
    ChapterTxt,
    Epub,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChineseConversion {
    Keep,
    ZhHans,
    ZhHant,
    ZhTw,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportFormatInfo {
    pub id: ExportFormat,
    pub label: String,
    pub extension: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub conversion: ChineseConversion,
    pub txt_encoding: String,
    pub first_line_indent_em: f32,
    pub embed_images: bool,
    pub archive_existing: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: ExportFormat::Epub,
            conversion: ChineseConversion::Keep,
            txt_encoding: "utf-8".to_string(),
            first_line_indent_em: 2.0,
            embed_images: true,
            archive_existing: true,
        }
    }
}

pub fn supported_formats() -> Vec<ExportFormatInfo> {
    vec![
        ExportFormatInfo {
            id: ExportFormat::Epub,
            label: "EPUB 3.0 电子书".to_string(),
            extension: ".epub".to_string(),
            description: "含封面、双导航目录、Kindle/Calibre 兼容修正与图片内嵌（M2 落地）"
                .to_string(),
        },
        ExportFormatInfo {
            id: ExportFormat::Txt,
            label: "单文件 TXT".to_string(),
            extension: ".txt".to_string(),
            description: "合集文本，支持 UTF-8 / UTF-8 BOM / GB18030（M2 落地）".to_string(),
        },
        ExportFormatInfo {
            id: ExportFormat::ChapterTxt,
            label: "分章目录 TXT".to_string(),
            extension: "dir".to_string(),
            description: "每章独立文本文件 + 书籍信息文件（M2 落地）".to_string(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_three_phase_one_formats() {
        let formats = supported_formats();
        assert_eq!(formats.len(), 3);
        assert_eq!(formats[0].id, ExportFormat::Epub);
    }
}
