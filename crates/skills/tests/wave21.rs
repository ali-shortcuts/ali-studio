//! Wave 21: search synonyms (database found 0 of 12,233 skills in
//! the live audit) and the totals/search-page API (page-local
//! counts were presented as registry totals).

use unified_skills::seed::default_registry;
use unified_skills::{search_synonyms, SearchFilter, SEARCH_PAGE_MAX_LIMIT};

#[test]
fn wave21_database_search_finds_table_skills() {
    let registry = default_registry();
    for query in ["database", "databases", "spreadsheet", "excel", "sql"] {
        let hits = registry.search(query, &SearchFilter::default());
        assert!(!hits.is_empty(), "{query} must not return 0 matches");
        assert!(
            hits.iter().take(10).any(|d| d.id.contains("table")),
            "{query} top hits should include data.table-* skills: {:?}",
            hits.iter().take(5).map(|d| &d.id).collect::<Vec<_>>()
        );
    }
    assert!(search_synonyms("databases").contains(&"table"));
    assert!(search_synonyms("unrelatedword").is_empty());
}

#[test]
fn wave21_synonyms_cover_common_user_words() {
    let registry = default_registry();
    for (query, needle) in [("movie", "video"), ("picture", "image"), ("film", "video")] {
        let hits = registry.search(query, &SearchFilter::default());
        assert!(
            hits.iter().any(|d| d.id.contains(needle)),
            "{query} should find {needle} skills, got {} hits",
            hits.len()
        );
    }
    // Direct hits still rank above synonym-only hits: an exact id
    // search is unchanged by expansion.
    let exact = registry.search("data.markdown-table", &SearchFilter::default());
    assert_eq!(exact.first().map(|d| d.id.as_str()), Some("data.markdown-table"));
    // AND semantics survive expansion: both tokens must match.
    let both = registry.search("database markdown", &SearchFilter::default());
    assert!(both.iter().all(|d| {
        let text = format!("{} {} {}", d.id, d.name, d.description).to_lowercase();
        text.contains("markdown")
    }));
    assert!(!both.is_empty());
}

#[test]
fn wave21_totals_and_search_page_are_honest() {
    let registry = default_registry();
    let totals = registry.totals();
    assert_eq!(totals.total, registry.len());
    assert_eq!(totals.native + totals.engine_driven, totals.total);
    assert_eq!(totals.executable + totals.descriptor_only, totals.total);
    assert_eq!(totals.tested + totals.untested, totals.total);
    // Cross-check against the full count report.
    let report = registry.count_report();
    assert_eq!(totals.total, report.total);
    assert_eq!(totals.native, report.native);
    assert_eq!(totals.tested, report.tested);

    // A page reports matches/returned/registry totals separately.
    let page = registry.search_page("database", &SearchFilter::default(), 0, 5);
    assert_eq!(page.returned, 5);
    assert_eq!(page.hits.len(), 5);
    assert!(page.total_matches > 5, "total_matches={}", page.total_matches);
    assert!(page.has_more);
    assert!(!page.limit_clamped);
    assert_eq!(page.registry_totals, totals);

    // Oversized limits clamp loudly, never silently.
    let clamped = registry.search_page("", &SearchFilter::default(), 0, 100_000);
    assert_eq!(clamped.limit, SEARCH_PAGE_MAX_LIMIT);
    assert!(clamped.limit_clamped);
    assert_eq!(clamped.returned, SEARCH_PAGE_MAX_LIMIT);
    assert_eq!(clamped.total_matches, totals.total);

    // Offset past the end: empty page, totals still truthful.
    let past = registry.search_page("database", &SearchFilter::default(), usize::MAX / 2, 10);
    assert_eq!(past.returned, 0);
    assert!(!past.has_more);
    assert_eq!(past.registry_totals.total, totals.total);

    let json = page.to_json();
    assert_eq!(json["returned"], 5);
    assert_eq!(json["registry_totals"]["total"], totals.total);
    assert_eq!(json["hits"].as_array().unwrap().len(), 5);
}
