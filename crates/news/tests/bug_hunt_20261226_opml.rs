//! Regression tests from the 2026-12-26 bug-hunt cycle (opml slice).

use unified_news::opml::{detect_province, parse_opml, FeedPack, FeedSource, PersistentNewsStore};
use unified_news::NewsItem;

fn item(title: &str, link: &str, fetched_ms: u128) -> NewsItem {
    NewsItem {
        title: title.to_string(),
        link: link.to_string(),
        summary: String::new(),
        source: "test".to_string(),
        category: "general".to_string(),
        fetched_ms,
        guid: None,
        published_ms: None,
        author: None,
        image_url: None,
        full_text: None,
        extraction_method: None,
    }
}

#[test]
fn depth_cap_overflow_does_not_pop_real_folders() {
    // 40 nested folders (cap is 32): the 8 overflow containers are not
    // pushed, so their closing tags must not pop real ancestors. A
    // feed after the overflow block closes still sits in folder 32,
    // and a feed after everything closes is top-level.
    let mut xml = String::from("<opml><body>");
    for i in 0..40 {
        xml.push_str(&format!("<outline text=\"F{i}\">"));
    }
    for _ in 0..8 {
        xml.push_str("</outline>");
    }
    xml.push_str("<outline text=\"deep\" xmlUrl=\"https://a.af/feed\"/>");
    for _ in 0..32 {
        xml.push_str("</outline>");
    }
    xml.push_str("<outline text=\"top\" xmlUrl=\"https://b.af/feed\"/>");
    xml.push_str("</body></opml>");
    let pack = parse_opml(&xml);
    assert_eq!(pack.feeds.len(), 2);
    assert_eq!(pack.feeds[0].folder.len(), 32, "{:?}", pack.feeds[0].folder);
    assert_eq!(pack.feeds[0].folder[31], "F31");
    assert!(pack.feeds[1].folder.is_empty(), "{:?}", pack.feeds[1].folder);
}

#[test]
fn cdata_and_processing_instructions_hold_no_ghost_outlines() {
    let xml = r#"<opml><head><title><![CDATA[Pack & Co]]></title></head><body>
      <![CDATA[<outline text="Ghost" xmlUrl="https://ghost.af/feed"/>]]>
      <?render <outline text="Ghost2" xmlUrl="https://ghost2.af/feed"/> ?>
      <outline text="Real" xmlUrl="https://real.af/feed"/>
    </body></opml>"#;
    let pack = parse_opml(xml);
    assert_eq!(pack.title, "Pack & Co");
    assert_eq!(pack.feeds.len(), 1, "{pack:?}");
    assert_eq!(pack.feeds[0].title, "Real");
}

#[test]
fn empty_optional_attributes_round_trip() {
    let pack = FeedPack {
        title: "T".into(),
        feeds: vec![FeedSource {
            title: "Solo".into(),
            xml_url: "https://solo.af/feed".into(),
            html_url: Some(String::new()),
            folder: Vec::new(),
            category_key: Some(String::new()),
            language: Some(String::new()),
            scope: None,
            priority: None,
            source_type: None,
        }],
    };
    assert_eq!(parse_opml(&pack.to_opml()), pack);
}

#[test]
fn numeric_entities_cannot_smuggle_forbidden_xml_chars() {
    let xml = "<opml><body><outline text=\"A&#0;B&#xFFFE;C&#00000000068;\" \
               xmlUrl=\"https://a.af/feed\"/></body></opml>";
    let pack = parse_opml(xml);
    assert_eq!(pack.feeds.len(), 1);
    let title = &pack.feeds[0].title;
    assert!(!title.contains('\0'), "{title:?}");
    assert!(!title.contains('\u{fffe}'), "{title:?}");
    assert!(title.ends_with('D'), "{title:?}");
}

#[test]
fn province_alias_needs_a_real_word_boundary() {
    assert_eq!(detect_province("kabul123 update", ""), None);
    assert_eq!(detect_province("kabul_news update", ""), None);
    assert_eq!(detect_province("kabul, update", ""), Some("Kabul"));
}

#[test]
fn store_rejects_unknown_format_version() {
    let path = std::env::temp_dir().join(format!(
        "unified-news-opml-test-{}-version.json",
        std::process::id()
    ));
    std::fs::write(&path, r#"{"version":999,"items":[]}"#).unwrap();
    assert!(PersistentNewsStore::load(&path).is_err());
    let _ = std::fs::remove_file(&path);
}

#[test]
fn store_dedup_is_canonical_and_empty_links_are_not_one_item() {
    let mut store = PersistentNewsStore::new();
    let added = store.ingest(vec![
        item("one", "https://www.e.af/story?utm_source=x", 100),
        item("dup", "https://e.af/story", 200),
        item("no link a", "", 300),
        item("no link b", "", 400),
    ]);
    assert_eq!(added, 3);
    let titles: Vec<&str> = store.items.iter().map(|s| s.item.title.as_str()).collect();
    assert_eq!(titles, vec!["one", "no link a", "no link b"]);
}

#[test]
fn retain_latest_keeps_newest_ingested_on_timestamp_ties() {
    let mut store = PersistentNewsStore::new();
    store.ingest(vec![
        item("first", "https://e.af/1", 100),
        item("second", "https://e.af/2", 100),
        item("third", "https://e.af/3", 100),
    ]);
    store.retain_latest(2);
    let titles: Vec<&str> = store.items.iter().map(|s| s.item.title.as_str()).collect();
    assert_eq!(titles, vec!["second", "third"]);
}
