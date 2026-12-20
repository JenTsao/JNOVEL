use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{FuturesUnordered, StreamExt};
use jnovel_core::{
    BatchChapterReq, BookDetail, BookRef, ChapterPayload, ChapterRef, CrawlHints, HttpClient,
    HttpClientConfig, HttpClientPool, NovelSource, RequestCtx, SearchHit, SearchOptions,
    SourceCapabilities, SourceError,
};
use reqwest::Method;
use scraper::{Html, Selector};

use crate::extractor::{
    extract_from_doc, extract_from_element, extract_og_meta, parse_expr, resolve_abs_url,
};
use crate::rule_schema::RuleDefinition;
use crate::similarity::rank_and_filter_hits;

const MAX_SEARCH_PAGES: usize = 10;
const MAX_TOC_PAGES: usize = 100;
const MAX_CHAPTER_PAGES: usize = 30;

pub struct RuleSource {
    rule: RuleDefinition,
    global_proxy: Option<String>,
    allow_private_network: bool,
    http_pool: HttpClientPool,
    book_url_re: Option<regex::Regex>,
    next_chapter_re: Option<regex::Regex>,
    toc_item_sel: OnceLock<Option<Selector>>,
}

impl RuleSource {
    pub fn new(
        rule: RuleDefinition,
        global_proxy: Option<String>,
        allow_private_network: bool,
    ) -> Self {
        let book_url_re = if rule.book.url.trim().is_empty() {
            None
        } else {
            regex::Regex::new(&rule.book.url).ok()
        };
        let next_chapter_re = if rule.chapter.next_chapter_link.trim().is_empty() {
            None
        } else {
            regex::Regex::new(&rule.chapter.next_chapter_link).ok()
        };
        Self {
            rule,
            global_proxy,
            allow_private_network,
            http_pool: HttpClientPool::new(),
            book_url_re,
            next_chapter_re,
            toc_item_sel: OnceLock::new(),
        }
    }

    pub fn rule(&self) -> &RuleDefinition {
        &self.rule
    }

    fn build_client(&self, ctx: &RequestCtx) -> Result<HttpClient, SourceError> {
        let proxy = ctx.proxy_url.clone().or_else(|| self.global_proxy.clone());
        self.http_pool.get_or_create(HttpClientConfig {
            timeout_ms: if ctx.timeout_ms > 0 {
                ctx.timeout_ms
            } else {
                self.rule.crawl.timeout_ms
            },
            max_retries: self.rule.crawl.max_attempts,
            retry_min_interval_ms: self.rule.crawl.retry_min_interval_ms,
            retry_max_interval_ms: self.rule.crawl.retry_max_interval_ms,
            proxy_url: proxy,
            ignore_ssl: self.rule.ignore_ssl,
            allow_private_network: self.allow_private_network || ctx.allow_private_network,
        })
    }

    fn extract_book_id_from_url(&self, book_url: &str) -> String {
        if let Some(re) = self.book_url_re.as_ref()
            && let Some(cap) = re.captures(book_url)
            && let Some(m) = cap.get(1)
        {
            return m.as_str().to_string();
        }
        book_url.to_string()
    }

    fn resolve_toc_url(&self, book_ref: &BookRef) -> String {
        if !self.rule.toc.url.trim().is_empty() {
            let id = if let Some(u) = book_ref.url.as_deref() {
                self.extract_book_id_from_url(u)
            } else {
                book_ref.book_id.clone()
            };
            if self.rule.toc.url.contains("%s") {
                return self.rule.toc.url.replace("%s", &id);
            }
            return self.rule.toc.url.clone();
        }
        book_ref
            .url
            .clone()
            .unwrap_or_else(|| book_ref.book_id.clone())
    }

    fn build_search_form(&self, query: &str) -> Vec<(String, String)> {
        let raw = self.rule.search.data.trim();
        if raw.is_empty() {
            return Vec::new();
        }
        let replaced = raw.replace("%s", query);
        // Accept strict JSON object {"k": "v"} first, then fallback to key=value&...
        if let Ok(map) = serde_json::from_str::<HashMap<String, serde_json::Value>>(&replaced) {
            return map
                .into_iter()
                .map(|(k, v)| {
                    let s = match v {
                        serde_json::Value::String(st) => st,
                        other => other.to_string(),
                    };
                    (k, s)
                })
                .collect();
        }
        url::form_urlencoded::parse(replaced.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    pub async fn probe_latency_ms(&self, ctx: &RequestCtx) -> Result<u64, SourceError> {
        let client = self.build_client(ctx)?;
        client.probe_latency_ms(&self.rule.url).await
    }
}

#[async_trait]
impl NovelSource for RuleSource {
    fn id(&self) -> &str {
        &self.rule.id
    }

    fn name(&self) -> &str {
        &self.rule.name
    }

    fn kind(&self) -> &str {
        "rule_engine"
    }

    fn enabled(&self) -> bool {
        self.rule.enabled
    }

    fn configured(&self) -> bool {
        true
    }

    fn note(&self) -> &str {
        &self.rule.url
    }

    fn crawl_hints(&self) -> Option<CrawlHints> {
        Some(CrawlHints {
            concurrency: self.rule.crawl.concurrency.clamp(1, 32),
            batch_size: 1,
            min_interval_ms: self.rule.crawl.min_interval_ms,
            max_interval_ms: self.rule.crawl.max_interval_ms,
            deferred_retries: 1,
            deferred_retry_delay_ms: self.rule.crawl.retry_min_interval_ms,
            filter_text_regex: if self.rule.chapter.filter_text.trim().is_empty() {
                None
            } else {
                Some(self.rule.chapter.filter_text.clone())
            },
            filter_tags_css: self.rule.filter_tag_list(),
            paragraph_tag_closed: self.rule.chapter.paragraph_tag_closed,
            paragraph_tag: self.rule.chapter.paragraph_tag.clone(),
            source_language: Some(self.rule.normalized_language()),
        })
    }

    fn capabilities(&self) -> SourceCapabilities {
        SourceCapabilities {
            search: !self.rule.search.disabled && !self.rule.search.url.trim().is_empty(),
            book_detail: true,
            per_chapter: true,
            bulk_archive: false,
            covers: true,
            needs_proxy: self.rule.need_proxy,
            supports_resume: true,
        }
    }

    fn matches_url(&self, url: &str) -> bool {
        let prefix = self.rule.url.trim_end_matches('/').to_ascii_lowercase();
        !prefix.is_empty() && url.trim().to_ascii_lowercase().starts_with(&prefix)
    }

    async fn search(
        &self,
        query: &str,
        opts: &SearchOptions,
        ctx: &RequestCtx,
    ) -> Result<Vec<SearchHit>, SourceError> {
        if self.rule.search.disabled || self.rule.search.url.trim().is_empty() {
            return Err(SourceError::Unsupported {
                source_id: self.id().to_string(),
                operation: "search".to_string(),
            });
        }
        let client = self.build_client(ctx)?;
        let limit = opts.limit.max(1);
        let method = if self.rule.search.method.eq_ignore_ascii_case("post") {
            Method::POST
        } else {
            Method::GET
        };
        let encoded_query: String =
            url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
        let initial_url = if method == Method::GET && self.rule.search.url.contains("%s") {
            self.rule.search.url.replace("%s", &encoded_query)
        } else {
            self.rule.search.url.clone()
        };
        let initial_form = if method == Method::POST {
            Some(self.build_search_form(query))
        } else {
            None
        };
        let headers: Vec<(String, String)> = self
            .rule
            .search
            .headers
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let cookie = self.rule.search.cookies.to_header_value();

        let mut hits = Vec::new();
        let mut visited = HashSet::new();
        let mut next_url = Some(initial_url);
        let mut current_method = method;
        let mut current_form = initial_form;

        for _ in 0..MAX_SEARCH_PAGES {
            let Some(url) = next_url.take() else {
                break;
            };
            if url.is_empty() || !visited.insert(url.clone()) {
                break;
            }

            let resp = client
                .fetch_text(
                    current_method.clone(),
                    &url,
                    current_form.as_deref(),
                    &headers,
                    cookie.as_deref(),
                    self.rule.explicit_encoding(),
                    &self.rule.chapter.rate_limit_markers,
                    None,
                )
                .await?;

            let doc = Html::parse_document(&resp.body);
            let list_expr = parse_expr(&self.rule.search.result);
            let list_html = if !list_expr.transforms.is_empty() {
                extract_from_doc(&doc, &self.rule.search.result, Some(&resp.final_url))?
            } else {
                resp.body.clone()
            };
            let parse_doc = if list_expr.transforms.is_empty() {
                doc
            } else {
                Html::parse_document(&list_html)
            };

            let row_selector = if list_expr.transforms.is_empty() && !list_expr.selector.is_empty()
            {
                Selector::parse(&list_expr.selector).ok()
            } else {
                None
            };

            let mut found_on_page = 0usize;
            if let Some(sel) = row_selector {
                for row in parse_doc.select(&sel) {
                    let title = strip_inline_html(
                        &extract_from_element(
                            row,
                            &self.rule.search.book_name,
                            Some(&resp.final_url),
                        )
                        .unwrap_or_default(),
                    );
                    if title.is_empty() {
                        continue;
                    }
                    let url_expr = if !self.rule.search.book_url.trim().is_empty() {
                        self.rule.search.book_url.clone()
                    } else {
                        let base = parse_expr(&self.rule.search.book_name).selector;
                        if base.is_empty() {
                            String::new()
                        } else {
                            format!("{base}@href")
                        }
                    };
                    let book_url = extract_from_element(row, &url_expr, Some(&resp.final_url))
                        .unwrap_or_default();
                    let author = if self.rule.search.author.is_empty() {
                        String::new()
                    } else {
                        strip_inline_html(
                            &extract_from_element(
                                row,
                                &self.rule.search.author,
                                Some(&resp.final_url),
                            )
                            .unwrap_or_default(),
                        )
                    };
                    let opt = |expr: &str| -> Option<String> {
                        if expr.trim().is_empty() {
                            None
                        } else {
                            let v = extract_from_element(row, expr, Some(&resp.final_url))
                                .unwrap_or_default();
                            if v.is_empty() { None } else { Some(v) }
                        }
                    };
                    hits.push(SearchHit {
                        source_id: self.id().to_string(),
                        book_id: if book_url.is_empty() {
                            title.clone()
                        } else {
                            book_url.clone()
                        },
                        title,
                        author,
                        category: opt(&self.rule.search.category),
                        latest_chapter: opt(&self.rule.search.latest_chapter),
                        status: opt(&self.rule.search.status),
                        word_count: opt(&self.rule.search.word_count),
                        cover_url: opt(&self.rule.search.cover_url),
                        url: if book_url.is_empty() {
                            None
                        } else {
                            Some(book_url)
                        },
                        score: 0.0,
                    });
                    found_on_page += 1;
                    // Stop promptly once search_limit is reached (fixes so-novel pagination TODO).
                    if hits.len() >= limit {
                        return Ok(hits);
                    }
                }
            }

            // Handle exact-match redirect straight to a book detail page.
            if found_on_page == 0 && hits.is_empty() {
                let og_title = extract_og_meta(&parse_doc, "og:novel:book_name");
                if !og_title.is_empty() {
                    hits.push(SearchHit {
                        source_id: self.id().to_string(),
                        book_id: resp.final_url.clone(),
                        title: og_title,
                        author: extract_og_meta(&parse_doc, "og:novel:author"),
                        category: non_empty(extract_og_meta(&parse_doc, "og:novel:category")),
                        latest_chapter: non_empty(extract_og_meta(
                            &parse_doc,
                            "og:novel:latest_chapter_name",
                        )),
                        status: non_empty(extract_og_meta(&parse_doc, "og:novel:status")),
                        word_count: None,
                        cover_url: non_empty(extract_og_meta(&parse_doc, "og:image")),
                        url: Some(resp.final_url.clone()),
                        score: 1.0,
                    });
                    break;
                }
            }

            if !self.rule.search.next_page.trim().is_empty() {
                let expr = ensure_href_hint(&self.rule.search.next_page);
                let next =
                    extract_from_doc(&parse_doc, &expr, Some(&resp.final_url)).unwrap_or_default();
                if !next.is_empty() && !visited.contains(&next) {
                    next_url = Some(resolve_abs_url(Some(&resp.final_url), &next));
                    current_method = Method::GET;
                    current_form = None;
                }
            }
        }

        Ok(hits)
    }

    async fn fetch_book_detail(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<BookDetail, SourceError> {
        let client = self.build_client(ctx)?;
        let url = book_ref
            .url
            .clone()
            .unwrap_or_else(|| book_ref.book_id.clone());
        let resp = client
            .fetch_text(
                Method::GET,
                &url,
                None,
                &[],
                None,
                self.rule.explicit_encoding(),
                &self.rule.chapter.rate_limit_markers,
                None,
            )
            .await?;
        let doc = Html::parse_document(&resp.body);

        let field = |expr: &str, og_key: &str| -> String {
            if !expr.trim().is_empty() {
                let v = extract_from_doc(&doc, expr, Some(&resp.final_url)).unwrap_or_default();
                if !v.is_empty() {
                    return v;
                }
            }
            extract_og_meta(&doc, og_key)
        };

        let title = field(&self.rule.book.book_name, "og:novel:book_name");
        let author = field(&self.rule.book.author, "og:novel:author");
        let intro = field(&self.rule.book.intro, "description");
        let category = non_empty(field(&self.rule.book.category, "og:novel:category"));
        let status = non_empty(field(&self.rule.book.status, "og:novel:status"));
        let latest_chapter = non_empty(field(
            &self.rule.book.latest_chapter,
            "og:novel:latest_chapter_name",
        ));
        let cover_raw = if !self.rule.book.cover_url.trim().is_empty() {
            let expr = ensure_src_hint(&self.rule.book.cover_url);
            let v = extract_from_doc(&doc, &expr, Some(&resp.final_url)).unwrap_or_default();
            if v.is_empty() {
                extract_og_meta(&doc, "og:image")
            } else {
                v
            }
        } else {
            extract_og_meta(&doc, "og:image")
        };

        Ok(BookDetail {
            source_id: self.id().to_string(),
            book_id: book_ref.book_id.clone(),
            title: if title.is_empty() {
                extract_og_meta(&doc, "og:title")
            } else {
                title
            },
            author,
            intro,
            category,
            status,
            latest_chapter,
            cover_url: non_empty(resolve_abs_url(Some(&resp.final_url), &cover_raw)),
            word_count: None,
        })
    }

    async fn fetch_toc(
        &self,
        book_ref: &BookRef,
        ctx: &RequestCtx,
    ) -> Result<Vec<ChapterRef>, SourceError> {
        let client = self.build_client(ctx)?;
        let initial_url = self.resolve_toc_url(book_ref);
        let item_sel = self
            .toc_item_sel
            .get_or_init(|| Selector::parse(&parse_expr(&self.rule.toc.item).selector).ok())
            .as_ref()
            .ok_or_else(|| SourceError::InvalidInput("invalid toc.item selector".to_string()))?;

        let mut chapters: Vec<ChapterRef> = Vec::new();
        let mut seen_urls = HashSet::new();
        let mut visited_pages = HashSet::new();
        let mut page_queue = VecDeque::from([initial_url]);

        for _ in 0..MAX_TOC_PAGES {
            let Some(page_url) = page_queue.pop_front() else {
                break;
            };
            if page_url.is_empty() || !visited_pages.insert(page_url.clone()) {
                continue;
            }

            let resp = client
                .fetch_text(
                    Method::GET,
                    &page_url,
                    None,
                    &[],
                    None,
                    self.rule.explicit_encoding(),
                    &self.rule.chapter.rate_limit_markers,
                    None,
                )
                .await?;
            let raw_doc = Html::parse_document(&resp.body);
            let list_html = if !self.rule.toc.list.trim().is_empty() {
                extract_from_doc(&raw_doc, &self.rule.toc.list, Some(&resp.final_url))?
            } else {
                resp.body.clone()
            };
            let parse_doc = if self.rule.toc.list.trim().is_empty() {
                raw_doc.clone()
            } else {
                Html::parse_document(&list_html)
            };

            for anchor in parse_doc.select(item_sel) {
                let title = strip_inline_html(&anchor.text().collect::<String>());
                let href = anchor.value().attr("href").unwrap_or_default();
                let abs = resolve_abs_url(Some(&resp.final_url), href);
                if title.is_empty() || abs.is_empty() {
                    continue;
                }
                if !seen_urls.insert(abs.clone()) {
                    continue;
                }
                chapters.push(ChapterRef {
                    id: abs.clone(),
                    index: chapters.len(),
                    title,
                    volume: None,
                    url: Some(abs),
                });
            }

            if !self.rule.toc.next_page.trim().is_empty() {
                let np = self.rule.toc.next_page.trim();
                if np.contains("option") {
                    if let Ok(sel) = Selector::parse(np) {
                        for opt in raw_doc.select(&sel) {
                            if let Some(val) = opt.value().attr("value") {
                                let abs = resolve_abs_url(Some(&resp.final_url), val);
                                if !visited_pages.contains(&abs) && !page_queue.contains(&abs) {
                                    page_queue.push_back(abs);
                                }
                            }
                        }
                    }
                } else {
                    let expr = ensure_href_hint(np);
                    let next = extract_from_doc(&raw_doc, &expr, Some(&resp.final_url))
                        .unwrap_or_default();
                    if !next.is_empty() {
                        let abs = resolve_abs_url(Some(&resp.final_url), &next);
                        if !visited_pages.contains(&abs) && !page_queue.contains(&abs) {
                            page_queue.push_back(abs);
                        }
                    }
                }
            }
        }

        if self.rule.toc.is_desc {
            chapters.reverse();
        }
        // Drop duplicate leading preview-block titles when the same title appears later in the real TOC.
        dedup_leading_preview_toc(&mut chapters);
        for (i, ch) in chapters.iter_mut().enumerate() {
            ch.index = i;
        }

        Ok(chapters)
    }

    async fn fetch_chapters_batch(
        &self,
        req: &BatchChapterReq,
        ctx: &RequestCtx,
    ) -> Result<Vec<ChapterPayload>, SourceError> {
        let client = self.build_client(ctx)?;
        let stop_re = self.next_chapter_re.as_ref();

        let mut payloads = Vec::with_capacity(req.chapters.len());
        for ch in &req.chapters {
            let start_url = ch.url.clone().unwrap_or_else(|| ch.id.clone());
            let mut visited = HashSet::new();
            let mut next_url = Some(start_url);
            let mut combined_title = ch.title.clone();
            let mut combined_html = String::new();

            for page_idx in 0..MAX_CHAPTER_PAGES {
                let Some(url) = next_url.take() else {
                    break;
                };
                if url.is_empty() || !visited.insert(url.clone()) {
                    break;
                }
                if page_idx > 0
                    && let Some(re) = stop_re
                    && re.is_match(&url)
                {
                    break;
                }

                let resp = client
                    .fetch_text(
                        Method::GET,
                        &url,
                        None,
                        &[],
                        None,
                        self.rule.explicit_encoding(),
                        &self.rule.chapter.rate_limit_markers,
                        None,
                    )
                    .await?;
                let doc = Html::parse_document(&resp.body);

                if page_idx == 0 && !self.rule.chapter.title.trim().is_empty() {
                    let t = extract_from_doc(&doc, &self.rule.chapter.title, Some(&resp.final_url))
                        .unwrap_or_default();
                    if !t.is_empty() {
                        combined_title = t;
                    }
                }

                let content_expr = if parse_expr(&self.rule.chapter.content).transforms.is_empty()
                    && !self.rule.chapter.content.contains("@html")
                    && !self.rule.chapter.content.contains("@text")
                {
                    format!("{}@html", self.rule.chapter.content.trim())
                } else {
                    self.rule.chapter.content.clone()
                };
                let page_html = extract_from_doc(&doc, &content_expr, Some(&resp.final_url))?;
                if !page_html.trim().is_empty() {
                    combined_html.push_str(&page_html);
                    combined_html.push('\n');
                }

                // Follow next page inside chapter with cycle guard.
                let mut candidate_next = String::new();
                if !self.rule.chapter.next_page_in_js.trim().is_empty() {
                    candidate_next = extract_from_doc(
                        &doc,
                        &self.rule.chapter.next_page_in_js,
                        Some(&resp.final_url),
                    )
                    .unwrap_or_default();
                }
                if candidate_next.is_empty() && !self.rule.chapter.next_page.trim().is_empty() {
                    let expr = ensure_href_hint(&self.rule.chapter.next_page);
                    let maybe_href =
                        extract_from_doc(&doc, &expr, Some(&resp.final_url)).unwrap_or_default();
                    let label = extract_from_doc(
                        &doc,
                        &parse_expr(&self.rule.chapter.next_page).selector,
                        Some(&resp.final_url),
                    )
                    .unwrap_or_default();
                    if !maybe_href.is_empty() && !is_likely_next_chapter_link(&label, &maybe_href) {
                        candidate_next = maybe_href;
                    }
                }

                if !candidate_next.is_empty() {
                    if let Some(re) = stop_re
                        && re.is_match(&candidate_next)
                    {
                        break;
                    }
                    let abs = resolve_abs_url(Some(&resp.final_url), &candidate_next);
                    if !visited.contains(&abs) {
                        next_url = Some(abs);
                    }
                }
            }

            payloads.push(ChapterPayload {
                id: ch.id.clone(),
                title: combined_title,
                content_xhtml: combined_html,
            });
        }

        Ok(payloads)
    }
}

/// Runs multi-source aggregated search concurrently across all enabled searchable sources.
pub async fn aggregated_search(
    sources: &[Arc<dyn NovelSource>],
    query: &str,
    opts: &SearchOptions,
    ctx: &RequestCtx,
    filter_noise: bool,
) -> (Vec<SearchHit>, Vec<(String, String)>) {
    let mut futs = FuturesUnordered::new();
    for src in sources {
        if !src.enabled() || !src.configured() || !src.capabilities().search {
            continue;
        }
        let s = Arc::clone(src);
        let q = query.to_string();
        let o = opts.clone();
        let c = ctx.clone();
        let timeout_ms = ctx.timeout_ms.max(10_000);
        futs.push(async move {
            let sid = s.id().to_string();
            let res =
                tokio::time::timeout(Duration::from_millis(timeout_ms), s.search(&q, &o, &c)).await;
            match res {
                Ok(Ok(hits)) => Ok(hits),
                Ok(Err(err)) => Err((sid, err.to_string())),
                Err(_) => Err((sid, "search timed out".to_string())),
            }
        });
    }

    let mut all_hits = Vec::new();
    let mut errors = Vec::new();
    while let Some(item) = futs.next().await {
        match item {
            Ok(mut hits) => all_hits.append(&mut hits),
            Err(e) => errors.push(e),
        }
    }

    (rank_and_filter_hits(all_hits, query, filter_noise), errors)
}

fn ensure_href_hint(expr: &str) -> String {
    let t = expr.trim();
    if t.contains("@href") || t.contains("@attr(") || t.contains("@js:") {
        t.to_string()
    } else {
        format!("{t}@href")
    }
}

fn ensure_src_hint(expr: &str) -> String {
    let t = expr.trim();
    if t.contains("@src") || t.contains("@attr(") || t.contains("@js:") {
        t.to_string()
    } else {
        format!("{t}@src")
    }
}

fn non_empty(s: String) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn strip_inline_html(s: &str) -> String {
    if !s.contains('<') {
        return s.trim().to_string();
    }
    static RE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"<[^>]+>").unwrap());
    RE.replace_all(s, "").trim().to_string()
}

/// Filters out duplicate "latest chapters" preview blocks commonly placed at the top of Chinese web-novel TOCs.
fn dedup_leading_preview_toc(chapters: &mut Vec<ChapterRef>) {
    if chapters.len() <= 20 {
        return;
    }
    let later_titles: HashSet<String> = chapters[20..]
        .iter()
        .map(|c| c.title.trim().to_string())
        .collect();
    let preview_window = chapters[..20.min(chapters.len())].to_vec();
    let mut drop_indices = HashSet::new();
    for (idx, ch) in preview_window.iter().enumerate() {
        if later_titles.contains(ch.title.trim()) {
            drop_indices.insert(idx);
        }
    }
    if drop_indices.len() >= 2 {
        let mut kept = Vec::with_capacity(chapters.len() - drop_indices.len());
        for (idx, ch) in chapters.drain(..).enumerate() {
            if !drop_indices.contains(&idx) {
                kept.push(ch);
            }
        }
        *chapters = kept;
    }
}

/// Heuristic preventing chapter pagination selectors from accidentally jumping to the next chapter.
fn is_likely_next_chapter_link(link_text: &str, href: &str) -> bool {
    static RE_SUBPAGE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"[-_]\d+\.html?($|\?)").unwrap());
    if RE_SUBPAGE.is_match(href) {
        return false;
    }
    let t = link_text.trim();
    t.contains("下一章") || t.contains("下一篇") || t.contains("没有了") || t.contains("书末页")
}
