use std::io::{Cursor, Write};
use std::sync::Arc;

use aes::Aes128;
use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use jnovel_core::{
    BookCacheStore, BookRef, DownloadMode, NovelSource, PipelineConfig, QimaoSourceConfig,
    RequestCtx, SearchOptions, run_per_chapter_pipeline,
};
use jnovel_sources::{
    QimaoSkeletonSource, RuleDefinition, RuleSource, TomatoSource, WikisourceSource,
    aggregated_search, parse_rules_json,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zip::write::SimpleFileOptions;

type Aes128CbcEnc = cbc::Encryptor<Aes128>;

fn encrypt_b64(key: &[u8; 16], iv: &[u8; 16], plain: &str) -> Vec<u8> {
    let ct = Aes128CbcEnc::new_from_slices(key, iv)
        .unwrap()
        .encrypt_padded_vec_mut::<Pkcs7>(plain.as_bytes());
    let mut out = Vec::with_capacity(16 + ct.len());
    out.extend_from_slice(iv);
    out.extend_from_slice(&ct);
    BASE64.encode(out).into_bytes()
}

async fn spawn_mock_server(
    handler: impl Fn(String) -> (String, String, Vec<u8>) + Send + Sync + 'static,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);

    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let h = Arc::clone(&handler);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("GET / HTTP/1.1");
                let path = first_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_string();
                let (status, content_type, body) = h(path);
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = sock.write_all(header.as_bytes()).await;
                let _ = sock.write_all(&body).await;
            });
        }
    });

    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn rule_engine_handles_search_og_fallback_boa_js_base64_and_cycle_guard() {
    let (base, server) = spawn_mock_server(|path| match path.as_str() {
        p if p.starts_with("/search") => (
            "200 OK".into(),
            "text/html; charset=utf-8".into(),
            r#"<html><body><ul class="res">
                <li><a class="t" href="/book/1">星辰测试</a><span class="a">作者甲</span></li>
                <li><a class="t" href="/book/2">无关书籍</a><span class="a">作者乙</span></li>
            </ul></body></html>"#
                .as_bytes()
                .to_vec(),
        ),
        "/book/1" => (
            "200 OK".into(),
            "text/html; charset=utf-8".into(),
            r#"<html><head>
                <meta property="og:novel:book_name" content="星辰测试">
                <meta property="og:novel:author" content="作者甲">
                <meta name="description" content="一段测试简介">
            </head><body>
                <ul class="toc">
                    <li><a href="/ch/1">第一章 初遇</a></li>
                    <li><a href="/ch/2">第二章 离别</a></li>
                </ul>
            </body></html>"#
                .as_bytes()
                .to_vec(),
        ),
        "/ch/1" => (
            "200 OK".into(),
            "text/html; charset=utf-8".into(),
            r#"<html><body>
                <h1>第一章 初遇（第1页）</h1>
                <div class="body">5L2g5aW9</div>
                <a class="next" href="/ch/1_2">下一页</a>
            </body></html>"#
                .as_bytes()
                .to_vec(),
        ),
        "/ch/1_2" => (
            "200 OK".into(),
            "text/html; charset=utf-8".into(),
            r#"<html><body>
                <div class="body">5LiW55WM</div>
                <a class="next" href="/ch/1">循环回第1页</a>
            </body></html>"#
                .as_bytes()
                .to_vec(),
        ),
        "/ch/2" => (
            "200 OK".into(),
            "text/html; charset=utf-8".into(),
            r#"<html><body>
                <h1>第二章 离别（第1页）</h1>
                <div class="body">5YaN6KeB</div>
            </body></html>"#
                .as_bytes()
                .to_vec(),
        ),
        _ => (
            "404 Not Found".into(),
            "text/plain".into(),
            b"missing".to_vec(),
        ),
    })
    .await;

    let rule_json = format!(
        r#"{{
          "id": "mock-rule",
          "name": "Mock站",
          "url": "{base}/",
          "search": {{
            "url": "{base}/search?q=%s",
            "method": "get",
            "result": "ul.res > li",
            "book_name": "a.t",
            "author": "span.a"
          }},
          "toc": {{
            "item": "ul.toc > li > a"
          }},
          "chapter": {{
            "title": "h1@js:r=r.replace(/（第\\d+页）$/,'')",
            "content": "div.body@base64:decode()",
            "next_page": "a.next"
          }},
          "crawl": {{ "concurrency": 2, "min_interval_ms": 0, "max_interval_ms": 0 }}
        }}"#
    );
    let rule: RuleDefinition = parse_rules_json(&rule_json).unwrap().pop().unwrap();
    let src: Arc<dyn NovelSource> = Arc::new(RuleSource::new(rule, None, true));
    let ctx = RequestCtx {
        timeout_ms: 5_000,
        proxy_url: None,
        allow_private_network: true,
    };

    let (hits, errors) = aggregated_search(
        &[Arc::clone(&src)],
        "星辰测试",
        &SearchOptions::default(),
        &ctx,
        true,
    )
    .await;
    assert!(errors.is_empty());
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "星辰测试");

    let book_ref = BookRef {
        source_id: "mock-rule".into(),
        book_id: hits[0].book_id.clone(),
        url: hits[0].url.clone(),
    };
    let detail = src.fetch_book_detail(&book_ref, &ctx).await.unwrap();
    assert_eq!(detail.title, "星辰测试");
    assert_eq!(detail.author, "作者甲");
    assert_eq!(detail.intro, "一段测试简介");

    let toc = src.fetch_toc(&book_ref, &ctx).await.unwrap();
    assert_eq!(toc.len(), 2);

    let dir = tempfile::tempdir().unwrap();
    let cache = BookCacheStore::open(dir.path(), "mock-rule", &book_ref.book_id).unwrap();
    let report = run_per_chapter_pipeline(
        src,
        &book_ref,
        &toc,
        &cache,
        &ctx,
        &PipelineConfig {
            concurrency: 2,
            batch_size: 1,
            min_interval_ms: 0,
            max_interval_ms: 0,
            deferred_retries: 0,
            deferred_retry_delay_ms: 0,
            mode: DownloadMode::Resume,
        },
        &tokio_util::sync::CancellationToken::new(),
        &jnovel_core::PauseController::new(),
        |_, _, _| {},
    )
    .await
    .unwrap();
    assert_eq!(report.fetched_ok, 2);
    assert_eq!(report.failed, 0);

    let snap = cache.load_snapshot().unwrap();
    let ch1 = snap.chapters.get(&toc[0].id).unwrap();
    assert_eq!(ch1.title, "第一章 初遇");
    let body1 = ch1.content_xhtml.as_deref().unwrap();
    assert!(body1.contains("你好"));
    assert!(body1.contains("世界"));

    server.abort();
}

#[tokio::test]
async fn tomato_adapter_parses_metadata_toc_and_rotates_dead_endpoint() {
    let (base, server) = spawn_mock_server(|path| match path.as_str() {
        "/page/777" => (
            "200 OK".into(),
            "text/html; charset=utf-8".into(),
            r#"<html><body>
                <script id="__NEXT_DATA__" type="application/json">
                  {"props":{"bookName":"番茄测试书","authorName":"番茄作者","abstract":"简介文本"}}
                </script>
            </body></html>"#
                .as_bytes()
                .to_vec(),
        ),
        p if p.starts_with("/api/reader/directory/detail") => (
            "200 OK".into(),
            "application/json".into(),
            r#"{"data":{"chapterListWithVolume":[[{"itemId":"c1","title":"第1章"},{"itemId":"c2","title":"第2章"}]]}}"#
                .as_bytes()
                .to_vec(),
        ),
        p if p.starts_with("/dead/") => ("200 OK".into(), "application/json".into(), b"{}".to_vec()),
        p if p.starts_with("/good/") => (
            "200 OK".into(),
            "application/json".into(),
            r#"{"data":{"c1":{"title":"第1章","content":"<p>正文一</p>"},"c2":{"title":"第2章","content":"<p>正文二</p>"}}}"#
                .as_bytes()
                .to_vec(),
        ),
        _ => ("404 Not Found".into(), "text/plain".into(), b"404".to_vec()),
    })
    .await;

    let tomato = TomatoSource::with_options(
        base.clone(),
        vec![format!("{base}/dead"), format!("{base}/good")],
        0,
        None,
        true,
    );
    let ctx = RequestCtx {
        timeout_ms: 5_000,
        proxy_url: None,
        allow_private_network: true,
    };
    let book = BookRef {
        source_id: "tomato".into(),
        book_id: "777".into(),
        url: None,
    };
    let detail = tomato.fetch_book_detail(&book, &ctx).await.unwrap();
    assert_eq!(detail.title, "番茄测试书");
    assert_eq!(detail.author, "番茄作者");

    let toc = tomato.fetch_toc(&book, &ctx).await.unwrap();
    assert_eq!(toc.len(), 2);

    let payloads = tomato
        .fetch_chapters_batch(
            &jnovel_core::BatchChapterReq {
                book,
                chapters: toc,
            },
            &ctx,
        )
        .await
        .unwrap();
    assert_eq!(payloads.len(), 2);

    server.abort();
}

#[tokio::test]
async fn qimao_skeleton_downloads_and_decrypts_aes_cache_zip() {
    let key = [0x42u8; 16];
    let iv = [0x24u8; 16];
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        zw.start_file("101.txt", SimpleFileOptions::default())
            .unwrap();
        zw.write_all(&encrypt_b64(&key, &iv, "缓存包第一章内容"))
            .unwrap();
        zw.finish().unwrap();
    }
    let zip_bytes = zip_buf.into_inner();

    let (base_holder, server) = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let base_for_srv = base.clone();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let zb = zip_bytes.clone();
                let b = base_for_srv.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .unwrap_or("")
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/");
                    let (ct, body) = if path.starts_with("/api/v1/book/download") {
                        (
                            "application/json",
                            format!(r#"{{"data":{{"url":"{b}/bundle.zip"}}}}"#).into_bytes(),
                        )
                    } else if path == "/bundle.zip" {
                        ("application/zip", zb)
                    } else {
                        ("text/plain", b"not found".to_vec())
                    };
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(header.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                });
            }
        });
        (base, handle)
    };

    let src = QimaoSkeletonSource::from_config(
        QimaoSourceConfig {
            enabled: true,
            api_base_url: base_holder.clone(),
            chapter_api_base_url: base_holder,
            decrypt_key_hex: hex::encode(key),
            base64_encoded_payload: true,
        },
        None,
        true,
    );
    let work = tempfile::tempdir().unwrap();
    let mut stages = Vec::new();
    let map = src
        .download_and_decrypt_archive(
            &BookRef {
                source_id: "qimao-skeleton".into(),
                book_id: "888".into(),
                url: None,
            },
            work.path(),
            &RequestCtx {
                timeout_ms: 5_000,
                proxy_url: None,
                allow_private_network: true,
            },
            |stage, _, _, pct| stages.push((stage.to_string(), pct)),
        )
        .await
        .unwrap();

    assert_eq!(map.get("101").map(String::as_str), Some("缓存包第一章内容"));
    assert!(stages.iter().any(|(s, _)| s == "download"));
    assert!(stages.iter().any(|(s, _)| s == "extract"));
    assert!(stages.iter().any(|(s, _)| s == "decrypt"));

    server.abort();
}

#[tokio::test]
async fn tomato_search_hydrates_pua_obfuscated_metadata() {
    let (base, server) = spawn_mock_server(|path| match path.as_str() {
        p if p.starts_with("/api/author/search/search_book/v0") => (
            "200 OK".into(),
            "application/json".into(),
            "{\"data\":{\"search_book_data_list\":[{\"book_id\":\"555\",\"book_name\":\"\u{E001}\u{E002}终焉\",\"author\":\"杀虫队\u{E003}\",\"category\":\"悬疑\",\"last_chapter_title\":\"第100章\",\"creation_status\":0,\"word_count\":\"1000000\"}]}}"
                .as_bytes()
                .to_vec(),
        ),
        "/page/555" => (
            "200 OK".into(),
            "text/html; charset=utf-8".into(),
            r#"<html><body>
                <script type="application/ld+json">{"@type":"NewsArticle","headline":"十日终焉完整版在线免费阅读_十日终焉小说_番茄小说官网","author":[{"@type":"Person","name":"杀虫队队员"}]}</script>
                <script>(function(){window.__INITIAL_STATE__={"page":{"bookName":"十日终焉","authorName":"杀虫队队员"}};\n})()</script>
            </body></html>"#
                .as_bytes()
                .to_vec(),
        ),
        _ => ("404 Not Found".into(), "text/plain".into(), b"404".to_vec()),
    })
    .await;

    let tomato: Arc<dyn NovelSource> = Arc::new(TomatoSource::with_enabled(
        true,
        base,
        vec![],
        0,
        None,
        true,
    ));
    let ctx = RequestCtx {
        timeout_ms: 5_000,
        proxy_url: None,
        allow_private_network: true,
    };

    let (hits, errors) =
        aggregated_search(&[tomato], "十日终焉", &SearchOptions::default(), &ctx, true).await;
    assert!(errors.is_empty());
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "十日终焉");
    assert_eq!(hits[0].author, "杀虫队队员");
    assert_eq!(hits[0].status.as_deref(), Some("已完结"));

    server.abort();
}

#[tokio::test]
async fn wikisource_searches_lists_toc_and_fetches_chapter_xhtml() {
    let (base, server) = spawn_mock_server(|path| {
        if path.contains("list=search") {
            (
                "200 OK".into(),
                "application/json".into(),
                r#"{"query":{"search":[
                    {"title":"西遊記","snippet":"<span>明代神魔小说</span>","wordcount":100},
                    {"title":"西遊記/第001回","snippet":"subpage","wordcount":50},
                    {"title":"西遊記 (消歧義)","snippet":"disambig","wordcount":10}
                ]}}"#
                    .as_bytes()
                    .to_vec(),
            )
        } else if path.contains("list=prefixsearch") {
            (
                "200 OK".into(),
                "application/json".into(),
                r#"{"query":{"prefixsearch":[
                    {"title":"西遊記/第002回"},
                    {"title":"西遊記/第001回"}
                ]}}"#
                    .as_bytes()
                    .to_vec(),
            )
        } else if path.contains("exintro=1") {
            (
                "200 OK".into(),
                "application/json".into(),
                r#"{"query":{"pages":{"305":{"title":"西遊記","extract":"古典神魔小说。"}}}}"#
                    .as_bytes()
                    .to_vec(),
            )
        } else if path.contains("prop=extracts") {
            (
                "200 OK".into(),
                "application/json".into(),
                r#"{"query":{"pages":{"306":{"title":"西遊記/第001回","extract":"第一段内容。\n第二段<测试>&内容。"}}}}"#
                    .as_bytes()
                    .to_vec(),
            )
        } else {
            ("404 Not Found".into(), "text/plain".into(), b"404".to_vec())
        }
    })
    .await;

    let ws: Arc<dyn NovelSource> =
        Arc::new(WikisourceSource::with_base_url(true, base, None, true));
    let ctx = RequestCtx {
        timeout_ms: 5_000,
        proxy_url: None,
        allow_private_network: true,
    };

    let (hits, errors) = aggregated_search(
        &[Arc::clone(&ws)],
        "西游记",
        &SearchOptions::default(),
        &ctx,
        true,
    )
    .await;
    assert!(errors.is_empty());
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "西遊記");

    let book = BookRef {
        source_id: "wikisource".into(),
        book_id: hits[0].book_id.clone(),
        url: hits[0].url.clone(),
    };
    let detail = ws.fetch_book_detail(&book, &ctx).await.unwrap();
    assert_eq!(detail.intro, "古典神魔小说。");

    let toc = ws.fetch_toc(&book, &ctx).await.unwrap();
    assert_eq!(toc.len(), 2);
    assert_eq!(toc[0].title, "第001回");

    let payloads = ws
        .fetch_chapters_batch(
            &jnovel_core::BatchChapterReq {
                book,
                chapters: vec![toc[0].clone()],
            },
            &ctx,
        )
        .await
        .unwrap();
    assert_eq!(payloads.len(), 1);
    assert!(payloads[0].content_xhtml.contains("<p>第一段内容。</p>"));
    assert!(
        payloads[0]
            .content_xhtml
            .contains("&lt;测试&gt;&amp;内容。")
    );

    server.abort();
}
