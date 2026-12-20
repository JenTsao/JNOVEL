use std::sync::Arc;

use jnovel_core::{NovelSource, RequestCtx, SearchHit, SearchOptions};
use serde::{Deserialize, Serialize};

use crate::rule_engine::aggregated_search;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchBookQuery {
    pub title: String,
    pub author: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchMatchItem {
    pub query: BatchBookQuery,
    pub best_hit: SearchHit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchSearchReport {
    pub matched: Vec<BatchMatchItem>,
    pub missed: Vec<BatchBookQuery>,
}

/// Parses newline-separated `bookName [author]` entries (ignoring blank lines, comments `#...`).
pub fn parse_batch_queries(raw_lines: &[String]) -> Vec<BatchBookQuery> {
    let mut out = Vec::new();
    for line in raw_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(title) = parts.next() else {
            continue;
        };
        let author = parts.collect::<Vec<_>>().join(" ");
        out.push(BatchBookQuery {
            title: title.to_string(),
            author: if author.is_empty() {
                None
            } else {
                Some(author)
            },
        });
    }
    out
}

/// Runs aggregated search sequentially for each booklist line, selecting the best hit
/// meeting `min_score` and recording misses explicitly (no silent drops).
pub async fn batch_search_books(
    sources: &[Arc<dyn NovelSource>],
    raw_lines: &[String],
    min_score: f32,
    ctx: &RequestCtx,
) -> BatchSearchReport {
    let queries = parse_batch_queries(raw_lines);
    let mut matched = Vec::new();
    let mut missed = Vec::new();
    let opts = SearchOptions { limit: 10, page: 1 };

    for q in queries {
        let query_text = if let Some(ref author) = q.author {
            format!("{} {author}", q.title)
        } else {
            q.title.clone()
        };
        let (hits, _) = aggregated_search(sources, &query_text, &opts, ctx, true).await;
        let best = hits.into_iter().find(|h| {
            h.score >= min_score
                && q.author
                    .as_deref()
                    .is_none_or(|a| h.author.is_empty() || h.author.contains(a))
        });
        match best {
            Some(hit) => matched.push(BatchMatchItem {
                query: q,
                best_hit: hit,
            }),
            None => missed.push(q),
        }
    }

    BatchSearchReport { matched, missed }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_batch_lines_and_skips_comments() {
        let lines = vec![
            "# booklist".to_string(),
            "".to_string(),
            "诡秘之主 爱潜水的乌贼".to_string(),
            "凡人修仙传".to_string(),
        ];
        let parsed = parse_batch_queries(&lines);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].title, "诡秘之主");
        assert_eq!(parsed[0].author.as_deref(), Some("爱潜水的乌贼"));
        assert_eq!(parsed[1].author, None);
    }
}
