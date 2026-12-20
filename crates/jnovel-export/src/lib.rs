pub mod cleaner;
pub mod epub;
pub mod fs_name;
pub mod html_zip;
pub mod images;
pub mod txt;
pub mod zhconv_ext;

use std::path::{Path, PathBuf};

use jnovel_core::SourceError;
use serde::{Deserialize, Serialize};

pub use cleaner::{
    CleanOptions, bounded_decode_entities, clean_chapter_to_paragraphs, clean_invisible_and_pua,
    extract_image_urls, normalize_chapter_title, strip_html_tags,
};
pub use epub::export_epub3;
pub use fs_name::{archive_existing_output, safe_fs_name, write_bytes_atomic};
pub use html_zip::export_html_zip;
pub use images::{DetectedImageFormat, ImageAsset, prepare_image_asset, sniff_image_format};
pub use txt::{export_chapter_txt, export_single_txt};
pub use zhconv_ext::{convert_chinese, parse_conversion_mode};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Txt,
    ChapterTxt,
    Epub,
    HtmlZip,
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

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub conversion: ChineseConversion,
    pub txt_encoding: String,
    pub first_line_indent_em: f32,
    pub embed_images: bool,
    pub archive_existing: bool,
    pub clean: CleanOptions,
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
            clean: CleanOptions::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExportBook {
    pub source_id: String,
    pub book_id: String,
    pub title: String,
    pub author: String,
    pub intro: String,
    pub source_name: String,
    pub status: Option<String>,
    pub cover_bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct ExportChapter {
    pub id: String,
    pub title: String,
    pub volume: Option<String>,
    pub content_xhtml: String,
    pub inline_images: Vec<Vec<u8>>,
}

pub fn export_book(
    book: &ExportBook,
    chapters: &[ExportChapter],
    opts: &ExportOptions,
    output_dir: &Path,
) -> Result<PathBuf, SourceError> {
    match opts.format {
        ExportFormat::Txt => export_single_txt(book, chapters, opts, output_dir),
        ExportFormat::ChapterTxt => export_chapter_txt(book, chapters, opts, output_dir),
        ExportFormat::Epub => export_epub3(book, chapters, opts, output_dir),
        ExportFormat::HtmlZip => export_html_zip(book, chapters, opts, output_dir),
    }
}

pub fn supported_formats() -> Vec<ExportFormatInfo> {
    vec![
        ExportFormatInfo {
            id: ExportFormat::Epub,
            label: "EPUB 3.0 电子书".to_string(),
            extension: ".epub".to_string(),
            description: "含封面、双导航目录、Kindle/Calibre 兼容修正与图片内嵌".to_string(),
        },
        ExportFormatInfo {
            id: ExportFormat::Txt,
            label: "单文件 TXT".to_string(),
            extension: ".txt".to_string(),
            description: "合集文本，支持 UTF-8 / UTF-8 BOM / GB18030".to_string(),
        },
        ExportFormatInfo {
            id: ExportFormat::ChapterTxt,
            label: "分章目录 TXT".to_string(),
            extension: "dir".to_string(),
            description: "每章独立文本文件 + 书籍信息文件".to_string(),
        },
        ExportFormatInfo {
            id: ExportFormat::HtmlZip,
            label: "离线 HTML 阅读包".to_string(),
            extension: "_html.zip".to_string(),
            description: "零外链 CDN、支持浅/深主题切换与方向键翻章".to_string(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_four_export_formats() {
        let formats = supported_formats();
        assert_eq!(formats.len(), 4);
        assert_eq!(formats[0].id, ExportFormat::Epub);
        assert_eq!(formats[3].id, ExportFormat::HtmlZip);
    }

    #[test]
    fn exports_single_and_chapter_txt_with_zhconv() {
        let dir = tempfile::tempdir().unwrap();
        let book = ExportBook {
            source_id: "s1".into(),
            book_id: "b1".into(),
            title: "繁體測試".into(),
            author: "作者".into(),
            intro: "這是一本測試書".into(),
            source_name: "Test".into(),
            status: Some("連載".into()),
            cover_bytes: None,
        };
        let chapters = vec![ExportChapter {
            id: "1".into(),
            title: "第1章 開始".into(),
            volume: Some("卷一".into()),
            content_xhtml: "<p>你好，世界！</p>".into(),
            inline_images: Vec::new(),
        }];
        let opts = ExportOptions {
            format: ExportFormat::Txt,
            conversion: ChineseConversion::ZhHans,
            txt_encoding: "utf-8-bom".into(),
            ..ExportOptions::default()
        };
        let single_path = export_book(&book, &chapters, &opts, dir.path()).unwrap();
        let bytes = std::fs::read(&single_path).unwrap();
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
        let txt = String::from_utf8_lossy(&bytes[3..]);
        assert!(txt.contains("繁体测试"));
        assert!(txt.contains("第1章 开始"));
        assert!(txt.contains("你好，世界！"));

        let ch_opts = ExportOptions {
            format: ExportFormat::ChapterTxt,
            txt_encoding: "utf-8".into(),
            ..opts
        };
        let folder = export_book(&book, &chapters, &ch_opts, dir.path()).unwrap();
        assert!(folder.join("0000_书籍信息.txt").exists());
        assert!(folder.join("0001_第1章 开始.txt").exists());
    }
}
