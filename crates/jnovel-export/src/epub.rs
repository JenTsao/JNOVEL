use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use jnovel_core::SourceError;
use quick_xml::Writer;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::cleaner::{CompiledCleaner, normalize_chapter_title};
use crate::fs_name::{
    archive_existing_output, begin_atomic_write, commit_atomic_write, safe_fs_name,
};
use crate::images::{ImageAsset, prepare_image_asset};
use crate::zhconv_ext::convert_chinese;
use crate::{ExportBook, ExportChapter, ExportOptions};

const JNOVEL_UUID_NS: Uuid = Uuid::from_bytes([
    0x6b, 0xa7, 0xb8, 0x11, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8,
]);

fn write_xml_element_text<W: Write>(
    w: &mut Writer<W>,
    tag: &str,
    attrs: &[(&str, &str)],
    text: &str,
) -> Result<(), SourceError> {
    let mut start = BytesStart::new(tag);
    for (k, v) in attrs {
        start.push_attribute((*k, *v));
    }
    w.write_event(Event::Start(start))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    w.write_event(Event::Text(BytesText::new(text)))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    w.write_event(Event::End(BytesEnd::new(tag)))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    Ok(())
}

fn build_css(first_line_indent_em: f32) -> String {
    let indent = first_line_indent_em.clamp(0.0, 6.0);
    format!(
        r#"@charset "utf-8";
body {{
  line-height: 1.7;
  margin: 0.6em 0.8em;
  text-align: justify;
}}
h1, h2 {{
  text-align: center;
  margin: 1em 0 0.8em 0;
  font-weight: bold;
}}
h2.volume-title {{
  margin-top: 1.2em;
  border-bottom: 1px solid #888;
  padding-bottom: 0.3em;
}}
p {{
  text-indent: {indent:.2}em;
  margin: 0.35em 0;
}}
p.meta-line {{
  text-indent: 0;
  margin: 0.25em 0;
}}
div.cover-wrap {{
  text-align: center;
  margin: 0;
  padding: 0;
}}
img.cover-img {{
  max-width: 100%;
  max-height: 98vh;
}}
img.chapter-img {{
  display: block;
  max-width: 100%;
  margin: 0.6em auto;
}}
nav#toc ol {{
  list-style-type: none;
  padding-left: 1em;
}}
nav#toc li {{
  margin: 0.3em 0;
}}
"#
    )
}

fn build_container_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>
"#
    .to_string()
}

fn build_xhtml_page(
    title: &str,
    css_href: &str,
    body_fn: impl FnOnce(&mut Writer<Cursor<Vec<u8>>>) -> Result<(), SourceError>,
) -> Result<Vec<u8>, SourceError> {
    let mut w = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 2);
    w.write_event(Event::Decl(BytesDecl::new("1.0", Some("utf-8"), None)))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;

    let mut html = BytesStart::new("html");
    html.push_attribute(("xmlns", "http://www.w3.org/1999/xhtml"));
    html.push_attribute(("xmlns:epub", "http://www.idpf.org/2007/ops"));
    html.push_attribute(("xml:lang", "zh-CN"));
    html.push_attribute(("lang", "zh-CN"));
    w.write_event(Event::Start(html))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;

    w.write_event(Event::Start(BytesStart::new("head")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    write_xml_element_text(&mut w, "title", &[], title)?;
    let mut link = BytesStart::new("link");
    link.push_attribute(("rel", "stylesheet"));
    link.push_attribute(("type", "text/css"));
    link.push_attribute(("href", css_href));
    w.write_event(Event::Empty(link))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    w.write_event(Event::End(BytesEnd::new("head")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;

    w.write_event(Event::Start(BytesStart::new("body")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    body_fn(&mut w)?;
    w.write_event(Event::End(BytesEnd::new("body")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    w.write_event(Event::End(BytesEnd::new("html")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;

    Ok(w.into_inner().into_inner())
}

struct NavEntry {
    id: String,
    href: String,
    title: String,
}

/// Clean-room EPUB 3.0 exporter with:
/// - `mimetype` written first and uncompressed (`Stored`)
/// - deterministic UUID v5 `dc:identifier`
/// - both EPUB 3 `nav.xhtml` and EPUB 2 `toc.ncx` (matching `dtb:uid`)
/// - no `com.apple.ibooks.display-options.xml` (better Kindle/Calibre font fallback)
/// - no dangling `@font-face` references
/// - single-pass XML escaping via `quick-xml`
pub fn export_epub3(
    book: &ExportBook,
    chapters: &[ExportChapter],
    opts: &ExportOptions,
    output_dir: &Path,
) -> Result<PathBuf, SourceError> {
    std::fs::create_dir_all(output_dir)?;
    let title = convert_chinese(&book.title, opts.conversion);
    let author = convert_chinese(&book.author, opts.conversion);
    let intro = convert_chinese(&book.intro, opts.conversion);

    let out_path = output_dir.join(format!("{}.epub", safe_fs_name(&title, 80)));
    if opts.archive_existing && out_path.exists() {
        archive_existing_output(&out_path)?;
    }

    let uid = Uuid::new_v5(
        &JNOVEL_UUID_NS,
        format!("{}:{}", book.source_id, book.book_id).as_bytes(),
    )
    .to_string();
    let book_identifier = format!("urn:uuid:{uid}");

    let cover_asset: Option<ImageAsset> = book
        .cover_bytes
        .as_deref()
        .and_then(|raw| prepare_image_asset(raw, Some(1600)));

    let cleaner = CompiledCleaner::new(&opts.clean);
    let (part_path, part_writer) = begin_atomic_write(&out_path)?;
    let write_res: Result<(), SourceError> = (|| {
        let mut zip = ZipWriter::new(part_writer);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        // 1. mimetype MUST be the very first entry and uncompressed.
        zip.start_file("mimetype", stored)
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        zip.write_all(b"application/epub+zip")?;

        // 2. META-INF/container.xml
        zip.start_file("META-INF/container.xml", deflated)
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        zip.write_all(build_container_xml().as_bytes())?;

        // 3. CSS (no missing font references!)
        zip.start_file("OEBPS/styles/main.css", deflated)
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        zip.write_all(build_css(opts.first_line_indent_em).as_bytes())?;

        let mut manifest_items: Vec<(String, String, String, Option<String>)> = vec![
            (
                "style-main".to_string(),
                "styles/main.css".to_string(),
                "text/css".to_string(),
                None,
            ),
            (
                "nav".to_string(),
                "nav.xhtml".to_string(),
                "application/xhtml+xml".to_string(),
                Some("nav".to_string()),
            ),
            (
                "ncx".to_string(),
                "toc.ncx".to_string(),
                "application/x-dtbncx+xml".to_string(),
                None,
            ),
        ];
        let mut spine_ids = Vec::new();
        let mut nav_entries = Vec::new();

        // 4. Optional cover image & cover page
        if let Some(ref cover) = cover_asset {
            let cover_href = format!("images/{}", cover.file_name);
            zip.start_file(format!("OEBPS/{cover_href}"), deflated)
                .map_err(|e| SourceError::Archive(e.to_string()))?;
            zip.write_all(&cover.bytes)?;
            manifest_items.push((
                "cover-image".to_string(),
                cover_href.clone(),
                cover.media_type.clone(),
                Some("cover-image".to_string()),
            ));

            let cover_xhtml = build_xhtml_page(&title, "styles/main.css", |w| {
                let mut div = BytesStart::new("div");
                div.push_attribute(("class", "cover-wrap"));
                w.write_event(Event::Start(div))
                    .map_err(|e| SourceError::Serialization(e.to_string()))?;
                let mut img = BytesStart::new("img");
                img.push_attribute(("class", "cover-img"));
                img.push_attribute(("src", cover_href.as_str()));
                img.push_attribute(("alt", title.as_str()));
                w.write_event(Event::Empty(img))
                    .map_err(|e| SourceError::Serialization(e.to_string()))?;
                w.write_event(Event::End(BytesEnd::new("div")))
                    .map_err(|e| SourceError::Serialization(e.to_string()))?;
                Ok(())
            })?;
            zip.start_file("OEBPS/cover.xhtml", deflated)
                .map_err(|e| SourceError::Archive(e.to_string()))?;
            zip.write_all(&cover_xhtml)?;
            manifest_items.push((
                "cover".to_string(),
                "cover.xhtml".to_string(),
                "application/xhtml+xml".to_string(),
                None,
            ));
            spine_ids.push("cover".to_string());
            nav_entries.push(NavEntry {
                id: "cover".to_string(),
                href: "cover.xhtml".to_string(),
                title: "封面".to_string(),
            });
        }

        // 5. Intro page
        let intro_xhtml = build_xhtml_page("书籍信息", "styles/main.css", |w| {
            write_xml_element_text(w, "h1", &[], &title)?;
            write_xml_element_text(
                w,
                "p",
                &[("class", "meta-line")],
                &format!("作者：{author}"),
            )?;
            if !book.source_name.is_empty() {
                write_xml_element_text(
                    w,
                    "p",
                    &[("class", "meta-line")],
                    &format!("来源：{}", book.source_name),
                )?;
            }
            if let Some(st) = book.status.as_deref().filter(|s| !s.is_empty()) {
                write_xml_element_text(
                    w,
                    "p",
                    &[("class", "meta-line")],
                    &format!("状态：{}", convert_chinese(st, opts.conversion)),
                )?;
            }
            if !intro.trim().is_empty() {
                write_xml_element_text(w, "h2", &[], "简介")?;
                for line in intro.lines() {
                    let t = line.trim();
                    if !t.is_empty() {
                        write_xml_element_text(w, "p", &[], t)?;
                    }
                }
            }
            Ok(())
        })?;
        zip.start_file("OEBPS/intro.xhtml", deflated)
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        zip.write_all(&intro_xhtml)?;
        manifest_items.push((
            "intro".to_string(),
            "intro.xhtml".to_string(),
            "application/xhtml+xml".to_string(),
            None,
        ));
        spine_ids.push("intro".to_string());
        nav_entries.push(NavEntry {
            id: "intro".to_string(),
            href: "intro.xhtml".to_string(),
            title: "书籍信息".to_string(),
        });

        // 6. Chapter pages + optional inline images
        let mut last_volume: Option<String> = None;
        let mut added_inline_images = std::collections::HashSet::new();

        for (idx, ch) in chapters.iter().enumerate() {
            let norm_title = if opts.clean.normalize_title {
                normalize_chapter_title(&ch.title)
            } else {
                ch.title.trim().to_string()
            };
            let ch_title = convert_chinese(&norm_title, opts.conversion);
            let vol_header = ch
                .volume
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| convert_chinese(v, opts.conversion))
                .and_then(|v| {
                    if last_volume.as_deref() != Some(v.as_str()) {
                        last_volume = Some(v.clone());
                        Some(v)
                    } else {
                        None
                    }
                });

            let paragraphs = cleaner.clean_chapter_to_paragraphs(&ch.content_xhtml, &norm_title);
            let mut ch_img_hrefs = Vec::new();
            if opts.embed_images {
                for raw_img in &ch.inline_images {
                    if let Some(asset) = prepare_image_asset(raw_img, Some(1400)) {
                        let href = format!("../images/{}", asset.file_name);
                        let opf_href = format!("images/{}", asset.file_name);
                        if added_inline_images.insert(asset.file_name.clone()) {
                            zip.start_file(format!("OEBPS/{opf_href}"), deflated)
                                .map_err(|e| SourceError::Archive(e.to_string()))?;
                            zip.write_all(&asset.bytes)?;
                            manifest_items.push((
                                format!("img-{}", added_inline_images.len()),
                                opf_href,
                                asset.media_type,
                                None,
                            ));
                        }
                        ch_img_hrefs.push(href);
                    }
                }
            }

            let ch_id = format!("ch-{:04}", idx + 1);
            let ch_href = format!("chapters/ch{:04}.xhtml", idx + 1);
            let ch_xhtml = build_xhtml_page(&ch_title, "../styles/main.css", |w| {
                if let Some(ref vol) = vol_header {
                    write_xml_element_text(w, "h2", &[("class", "volume-title")], vol)?;
                }
                write_xml_element_text(w, "h1", &[], &ch_title)?;
                for p in &paragraphs {
                    let conv = convert_chinese(p, opts.conversion);
                    write_xml_element_text(w, "p", &[], &conv)?;
                }
                for href in &ch_img_hrefs {
                    let mut img = BytesStart::new("img");
                    img.push_attribute(("class", "chapter-img"));
                    img.push_attribute(("src", href.as_str()));
                    img.push_attribute(("alt", ""));
                    w.write_event(Event::Empty(img))
                        .map_err(|e| SourceError::Serialization(e.to_string()))?;
                }
                Ok(())
            })?;

            zip.start_file(format!("OEBPS/{ch_href}"), deflated)
                .map_err(|e| SourceError::Archive(e.to_string()))?;
            zip.write_all(&ch_xhtml)?;
            manifest_items.push((
                ch_id.clone(),
                ch_href.clone(),
                "application/xhtml+xml".to_string(),
                None,
            ));
            spine_ids.push(ch_id.clone());
            nav_entries.push(NavEntry {
                id: ch_id,
                href: ch_href,
                title: ch_title,
            });
        }

        // 7. EPUB 3 nav.xhtml
        let nav_xhtml = build_xhtml_page("目录", "styles/main.css", |w| {
            let mut nav = BytesStart::new("nav");
            nav.push_attribute(("epub:type", "toc"));
            nav.push_attribute(("id", "toc"));
            w.write_event(Event::Start(nav))
                .map_err(|e| SourceError::Serialization(e.to_string()))?;
            write_xml_element_text(w, "h1", &[], "目录")?;
            w.write_event(Event::Start(BytesStart::new("ol")))
                .map_err(|e| SourceError::Serialization(e.to_string()))?;
            for entry in &nav_entries {
                w.write_event(Event::Start(BytesStart::new("li")))
                    .map_err(|e| SourceError::Serialization(e.to_string()))?;
                write_xml_element_text(w, "a", &[("href", entry.href.as_str())], &entry.title)?;
                w.write_event(Event::End(BytesEnd::new("li")))
                    .map_err(|e| SourceError::Serialization(e.to_string()))?;
            }
            w.write_event(Event::End(BytesEnd::new("ol")))
                .map_err(|e| SourceError::Serialization(e.to_string()))?;
            w.write_event(Event::End(BytesEnd::new("nav")))
                .map_err(|e| SourceError::Serialization(e.to_string()))?;
            Ok(())
        })?;
        zip.start_file("OEBPS/nav.xhtml", deflated)
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        zip.write_all(&nav_xhtml)?;

        // 8. EPUB 2 compatibility toc.ncx
        let ncx_bytes = build_toc_ncx(&book_identifier, &title, &nav_entries)?;
        zip.start_file("OEBPS/toc.ncx", deflated)
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        zip.write_all(&ncx_bytes)?;

        // 9. OEBPS/content.opf
        let opf_bytes = build_content_opf(
            &book_identifier,
            &title,
            &author,
            &intro,
            &manifest_items,
            &spine_ids,
        )?;
        zip.start_file("OEBPS/content.opf", deflated)
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        zip.write_all(&opf_bytes)?;

        let finished_writer = zip
            .finish()
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        commit_atomic_write(&part_path, finished_writer, &out_path)
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&part_path);
        return Err(err);
    }
    Ok(out_path)
}

fn build_toc_ncx(uid: &str, title: &str, entries: &[NavEntry]) -> Result<Vec<u8>, SourceError> {
    let mut w = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 2);
    w.write_event(Event::Decl(BytesDecl::new("1.0", Some("utf-8"), None)))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    let mut ncx = BytesStart::new("ncx");
    ncx.push_attribute(("xmlns", "http://www.daisy.org/z3986/2005/ncx/"));
    ncx.push_attribute(("version", "2005-1"));
    w.write_event(Event::Start(ncx))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;

    w.write_event(Event::Start(BytesStart::new("head")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    for (name, content) in [
        ("dtb:uid", uid),
        ("dtb:depth", "1"),
        ("dtb:totalPageCount", "0"),
        ("dtb:maxPageNumber", "0"),
    ] {
        let mut meta = BytesStart::new("meta");
        meta.push_attribute(("name", name));
        meta.push_attribute(("content", content));
        w.write_event(Event::Empty(meta))
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
    }
    w.write_event(Event::End(BytesEnd::new("head")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;

    w.write_event(Event::Start(BytesStart::new("docTitle")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    write_xml_element_text(&mut w, "text", &[], title)?;
    w.write_event(Event::End(BytesEnd::new("docTitle")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;

    w.write_event(Event::Start(BytesStart::new("navMap")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    for (idx, entry) in entries.iter().enumerate() {
        let order = (idx + 1).to_string();
        let mut np = BytesStart::new("navPoint");
        np.push_attribute(("id", entry.id.as_str()));
        np.push_attribute(("playOrder", order.as_str()));
        w.write_event(Event::Start(np))
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        w.write_event(Event::Start(BytesStart::new("navLabel")))
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        write_xml_element_text(&mut w, "text", &[], &entry.title)?;
        w.write_event(Event::End(BytesEnd::new("navLabel")))
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        let mut content = BytesStart::new("content");
        content.push_attribute(("src", entry.href.as_str()));
        w.write_event(Event::Empty(content))
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        w.write_event(Event::End(BytesEnd::new("navPoint")))
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
    }
    w.write_event(Event::End(BytesEnd::new("navMap")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    w.write_event(Event::End(BytesEnd::new("ncx")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    Ok(w.into_inner().into_inner())
}

fn build_content_opf(
    uid: &str,
    title: &str,
    author: &str,
    intro: &str,
    manifest_items: &[(String, String, String, Option<String>)],
    spine_ids: &[String],
) -> Result<Vec<u8>, SourceError> {
    let mut w = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 2);
    w.write_event(Event::Decl(BytesDecl::new("1.0", Some("utf-8"), None)))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    let mut pkg = BytesStart::new("package");
    pkg.push_attribute(("xmlns", "http://www.idpf.org/2007/opf"));
    pkg.push_attribute(("version", "3.0"));
    pkg.push_attribute(("unique-identifier", "BookId"));
    pkg.push_attribute(("xml:lang", "zh-CN"));
    w.write_event(Event::Start(pkg))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;

    let mut metadata = BytesStart::new("metadata");
    metadata.push_attribute(("xmlns:dc", "http://purl.org/dc/elements/1.1/"));
    w.write_event(Event::Start(metadata))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    write_xml_element_text(&mut w, "dc:identifier", &[("id", "BookId")], uid)?;
    write_xml_element_text(&mut w, "dc:title", &[], title)?;
    write_xml_element_text(&mut w, "dc:creator", &[], author)?;
    write_xml_element_text(&mut w, "dc:language", &[], "zh-CN")?;
    if !intro.trim().is_empty() {
        write_xml_element_text(&mut w, "dc:description", &[], intro.trim())?;
    }
    write_xml_element_text(
        &mut w,
        "meta",
        &[("property", "dcterms:modified")],
        "2026-01-01T00:00:00Z",
    )?;
    w.write_event(Event::End(BytesEnd::new("metadata")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;

    w.write_event(Event::Start(BytesStart::new("manifest")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    for (id, href, media_type, props) in manifest_items {
        let mut item = BytesStart::new("item");
        item.push_attribute(("id", id.as_str()));
        item.push_attribute(("href", href.as_str()));
        item.push_attribute(("media-type", media_type.as_str()));
        if let Some(p) = props {
            item.push_attribute(("properties", p.as_str()));
        }
        w.write_event(Event::Empty(item))
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
    }
    w.write_event(Event::End(BytesEnd::new("manifest")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;

    let mut spine = BytesStart::new("spine");
    spine.push_attribute(("toc", "ncx"));
    w.write_event(Event::Start(spine))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    for idref in spine_ids {
        let mut iref = BytesStart::new("itemref");
        iref.push_attribute(("idref", idref.as_str()));
        w.write_event(Event::Empty(iref))
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
    }
    w.write_event(Event::End(BytesEnd::new("spine")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    w.write_event(Event::End(BytesEnd::new("package")))
        .map_err(|e| SourceError::Serialization(e.to_string()))?;
    Ok(w.into_inner().into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use zip::ZipArchive;

    #[test]
    fn epub3_has_uncompressed_first_mimetype_single_escape_and_no_ibooks_xml() {
        let dir = tempfile::tempdir().unwrap();
        let book = ExportBook {
            source_id: "test".to_string(),
            book_id: "42".to_string(),
            title: "A & B <测试书>".to_string(),
            author: "作者".to_string(),
            intro: "简介包含 <标签> & 符号".to_string(),
            source_name: "测试源".to_string(),
            status: Some("完结".to_string()),
            cover_bytes: None,
        };
        let chapters = vec![ExportChapter {
            id: "c1".to_string(),
            title: "1.启程".to_string(),
            volume: Some("第一卷".to_string()),
            content_xhtml: "<p>A &amp; B &lt;C&gt; 正文内容</p>".to_string(),
            inline_images: Vec::new(),
        }];
        let opts = ExportOptions::default();
        let path = export_epub3(&book, &chapters, &opts, dir.path()).unwrap();
        assert!(path.exists());

        let file = std::fs::File::open(&path).unwrap();
        let mut zip = ZipArchive::new(file).unwrap();

        // First entry must be uncompressed mimetype.
        {
            let first = zip.by_index(0).unwrap();
            assert_eq!(first.name().unwrap(), "mimetype");
            assert_eq!(first.compression(), CompressionMethod::Stored);
        }

        // No iBooks display-options.xml.
        let names: Vec<String> = (0..zip.len())
            .map(|i| zip.by_index(i).unwrap().name().unwrap().into_owned())
            .collect();
        assert!(!names.iter().any(|n| n.contains("ibooks.display-options")));
        assert!(names.contains(&"OEBPS/nav.xhtml".to_string()));
        assert!(names.contains(&"OEBPS/toc.ncx".to_string()));

        // Verify XML escaping happened exactly once (no &amp;amp; or &amp;lt;).
        let mut ch_xml = String::new();
        zip.by_name("OEBPS/chapters/ch0001.xhtml")
            .unwrap()
            .read_to_string(&mut ch_xml)
            .unwrap();
        assert!(ch_xml.contains("A &amp; B &lt;C&gt;"));
        assert!(!ch_xml.contains("&amp;amp;"));
        assert!(!ch_xml.contains("&amp;lt;"));
        assert!(ch_xml.contains("第1章 启程"));
        assert!(ch_xml.contains("第一卷"));

        // Verify CSS contains no missing font references.
        let mut css = String::new();
        zip.by_name("OEBPS/styles/main.css")
            .unwrap()
            .read_to_string(&mut css)
            .unwrap();
        assert!(!css.contains("@font-face"));
    }
}
