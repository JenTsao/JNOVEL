use jnovel_core::SearchHit;

/// Normalized bigram Dice similarity combined with substring boost (`0.0..=1.0`).
pub fn string_similarity(a: &str, b: &str) -> f32 {
    let a_norm: Vec<char> = a
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let b_norm: Vec<char> = b
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();

    if a_norm.is_empty() || b_norm.is_empty() {
        return 0.0;
    }
    if a_norm == b_norm {
        return 1.0;
    }

    let a_str: String = a_norm.iter().collect();
    let b_str: String = b_norm.iter().collect();
    let substring_bonus = if b_str.contains(&a_str) || a_str.contains(&b_str) {
        let shorter = a_norm.len().min(b_norm.len()) as f32;
        let longer = a_norm.len().max(b_norm.len()) as f32;
        0.55 + 0.40 * (shorter / longer)
    } else {
        0.0
    };

    if a_norm.len() < 2 || b_norm.len() < 2 {
        return substring_bonus;
    }

    let mut counts = std::collections::HashMap::new();
    for pair in a_norm.windows(2) {
        *counts.entry((pair[0], pair[1])).or_insert(0usize) += 1;
    }
    let mut matches = 0usize;
    for pair in b_norm.windows(2) {
        if let Some(c) = counts.get_mut(&(pair[0], pair[1]))
            && *c > 0
        {
            *c -= 1;
            matches += 1;
        }
    }
    let dice = (2.0 * matches as f32) / ((a_norm.len() - 1 + b_norm.len() - 1) as f32);
    dice.max(substring_bonus).clamp(0.0, 1.0)
}

/// Computes relevance score inferring whether query targets book title or author.
pub fn score_search_hit(query: &str, title: &str, author: &str) -> f32 {
    let q_len = query.chars().filter(|c| !c.is_whitespace()).count();
    let title_sim = string_similarity(query, title);
    let author_sim = string_similarity(query, author);

    // Short queries (2-4 chars) are frequently author names; boost exact author match.
    let (w_title, w_author) = if (2..=4).contains(&q_len) && author_sim > title_sim {
        (0.25, 0.75)
    } else {
        (0.80, 0.20)
    };
    (title_sim * w_title + author_sim * w_author)
        .max(title_sim)
        .max(author_sim * 0.92)
        .clamp(0.0, 1.0)
}

pub fn rank_and_filter_hits(
    mut hits: Vec<SearchHit>,
    query: &str,
    filter_noise: bool,
) -> Vec<SearchHit> {
    for hit in &mut hits {
        let computed = score_search_hit(query, &hit.title, &hit.author);
        hit.score = hit.score.max(computed).clamp(0.0, 1.0);
    }
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.title.cmp(&b.title))
    });

    if filter_noise {
        let filtered: Vec<SearchHit> = hits.iter().filter(|h| h.score > 0.20).cloned().collect();
        if !filtered.is_empty() {
            return filtered;
        }
        let non_zero: Vec<SearchHit> = hits.into_iter().filter(|h| h.score > 0.0).collect();
        return non_zero;
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(title: &str, author: &str) -> SearchHit {
        SearchHit {
            source_id: "s".into(),
            book_id: title.into(),
            title: title.into(),
            author: author.into(),
            category: None,
            latest_chapter: None,
            status: None,
            word_count: None,
            cover_url: None,
            url: None,
            score: 0.0,
        }
    }

    #[test]
    fn ranks_exact_title_and_author_above_noise() {
        let hits = vec![
            mk("完全无关的书", "路人甲"),
            mk("诡秘之主外传", "其他"),
            mk("诡秘之主", "爱潜水的乌贼"),
        ];
        let ranked = rank_and_filter_hits(hits, "诡秘之主", true);
        assert_eq!(ranked[0].title, "诡秘之主");
        assert!(!ranked.iter().any(|h| h.title == "完全无关的书"));
    }
}
