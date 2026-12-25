pub mod batch;
pub mod cover_picker;
pub mod extractor;
pub mod js_sandbox;
pub mod qimao_skeleton;
pub mod rule_engine;
pub mod rule_schema;
pub mod similarity;
pub mod subscription;
pub mod tomato;
pub mod wikisource;

use std::sync::Arc;

use jnovel_core::{JnovelConfig, NovelSource};

pub use batch::{
    BatchBookQuery, BatchMatchItem, BatchSearchReport, batch_search_books, parse_batch_queries,
};
pub use cover_picker::{CoverCandidateResult, select_best_cover, sniff_image_dimensions};
pub use js_sandbox::run_js_transform;
pub use qimao_skeleton::QimaoSkeletonSource;
pub use rule_engine::{RuleSource, aggregated_search};
pub use rule_schema::{
    BookRule, ChapterRule, CookieSpec, CrawlRule, RuleDefinition, SearchRule, TocRule,
    load_rules_from_paths, parse_rules_json, validate_rule,
};
pub use similarity::{rank_and_filter_hits, score_search_hit, string_similarity};
pub use subscription::{RuleImportOutcome, import_rules_from_json, import_rules_from_url};
pub use tomato::TomatoSource;
pub use wikisource::WikisourceSource;

pub fn build_sources_from_config(cfg: &JnovelConfig) -> (Vec<Arc<dyn NovelSource>>, Vec<String>) {
    let proxy = if cfg.network.proxy_url.trim().is_empty() {
        None
    } else {
        Some(cfg.network.proxy_url.clone())
    };
    let mut sources: Vec<Arc<dyn NovelSource>> = Vec::new();
    sources.push(Arc::new(TomatoSource::with_enabled(
        cfg.sources.tomato.enabled,
        "https://fanqienovel.com".to_string(),
        cfg.sources.tomato.api_endpoints.clone(),
        cfg.sources.tomato.directory_interval_ms,
        proxy.clone(),
        cfg.network.allow_private_network,
    )));
    let wikisource_enabled = !cfg
        .sources
        .disabled_rule_ids
        .iter()
        .any(|id| id == "wikisource");
    sources.push(Arc::new(WikisourceSource::new(
        wikisource_enabled,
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
    fn default_registry_has_searchable_tomato_and_wikisource_without_hardcoded_keys() {
        let sources = default_sources();
        assert!(sources.len() >= 3);

        let tomato = sources.iter().find(|s| s.id() == "tomato").unwrap();
        assert!(tomato.enabled());
        assert!(tomato.configured());
        assert!(tomato.capabilities().search);

        let wikisource = sources.iter().find(|s| s.id() == "wikisource").unwrap();
        assert!(wikisource.enabled());
        assert!(wikisource.configured());
        assert!(wikisource.capabilities().search);

        let qimao = sources.iter().find(|s| s.id() == "qimao-skeleton").unwrap();
        assert!(!qimao.configured());
        assert!(!qimao.enabled());
        assert!(qimao.capabilities().bulk_archive);
    }

    #[test]
    fn config_toggles_tomato_and_wikisource_enabled_state() {
        let mut cfg = JnovelConfig::default();
        cfg.sources.tomato.enabled = false;
        cfg.sources.disabled_rule_ids.push("wikisource".to_string());
        let (sources, _) = build_sources_from_config(&cfg);
        assert!(
            !sources
                .iter()
                .find(|s| s.id() == "tomato")
                .unwrap()
                .enabled()
        );
        assert!(
            !sources
                .iter()
                .find(|s| s.id() == "wikisource")
                .unwrap()
                .enabled()
        );
    }
}
