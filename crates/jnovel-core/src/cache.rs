use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::SourceError;
use crate::models::{
    BookMetaRecord, ChapterJournalEntry, ChapterRef, ChapterStatus, DownloadRange, HistoryEntry,
    LibraryBookSummary,
};

const CACHE_MARKER_FILE: &str = ".jnovel-cache";
const META_FILE: &str = "meta.json";
const JOURNAL_FILE: &str = "chapters.jsonl";
const HISTORY_FILE: &str = "history.jsonl";

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Records the previous book title in `meta.previous_titles` when a rename is detected.
pub fn update_title_tracking_previous(meta: &mut BookMetaRecord, new_title: &str) {
    let trimmed = new_title.trim();
    if trimmed.is_empty() || meta.title == trimmed {
        return;
    }
    if !meta.title.trim().is_empty() && !meta.previous_titles.contains(&meta.title) {
        meta.previous_titles.push(meta.title.clone());
    }
    meta.title = trimmed.to_string();
}

fn sanitize_id_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.len() >= 64 {
            break;
        }
    }
    let trimmed = out.trim_matches('.').trim_matches('_');
    if trimmed.is_empty() {
        // Fallback deterministic hash for URL-based book IDs containing mostly punctuation.
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(raw.as_bytes());
        hex::encode(&digest[..8])
    } else if raw.contains('/') || raw.contains(':') || raw.len() > 64 {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(raw.as_bytes());
        format!(
            "{}_{}",
            &trimmed[..trimmed.len().min(24)],
            hex::encode(&digest[..6])
        )
    } else {
        trimmed.to_string()
    }
}

pub fn apply_range(chapters: &[ChapterRef], range: &DownloadRange) -> Vec<ChapterRef> {
    if chapters.is_empty() {
        return Vec::new();
    }
    match range {
        DownloadRange::All => chapters.to_vec(),
        DownloadRange::Range { start, end } => {
            let s = (*start).max(1);
            let e = (*end).max(s);
            chapters
                .iter()
                .enumerate()
                .filter(|(idx, _)| {
                    let one_based = idx + 1;
                    one_based >= s && one_based <= e
                })
                .map(|(_, ch)| ch.clone())
                .collect()
        }
        DownloadRange::Latest { count } => {
            let n = (*count).min(chapters.len());
            chapters[chapters.len() - n..].to_vec()
        }
    }
}

#[derive(Debug, Default)]
pub struct CachedBookSnapshot {
    pub meta: Option<BookMetaRecord>,
    pub chapters: HashMap<String, ChapterJournalEntry>,
    pub skipped_corrupt_lines: usize,
}

impl CachedBookSnapshot {
    pub fn ok_count(&self) -> usize {
        self.chapters
            .values()
            .filter(|e| e.status == ChapterStatus::Ok && e.content_xhtml.is_some())
            .count()
    }

    pub fn failed_count(&self) -> usize {
        self.chapters
            .values()
            .filter(|e| e.status == ChapterStatus::Failed)
            .count()
    }
}

pub struct BookCacheStore {
    dir: PathBuf,
}

impl BookCacheStore {
    pub fn open(data_dir: &Path, source_id: &str, book_id: &str) -> Result<Self, SourceError> {
        let dir = data_dir
            .join("cache")
            .join(sanitize_id_segment(source_id))
            .join(sanitize_id_segment(book_id));
        fs::create_dir_all(&dir)?;
        let marker = dir.join(CACHE_MARKER_FILE);
        if !marker.exists() {
            fs::write(&marker, format!("source={source_id}\nbook={book_id}\n"))?;
        }
        Ok(Self { dir })
    }

    pub fn from_existing_dir(dir: PathBuf) -> Option<Self> {
        if dir.join(CACHE_MARKER_FILE).exists() {
            Some(Self { dir })
        } else {
            None
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn save_meta(&self, meta: &BookMetaRecord) -> Result<(), SourceError> {
        let meta_path = self.dir.join(META_FILE);
        let tmp_path = self.dir.join(".meta.json.tmp");
        let json = serde_json::to_string_pretty(meta)
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
        }
        if fs::rename(&tmp_path, &meta_path).is_err() {
            if meta_path.exists() {
                let _ = fs::remove_file(&meta_path);
            }
            fs::rename(&tmp_path, &meta_path)?;
        }
        Ok(())
    }

    pub fn append_chapter_entry(&self, entry: &ChapterJournalEntry) -> Result<(), SourceError> {
        let mut writer = self.open_journal_writer()?;
        writer.append(entry)?;
        writer.flush()
    }

    /// Opens a persistent buffered handle for high-throughput batch writes to `chapters.jsonl`,
    /// avoiding repeated open/close syscalls on every chapter.
    pub fn open_journal_writer(&self) -> Result<JournalWriter, SourceError> {
        let journal_path = self.dir.join(JOURNAL_FILE);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(journal_path)?;
        Ok(JournalWriter {
            writer: BufWriter::with_capacity(64 * 1024, file),
        })
    }

    pub fn load_snapshot(&self) -> Result<CachedBookSnapshot, SourceError> {
        let mut snapshot = CachedBookSnapshot::default();
        let meta_path = self.dir.join(META_FILE);
        if meta_path.exists() {
            let raw = fs::read_to_string(&meta_path)?;
            if let Ok(meta) = serde_json::from_str::<BookMetaRecord>(&raw) {
                snapshot.meta = Some(meta);
            }
        }

        let journal_path = self.dir.join(JOURNAL_FILE);
        if journal_path.exists() {
            let file = fs::File::open(journal_path)?;
            let reader = BufReader::new(file);
            for line in reader.lines() {
                let line = line?;
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<ChapterJournalEntry>(&line) {
                    Ok(entry) => {
                        snapshot.chapters.insert(entry.chapter_id.clone(), entry);
                    }
                    Err(_) => {
                        // Crash-tolerant replay: ignore truncated/corrupt tail line.
                        snapshot.skipped_corrupt_lines += 1;
                    }
                }
            }
        }
        Ok(snapshot)
    }

    pub fn remove_cache_dir(&self) -> Result<(), SourceError> {
        if self.dir.join(CACHE_MARKER_FILE).exists() {
            fs::remove_dir_all(&self.dir)?;
        }
        Ok(())
    }
}

pub struct JournalWriter {
    writer: BufWriter<fs::File>,
}

impl JournalWriter {
    pub fn append(&mut self, entry: &ChapterJournalEntry) -> Result<(), SourceError> {
        serde_json::to_writer(&mut self.writer, entry)
            .map_err(|e| SourceError::Serialization(e.to_string()))?;
        self.writer.write_all(b"\n")?;
        Ok(())
    }

    pub fn flush(&mut self) -> Result<(), SourceError> {
        self.writer.flush()?;
        Ok(())
    }
}

impl Drop for JournalWriter {
    fn drop(&mut self) {
        let _ = self.writer.flush();
    }
}

pub fn record_history(data_dir: &Path, entry: &HistoryEntry) -> Result<(), SourceError> {
    let logs_dir = data_dir.join("logs");
    fs::create_dir_all(&logs_dir)?;
    let path = logs_dir.join(HISTORY_FILE);
    let line =
        serde_json::to_string(entry).map_err(|e| SourceError::Serialization(e.to_string()))?;
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")?;
    file.flush()?;
    Ok(())
}

pub fn load_history(data_dir: &Path, limit: usize) -> Vec<HistoryEntry> {
    let path = data_dir.join("logs").join(HISTORY_FILE);
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let mut entries: Vec<HistoryEntry> = BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<HistoryEntry>(&l).ok())
        .collect();
    entries.reverse();
    if limit > 0 && entries.len() > limit {
        entries.truncate(limit);
    }
    entries
}

pub fn list_cached_books(data_dir: &Path) -> Vec<LibraryBookSummary> {
    let cache_root = data_dir.join("cache");
    let Ok(source_dirs) = fs::read_dir(cache_root) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for src_entry in source_dirs.flatten() {
        if !src_entry.path().is_dir() {
            continue;
        }
        let Ok(book_dirs) = fs::read_dir(src_entry.path()) else {
            continue;
        };
        for book_entry in book_dirs.flatten() {
            let path = book_entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(store) = BookCacheStore::from_existing_dir(path) else {
                continue;
            };
            let Ok(snap) = store.load_snapshot() else {
                continue;
            };
            let Some(meta) = snap.meta.as_ref() else {
                continue;
            };
            items.push(LibraryBookSummary {
                source_id: meta.source_id.clone(),
                book_id: meta.book_id.clone(),
                title: meta.title.clone(),
                author: meta.author.clone(),
                cached_ok: snap.ok_count(),
                cached_failed: snap.failed_count(),
                total_chapters: meta.total_chapters,
                latest_chapter: meta.latest_chapter.clone(),
                last_exported_path: meta.last_exported_path.clone(),
                last_export_format: meta.last_export_format.clone(),
                ignore_updates: meta.ignore_updates,
                updated_at_ms: meta.updated_at_ms,
            });
        }
    }
    items.sort_by_key(|b| std::cmp::Reverse(b.updated_at_ms));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonl_journal_recovers_after_truncated_tail_line() {
        let dir = tempfile::tempdir().unwrap();
        let store = BookCacheStore::open(dir.path(), "tomato", "12345").unwrap();
        let meta = BookMetaRecord {
            source_id: "tomato".to_string(),
            book_id: "12345".to_string(),
            title: "测试小说".to_string(),
            author: "作者甲".to_string(),
            intro: "简介".to_string(),
            cover_url: None,
            status: Some("连载中".to_string()),
            latest_chapter: Some("第2章".to_string()),
            total_chapters: 2,
            last_exported_path: None,
            last_export_format: None,
            ignore_updates: false,
            updated_at_ms: now_ms(),
            previous_titles: Vec::new(),
        };
        store.save_meta(&meta).unwrap();
        store
            .append_chapter_entry(&ChapterJournalEntry {
                chapter_id: "c1".to_string(),
                index: 0,
                title: "第1章".to_string(),
                volume: None,
                status: ChapterStatus::Ok,
                content_xhtml: Some("<p>内容一</p>".to_string()),
                error: None,
                timestamp_ms: now_ms(),
            })
            .unwrap();
        // Simulate a mid-write power loss leaving a truncated JSON line.
        let mut raw = OpenOptions::new()
            .append(true)
            .open(store.dir().join(JOURNAL_FILE))
            .unwrap();
        writeln!(raw, "{{\"chapter_id\":\"c2\",\"title\":\"truncated").unwrap();

        let snap = store.load_snapshot().unwrap();
        assert_eq!(snap.ok_count(), 1);
        assert_eq!(snap.skipped_corrupt_lines, 1);
        assert_eq!(list_cached_books(dir.path()).len(), 1);
    }

    #[test]
    fn applies_download_ranges_accurately() {
        let toc: Vec<ChapterRef> = (1..=5)
            .map(|i| ChapterRef {
                id: format!("c{i}"),
                index: i - 1,
                title: format!("第{i}章"),
                volume: None,
                url: None,
            })
            .collect();

        assert_eq!(apply_range(&toc, &DownloadRange::All).len(), 5);
        let slice = apply_range(&toc, &DownloadRange::Range { start: 2, end: 4 });
        assert_eq!(
            slice.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["c2", "c3", "c4"]
        );
        let latest = apply_range(&toc, &DownloadRange::Latest { count: 2 });
        assert_eq!(
            latest.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["c4", "c5"]
        );
    }
}
