// Clean-room A5 CJK PDF backend built on `pdf-writer` (MIT OR Apache-2.0).
// Uses standard Type0 CIDFont (`STSong-Light` + `UniGB-UCS2-H` UTF-16BE) so PDFs are
// compact, searchable, and require zero bundled font files or legacy `lopdf` dependencies.

use std::path::{Path, PathBuf};

use jnovel_core::SourceError;
use pdf_writer::types::{CidFontType, FontFlags, SystemInfo};
use pdf_writer::{Content, Filter, Name, Pdf, Rect, Ref, Str};

use crate::cleaner::{CompiledCleaner, normalize_chapter_title};
use crate::fs_name::{archive_existing_output, safe_fs_name};
use crate::images::{DetectedImageFormat, sniff_image_format};
use crate::zhconv_ext::convert_chinese;
use crate::{ExportBook, ExportChapter, ExportOptions};

const A5_W: f32 = 419.53; // 148 mm in pt
const A5_H: f32 = 595.28; // 210 mm in pt
const MARGIN_X: f32 = 42.52; // 15 mm in pt
const MARGIN_TOP: f32 = 42.52;
const MARGIN_BOTTOM: f32 = 42.52;

const WRAP_OVERFLOW_TOLERANCE: usize = 6;
const MAX_HW_BODY: usize = 64;
const MAX_HW_TITLE: usize = 38;

#[derive(Clone, Copy)]
struct LineSpec {
    font_size: f32,
    leading: f32,
    centered: bool,
    extra_gap_before: f32,
    extra_gap_after: f32,
}

enum LayoutItem {
    Line { text: String, spec: LineSpec },
    Blank(f32),
    PageBreak,
}

/// Kept for API compatibility; returns `explicit` if it points to a readable file.
pub fn resolve_default_cjk_font_path(explicit: Option<&Path>) -> Option<PathBuf> {
    explicit.filter(|p| p.is_file()).map(Path::to_path_buf)
}

fn char_visual_width(c: char) -> usize {
    match c {
        '\u{1100}'..='\u{115F}'
        | '\u{2E80}'..='\u{303E}'
        | '\u{3040}'..='\u{33BF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{A000}'..='\u{A4CF}'
        | '\u{AC00}'..='\u{D7AF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE6F}'
        | '\u{FF01}'..='\u{FF60}'
        | '\u{FFE0}'..='\u{FFE6}'
        | '\u{20000}'..='\u{2FA1F}' => 2,
        _ => 1,
    }
}

fn is_no_break_before(c: char) -> bool {
    matches!(
        c,
        '，' | '。'
            | '、'
            | '；'
            | '：'
            | '！'
            | '？'
            | '）'
            | '》'
            | '」'
            | '』'
            | '】'
            | '〉'
            | '〕'
            | '…'
            | '—'
            | '～'
            | '·'
            | '.'
            | ','
            | '!'
            | '?'
            | ')'
            | ';'
            | ':'
            | '>'
    )
}

/// Pre-wraps CJK text by visual half-width units while respecting kinsoku punctuation rules.
pub fn pre_wrap_cjk_line(line: &str, max_half_widths: usize) -> Vec<String> {
    if line.is_empty() {
        return vec![String::new()];
    }
    let max_overflow = max_half_widths + WRAP_OVERFLOW_TOLERANCE;
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut current_width = 0usize;

    for c in line.chars() {
        let w = char_visual_width(c);
        let would_overflow = current_width + w > max_half_widths;
        let over_tolerance = current_width + w > max_overflow;
        if would_overflow && !current.is_empty() && (!is_no_break_before(c) || over_tolerance) {
            segments.push(current);
            current = String::new();
            current_width = 0;
        }
        current.push(c);
        current_width += w;
    }
    if !current.is_empty() {
        segments.push(current);
    }
    if segments.is_empty() {
        segments.push(String::new());
    }
    segments
}

fn utf16be_bytes(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for unit in s.encode_utf16() {
        out.extend_from_slice(&unit.to_be_bytes());
    }
    out
}

fn approx_text_width_pt(text: &str, font_size: f32) -> f32 {
    let half_widths: usize = text.chars().map(char_visual_width).sum();
    (half_widths as f32) * font_size * 0.5
}

pub fn export_pdf(
    book: &ExportBook,
    chapters: &[ExportChapter],
    opts: &ExportOptions,
    output_dir: &Path,
) -> Result<PathBuf, SourceError> {
    export_pdf_with_font(book, chapters, opts, output_dir, None)
}

pub fn export_pdf_with_font(
    book: &ExportBook,
    chapters: &[ExportChapter],
    opts: &ExportOptions,
    output_dir: &Path,
    _font_path_override: Option<&Path>,
) -> Result<PathBuf, SourceError> {
    let conv = |s: &str| convert_chinese(s, opts.conversion);
    let title = conv(&book.title);
    let author = conv(&book.author);
    let intro = conv(&book.intro);

    let title_spec = LineSpec {
        font_size: 18.0,
        leading: 26.0,
        centered: true,
        extra_gap_before: 0.0,
        extra_gap_after: 2.0,
    };
    let meta_spec = LineSpec {
        font_size: 10.5,
        leading: 16.0,
        centered: false,
        extra_gap_before: 0.0,
        extra_gap_after: 0.0,
    };
    let vol_spec = LineSpec {
        font_size: 15.0,
        leading: 22.0,
        centered: true,
        extra_gap_before: 10.0,
        extra_gap_after: 10.0,
    };
    let ch_spec = LineSpec {
        font_size: 13.5,
        leading: 20.0,
        centered: false,
        extra_gap_before: 0.0,
        extra_gap_after: 4.0,
    };
    let body_spec = LineSpec {
        font_size: 10.0,
        leading: 15.5,
        centered: false,
        extra_gap_before: 0.0,
        extra_gap_after: 0.0,
    };

    let mut items = Vec::new();
    items.push(LayoutItem::Blank(60.0));
    for seg in pre_wrap_cjk_line(&title, MAX_HW_TITLE) {
        items.push(LayoutItem::Line {
            text: seg,
            spec: title_spec,
        });
    }
    items.push(LayoutItem::Blank(18.0));
    if !author.trim().is_empty() {
        items.push(LayoutItem::Line {
            text: format!("作者：{}", author.trim()),
            spec: meta_spec,
        });
    }
    if let Some(status) = book.status.as_deref().filter(|s| !s.trim().is_empty()) {
        items.push(LayoutItem::Line {
            text: format!("状态：{}", conv(status.trim())),
            spec: meta_spec,
        });
    }
    if !intro.trim().is_empty() {
        items.push(LayoutItem::Blank(12.0));
        items.push(LayoutItem::Line {
            text: "简介：".to_string(),
            spec: meta_spec,
        });
        for line in intro.trim().lines() {
            let t = line.trim();
            if t.is_empty() {
                items.push(LayoutItem::Blank(6.0));
            } else {
                for seg in pre_wrap_cjk_line(t, MAX_HW_BODY) {
                    items.push(LayoutItem::Line {
                        text: seg,
                        spec: meta_spec,
                    });
                }
            }
        }
    }
    items.push(LayoutItem::PageBreak);

    let cleaner = CompiledCleaner::new(&opts.clean);
    let mut last_volume: Option<String> = None;
    for ch in chapters {
        if let Some(vol) = ch.volume.as_deref().filter(|v| !v.trim().is_empty()) {
            let v_conv = conv(vol.trim());
            if last_volume.as_deref() != Some(v_conv.as_str()) {
                items.push(LayoutItem::Line {
                    text: v_conv.clone(),
                    spec: vol_spec,
                });
                last_volume = Some(v_conv);
            }
        }

        let raw_title = if opts.clean.normalize_title {
            normalize_chapter_title(&ch.title)
        } else {
            ch.title.clone()
        };
        let ch_title = conv(&raw_title);
        for seg in pre_wrap_cjk_line(&ch_title, MAX_HW_TITLE) {
            items.push(LayoutItem::Line {
                text: seg,
                spec: ch_spec,
            });
        }
        items.push(LayoutItem::Blank(4.0));

        let paragraphs = cleaner.clean_chapter_to_paragraphs(&ch.content_xhtml, &raw_title);
        for p in paragraphs {
            let indented = format!("\u{3000}\u{3000}{}", conv(&p));
            for seg in pre_wrap_cjk_line(&indented, MAX_HW_BODY) {
                items.push(LayoutItem::Line {
                    text: seg,
                    spec: body_spec,
                });
            }
            items.push(LayoutItem::Blank(2.5));
        }
        items.push(LayoutItem::PageBreak);
    }

    // Build page content streams.
    let mut pages_content: Vec<Vec<u8>> = Vec::new();
    let mut cur = Content::new();
    let mut y = A5_H - MARGIN_TOP;
    let mut page_has_content = false;
    let font_name = Name(b"F1");

    let flush_page = |cur: &mut Content, pages: &mut Vec<Vec<u8>>, has: &mut bool| {
        if *has {
            let taken = std::mem::replace(cur, Content::new());
            pages.push(taken.finish().to_vec());
            *has = false;
        }
    };

    for item in items {
        match item {
            LayoutItem::PageBreak => {
                flush_page(&mut cur, &mut pages_content, &mut page_has_content);
                y = A5_H - MARGIN_TOP;
            }
            LayoutItem::Blank(gap) => {
                if page_has_content {
                    y -= gap;
                    if y < MARGIN_BOTTOM {
                        flush_page(&mut cur, &mut pages_content, &mut page_has_content);
                        y = A5_H - MARGIN_TOP;
                    }
                }
            }
            LayoutItem::Line { text, spec } => {
                y -= spec.extra_gap_before;
                if y - spec.leading < MARGIN_BOTTOM && page_has_content {
                    flush_page(&mut cur, &mut pages_content, &mut page_has_content);
                    y = A5_H - MARGIN_TOP;
                }
                let baseline_y = y - spec.font_size;
                let x = if spec.centered {
                    let w = approx_text_width_pt(&text, spec.font_size);
                    ((A5_W - w) * 0.5).max(MARGIN_X)
                } else {
                    MARGIN_X
                };
                let encoded = utf16be_bytes(&text);
                cur.begin_text();
                cur.set_font(font_name, spec.font_size);
                cur.next_line(x, baseline_y);
                cur.show(Str(&encoded));
                cur.end_text();
                page_has_content = true;
                y -= spec.leading + spec.extra_gap_after;
            }
        }
    }
    flush_page(&mut cur, &mut pages_content, &mut page_has_content);
    if pages_content.is_empty() {
        pages_content.push(Content::new().finish().to_vec());
    }

    // Optional JPEG cover page XObject.
    let jpeg_cover: Option<(Vec<u8>, u32, u32)> = if opts.embed_images
        && let Some(ref cover_bytes) = book.cover_bytes
        && sniff_image_format(cover_bytes) == DetectedImageFormat::Jpeg
        && let Ok(reader) =
            image::ImageReader::new(std::io::Cursor::new(cover_bytes)).with_guessed_format()
        && let Ok((w, h)) = reader.into_dimensions()
        && w > 0
        && h > 0
    {
        Some((cover_bytes.clone(), w, h))
    } else {
        None
    };

    // Assemble PDF document.
    let mut pdf = Pdf::new();
    let mut next_id = 1i32;
    let mut alloc = || {
        let r = Ref::new(next_id);
        next_id += 1;
        r
    };

    let catalog_id = alloc();
    let pages_id = alloc();
    let font_id = alloc();
    let cid_font_id = alloc();
    let descriptor_id = alloc();
    let info_id = alloc();

    let cover_refs = jpeg_cover.as_ref().map(|_| (alloc(), alloc(), alloc()));

    let mut page_ids = Vec::with_capacity(pages_content.len() + usize::from(cover_refs.is_some()));
    if let Some((cover_page_id, _, _)) = cover_refs {
        page_ids.push(cover_page_id);
    }
    let content_page_pairs: Vec<(Ref, Ref)> =
        pages_content.iter().map(|_| (alloc(), alloc())).collect();
    for (pid, _) in &content_page_pairs {
        page_ids.push(*pid);
    }

    pdf.catalog(catalog_id).pages(pages_id);
    pdf.pages(pages_id)
        .kids(page_ids.iter().copied())
        .count(page_ids.len() as i32);

    // Info dictionary.
    {
        let mut info = pdf.document_info(info_id);
        info.title(pdf_writer::TextStr(&title));
        if !author.trim().is_empty() {
            info.author(pdf_writer::TextStr(author.trim()));
        }
        info.producer(pdf_writer::TextStr("Jnovel PDF Writer"));
    }

    // Standard Type0 CJK font (`STSong-Light` with `UniGB-UCS2-H`).
    pdf.type0_font(font_id)
        .base_font(Name(b"STSong-Light"))
        .encoding_predefined(Name(b"UniGB-UCS2-H"))
        .descendant_font(cid_font_id);

    pdf.cid_font(cid_font_id)
        .subtype(CidFontType::Type0)
        .base_font(Name(b"STSong-Light"))
        .system_info(SystemInfo {
            registry: Str(b"Adobe"),
            ordering: Str(b"GB1"),
            supplement: 2,
        })
        .default_width(1000.0)
        .font_descriptor(descriptor_id);

    pdf.font_descriptor(descriptor_id)
        .name(Name(b"STSong-Light"))
        .flags(FontFlags::SERIF | FontFlags::SYMBOLIC)
        .bbox(Rect::new(-250.0, -143.0, 1000.0, 857.0))
        .italic_angle(0.0)
        .ascent(857.0)
        .descent(-143.0)
        .cap_height(700.0)
        .stem_v(90.0);

    // Cover page.
    if let (Some((bytes, w, h)), Some((cover_page_id, cover_content_id, cover_img_id))) =
        (jpeg_cover.as_ref(), cover_refs)
    {
        let max_w = A5_W - MARGIN_X * 2.0;
        let max_h = A5_H - MARGIN_TOP - MARGIN_BOTTOM;
        let scale = (max_w / (*w as f32)).min(max_h / (*h as f32));
        let draw_w = (*w as f32) * scale;
        let draw_h = (*h as f32) * scale;
        let x = (A5_W - draw_w) * 0.5;
        let y = (A5_H - draw_h) * 0.5;

        let mut c = Content::new();
        c.save_state();
        c.transform([draw_w, 0.0, 0.0, draw_h, x, y]);
        c.x_object(Name(b"Im0"));
        c.restore_state();
        let stream = c.finish();

        let mut img = pdf.image_xobject(cover_img_id, bytes);
        img.filter(Filter::DctDecode);
        img.width(*w as i32);
        img.height(*h as i32);
        img.color_space().device_rgb();
        img.bits_per_component(8);
        drop(img);
        pdf.stream(cover_content_id, &stream);
        let mut page = pdf.page(cover_page_id);
        page.parent(pages_id);
        page.media_box(Rect::new(0.0, 0.0, A5_W, A5_H));
        page.contents(cover_content_id);
        page.resources()
            .x_objects()
            .pair(Name(b"Im0"), cover_img_id);
    }

    // Text pages.
    for ((pid, cid), stream) in content_page_pairs.iter().zip(pages_content.iter()) {
        pdf.stream(*cid, stream);
        let mut page = pdf.page(*pid);
        page.parent(pages_id);
        page.media_box(Rect::new(0.0, 0.0, A5_W, A5_H));
        page.contents(*cid);
        page.resources().fonts().pair(font_name, font_id);
    }

    let pdf_bytes = pdf.finish();
    std::fs::create_dir_all(output_dir)?;
    let filename = format!("{}.pdf", safe_fs_name(&title, 100));
    let out_path = output_dir.join(filename);
    if opts.archive_existing {
        let _ = archive_existing_output(&out_path);
    }
    let tmp_path = out_path.with_extension("pdf.part");
    std::fs::write(&tmp_path, pdf_bytes)?;
    if std::fs::rename(&tmp_path, &out_path).is_err() {
        if out_path.exists() {
            let _ = std::fs::remove_file(&out_path);
        }
        std::fs::rename(&tmp_path, &out_path)?;
    }
    Ok(out_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_wraps_cjk_respecting_kinsoku_punctuation() {
        let wrapped = pre_wrap_cjk_line("天地玄黄宇宙洪荒，日月盈昃辰宿列张。", 16);
        assert!(wrapped.len() >= 2);
        assert!(!wrapped[1].starts_with('，'));
        assert!(!wrapped[1].starts_with('。'));
    }

    #[test]
    fn exports_valid_a5_cjk_pdf_without_external_fonts() {
        let dir = tempfile::tempdir().unwrap();
        let book = ExportBook {
            source_id: "t".into(),
            book_id: "1".into(),
            title: "PDF测试书".into(),
            author: "测试作者".into(),
            intro: "这是一段中文简介，用于验证 PDF 导出后端。".into(),
            source_name: "Test".into(),
            status: Some("完结".into()),
            cover_bytes: None,
        };
        let chapters = vec![ExportChapter {
            id: "c1".into(),
            title: "第一章 启程".into(),
            volume: Some("卷一".into()),
            content_xhtml: "<p>天地玄黄，宇宙洪荒。</p><p>第二段继续测试换行与排版效果。</p>"
                .into(),
            inline_images: Vec::new(),
        }];
        let out = export_pdf(&book, &chapters, &ExportOptions::default(), dir.path()).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let raw = String::from_utf8_lossy(&bytes);
        assert!(raw.contains("STSong-Light"));
        assert!(raw.contains("419.53"));
    }
}
