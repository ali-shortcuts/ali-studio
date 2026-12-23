//! Wave 15 labelled dedupe/cluster quality measurement.
//!
//! A hand-labelled sample (story group per item; fa/ps/en coverage,
//! wire rewrites, excerpts, hard negatives: same province+event with
//! different numbers, generic titles, unrelated singletons) is run
//! through the production ingest path and scored pairwise
//! (precision / recall / F1 over same-cluster pairs). Persian and
//! Pashto strings below are content data under test, not UI text;
//! every label and assertion message is English.
//!
//! Run with `-- --nocapture` to see the measured numbers and every
//! missed / false pair by group name.

use unified_news::store::{FeedMeta, NewsDb};
use unified_news::NewsItem;

/// (group, language, source, title, summary)
const SAMPLE: &[(&str, &str, &str, &str, &str)] = &[
    // A: Herat flood, 12 dead / 340 homes (en wire + rewrite + fa + ps)
    ("herat-flood-a", "en", "Wire EN",
     "Herat floods kill 12 people, officials say",
     "Floods swept through Herat province on Monday killing at least 12 people and destroying 340 homes in Injil district, officials said. Rescue teams were dispatched to the worst hit villages where roads were cut off and drinking water ran short."),
    ("herat-flood-a", "en", "Daily EN",
     "Twelve dead as floodwater spreads across Herat",
     "Rescue teams were dispatched to the worst hit villages of Herat where roads were cut off and drinking water ran short after floods swept through the province on Monday. Officials said 12 people were killed and 340 homes destroyed in Injil district."),
    ("herat-flood-a", "fa", "Wire FA",
     "سیلاب در هرات ۱۲ کشته برجا گذاشت",
     "در پی سیلاب در ولسوالی انجیل ولایت هرات ۳۴۰ خانه ویران شد و تیم‌های نجات به روستاهای آسیب‌دیده اعزام شدند."),
    ("herat-flood-a", "ps", "Wire PS",
     "په هرات کې سېلاب ۱۲ تنه ووژل",
     "د هرات ولایت په انجیل ولسوالۍ کې ۳۴۰ کورونه ویجاړ شول او د ژغورنې ډلې زیانمنو کلیو ته واستول شوې."),
    // B: Kandahar blast, 5 dead / 23 wounded (en + fa + ps)
    ("kandahar-blast", "en", "Wire EN",
     "Kandahar blast kills 5 people near market",
     "An explosion near a crowded market in Kandahar killed 5 people and wounded 23 others on Tuesday morning, local officials reported. Security forces sealed off the area while ambulances carried the wounded to hospital."),
    ("kandahar-blast", "fa", "Daily FA",
     "انفجار در قندهار ۵ کشته برجا گذاشت",
     "انفجار نزدیک یک بازار شلوغ در قندهار ۲۳ نفر را زخمی کرد و نیروهای امنیتی ساحه را محاصره کردند."),
    ("kandahar-blast", "ps", "Daily PS",
     "په کندهار کې چاودنې ۵ تنه ووژل",
     "په کندهار کې د بازار سره نږدې چاودنه کې ۲۳ تنه ټپیان شول او امنیتي ځواکونو سیمه کلابنده کړه."),
    // C: Kabul cricket win, 6 wickets / 250 runs (en + en rewrite + fa)
    ("kabul-cricket", "en", "Sports EN",
     "Afghanistan beat rivals by 6 wickets in Kabul cricket final",
     "Afghanistan chased down 250 runs to win the cricket final in Kabul by 6 wickets, sparking celebrations among fans who filled the stadium and waved flags long after the last ball."),
    ("kabul-cricket", "en", "Wire EN",
     "Kabul stadium celebrates as Afghanistan win cricket final",
     "Fans filled the Kabul stadium as Afghanistan chased 250 runs and won the cricket final by 6 wickets, waving flags long after the last ball was bowled on Sunday evening."),
    ("kabul-cricket", "fa", "Sports FA",
     "پیروزی تیم کرکت افغانستان در کابل با اختلاف ۶ ویکت",
     "تیم کرکت افغانستان با تعقیب هدف ۲۵۰ دوش در مسابقه نهایی کابل پیروز شد و هواداران در ورزشگاه جشن گرفتند."),
    // D: Badakhshan earthquake, magnitude 5.8 / 40 houses (en + fa)
    ("badakhshan-quake", "en", "Wire EN",
     "Earthquake of magnitude 5.8 strikes Badakhshan",
     "An earthquake measuring 5.8 struck Badakhshan province before dawn, damaging 40 houses in remote mountain villages and injuring several residents, officials reported."),
    ("badakhshan-quake", "fa", "Wire FA",
     "زلزله ۵٫۸ ریشتری بدخشان را لرزاند",
     "زلزله‌ای به بزرگی ۵٫۸ در ولایت بدخشان ۴۰ خانه را در روستاهای کوهستانی آسیب رساند و چند نفر زخمی شدند."),
    // E: Nangarhar road crash, 9 dead / 14 injured (en + ps)
    ("nangarhar-crash", "en", "Daily EN",
     "Bus crash in Nangarhar kills 9 passengers",
     "A bus collided with a truck on the highway in Nangarhar province, killing 9 passengers and injuring 14 others, traffic police said. The road was closed for several hours."),
    ("nangarhar-crash", "ps", "Wire PS",
     "په ننګرهار کې ترافیکي پېښې ۹ تنه ووژل",
     "په ننګرهار ولایت کې د بس او لارۍ ټکر کې ۱۴ تنه ټپیان شول او لویه لاره د څو ساعتونو لپاره وتړل شوه."),
    // F: Balkh market fire, 30 shops / 2 injured (en + fa)
    ("balkh-fire", "en", "Wire EN",
     "Fire destroys 30 shops in Balkh market",
     "A fire swept through a market in Balkh province overnight, destroying 30 shops and injuring 2 firefighters before crews brought the blaze under control at dawn."),
    ("balkh-fire", "fa", "Daily FA",
     "آتش‌سوزی در بازار بلخ ۳۰ دکان را خاکستر کرد",
     "آتش‌سوزی شبانه در بازار ولایت بلخ ۲ آتش‌نشان را زخمی کرد و تا صبح ادامه یافت تا آتش مهار شد."),
    // G: a DIFFERENT Herat flood, 3 dead / 40 homes (hard negative vs A)
    ("herat-flood-g", "en", "Daily EN",
     "Three dead as water rises in Herat province",
     "Floodwater rose in a Herat district after heavy rain, killing 3 people and damaging 40 homes, the provincial governor office said in a statement on Friday."),
    ("herat-flood-g", "fa", "Wire FA",
     "سیلاب تازه در هرات ۳ کشته برجا گذاشت",
     "سیلاب تازه در یک ولسوالی هرات پس از باران شدید ۴۰ خانه را آسیب رساند و مقام‌های محلی هشدار دادند."),
    // H: Kabul explosion, 7 dead / 31 wounded (en + fa)
    ("kabul-blast", "en", "Wire EN",
     "Explosion in Kabul kills 7 people",
     "An explosion at a bus stop in Kabul killed 7 people and wounded 31 others during the morning rush hour, police said. No group immediately claimed responsibility."),
    ("kabul-blast", "fa", "Daily FA",
     "انفجار در کابل ۷ کشته برجا گذاشت",
     "انفجار در یک ایستگاه بس در کابل ۳۱ نفر را زخمی کرد و پولیس ساحه را محاصره کرد."),
    // I: Pakistan trade closure cost (en + en rewrite + fa), no province
    ("pakistan-trade", "en", "Daily EN",
     "Pakistan says Afghanistan trade closure cost $1.5 billion",
     "Pakistan said the closure of trade routes with Afghanistan has cost its economy $1.5 billion, as border crossings remained shut for a third month and traders demanded reopening."),
    ("pakistan-trade", "en", "Wire EN",
     "Trade closure with Afghanistan cost Pakistan $1.5 billion, minister says",
     "Border crossings between Pakistan and Afghanistan remained shut for a third month, and a minister said the trade closure has cost the economy $1.5 billion while traders demanded reopening."),
    ("pakistan-trade", "fa", "Wire FA",
     "پاکستان: بسته‌ماندن تجارت با افغانستان ۱٫۵ میلیارد دالر زیان رسانده است",
     "مقام‌های پاکستان گفتند بسته‌ماندن گذرگاه‌های مرزی با افغانستان برای سومین ماه ادامه دارد و تاجران خواستار بازگشایی شدند."),
    // J: Afghanistan Premier League starts January 7 (ps + en + fa)
    ("apl-jan7", "ps", "Sports PS",
     "د افغانستان کرېکټ غوره ليګ د جنورۍ پر اوومه پيلېږي",
     "د افغانستان کرېکټ غوره ليګ به د جنورۍ پر اوومه په شارجه کې پيل شي او شپږ لوبډلې به پکې ګډون وکړي."),
    ("apl-jan7", "en", "Sports EN",
     "Afghanistan Premier League rescheduled to begin on January 7 in Sharjah",
     "The Afghanistan Premier League cricket tournament will begin on January 7 in Sharjah, with six teams taking part in the rescheduled competition, organisers announced."),
    ("apl-jan7", "fa", "Sports FA",
     "لیگ برتر کرکت افغانستان ۷ جنوری در شارجه آغاز می‌شود",
     "لیگ برتر کرکت افغانستان به تاریخ ۷ جنوری در شارجه با حضور شش تیم آغاز خواهد شد، برگزارکنندگان اعلام کردند."),
    // K: Iran blames US for Iraq strike, three killed (fa + en)
    ("iran-iraq-strike", "fa", "Wire FA",
     "ایران آمریکا را مسئول کشته‌ شدن سه ایرانی در عراق دانست",
     "ایران آمریکا را مسئول حمله‌ای در عراق دانست که در آن سه ایرانی و یک عراقی کشته شدند و تهران خواستار پاسخگویی شد."),
    ("iran-iraq-strike", "en", "Wire EN",
     "Iran blames US for Iraq strike that killed three Iranians",
     "Iran blamed the United States for a strike in Iraq that killed three Iranians and an Iraqi, and Tehran demanded accountability for the attack on its citizens."),
    // L: WHO campaign reached 146,000 people (en + fa scale word)
    ("who-campaign", "en", "Daily EN",
     "WHO: 146,000 people reached with health awareness campaigns in Afghanistan",
     "The World Health Organization said 146,000 people were reached with health awareness campaigns across Afghanistan, covering vaccination, nutrition and disease prevention in remote districts."),
    ("who-campaign", "fa", "Wire FA",
     "سازمان صحی جهان: ۱۴۶ هزار نفر در افغانستان تحت پوشش کمپاین آگاهی صحی قرار گرفتند",
     "سازمان صحی جهان گفت کمپاین‌های آگاهی صحی در ولسوالی‌های دورافتاده افغانستان واکسین و تغذیه را پوشش داده است."),
    // M: UN hunger warning, 17 million (en + fa scale word)
    ("un-hunger", "en", "Wire EN",
     "UN warns 17 million people face hunger in Afghanistan",
     "The United Nations warned that 17 million people face acute hunger in Afghanistan this winter and appealed for emergency food aid for the most vulnerable families."),
    ("un-hunger", "fa", "Daily FA",
     "ملل متحد: ۱۷ میلیون نفر در افغانستان با گرسنگی روبه‌رو هستند",
     "ملل متحد هشدار داد که میلیون‌ها خانواده در زمستان امسال در افغانستان به کمک‌های غذایی اضطراری نیاز دارند."),
    // Hard-negative singletons: same province/event, other numbers.
    ("herat-flood-other", "en", "Wire EN",
     "Herat flood warning issued for 8 districts",
     "Officials issued a flood warning for 8 districts of Herat and said 90 families were moved to higher ground as river levels kept rising through the night."),
    ("kandahar-blast-other", "fa", "Wire FA",
     "انفجار کوچک در قندهار ۲ زخمی برجا گذاشت",
     "انفجار کوچک نزدیک یک پوسته امنیتی در قندهار ۶ موتر را آسیب رساند و ساحه برای بررسی بسته شد."),
    // Generic titles, unrelated stories (must neither drop nor cluster).
    ("briefing-1", "en", "Daily EN",
     "Daily briefing",
     "Officials described road repairs, school reopenings and market prices in a long briefing for residents of the province today."),
    ("briefing-2", "en", "Wire EN",
     "Daily briefing",
     "Cricket training, football fixtures and stadium repairs dominated the sports segment of the morning programme for listeners."),
    // Unrelated singletons.
    ("gold-price", "en", "Daily EN",
     "Gold prices climb in Kabul markets",
     "Gold prices climbed in Kabul markets this week as traders reported strong demand ahead of the wedding season and a weaker currency."),
    ("school-reopen", "fa", "Daily FA",
     "مکتب‌های دخترانه در بامیان بازگشایی شدند",
     "مکتب‌های دخترانه در ولایت بامیان پس از ماه‌ها تعطیلی بازگشایی شدند و شاگردان به صنف‌ها برگشتند."),
    ("road-paving", "ps", "Daily PS",
     "په خوست کې د سړک جوړولو چارې پيل شوې",
     "په خوست ولایت کې د یوه سړک د جوړولو چارې پيل شوې چې کلي به له ښار سره ونښلوي."),
    ("museum-copy", "en", "Wire EN",
     "Museum discovers copy is an original masterpiece",
     "A museum has discovered that a painting long dismissed as a copy is an original masterpiece worth millions, curators announced after months of laboratory analysis."),
    // Wave 16 groups.
    // N: Badakhshan avalanche, compound number word vs fa digits.
    ("badakhshan-avalanche", "en", "Wire EN",
     "Avalanche kills twenty-five people in Badakhshan",
     "An avalanche buried 40 houses in a remote Badakhshan village, killing twenty-five people as rescuers dug through deep snow searching for survivors."),
    ("badakhshan-avalanche", "fa", "Wire FA",
     "برفکوچ در بدخشان ۲۵ کشته برجا گذاشت",
     "برفکوچ در یک روستای دورافتاده بدخشان ۴۰ خانه را زیر برف برد و تیم‌های نجات در جستجوی بازماندگان هستند."),
    // O: Kabul protest, 300 protesters / 12 detained (en + fa).
    ("kabul-protest", "en", "Daily EN",
     "Protest in Kabul draws 300 people over water shortages",
     "About 300 people joined a protest in Kabul over water shortages, and police detained 12 demonstrators near the city center on Wednesday."),
    ("kabul-protest", "fa", "Daily FA",
     "اعتراض در کابل با حضور ۳۰۰ نفر برگزار شد",
     "حدود ۳۰۰ نفر در اعتراض به کمبود آب در کابل شرکت کردند و پولیس ۱۲ معترض را بازداشت کرد."),
    // P: Takhar earthquake, decimal-comma magnitude (en) vs fa.
    ("takhar-quake", "en", "Wire EN",
     "Earthquake of magnitude 5,8 strikes Takhar province",
     "An earthquake measuring 5,8 struck Takhar province at dawn, damaging 18 houses in mountain villages and injuring several residents."),
    ("takhar-quake", "fa", "Wire FA",
     "زلزله ۵٫۸ ریشتری تخار را لرزاند",
     "زلزله‌ای به بزرگی ۵٫۸ در ولایت تخار ۱۸ خانه را در روستاهای کوهستانی آسیب رساند."),
    // A-update: same Herat flood story, toll revised 12 -> 15,
    // homes figure unchanged (must stay in group A's cluster).
    ("herat-flood-a", "en", "Wire EN",
     "Herat flood death toll rises to 15, officials say",
     "Floods swept through Herat province on Monday killing at least 15 people and destroying 340 homes in Injil district, officials said. Rescue teams were dispatched to the worst hit villages where roads were cut off and drinking water ran short."),
    ("herat-flood-a", "fa", "Daily FA",
     "شمار قربانیان سیلاب هرات به ۱۵ نفر رسید",
     "در پی سیلاب در ولسوالی انجیل ولایت هرات ۳۴۰ خانه ویران شد و تیم‌های نجات به روستاهای آسیب‌دیده اعزام شدند و شمار کشته‌ها به ۱۵ نفر رسید."),
    // Hard negative: a different, small Kabul protest.
    ("kabul-protest-other", "en", "Daily EN",
     "Small protest in Kabul over bus fares",
     "About 40 people held a brief protest in Kabul over bus fares before dispersing peacefully, witnesses said on Thursday afternoon."),
];

fn meta(source: &str, lang: &str, idx: usize) -> FeedMeta {
    FeedMeta {
        source_name: source.into(),
        category_key: None,
        language: Some(lang.into()),
        scope: None,
        feed_url: format!("https://source-{idx}.example.af/rss"),
        priority: 3,
        official_realtime: false,
    }
}

#[test]
fn labelled_cluster_quality_measured() {
    let base: u128 = 1_800_000_000_000;
    let mut db = NewsDb::new();
    // Round-robin interleave groups like real multi-feed ingest:
    // sort by (position within group, group order) is complex; the
    // sample order already interleaves languages, and ingest is
    // one item per call so every item faces the full prior store.
    let mut inserted = 0usize;
    for (i, (group, lang, source, title, summary)) in SAMPLE.iter().enumerate() {
        let item = NewsItem {
            title: (*title).into(),
            link: format!("https://source-{i}.example.af/story/{group}"),
            summary: (*summary).into(),
            source: (*source).into(),
            category: "general".into(),
            fetched_ms: base + (i as u128) * 60_000,
            guid: None,
            published_ms: Some((base + (i as u128) * 60_000) as i64),
            author: None,
            image_url: None,
            full_text: None,
            extraction_method: None,
        };
        let r = db.ingest_items(vec![item], &meta(source, lang, i));
        inserted += r.inserted;
        assert_eq!(r.inserted, 1, "sample item {i} ({group}) must insert: {r:?}");
    }
    assert_eq!(inserted, SAMPLE.len());
    assert_eq!(db.len(), SAMPLE.len());

    // Map each sample item to its stored cluster via its URL.
    let cluster_of: Vec<String> = SAMPLE
        .iter()
        .enumerate()
        .map(|(i, (group, ..))| {
            let url = format!("https://source-{i}.example.af/story/{group}");
            db.articles
                .iter()
                .find(|a| a.original_url == url)
                .unwrap_or_else(|| panic!("stored article for {url}"))
                .cluster_id
                .clone()
        })
        .collect();

    let (mut tp, mut fp, mut fn_) = (0usize, 0usize, 0usize);
    let mut misses: Vec<String> = Vec::new();
    let mut false_pairs: Vec<String> = Vec::new();
    for i in 0..SAMPLE.len() {
        for j in (i + 1)..SAMPLE.len() {
            let same_label = SAMPLE[i].0 == SAMPLE[j].0;
            let same_cluster = cluster_of[i] == cluster_of[j];
            match (same_label, same_cluster) {
                (true, true) => tp += 1,
                (false, true) => {
                    fp += 1;
                    false_pairs.push(format!("{} <> {}", SAMPLE[i].0, SAMPLE[j].0));
                }
                (true, false) => {
                    fn_ += 1;
                    misses.push(format!(
                        "{} ({} vs {})",
                        SAMPLE[i].0, SAMPLE[i].1, SAMPLE[j].1
                    ));
                }
                (false, false) => {}
            }
        }
    }
    let precision = tp as f64 / (tp + fp).max(1) as f64;
    let recall = tp as f64 / (tp + fn_).max(1) as f64;
    let f1 = 2.0 * precision * recall / (precision + recall).max(f64::EPSILON);
    let groups = {
        let mut g: Vec<&str> = SAMPLE.iter().map(|s| s.0).collect();
        g.sort();
        g.dedup();
        g.len()
    };
    println!(
        "labelled sample: items={} groups={} tp={tp} fp={fp} fn={fn_} \
         precision={precision:.3} recall={recall:.3} f1={f1:.3}",
        SAMPLE.len(),
        groups
    );
    println!("missed pairs: {misses:?}");
    println!("false pairs: {false_pairs:?}");
    assert!(precision >= 0.90, "precision {precision:.3} < 0.90; false pairs {false_pairs:?}");
    assert!(recall >= 0.85, "recall {recall:.3} < 0.85; missed pairs {misses:?}");
}

#[test]
fn labelled_dedupe_quality_measured() {
    let base: u128 = 1_800_000_000_000;
    let mut db = NewsDb::new();
    let mk = |title: &str, link: &str, guid: Option<&str>, summary: &str, i: u128| NewsItem {
        title: title.into(),
        link: link.into(),
        summary: summary.into(),
        source: "Wire EN".into(),
        category: "general".into(),
        fetched_ms: base + i * 60_000,
        guid: guid.map(|g| g.into()),
        published_ms: Some((base + i * 60_000) as i64),
        author: None,
        image_url: None,
        full_text: None,
        extraction_method: None,
    };
    let summary = "Floods swept through Herat province on Monday killing at least \
        twelve people and destroying hundreds of homes, officials said today.";
    let cases: Vec<(NewsItem, bool, &str)> = vec![
        (mk("Herat floods kill twelve people", "https://a.example.af/1", Some("g1"), summary, 0), true, "first insert"),
        // Tracking parameters + www + trailing slash: same story URL.
        (mk("Herat floods kill twelve people", "https://www.a.example.af/1/?utm_source=feed&fbclid=x", Some("g1"), summary, 1), false, "tracking-url duplicate"),
        // Same GUID, rewritten URL, same source.
        (mk("Herat floods kill twelve people update", "https://a.example.af/1-new-slug", Some("g1"), summary, 2), false, "guid duplicate"),
        // Same title, same source, fresh URL, no GUID.
        (mk("Herat floods kill twelve people", "https://a.example.af/2", None, "Different summary text that is long enough to carry its own identity here.", 3), false, "title duplicate same source"),
        // Generic title, same source, same substantial summary, fresh URL.
        (mk("Daily briefing", "https://a.example.af/brief/1", None, summary, 4), true, "generic title first"),
        (mk("Daily briefing", "https://a.example.af/brief/2", None, summary, 5), false, "generic title content duplicate"),
        // Generic title, different summary: a different story, inserts.
        (mk("Daily briefing", "https://a.example.af/brief/3", None,
            "Farmers discussed wheat prices, irrigation water and seed distribution for the coming planting season.", 6), true, "generic title different story"),
        // Same GUID string from a DIFFERENT source is not a duplicate.
        (mk("Kabul cricket final draws huge crowd", "https://b.example.af/9", Some("g1"),
            "Fans filled the Kabul stadium for the cricket final on Sunday evening in large numbers.", 7), true, "guid reuse other source"),
    ];
    let mut correct = 0usize;
    for (idx, (item, expect_insert, name)) in cases.into_iter().enumerate() {
        // Item 7 comes from another source/feed.
        let m = if idx == 7 { meta("Other EN", "en", 99) } else { meta("Wire EN", "en", 0) };
        let r = db.ingest_items(vec![item], &m);
        let ok = (r.inserted == 1) == expect_insert;
        if ok { correct += 1; }
        println!("dedupe case {name}: expect_insert={expect_insert} report={r:?} ok={ok}");
        assert!(ok, "dedupe case {name} failed: {r:?}");
    }
    println!("labelled dedupe: {correct}/8 correct, stored={}", db.len());
    assert_eq!(db.len(), 4);
}
