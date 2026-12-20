pub mod batch;
pub mod extractor;
pub mod js_sandbox;
pub mod qimao_skeleton;
pub mod rule_engine;
pub mod rule_schema;
pub mod similarity;
pub mod tomato;

use std::sync::Arc;

use jnovel_core::{JnovelConfig, NovelSource};

pub use batch::{
    BatchBookQuery, BatchMatchItem, BatchSearchReport, batch_search_books, parse_batch_queries,
};

pub use js_sandbox::run_js_transform;
pub use qimao_skeleton::QimaoSkeletonSource;
pub use rule_engine::{RuleSource, aggregated_search};
pub use rule_schema::{
    BookRule, ChapterRule, CookieSpec, CrawlRule, RuleDefinition, SearchRule, TocRule,
    load_rules_from_paths, parse_rules_json, validate_rule,
};
pub use similarity::{rank_and_filter_hits, score_search_hit, string_similarity};
pub use tomato::TomatoSource;

pub fn build_sources_from_config(cfg: &JnovelConfig) -> (Vec<Arc<dyn NovelSource>>, Vec<String>) {
    let proxy = if cfg.network.proxy_url.trim().is_empty() {
        None
    } else {
        Some(cfg.network.proxy_url.clone())
    };
    let mut sources: Vec<Arc<dyn NovelSource>> = Vec::new();
    sources.push(Arc::new(TomatoSource::with_options(
        "https://fanqienovel.com".to_string(),
        cfg.sources.tomato.api_endpoints.clone(),
        cfg.sources.tomato.directory_interval_ms,
        proxy.clone(),
        cfg.network.allow_private_network,
    )));
    sources.push(Arc::new(QimaoSkeletonSource::from_config(
        cfg.sources.qimao.clone(),
        proxy.clone(),
        cfg.network.allow_private_network,
    )));

    let (rules, warnings) =
        load_rules_from_paths(&cfg.sources.rule_paths, &cfg.sources.disabled_rule_ids);
    for rule in rules {
        sources.push(Arc::new(RuleSource::new(
            rule,
            proxy.clone(),
            cfg.network.allow_private_network,
        )));
    }
    (sources, warnings)
}

pub fn default_sources() -> Vec<Arc<dyn NovelSource>> {
    let (sources, _) = build_sources_from_config(&JnovelConfig::default());
    sources
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_registry_has_tomato_and_unconfigured_qimao_without_hardcoded_keys() {
        let sources = default_sources();
        assert!(sources.len() >= 2);
        let qimao = sources.iter().find(|s| s.id() == "qimao-skeleton").unwrap();
        assert!(!qimao.configured());
        assert!(!qimao.enabled());
        assert!(qimao.capabilities().bulk_archive);
    }
}
