use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

use crate::cache::{BookCacheStore, now_ms};
use crate::error::SourceError;
use crate::http::HttpClient;
use crate::models::{
    BatchChapterReq, BookRef, ChapterJournalEntry, ChapterPayload, ChapterRef, ChapterStatus,
    DownloadMode,
};
use crate::scheduler::PauseController;
use crate::traits::{NovelSource, RequestCtx};

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub concurrency: usize,
    pub batch_size: usize,
    pub min_interval_ms: u64,
    pub max_interval_ms: u64,
    pub deferred_retries: u32,
    pub deferred_retry_delay_ms: u64,
    pub mode: DownloadMode,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            concurrency: 2,
            batch_size: 1,
            min_interval_ms: 0,
            max_interval_ms: 0,
            deferred_retries: 1,
            deferred_retry_delay_ms: 1_200,
            mode: DownloadMode::Resume,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PipelineReport {
    pub skipped_cached: usize,
    pub fetched_ok: usize,
    pub failed: usize,
    pub failed_chapter_ids: Vec<String>,
}

/// Fetches a batch with automatic bisecting fallback when a batch fails, isolating poison chapters
/// so one bad chapter never blocks the rest of the batch (adapted from Tomato-Novel-Downloader).
async fn fetch_batch_with_bisect(
    source: &dyn NovelSource,
    book: &BookRef,
    chapters: &[ChapterRef],
    ctx: &RequestCtx,
    cancel: &CancellationToken,
) -> (Vec<ChapterPayload>, Vec<(ChapterRef, String)>) {
    if cancel.is_cancelled() {
        return (
            Vec::new(),
            chapters
                .iter()
                .map(|c| (c.clone(), "cancelled".to_string()))
                .collect(),
        );
    }
    if chapters.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let req = BatchChapterReq {
        book: book.clone(),
        chapters: chapters.to_vec(),
    };
    match source.fetch_chapters_batch(&req, ctx).await {
        Ok(payloads) => {
            let ok_ids: std::collections::HashSet<&str> =
                payloads.iter().map(|p| p.id.as_str()).collect();
            let missing: Vec<(ChapterRef, String)> = chapters
                .iter()
                .filter(|c| !ok_ids.contains(c.id.as_str()))
                .map(|c| (c.clone(), "source omitted chapter payload".to_string()))
                .collect();
            (payloads, missing)
        }
        Err(SourceError::Cancelled) => (
            Vec::new(),
            chapters
                .iter()
                .map(|c| (c.clone(), "cancelled".to_string()))
                .collect(),
        ),
        Err(err) => {
            if chapters.len() == 1 {
                return (Vec::new(), vec![(chapters[0].clone(), err.to_string())]);
            }
            let mid = chapters.len() / 2;
            let (mut ok_left, mut err_left) = Box::pin(fetch_batch_with_bisect(
                source,
                book,
                &chapters[..mid],
                ctx,
                cancel,
            ))
            .await;
            let (ok_right, err_right) = Box::pin(fetch_batch_with_bisect(
                source,
                book,
                &chapters[mid..],
                ctx,
                cancel,
            ))
            .await;
            ok_left.extend(ok_right);
            err_left.extend(err_right);
            (ok_left, err_left)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run_per_chapter_pipeline<F>(
    source: Arc<dyn NovelSource>,
    book: &BookRef,
    selected_chapters: &[ChapterRef],
    cache: &BookCacheStore,
    ctx: &RequestCtx,
    cfg: &PipelineConfig,
    cancel: &CancellationToken,
    pause: &PauseController,
    mut on_progress: F,
) -> Result<PipelineReport, SourceError>
where
    F: FnMut(u64, u64, &str),
{
    let snapshot = cache.load_snapshot()?;
    let mut pending = Vec::new();
    let mut report = PipelineReport::default();

    for ch in selected_chapters {
        let cached = snapshot.chapters.get(&ch.id);
        let skip = match cfg.mode {
            DownloadMode::Resume => {
                cached.is_some_and(|e| e.status == ChapterStatus::Ok && e.content_xhtml.is_some())
            }
            DownloadMode::FailedOnly => !cached.is_some_and(|e| e.status == ChapterStatus::Failed),
            DownloadMode::Full | DownloadMode::RangeIgnoreHistory => false,
        };
        if skip {
            report.skipped_cached += 1;
        } else {
            pending.push(ch.clone());
        }
    }

    let total = selected_chapters.len() as u64;
    let mut completed = report.skipped_cached as u64;
    on_progress(completed, total, "准备抓取章节");

    let batch_size = cfg.batch_size.max(1);
    let concurrency = cfg.concurrency.max(1);
    let semaphore = Arc::new(Semaphore::new(concurrency));
    let mut join_set = tokio::task::JoinSet::new();

    for (batch_idx, chunk) in pending.chunks(batch_size).enumerate() {
        let chunk_vec = chunk.to_vec();
        let src = Arc::clone(&source);
        let book_clone = book.clone();
        let ctx_clone = ctx.clone();
        let sem = Arc::clone(&semaphore);
        let tok = cancel.clone();
        let pause_ctrl = pause.clone();
        let min_ms = cfg.min_interval_ms;
        let max_ms = cfg.max_interval_ms;

        join_set.spawn(async move {
            let _permit = sem
                .acquire_owned()
                .await
                .map_err(|_| SourceError::Cancelled)?;
            if !pause_ctrl.wait_if_paused(&tok).await {
                return Err(SourceError::Cancelled);
            }
            if max_ms > 0 {
                let delay = HttpClient::jitter_delay_ms(min_ms, max_ms, batch_idx as u64 + 1);
                if delay > 0 {
                    tokio::select! {
                        _ = sleep(Duration::from_millis(delay)) => {}
                        _ = tok.cancelled() => return Err(SourceError::Cancelled),
                    }
                }
            }
            let (ok, failed) =
                fetch_batch_with_bisect(src.as_ref(), &book_clone, &chunk_vec, &ctx_clone, &tok)
                    .await;
            Ok((chunk_vec, ok, failed))
        });
    }

    let mut journal = cache.open_journal_writer()?;
    while let Some(res) = join_set.join_next().await {
        if cancel.is_cancelled() {
            join_set.abort_all();
            let _ = journal.flush();
            return Err(SourceError::Cancelled);
        }
        let (chunk_refs, payloads, failures) = match res {
            Ok(Ok(triple)) => triple,
            Ok(Err(e)) => {
                let _ = journal.flush();
                return Err(e);
            }
            Err(join_err) => {
                let _ = journal.flush();
                return Err(SourceError::Internal(format!(
                    "pipeline task join error: {join_err}"
                )));
            }
        };

        let ref_map: std::collections::HashMap<&str, &ChapterRef> =
            chunk_refs.iter().map(|c| (c.id.as_str(), c)).collect();

        for payload in payloads {
            let meta = ref_map.get(payload.id.as_str());
            journal.append(&ChapterJournalEntry {
                chapter_id: payload.id.clone(),
                index: meta.map(|m| m.index).unwrap_or(0),
                title: if payload.title.trim().is_empty() {
                    meta.map(|m| m.title.clone()).unwrap_or_default()
                } else {
                    payload.title
                },
                volume: meta.and_then(|m| m.volume.clone()),
                status: ChapterStatus::Ok,
                content_xhtml: Some(payload.content_xhtml),
                error: None,
                timestamp_ms: now_ms(),
            })?;
            report.fetched_ok += 1;
            completed += 1;
        }

        for (ch, err_msg) in failures {
            journal.append(&ChapterJournalEntry {
                chapter_id: ch.id.clone(),
                index: ch.index,
                title: ch.title.clone(),
                volume: ch.volume.clone(),
                status: ChapterStatus::Failed,
                content_xhtml: None,
                error: Some(err_msg),
                timestamp_ms: now_ms(),
            })?;
            report.failed += 1;
            report.failed_chapter_ids.push(ch.id);
            completed += 1;
        }
        // Flush once per completed batch rather than per chapter.
        journal.flush()?;

        on_progress(
            completed,
            total,
            &format!("已完成 {completed}/{total}（失败 {}）", report.failed),
        );
    }

    // Deferred retry pass for transient failures (rate-limits often clear by end of book).
    for pass in 0..cfg.deferred_retries {
        if report.failed_chapter_ids.is_empty() {
            break;
        }
        if !pause.wait_if_paused(cancel).await {
            return Err(SourceError::Cancelled);
        }
        if cfg.deferred_retry_delay_ms > 0 {
            let wait_ms = cfg
                .deferred_retry_delay_ms
                .saturating_mul((pass + 1) as u64);
            tokio::select! {
                _ = sleep(Duration::from_millis(wait_ms)) => {}
                _ = cancel.cancelled() => return Err(SourceError::Cancelled),
            }
        }
        let failed_set: std::collections::HashSet<String> =
            report.failed_chapter_ids.iter().cloned().collect();
        let retry_chapters: Vec<ChapterRef> = selected_chapters
            .iter()
            .filter(|c| failed_set.contains(&c.id))
            .cloned()
            .collect();
        if retry_chapters.is_empty() {
            break;
        }

        on_progress(
            completed,
            total,
            &format!(
                "延迟重试第 {} 轮（剩余 {} 章）…",
                pass + 1,
                retry_chapters.len()
            ),
        );

        let mut still_failed = Vec::new();
        for ch in retry_chapters {
            if !pause.wait_if_paused(cancel).await {
                return Err(SourceError::Cancelled);
            }
            let (ok, failed) = fetch_batch_with_bisect(
                source.as_ref(),
                book,
                std::slice::from_ref(&ch),
                ctx,
                cancel,
            )
            .await;
            for payload in ok {
                journal.append(&ChapterJournalEntry {
                    chapter_id: payload.id.clone(),
                    index: ch.index,
                    title: if payload.title.trim().is_empty() {
                        ch.title.clone()
                    } else {
                        payload.title
                    },
                    volume: ch.volume.clone(),
                    status: ChapterStatus::Ok,
                    content_xhtml: Some(payload.content_xhtml),
                    error: None,
                    timestamp_ms: now_ms(),
                })?;
                report.fetched_ok += 1;
                report.failed = report.failed.saturating_sub(1);
            }
            for (failed_ch, err_msg) in failed {
                journal.append(&ChapterJournalEntry {
                    chapter_id: failed_ch.id.clone(),
                    index: failed_ch.index,
                    title: failed_ch.title.clone(),
                    volume: failed_ch.volume.clone(),
                    status: ChapterStatus::Failed,
                    content_xhtml: None,
                    error: Some(err_msg),
                    timestamp_ms: now_ms(),
                })?;
                still_failed.push(failed_ch.id);
            }
        }
        journal.flush()?;
        report.failed_chapter_ids = still_failed;
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{BookDetail, SearchHit, SearchOptions, SourceCapabilities};
    use async_trait::async_trait;

    struct FlakyBatchSource;

    #[async_trait]
    impl NovelSource for FlakyBatchSource {
        fn id(&self) -> &str {
            "flaky"
        }
        fn name(&self) -> &str {
            "Flaky"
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
            Err(SourceError::Unsupported {
                source_id: "flaky".into(),
                operation: "search".into(),
            })
        }
        async fn fetch_book_detail(
            &self,
            _b: &BookRef,
            _c: &RequestCtx,
        ) -> Result<BookDetail, SourceError> {
            Err(SourceError::Unsupported {
                source_id: "flaky".into(),
                operation: "detail".into(),
            })
        }
        async fn fetch_toc(
            &self,
            _b: &BookRef,
            _c: &RequestCtx,
        ) -> Result<Vec<ChapterRef>, SourceError> {
            Ok(Vec::new())
        }
        async fn fetch_chapters_batch(
            &self,
            req: &BatchChapterReq,
            _ctx: &RequestCtx,
        ) -> Result<Vec<ChapterPayload>, SourceError> {
            if req.chapters.iter().any(|c| c.id == "poison") {
                return Err(SourceError::Network("poison chapter".to_string()));
            }
            Ok(req
                .chapters
                .iter()
                .map(|c| ChapterPayload {
                    id: c.id.clone(),
                    title: c.title.clone(),
                    content_xhtml: format!("<p>Body of {}</p>", c.id),
                })
                .collect())
        }
    }

    #[tokio::test]
    async fn bisect_retry_isolates_poison_chapter_and_resume_skips_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BookCacheStore::open(dir.path(), "flaky", "b1").unwrap();
        let book = BookRef {
            source_id: "flaky".to_string(),
            book_id: "b1".to_string(),
            url: None,
        };
        let chapters = vec![
            ChapterRef {
                id: "c1".into(),
                index: 0,
                title: "Ch1".into(),
                volume: None,
                url: None,
            },
            ChapterRef {
                id: "poison".into(),
                index: 1,
                title: "Ch2".into(),
                volume: None,
                url: None,
            },
            ChapterRef {
                id: "c3".into(),
                index: 2,
                title: "Ch3".into(),
                volume: None,
                url: None,
            },
            ChapterRef {
                id: "c4".into(),
                index: 3,
                title: "Ch4".into(),
                volume: None,
                url: None,
            },
        ];
        let cfg = PipelineConfig {
            concurrency: 1,
            batch_size: 4,
            min_interval_ms: 0,
            max_interval_ms: 0,
            deferred_retries: 0,
            deferred_retry_delay_ms: 0,
            mode: DownloadMode::Resume,
        };
        let cancel = CancellationToken::new();
        let pause = PauseController::new();
        let src: Arc<dyn NovelSource> = Arc::new(FlakyBatchSource);

        let report1 = run_per_chapter_pipeline(
            Arc::clone(&src),
            &book,
            &chapters,
            &cache,
            &RequestCtx::default(),
            &cfg,
            &cancel,
            &pause,
            |_, _, _| {},
        )
        .await
        .unwrap();

        assert_eq!(report1.fetched_ok, 3);
        assert_eq!(report1.failed, 1);
        assert_eq!(report1.failed_chapter_ids, vec!["poison"]);

        // Resume skips the 3 ok chapters and retries only poison.
        let report2 = run_per_chapter_pipeline(
            src,
            &book,
            &chapters,
            &cache,
            &RequestCtx::default(),
            &cfg,
            &cancel,
            &pause,
            |_, _, _| {},
        )
        .await
        .unwrap();
        assert_eq!(report2.skipped_cached, 3);
        assert_eq!(report2.fetched_ok, 0);
        assert_eq!(report2.failed, 1);
    }
}
