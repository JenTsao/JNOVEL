use std::io::Write;
use std::path::{Path, PathBuf};

use html_escape::encode_text;
use jnovel_core::SourceError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::cleaner::{CompiledCleaner, normalize_chapter_title};
use crate::fs_name::{
    archive_existing_output, begin_atomic_write, commit_atomic_write, safe_fs_name,
};
use crate::images::prepare_image_asset;
use crate::zhconv_ext::convert_chinese;
use crate::{ExportBook, ExportChapter, ExportOptions};

fn html_css(first_line_indent_em: f32) -> String {
    let indent = first_line_indent_em.clamp(0.0, 6.0);
    format!(
        r#":root {{
  --bg: #f8f9fa; --card: #ffffff; --fg: #1d2129; --muted: #667085; --accent: #2563eb; --border: #e4e7ec;
}}
body.dark {{
  --bg: #111318; --card: #1a1d24; --fg: #e5e7eb; --muted: #98a2b3; --accent: #60a5fa; --border: #2c313c;
}}
* {{ box-sizing: border-box; }}
body {{
  margin: 0; padding: 24px 16px; background: var(--bg); color: var(--fg);
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif;
  line-height: 1.8;
}}
.container {{
  max-width: 820px; margin: 0 auto; background: var(--card); border: 1px solid var(--border);
  border-radius: 12px; padding: 28px 32px;
}}
h1 {{ margin-top: 0; text-align: center; font-size: 1.6rem; }}
h2.vol {{ color: var(--muted); font-size: 1rem; border-bottom: 1px solid var(--border); padding-bottom: 6px; }}
p {{ text-indent: {indent:.2}em; margin: 0.55em 0; font-size: 1.05rem; }}
p.meta {{ text-indent: 0; color: var(--muted); }}
.cover {{ display: block; max-width: 240px; margin: 0 auto 16px auto; border-radius: 6px; }}
.inline-img {{ display: block; max-width: 100%; margin: 12px auto; border-radius: 4px; }}
.nav-bar {{ display: flex; justify-content: space-between; align-items: center; gap: 12px; margin: 18px 0; }}
.nav-bar a, .nav-bar button {{
  padding: 6px 14px; border-radius: 6px; border: 1px solid var(--border);
  color: var(--fg); background: transparent; text-decoration: none; cursor: pointer; font-size: 0.9rem;
}}
.nav-bar a:hover, .nav-bar button:hover {{ border-color: var(--accent); color: var(--accent); }}
ul.toc {{ list-style: none; padding: 0; display: grid; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr)); gap: 8px; }}
ul.toc a {{ color: var(--fg); text-decoration: none; display: block; padding: 6px 10px; border-radius: 6px; border: 1px solid var(--border); }}
ul.toc a:hover {{ border-color: var(--accent); color: var(--accent); }}
"#
    )
}

const THEME_AND_NAV_JS: &str = r#"
(function() {
  if (localStorage.getItem('jnovel-theme') === 'dark') {
    document.body.classList.add('dark');
  }
  window.toggleJnovelTheme = function() {
    var dark = document.body.classList.toggle('dark');
    localStorage.setItem('jnovel-theme', dark ? 'dark' : 'light');
  };
  document.addEventListener('keydown', function(e) {
    if (e.key === 'ArrowLeft') {
      var prev = document.getElementById('nav-prev');
      if (prev) location.href = prev.getAttribute('href');
    } else if (e.key === 'ArrowRight') {
      var next = document.getElementById('nav-next');
      if (next) location.href = next.getAttribute('href');
    }
  });
})();
"#;

/// Exports a fully self-contained offline HTML reading package (ZIP) with zero external CDN dependencies.
/// Supports light/dark theme persistence, chapter prev/next navigation, and keyboard arrow shortcuts.
pub fn export_html_zip(
    book: &ExportBook,
    chapters: &[ExportChapter],
    opts: &ExportOptions,
    output_dir: &Path,
) -> Result<PathBuf, SourceError> {
    std::fs::create_dir_all(output_dir)?;
    let title = convert_chinese(&book.title, opts.conversion);
    let author = convert_chinese(&book.author, opts.conversion);
    let intro = convert_chinese(&book.intro, opts.conversion);

    let out_path = output_dir.join(format!("{}_html.zip", safe_fs_name(&title, 75)));
    if opts.archive_existing && out_path.exists() {
        archive_existing_output(&out_path)?;
    }

    let cover_asset = book
        .cover_bytes
        .as_deref()
        .and_then(|raw| prepare_image_asset(raw, Some(1200)));

    let cleaner = CompiledCleaner::new(&opts.clean);
    let (part_path, part_writer) = begin_atomic_write(&out_path)?;
    let write_res: Result<(), SourceError> = (|| {
        let mut zip = ZipWriter::new(part_writer);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zip.start_file("assets/style.css", deflated)
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        zip.write_all(html_css(opts.first_line_indent_em).as_bytes())?;

        zip.start_file("assets/reader.js", deflated)
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        zip.write_all(THEME_AND_NAV_JS.as_bytes())?;

        let cover_html = if let Some(ref cover) = cover_asset {
            zip.start_file(format!("assets/{}", cover.file_name), deflated)
                .map_err(|e| SourceError::Archive(e.to_string()))?;
            zip.write_all(&cover.bytes)?;
            format!(
                r#"<img class="cover" src="assets/{}" alt="{}">"#,
                encode_text(&cover.file_name),
                encode_text(&title)
            )
        } else {
            String::new()
        };

        let mut toc_links = Vec::with_capacity(chapters.len());
        let mut added_images = std::collections::HashSet::new();

        for (idx, ch) in chapters.iter().enumerate() {
            let file_name = format!("ch{:04}.html", idx + 1);
            let norm_title = if opts.clean.normalize_title {
                normalize_chapter_title(&ch.title)
            } else {
                ch.title.trim().to_string()
            };
            let ch_title = convert_chinese(&norm_title, opts.conversion);
            toc_links.push(format!(
                r#"<li><a href="chapters/{file_name}">{}</a></li>"#,
                encode_text(&ch_title)
            ));

            let prev_link = if idx > 0 {
                format!(r#"<a id="nav-prev" href="ch{:04}.html">上一章</a>"#, idx)
            } else {
                r#"<a id="nav-prev" href="../index.html">返回目录</a>"#.to_string()
            };
            let next_link = if idx + 1 < chapters.len() {
                format!(
                    r#"<a id="nav-next" href="ch{:04}.html">下一章</a>"#,
                    idx + 2
                )
            } else {
                r#"<a id="nav-next" href="../index.html">返回目录</a>"#.to_string()
            };

            let vol_html = ch
                .volume
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| {
                    format!(
                        r#"<h2 class="vol">{}</h2>"#,
                        encode_text(&convert_chinese(v, opts.conversion))
                    )
                })
                .unwrap_or_default();

            let mut body_html = String::new();
            for p in cleaner.clean_chapter_to_paragraphs(&ch.content_xhtml, &norm_title) {
                let conv = convert_chinese(&p, opts.conversion);
                body_html.push_str(&format!("<p>{}</p>\n", encode_text(&conv)));
            }

            if opts.embed_images {
                for raw_img in &ch.inline_images {
                    if let Some(asset) = prepare_image_asset(raw_img, Some(1400)) {
                        if added_images.insert(asset.file_name.clone()) {
                            zip.start_file(format!("assets/{}", asset.file_name), deflated)
                                .map_err(|e| SourceError::Archive(e.to_string()))?;
                            zip.write_all(&asset.bytes)?;
                        }
                        body_html.push_str(&format!(
                            r#"<img class="inline-img" src="../assets/{}" alt="">"#,
                            encode_text(&asset.file_name)
                        ));
                    }
                }
            }

            let nav = format!(
                r#"<div class="nav-bar">{prev_link}<a href="../index.html">目录</a><button onclick="toggleJnovelTheme()">浅/深主题</button>{next_link}</div>"#
            );
            let page = format!(
                r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{}</title>
<link rel="stylesheet" href="../assets/style.css">
</head>
<body>
<div class="container">
{nav}
{vol_html}
<h1>{}</h1>
{body_html}
{nav}
</div>
<script src="../assets/reader.js"></script>
</body>
</html>
"#,
                encode_text(&ch_title),
                encode_text(&ch_title)
            );
            zip.start_file(format!("chapters/{file_name}"), deflated)
                .map_err(|e| SourceError::Archive(e.to_string()))?;
            zip.write_all(page.as_bytes())?;
        }

        let mut intro_html = String::new();
        for line in intro.lines() {
            let t = line.trim();
            if !t.is_empty() {
                intro_html.push_str(&format!("<p>{}</p>\n", encode_text(t)));
            }
        }
        let index_html = format!(
            r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{}</title>
<link rel="stylesheet" href="assets/style.css">
</head>
<body>
<div class="container">
<div class="nav-bar"><span>离线阅读包</span><button onclick="toggleJnovelTheme()">浅/深主题</button></div>
{cover_html}
<h1>{}</h1>
<p class="meta">作者：{}</p>
{intro_html}
<h2>目录（共 {} 章）</h2>
<ul class="toc">
{}
</ul>
</div>
<script src="assets/reader.js"></script>
</body>
</html>
"#,
            encode_text(&title),
            encode_text(&title),
            encode_text(&author),
            chapters.len(),
            toc_links.join("\n")
        );

        zip.start_file("index.html", deflated)
            .map_err(|e| SourceError::Archive(e.to_string()))?;
        zip.write_all(index_html.as_bytes())?;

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use zip::ZipArchive;

    #[test]
    fn offline_html_zip_contains_no_cdn_and_escapes_html_once() {
        let dir = tempfile::tempdir().unwrap();
        let book = ExportBook {
            source_id: "s".into(),
            book_id: "b".into(),
            title: "HTML <离线> & 测试".into(),
            author: "作者".into(),
            intro: "简介".into(),
            source_name: "Test".into(),
            status: None,
            cover_bytes: None,
        };
        let chapters = vec![ExportChapter {
            id: "1".into(),
            title: "第1章 开始".into(),
            volume: None,
            content_xhtml: "<p>A &amp; B &lt;tag&gt;</p>".into(),
            inline_images: Vec::new(),
        }];
        let path =
            export_html_zip(&book, &chapters, &ExportOptions::default(), dir.path()).unwrap();
        let mut zip = ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
        let mut index = String::new();
        zip.by_name("index.html")
            .unwrap()
            .read_to_string(&mut index)
            .unwrap();
        assert!(!index.contains("cdn.jsdelivr"));
        assert!(!index.contains("https://"));
        assert!(index.contains("HTML &lt;离线&gt; &amp; 测试"));

        let mut ch1 = String::new();
        zip.by_name("chapters/ch0001.html")
            .unwrap()
            .read_to_string(&mut ch1)
            .unwrap();
        assert!(ch1.contains("A &amp; B &lt;tag&gt;"));
        assert!(!ch1.contains("&amp;amp;"));
    }
}
