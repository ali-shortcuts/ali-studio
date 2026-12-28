//! Regression tests from the 2026-12-26 bug-hunt cycle (agent-ext-web).
use agent_ext_web::citation::CitationLedger;
use agent_ext_web::dedupe::dedupe;
use agent_ext_web::html::{decode_entities, plain_text, tokenize};
use agent_ext_web::markdown::html_to_markdown;
use agent_ext_web::readability::extract;
use agent_ext_web::robots::{parse_robots, Robots, RobotsGroup};
use agent_ext_web::sitemap::parse_sitemap;
use agent_ext_web::urlnorm::{canonicalize, resolve, same_host};
use agent_ext_web::{build_report, plan_crawl};

#[test]
fn robots_bom_bare_rule_percent_and_delay() {
    // BOM before the first field, a rule without the leading slash, and
    // percent-encoded rule/path spellings of the same path must all
    // still disallow. An invalid later crawl-delay must not erase a
    // valid earlier one.
    let r = parse_robots(
        "\u{feff}User-agent: *\nDisallow: private/\nDisallow: /%61dmin/\n\
         Disallow: /caf%C3%A9/\nCrawl-delay: 5\nCrawl-delay: abc\n");
    assert!(!r.is_allowed("AnyBot", "/private/x"), "bare rule");
    assert!(!r.is_allowed("AnyBot", "/admin/x"), "encoded rule");
    assert!(!r.is_allowed("AnyBot", "/%61dmin/x"), "encoded path");
    assert!(!r.is_allowed("AnyBot", "/café/x"), "utf8 path vs encoded rule");
    assert_eq!(r.crawl_delay_secs("AnyBot"), Some(5.0));
}

#[test]
fn robots_deserialised_uppercase_agent_and_unknown_directive() {
    // A Robots value built/deserialised outside parse_robots may carry
    // mixed-case agent tokens; matching must not silently miss them.
    let r = Robots {
        groups: vec![RobotsGroup {
            agents: vec!["AliStudioBot".into()],
            allow: vec![],
            disallow: vec!["/tmp/".into()],
            crawl_delay_secs: Some(2.0),
        }],
        sitemaps: vec![],
    };
    assert!(!r.is_allowed("AliStudioBot/1.0", "/tmp/x"));
    assert_eq!(r.crawl_delay_secs("AliStudioBot"), Some(2.0));
    // An unknown directive ends the user-agent list: the next
    // user-agent starts a new group instead of joining the previous.
    let r = parse_robots(
        "User-agent: AlphaBot\nRequest-rate: 1/5\nUser-agent: BetaBot\nDisallow: /only-beta/\n");
    assert!(r.is_allowed("AlphaBot", "/only-beta/x"));
    assert!(!r.is_allowed("BetaBot", "/only-beta/x"));
}

#[test]
fn url_port_zero_ipv6_canonical_and_query_backslash() {
    assert!(canonicalize("https://ex.com:0/a").is_none());
    assert_eq!(canonicalize("https://[0:0:0:0:0:0:0:1]/a").unwrap(),
               "https://[::1]/a");
    assert!(same_host("https://[0:0:0:0:0:0:0:1]/a", "https://[::1]/b"));
    // A backslash inside the query is data, also for relative hrefs.
    assert_eq!(resolve("https://ex.com/docs/", r"search?q=a\b").unwrap(),
               r"https://ex.com/docs/search?q=a\b");
    // Trailing dot segments keep the directory slash browsers give.
    assert_eq!(canonicalize("https://ex.com/a/b/.").unwrap(), "https://ex.com/a/b/");
    assert_eq!(canonicalize("https://ex.com/a/b/..").unwrap(), "https://ex.com/a/");
}

#[test]
fn sitemap_bom_empty_or_invalid_first_loc_lastmod_duplicates() {
    let xml = "\u{feff}<?xml version=\"1.0\"?><urlset>\
        <url><loc></loc><loc>https://ex.com/real</loc>\
        <lastmod>not-a-date</lastmod></url>\
        <url><loc>not a url</loc><loc>https://ex.com/second</loc>\
        <lastmod>2026-12-01</lastmod></url>\
        <url><loc>https://ex.com/real</loc></url></urlset>";
    let sm = parse_sitemap(xml);
    let locs: Vec<&str> = sm.entries.iter().map(|e| e.loc.as_str()).collect();
    assert_eq!(locs, vec!["https://ex.com/real", "https://ex.com/second"], "{sm:?}");
    assert_eq!(sm.entries[0].lastmod, None);
    assert_eq!(sm.entries[1].lastmod.as_deref(), Some("2026-12-01"));
}

#[test]
fn html_literal_angle_brackets_apostrophe_and_raw_drop_boundary() {
    // `< y >` in prose is text, not a tag.
    let toks = tokenize("<p>if x < y and y > z then ok</p>");
    assert_eq!(plain_text(&toks), "if x < y and y > z then ok");
    // An apostrophe in an unquoted attribute value must not swallow
    // the rest of the document looking for a closing quote.
    let toks = tokenize("<a title=it's href=/x>link</a><p>after</p>");
    assert_eq!(plain_text(&toks), "link\nafter");
    // <scriptx> inside a script is not a nested <script>: the real
    // close tag must still end the dropped region.
    let toks = tokenize("<script>var s = '<scriptx>';</script><p>keep</p>");
    assert_eq!(plain_text(&toks), "keep");
    assert_eq!(decode_entities("&copy; &#0; &#0000000000065;"), "© \u{fffd} A");
}

#[test]
fn readability_base_href_empty_title_hidden_and_unclosed_sidebar() {
    let page = extract(
        "<html><head><title></title><base href=\"https://cdn.ex.com/docs/\">\
         <meta property=\"og:title\" content=\"Real Title\"></head><body><article>\
         <p>This paragraph is long enough to be the main content of the page, with \
         several sentences in it. It explains the topic in some detail for readers. \
         See <a href=\"guide.html\">the guide</a> for more.</p>\
         <div style=\"display:none\"><p>hidden spam text that must not appear</p></div>\
         </article></body></html>",
        "https://ex.com/report");
    assert_eq!(page.title.as_deref(), Some("Real Title"));
    assert!(page.links.contains(&"https://cdn.ex.com/docs/guide.html".to_string()),
            "{:?}", page.links);
    assert!(!page.text.contains("hidden spam"), "{}", page.text);

    // An unclosed boilerplate div must not swallow everything after
    // its parent closes.
    let page = extract(
        "<html><body><article><div class=\"sidebar\"><p>junk links here</p></article>\
         <p>The real story continues here with enough words to count as content \
         for the reader. It has several sentences. Each one adds a little more \
         detail about what happened and why it matters to people.</p></body></html>",
        "https://ex.com/story");
    assert!(page.text.contains("real story"), "{}", page.text);
    assert!(!page.text.contains("junk links"), "{}", page.text);
}

#[test]
fn readability_prefers_tight_article_over_whole_page() {
    let para = "Deep sea mining involves extracting minerals from the ocean floor, \
        often at depths greater than two hundred metres. Supporters argue it could \
        supply metals needed for batteries, while critics warn about damage to \
        fragile ecosystems that recover slowly over many decades of time.";
    let html = format!(
        "<html><body><div><p>Short intro teaser.</p></div>\
         <article><p>{para}</p><p>{para}</p></article>\
         <div><p>Trailing teaser text.</p></div></body></html>");
    let page = extract(&html, "https://ex.com/report");
    assert!(page.text.contains("ocean floor"), "{}", page.text);
    assert!(!page.text.contains("teaser"), "{}", page.text);
}

#[test]
fn markdown_escapes_html_and_line_start_structure() {
    let md = html_to_markdown(
        "<p>&lt;img src=x onerror=alert(1)&gt;</p><p>- not a list</p>\
         <p>&gt; not a quote</p><p>1. not a list either</p>",
        "https://ex.com/");
    assert!(md.contains("\\<img"), "{md}");
    assert!(md.contains("\\- not a list"), "{md}");
    assert!(md.contains("\\> not a quote"), "{md}");
    assert!(md.contains("1\\. not a list either"), "{md}");
}

#[test]
fn markdown_unclosed_inline_and_table_at_eof() {
    let md = html_to_markdown(
        "<p>some <strong>bold and <a href=\"/x\">a link</p>",
        "https://ex.com/");
    assert!(md.contains("**bold and [a link](https://ex.com/x)**"), "{md}");
    let md = html_to_markdown(
        "<table><tr><th>A</th><th>B</th></tr><tr><td>1<td>2",
        "https://ex.com/");
    assert!(md.contains("| A | B |"), "{md}");
    assert!(md.contains("| 1 | 2 |"), "{md}");
}

#[test]
fn markdown_ol_value_reversed_and_huge_start() {
    let md = html_to_markdown(
        "<ol reversed><li>three</li><li>two</li><li>one</li></ol>\
         <ol start=\"9223372036854775807\"><li>max</li><li>next</li></ol>",
        "https://ex.com/");
    assert!(md.contains("3. three"), "{md}");
    assert!(md.contains("2. two"), "{md}");
    assert!(md.contains("1. one"), "{md}");
    assert!(md.contains("9223372036854775807. max"), "{md}");
}

#[test]
fn dedupe_wordless_near_duplicates_and_ledger_validation() {
    let (kept, dropped) = dedupe(
        vec!["!!!".to_string(), "???".to_string(),
             "real words about a topic here".to_string()],
        |s: &String| s.as_str(), 3);
    assert_eq!(kept.len(), 2);
    assert_eq!(dropped, 1);
    // A loaded ledger with duplicate ids is corrupt: refuse it rather
    // than letting `get` return the wrong entry.
    let dup = r#"{"entries":[
        {"id":1,"url":"https://ex.com/a","title":null,"author":null,
         "published":null,"accessed_at":"t","content_hash":"aa","simhash":0,
         "word_count":1,"snippet":"s","revision":1},
        {"id":1,"url":"https://ex.com/b","title":null,"author":null,
         "published":null,"accessed_at":"t","content_hash":"bb","simhash":0,
         "word_count":1,"snippet":"s","revision":1}]}"#;
    assert!(CitationLedger::from_json(dup).is_none());
}

#[test]
fn report_title_cannot_inject_link_and_plan_restrict_host_port() {
    let body = "<html><head><title>[click](https://evil.example)</title></head>\
        <body><article><p>This is a sufficiently long paragraph about the topic \
        at hand, with several sentences. It explains the background clearly. \
        Readers can follow the argument without difficulty at all.</p>\
        </article></body></html>";
    let report = build_report(
        &[("https://ex.com/story".to_string(), body.to_string())],
        "2026-12-26T00:00:00Z");
    assert!(!report.markdown.contains("[click]("), "{}", report.markdown);

    let robots = parse_robots("User-agent: *\nAllow: /\n");
    let plan = plan_crawl(&["https://ex.com/a", "https://other.com/b"],
                          None, &robots, "Bot", Some("ex.com:443"), 10);
    assert_eq!(plan.queue, vec!["https://ex.com/a"]);
}
