use std::fs;
use std::path::{Path, PathBuf};

use jnovel_core::{SourceError, encode_text_bytes};

use crate::cleaner::{CompiledCleaner, normalize_chapter_title};
use crate::fs_name::{archive_existing_output, safe_fs_name, write_bytes_atomic};
use crate::zhconv_ext::convert_chinese;
use crate::{ExportBook, ExportChapter, ExportOptions};

fn build_book_header(book: &ExportBook, opts: &ExportOptions) -> String {
    let title = convert_chinese(&book.title, opts.conversion);
    let author = convert_chinese(&book.author, opts.conversion);
    let intro = convert_chinese(&book.intro, opts.conversion);

    let mut out = String::new();
    out.push_str(&format!("书名：{title}\n"));
    out.push_str(&format!("作者：{author}\n"));
    if !book.source_name.is_empty() {
        out.push_str(&format!("来源：{}\n", book.source_name));
    }
    if let Some(status) = book.status.as_deref().filter(|s| !s.is_empty()) {
        out.push_str(&format!(
            "状态：{}\n",
            convert_chinese(status, opts.conversion)
        ));
    }
    if !intro.trim().is_empty() {
        out.push_str("\n简介：\n");
        for line in intro.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                out.push_str(&format!("　　{trimmed}\n"));
            }
        }
    }
    out.push('\n');
    out
}

pub fn export_single_txt(
    book: &ExportBook,
    chapters: &[ExportChapter],
    opts: &ExportOptions,
    output_dir: &Path,
) -> Result<PathBuf, SourceError> {
    fs::create_dir_all(output_dir)?;
    let title_conv = convert_chinese(&book.title, opts.conversion);
    let file_name = format!("{}.txt", safe_fs_name(&title_conv, 80));
    let out_path = output_dir.join(file_name);
    if opts.archive_existing && out_path.exists() {
        archive_existing_output(&out_path)?;
    }

    let cleaner = CompiledCleaner::new(&opts.clean);
    let mut text = String::with_capacity(chapters.len().saturating_mul(2048));
    text.push_str(&build_book_header(book, opts));
    let mut last_volume: Option<String> = None;

    for ch in chapters {
        if let Some(vol) = ch.volume.as_deref().filter(|v| !v.trim().is_empty()) {
            let vol_conv = convert_chinese(vol.trim(), opts.conversion);
            if last_volume.as_deref() != Some(vol_conv.as_str()) {
                text.push_str(&format!("\n==== {vol_conv} ====\n\n"));
                last_volume = Some(vol_conv);
            }
        }

        let norm_title = if opts.clean.normalize_title {
            normalize_chapter_title(&ch.title)
        } else {
            ch.title.trim().to_string()
        };
        let ch_title = convert_chinese(&norm_title, opts.conversion);
        text.push_str(&format!("{ch_title}\n\n"));

        let paras = cleaner.clean_chapter_to_paragraphs(&ch.content_xhtml, &norm_title);
        for p in paras {
            let p_conv = convert_chinese(&p, opts.conversion);
            text.push_str(&format!("　　{p_conv}\n"));
        }
        text.push('\n');
    }

    let (bytes, _) = encode_text_bytes(&text, &opts.txt_encoding);
    write_bytes_atomic(&out_path, &bytes)?;
    Ok(out_path)
}

pub fn export_chapter_txt(
    book: &ExportBook,
    chapters: &[ExportChapter],
    opts: &ExportOptions,
    output_dir: &Path,
) -> Result<PathBuf, SourceError> {
    fs::create_dir_all(output_dir)?;
    let title_conv = convert_chinese(&book.title, opts.conversion);
    let folder = output_dir.join(safe_fs_name(&title_conv, 80));
    if opts.archive_existing && folder.exists() {
        archive_existing_output(&folder)?;
    }
    fs::create_dir_all(&folder)?;

    let cleaner = CompiledCleaner::new(&opts.clean);
    let header = build_book_header(book, opts);
    let (header_bytes, _) = encode_text_bytes(&header, &opts.txt_encoding);
    write_bytes_atomic(&folder.join("0000_书籍信息.txt"), &header_bytes)?;

    for (idx, ch) in chapters.iter().enumerate() {
        let norm_title = if opts.clean.normalize_title {
            normalize_chapter_title(&ch.title)
        } else {
            ch.title.trim().to_string()
        };
        let ch_title = convert_chinese(&norm_title, opts.conversion);
        let mut body = format!("{ch_title}\n\n");
        for p in cleaner.clean_chapter_to_paragraphs(&ch.content_xhtml, &norm_title) {
            let p_conv = convert_chinese(&p, opts.conversion);
            body.push_str(&format!("　　{p_conv}\n"));
        }
        let filename = format!("{:04}_{}.txt", idx + 1, safe_fs_name(&ch_title, 60));
        let (bytes, _) = encode_text_bytes(&body, &opts.txt_encoding);
        write_bytes_atomic(&folder.join(filename), &bytes)?;
    }

    Ok(folder)
}
