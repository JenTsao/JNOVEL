use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::cache::{list_cached_books, now_ms};
use crate::models::{BookRef, LibraryBookSummary};
use crate::security::redact_sensitive;
use crate::traits::{NovelSource, RequestCtx};

const UPDATE_CACHE_FILE: &str = ".jnovel_update_cache.json";
pub const UPDATE_CACHE_TTL_MS: u64 = 10 * 60 * 1000;
const UPDATE_SCAN_WORKERS: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckRow {
    pub source_id: String,
    pub book_id: String,
    pub title: String,
    pub cached_ok: usize,
    pub cached_failed: usize,
    pub local_known_total: usize,
    pub remote_total: usize,
    pub new_count: usize,
    pub has_update: bool,
    pub from_cache: bool,
    pub error: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct UpdateCacheFile {
    #[serde(default)]
    entries: HashMap<String, CachedRemoteTotal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedRemoteTotal {
    remote_total: usize,
    checked_ms: u64,
}

fn cache_key(source_id: &str, book_id: &str) -> String {
    format!("{source_id}::{book_id}")
}

fn load_update_cache(data_dir: &Path) -> UpdateCacheFile {
    let path = data_dir.join(UPDATE_CACHE_FILE);
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<UpdateCacheFile>(&s).ok())
        .unwrap_or_default()
}

fn save_update_cache(data_dir: &Path, cache: &UpdateCacheFile) {
    let path = data_dir.join(UPDATE_CACHE_FILE);
    if let Ok(json) = serde_json::to_string_pretty(cache) {
        let _ = fs::write(path, json);
    }
}

/// Checks remote TOC chapter counts concurrently (up to 4 workers) with a 10-minute TTL cache.
/// Compares against `local_known_total` so failed chapters are never misreported as new chapters.
pub async fn scan_updates_cached(
    data_dir: &Path,
    sources: &[Arc<dyn NovelSource>],
    ctx: &RequestCtx,
    only_source_id: Option<&str>,
    only_book_id: Option<&str>,
    bypass_cache: bool,
) -> Vec<UpdateCheckRow> {
    let books: Vec<LibraryBookSummary> = list_cached_books(data_dir)
        .into_iter()
        .filter(|b| !b.ignore_updates)
        .filter(|b| only_source_id.is_none_or(|sid| b.source_id == sid))
        .filter(|b| only_book_id.is_none_or(|bid| b.book_id == bid))
        .collect();

    if books.is_empty() {
        return Vec::new();
    }

    let now = now_ms();
    let mut cache = load_update_cache(data_dir);
    let mut results = Vec::with_capacity(books.len());
    let mut pending = Vec::new();

    for book in books {
        let key = cache_key(&book.source_id, &book.book_id);
        let local_known_total = book.total_chapters.max(book.cached_ok + book.cached_failed);
        if !bypass_cache
            && let Some(cached) = cache.entries.get(&key)
            && now.saturating_sub(cached.checked_ms) <= UPDATE_CACHE_TTL_MS
            && cached.remote_total > 0
        {
            let new_count = cached.remote_total.saturating_sub(local_known_total);
            results.push(UpdateCheckRow {
                source_id: book.source_id,
                book_id: book.book_id,
                title: book.title,
                cached_ok: book.cached_ok,
                cached_failed: book.cached_failed,
                local_known_total,
                remote_total: cached.remote_total,
                new_count,
                has_update: new_count > 0,
                from_cache: true,
                error: None,
            });
            continue;
        }
        pending.push((book, local_known_total));
    }

    let sem = Arc::new(Semaphore::new(UPDATE_SCAN_WORKERS));
    let mut join_set = tokio::task::JoinSet::new();

    for (book, local_known_total) in pending {
        let src = sources.iter().find(|s| s.id() == book.source_id).cloned();
        let req_ctx = ctx.clone();
        let permit_sem = Arc::clone(&sem);

        join_set.spawn(async move {
            let _permit = permit_sem.acquire_owned().await.ok();
            let Some(source) = src else {
                return (
                    book.source_id.clone(),
                    book.book_id.clone(),
                    None,
                    UpdateCheckRow {
                        source_id: book.source_id,
                        book_id: book.book_id,
                        title: book.title,
                        cached_ok: book.cached_ok,
                        cached_failed: book.cached_failed,
                        local_known_total,
                        remote_total: local_known_total,
                        new_count: 0,
                        has_update: false,
                        from_cache: false,
                        error: Some("source no longer registered".to_string()),
                    },
                );
            };
            let bref = BookRef {
                source_id: book.source_id.clone(),
                book_id: book.book_id.clone(),
                url: if book.book_id.starts_with("http") {
                    Some(book.book_id.clone())
                } else {
                    None
                },
            };
            match source.fetch_toc(&bref, &req_ctx).await {
                Ok(toc) => {
                    let remote_total = toc.len();
                    let new_count = remote_total.saturating_sub(local_known_total);
                    (
                        book.source_id.clone(),
                        book.book_id.clone(),
                        Some(remote_total),
                        UpdateCheckRow {
                            source_id: book.source_id,
                            book_id: book.book_id,
                            title: book.title,
                            cached_ok: book.cached_ok,
                            cached_failed: book.cached_failed,
                            local_known_total,
                            remote_total,
                            new_count,
                            has_update: new_count > 0,
                            from_cache: false,
                            error: None,
                        },
                    )
                }
                Err(e) => (
                    book.source_id.clone(),
                    book.book_id.clone(),
                    None,
                    UpdateCheckRow {
                        source_id: book.source_id,
                        book_id: book.book_id,
                        title: book.title,
                        cached_ok: book.cached_ok,
                        cached_failed: book.cached_failed,
                        local_known_total,
                        remote_total: local_known_total,
                        new_count: 0,
                        has_update: false,
                        from_cache: false,
                        error: Some(redact_sensitive(&e.to_string())),
                    },
                ),
            }
        });
    }

    let mut cache_dirty = false;
    while let Some(Ok((sid, bid, remote_opt, row))) = join_set.join_next().await {
        if let Some(remote_total) = remote_opt {
            cache.entries.insert(
                cache_key(&sid, &bid),
                CachedRemoteTotal {
                    remote_total,
                    checked_ms: now_ms(),
                },
            );
            cache_dirty = true;
        }
        results.push(row);
    }

    if cache_dirty {
        save_update_cache(data_dir, &cache);
    }

    results.sort_by(|a, b| {
        b.has_update
            .cmp(&a.has_update)
            .then_with(|| a.title.cmp(&b.title))
    });
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::BookCacheStore;
    use crate::error::SourceError;
    use crate::models::{BookDetail, ChapterRef, SearchHit, SearchOptions, SourceCapabilities};
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingTocSource {
        calls: AtomicUsize,
        remote_len: usize,
    }

    #[async_trait]
    impl NovelSource for CountingTocSource {
        fn id(&self) -> &str {
            "cnt"
        }
        fn name(&self) -> &str {
            "Count"
        }
        fn kind(&self) -> &str {
            "test"
        }
        fn enabled(&self) -> bool {
            true
        }
        fn configured(&self) -> bool {
            true
        }
        fn capabilities(&self) -> SourceCapabilities {
            SourceCapabilities {
                search: false,
                book_detail: false,
                per_chapter: true,
                bulk_archive: false,
                covers: false,
                needs_proxy: false,
                supports_resume: true,
            }
        }
        fn matches_url(&self, _url: &str) -> bool {
            false
        }
        async fn search(
            &self,
            _q: &str,
            _o: &SearchOptions,
            _c: &RequestCtx,
        ) -> Result<Vec<SearchHit>, SourceError> {
            Ok(Vec::new())
        }
        async fn fetch_book_detail(
            &self,
            _b: &BookRef,
            _c: &RequestCtx,
        ) -> Result<BookDetail, SourceError> {
            Err(SourceError::NotImplemented("detail"))
        }
        async fn fetch_toc(
            &self,
            _b: &BookRef,
            _c: &RequestCtx,
        ) -> Result<Vec<ChapterRef>, SourceError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok((0..self.remote_len)
                .map(|i| ChapterRef {
                    id: format!("c{i}"),
                    index: i,
                    title: format!("Ch{i}"),
                    volume: None,
                    url: None,
                })
                .collect())
        }
    }

    #[tokio::test]
    async fn update_scanner_uses_ttl_cache_and_computes_new_count() {
        let dir = tempfile::tempdir().unwrap();
        let store = BookCacheStore::open(dir.path(), "cnt", "b1").unwrap();
        store
            .save_meta(&crate::models::BookMetaRecord {
                source_id: "cnt".into(),
                book_id: "b1".into(),
                title: "测试更新书".into(),
                author: "作者".into(),
                intro: String::new(),
                cover_url: None,
                status: None,
                latest_chapter: None,
                total_chapters: 3,
                last_exported_path: None,
                last_export_format: None,
                ignore_updates: false,
                updated_at_ms: now_ms(),
                previous_titles: Vec::new(),
            })
            .unwrap();

        let src = Arc::new(CountingTocSource {
            calls: AtomicUsize::new(0),
            remote_len: 5,
        });
        let dyn_src: Arc<dyn NovelSource> = src.clone();

        let first = scan_updates_cached(
            dir.path(),
            std::slice::from_ref(&dyn_src),
            &RequestCtx::default(),
            None,
            None,
            false,
        )
        .await;
        assert_eq!(first.len(), 1);
        assert!(first[0].has_update);
        assert_eq!(first[0].new_count, 2);
        assert!(!first[0].from_cache);
        assert_eq!(src.calls.load(Ordering::SeqCst), 1);

        let second = scan_updates_cached(
            dir.path(),
            &[dyn_src],
            &RequestCtx::default(),
            None,
            None,
            false,
        )
        .await;
        assert!(second[0].from_cache);
        assert_eq!(src.calls.load(Ordering::SeqCst), 1);
    }
}
