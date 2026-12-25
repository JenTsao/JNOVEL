use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use jnovel_core::{PauseController, SourceError};
use tokio_util::sync::CancellationToken;

use crate::cleaner::{CleanOptions, CompiledCleaner, normalize_chapter_title};
use crate::edge_tts::{EdgeTtsClient, SpeechConfig};
use crate::fs_name::safe_fs_name;
use crate::zhconv_ext::convert_chinese;
use crate::{ChineseConversion, ExportBook, ExportChapter};

pub const TTS_CHUNK_MAX_CHARS: usize = 1_800;

/// Splits long chapter text into bounded chunks suitable for Edge Read Aloud SSML,
/// preferring paragraph and sentence boundaries.
pub fn split_text_for_tts(text: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(100);
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;

    for para in text.lines() {
        let p = para.trim();
        if p.is_empty() {
            continue;
        }
        let p_len = p.chars().count();
        if current_len > 0 && current_len + p_len + 1 > limit {
            chunks.push(std::mem::take(&mut current));
            current_len = 0;
        }
        if p_len <= limit {
            if !current.is_empty() {
                current.push('\n');
                current_len += 1;
            }
            current.push_str(p);
            current_len += p_len;
            continue;
        }

        // Split oversized paragraph along sentence terminators or hard char limit.
        let mut piece = String::new();
        let mut piece_len = 0usize;
        for ch in p.chars() {
            piece.push(ch);
            piece_len += 1;
            let is_boundary = matches!(ch, '。' | '！' | '？' | '；' | '.' | '!' | '?' | ';');
            if (is_boundary && piece_len >= limit / 2) || piece_len >= limit {
                chunks.push(std::mem::take(&mut piece));
                piece_len = 0;
            }
        }
        if !piece.is_empty() {
            current.push_str(&piece);
            current_len += piece_len;
        }
    }
    if !current.trim().is_empty() {
        chunks.push(current);
    }
    chunks
}

pub struct AudiobookOptions {
    pub speech: SpeechConfig,
    pub conversion: ChineseConversion,
    pub clean: CleanOptions,
    pub resume_existing: bool,
}

impl Default for AudiobookOptions {
    fn default() -> Self {
        Self {
            speech: SpeechConfig::default(),
            conversion: ChineseConversion::Keep,
            clean: CleanOptions::default(),
            resume_existing: true,
        }
    }
}

pub struct AudiobookReport {
    pub output_dir: PathBuf,
    pub generated: usize,
    pub skipped_existing: usize,
    pub failed: usize,
}

/// Synthesizes chapters into MP3 files inside `<output_dir>/<book_title>_audiobook/`
/// using pure-Rust Edge TTS WebSocket with atomic `.part` writes and resume support.
pub async fn generate_audiobook<F>(
    book: &ExportBook,
    chapters: &[ExportChapter],
    opts: &AudiobookOptions,
    output_dir: &Path,
    cancel: &CancellationToken,
    pause: &PauseController,
    mut on_progress: F,
) -> Result<AudiobookReport, SourceError>
where
    F: FnMut(usize, usize, &str),
{
    let book_title = convert_chinese(&book.title, opts.conversion);
    let audio_dir = output_dir.join(format!("{}_audiobook", safe_fs_name(&book_title, 90)));
    fs::create_dir_all(&audio_dir)?;

    let cleaner = CompiledCleaner::new(&opts.clean);
    let total = chapters.len();
    let mut generated = 0usize;
    let mut skipped_existing = 0usize;
    let mut failed = 0usize;

    for (idx, ch) in chapters.iter().enumerate() {
        if !pause.wait_if_paused(cancel).await {
            return Err(SourceError::Cancelled);
        }
        let raw_title = if opts.clean.normalize_title {
            normalize_chapter_title(&ch.title)
        } else {
            ch.title.clone()
        };
        let title = convert_chinese(&raw_title, opts.conversion);
        let out_path = audio_dir.join(format!("{:04}_{}.mp3", idx + 1, safe_fs_name(&title, 80)));

        if opts.resume_existing && out_path.is_file() {
            skipped_existing += 1;
            on_progress(idx + 1, total, &format!("跳过已有音频：{title}"));
            continue;
        }

        let paras = cleaner.clean_chapter_to_paragraphs(&ch.content_xhtml, &raw_title);
        let mut full_text = String::with_capacity(title.len() + 2 + paras.len() * 48);
        full_text.push_str(&title);
        full_text.push('\n');
        for p in paras {
            full_text.push_str(&convert_chinese(&p, opts.conversion));
            full_text.push('\n');
        }
        let chunks = split_text_for_tts(&full_text, TTS_CHUNK_MAX_CHARS);
        if chunks.is_empty() {
            skipped_existing += 1;
            continue;
        }

        let speech = opts.speech.clone();
        let tmp_path = out_path.with_extension("mp3.part");
        let synth_res = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, SourceError> {
            let mut client = EdgeTtsClient::connect()?;
            let mut combined = Vec::new();
            for chunk in chunks {
                let bytes = client.synthesize(&chunk, &speech)?;
                combined.extend_from_slice(&bytes);
            }
            Ok(combined)
        })
        .await
        .map_err(|e| SourceError::Network(format!("tts worker join error: {e}")))?;

        match synth_res {
            Ok(bytes) if !bytes.is_empty() => {
                let mut f = fs::File::create(&tmp_path)?;
                f.write_all(&bytes)?;
                f.sync_all()?;
                if fs::rename(&tmp_path, &out_path).is_err() {
                    if out_path.exists() {
                        let _ = fs::remove_file(&out_path);
                    }
                    fs::rename(&tmp_path, &out_path)?;
                }
                generated += 1;
                on_progress(idx + 1, total, &format!("已合成：{title}"));
            }
            Ok(_) => {
                failed += 1;
                on_progress(idx + 1, total, &format!("空音频跳过：{title}"));
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                failed += 1;
                on_progress(idx + 1, total, &format!("合成失败：{title} ({err})"));
            }
        }
    }

    Ok(AudiobookReport {
        output_dir: audio_dir,
        generated,
        skipped_existing,
        failed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_long_text_on_boundaries_under_limit() {
        let long = "这是第一句话。".repeat(400);
        let chunks = split_text_for_tts(&long, 300);
        assert!(chunks.len() > 2);
        for c in chunks {
            assert!(c.chars().count() <= 300);
        }
    }
}
