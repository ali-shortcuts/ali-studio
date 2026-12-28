//! Regression tests from the 2026-12-26 bug-hunt cycle (news slice 2:
//! classify / extract / normalize / wire / persist / feed parse).
//!
//! Root pattern behind several cases: byte indices taken from a
//! Unicode-lowercased copy (`str::to_lowercase` can change byte
//! length, e.g. U+0130) were used to slice the original text, which
//! panics on a non-char-boundary or silently shifts the slice.

use unified_news::classify::{classify_article, extract_opportunity};
use unified_news::extract::{extract_from_html, ExtractOptions};
use unified_news::normalize::{parse_date_ms, parse_search_query};
use unified_news::wire::decode_body;
use unified_news::parse_feed;

const DOTTED_CAPITAL_I: char = '\u{0130}'; // lowercases to 3 bytes from 2

#[test]
fn extract_raw_tag_close_survives_length_changing_lowercase() {
    // Three U+0130 before a <script> whose content ends in a multibyte
    // char: the old lowercased-index slice landed inside that char.
    let dotted = DOTTED_CAPITAL_I.to_string().repeat(3);
    let html = format!(
        "<html><head><title>Story</title></head><body>{dotted}\
         <script>var x = '\u{00e9}';</script>\
         <article><p>{}</p></article></body></html>",
        "Flood water reached the old city bridge and rescue teams \
         moved families to higher ground before dawn broke over Herat. "
            .repeat(4)
    );
    let article = extract_from_html(&html, &ExtractOptions::default())
        .expect("article text must extract, not panic");
    assert!(article.text.contains("Flood water"), "{}", article.text);
    assert!(!article.text.contains("var x"), "{}", article.text);
}

#[test]
fn feed_summary_script_strip_survives_length_changing_lowercase() {
    let dotted = DOTTED_CAPITAL_I.to_string().repeat(3);
    let xml = format!(
        "<rss><channel><title>Wire</title><item><title>Story</title>\
         <link>https://e.af/1</link>\
         <description><![CDATA[{dotted}<script>alert(1)</script> Visible summary]]></description>\
         </item></channel></rss>"
    );
    let items = parse_feed(&xml, "Wire");
    assert_eq!(items.len(), 1);
    assert!(
        items[0].summary.contains("Visible summary"),
        "{:?}",
        items[0].summary
    );
    assert!(
        !items[0].summary.contains("alert") && !items[0].summary.contains("<sc"),
        "{:?}",
        items[0].summary
    );
}

#[test]
fn opportunity_deadline_and_reference_survive_length_changing_lowercase() {
    let dotted = DOTTED_CAPITAL_I.to_string().repeat(3);
    let now = parse_date_ms("2026-12-21T00:00:00Z").unwrap();
    let opp = extract_opportunity(
        Some("afghanistan-jobs-opportunities"),
        "World Bank Program Officer vacancy in Kabul",
        &format!(
            "{dotted} Full-time. Reference No: WB-2026-114. Deadline: 15/01/2027."
        ),
        now,
    )
    .expect("opportunity fields must extract");
    assert_eq!(opp.reference_number.as_deref(), Some("WB-2026-114"));
    assert_eq!(
        opp.deadline_ms,
        parse_date_ms("2027-01-15T00:00:00Z").or(opp.deadline_ms),
        "deadline present"
    );
    assert!(opp.deadline_ms.is_some(), "deadline must not be lost");
    // Exact instant: 2027-01-15 UTC midnight.
    assert_eq!(opp.deadline_ms, Some(1_799_971_200_000));
}

#[test]
fn opportunity_invalid_calendar_deadline_is_not_rolled_over() {
    let now = parse_date_ms("2026-12-21T00:00:00Z").unwrap();
    for bad in ["31/02/2027", "29/02/2027", "31/04/2027"] {
        let opp = extract_opportunity(
            Some("afghanistan-jobs-opportunities"),
            "World Bank Officer vacancy in Kabul",
            &format!("Deadline: {bad}."),
            now,
        )
        .expect("other fields still extract");
        assert_eq!(opp.deadline_ms, None, "{bad} is not a real date");
    }
    // A real leap day still parses.
    let opp = extract_opportunity(
        Some("afghanistan-jobs-opportunities"),
        "World Bank Officer vacancy in Kabul",
        "Deadline: 29/02/2028.",
        now,
    )
    .unwrap();
    assert!(opp.deadline_ms.is_some());
}

#[test]
fn hostile_huge_year_dates_reject_instead_of_overflowing() {
    assert_eq!(
        parse_date_ms("Mon, 21 Dec 99999999999999999 06:30:00 GMT"),
        None
    );
    assert_eq!(parse_date_ms("21 Dec 99999999999999999"), None);
    let q = parse_search_query("after:99999999999999999-01-01 flood");
    assert_eq!(q.after_ms, None);
    // Ordinary dates still parse.
    assert!(parse_date_ms("Mon, 21 Dec 2026 06:30:00 GMT").is_some());
}

#[test]
fn charset_header_spacing_quotes_and_windows_1252() {
    // Spaces around '=' and single quotes are legal header shapes;
    // the declared charset must not be silently ignored.
    let bytes = [0xd3u8, 0xed, 0xe1, 0xc7, 0xc8];
    let text = decode_body(&bytes, "text/html; charset = 'windows-1256'");
    assert!(text.contains('\u{633}'), "{text:?}");
    // windows-1252 0x80..=0x9F is punctuation, not C1 controls.
    let text = decode_body(&[0x93, b'H', 0x94, 0x85, 0x80], "text/html; charset=windows-1252");
    assert_eq!(text, "\u{201c}H\u{201d}\u{2026}\u{20ac}");
    // ISO-8859-1 keeps the C1 range as-is.
    let text = decode_body(&[0x93], "text/html; charset=iso-8859-1");
    assert_eq!(text, "\u{0093}");
}

#[test]
fn province_scoped_feed_needs_a_path_segment_match() {
    // A longer segment merely starting with a province id, and a
    // province named only in the query string, must not win.
    let c = classify_article(
        Some("afghanistan-provinces"),
        Some("afghanistan-province"),
        "https://e.af/feeds/heratabad.xml",
        "Road reopened",
        "",
    );
    assert_eq!(c.province_id, None);
    let c = classify_article(
        Some("afghanistan-provinces"),
        Some("afghanistan-province"),
        "https://e.af/feeds/kabul.xml?next=/herat",
        "Road reopened",
        "",
    );
    assert_eq!(c.province_id.as_deref(), Some("kabul"));
    // The plain segment form still resolves.
    let c = classify_article(
        Some("afghanistan-provinces"),
        Some("afghanistan-province"),
        "https://e.af/feeds/herat.xml",
        "Road reopened",
        "",
    );
    assert_eq!(c.province_id.as_deref(), Some("herat"));
}

#[cfg(unix)]
#[test]
fn atomic_write_preserves_existing_file_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!(
        "unified-news-bughunt2-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("registry.json");
    std::fs::write(&path, b"{}").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    unified_news::persist::atomic_write(&path, b"{\"a\":1}").unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "private registry must not widen on rewrite");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"a\":1}");
    let _ = std::fs::remove_dir_all(&dir);
}
